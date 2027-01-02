//! The logic of the letters to the readers. It has subscribed to the books that come back and to the
//! loans that begin, and does not know who publishes them. All stands in memory.

#![expect(
    clippy::unused_async_trait_impl,
    refining_impl_trait,
    reason = "the interfaces are made for logic that waits and for an answer that borrows, and here all stands in memory"
)]

use std::{
    convert::Infallible,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use books_api::{
    Book, BooksServiceClient, GetBookRequest, WatchReturnsResponse, books_service::GetBook,
};
use buffa_types::google::protobuf;
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use jiff::Timestamp;
use letters_api::{
    Letter, LettersService, LettersServiceExt, ListLettersRequest, ListLettersResponse, Subject,
    WaitForBookRequest, WaitForBookResponse, letters_service::WaitForBook,
};
use loans_api::WatchLoansResponse;
use tokio::time::sleep;
use unisono::{Neighbour, Subscriber, problem::Problem as _};
use unisono_auth::Caller;

/// How many letters are told at once when whoever calls does not say it. The contract tells of it.
const USUALLY: i32 = 100;

/// The letters, and the wishes of those who wait for a book.
pub struct Letters {
    books: BooksServiceClient<Neighbour>,
    /// How long the post takes before the library can go on with the next letter.
    post_takes: Duration,
    /// When the program has started: the numbers begin anew then, and this tells the letters of now from
    /// those that somebody has from before.
    begun: i64,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    wishes: Vec<Wish>,
    /// Each with the one to whom it is. The mark after one is its place here, and 0 stands before all.
    letters: Vec<(String, Letter)>,
}

#[derive(Clone, Eq, PartialEq)]
struct Wish {
    reader: String,
    book_id: String,
}

/// Writes to everybody who waits for the book that has come back.
impl Subscriber<WatchReturnsResponse> for Letters {
    type Error = Infallible;

    async fn receive(&self, one: &WatchReturnsResponse) -> Result<(), Infallible> {
        sleep(self.post_takes).await;
        self.tell(&one.returned.book);
        Ok(())
    }
}

/// Writes to a reader until when they have the book that they have just got.
impl Subscriber<WatchLoansResponse> for Letters {
    type Error = Infallible;

    async fn receive(&self, one: &WatchLoansResponse) -> Result<(), Infallible> {
        sleep(self.post_takes).await;
        let lent = &one.lent;
        let letter = Letter {
            subject: Some(Subject::SUBJECT_BOOK_IS_LENT.into()),
            book_id: lent.loan.book_id.clone(),
            title: lent.loan.title.clone(),
            due: lent.loan.due.clone(),
            ..Letter::default()
        };
        self.write(
            &mut self.kept(),
            lent.reader.clone().unwrap_or_default(),
            letter,
        );
        Ok(())
    }
}

impl Letters {
    /// None yet, with the way to the books, and with a post that takes so long.
    #[must_use]
    pub fn new(books: &Neighbour, post_takes: Duration) -> Arc<Self> {
        Arc::new(Self {
            books: books.client(BooksServiceClient::new),
            post_takes,
            begun: Timestamp::now().as_millisecond(),
            kept: Mutex::default(),
        })
    }

    /// The service for readers.
    pub fn letters(self: &Arc<Self>) -> Router {
        LettersServiceExt::register(Arc::clone(self), Router::new())
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes to everybody who waits for this book, when a copy of it is there. Their wishes end with it.
    fn tell(&self, book: &Book) {
        if book.copies.unwrap_or_default() == 0 {
            return;
        }
        let number = book.id.as_deref().unwrap_or_default();
        let title = book.title.as_deref().unwrap_or_default();
        let mut kept = self.kept();
        let (those, others) = std::mem::take(&mut kept.wishes)
            .into_iter()
            .partition(|wish| wish.book_id == number);
        kept.wishes = others;
        let those: Vec<Wish> = those;
        for wish in those {
            let letter = Letter::default().with_subject(Subject::SUBJECT_BOOK_IS_BACK);
            let letter = letter.with_book_id(number).with_title(title);
            self.write(&mut kept, wish.reader, letter);
        }
    }

    /// Gives the letter the next number.
    fn write(&self, kept: &mut Kept, reader: String, letter: Letter) {
        let now = protobuf::Timestamp {
            seconds: Timestamp::now().as_second(),
            ..protobuf::Timestamp::default()
        };
        let letter = Letter {
            event_id: Some(format!("letter-{}-{}", self.begun, kept.letters.len() + 1)),
            happened_at: now.into(),
            ..letter
        };
        kept.letters.push((reader, letter));
    }

    async fn book(&self, number: &str) -> Result<Book, ConnectError> {
        let asked = GetBookRequest::default().with_id(number);
        let found = self.books.get_book(asked).await?;
        Ok(found.into_owned().book.into_option().unwrap_or_default())
    }

    /// The place that a mark names, when it is one of now.
    fn place(&self, mark: &str) -> Option<usize> {
        let (begun, place) = mark.split_once('-')?;
        let is_of_now = begun.parse() == Ok(self.begun);
        place.parse().ok().filter(|_| is_of_now)
    }
}

impl LettersService for Letters {
    async fn wait_for_book(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, WaitForBookRequest>,
    ) -> ServiceResult<WaitForBookResponse> {
        let wanted = Wish {
            reader: Caller::of(&call)?.id.clone(),
            book_id: request.book_id.unwrap_or_default().to_owned(),
        };
        let is_new = {
            let wishes = &mut self.kept().wishes;
            let is_new = !wishes.contains(&wanted);
            if is_new {
                wishes.push(wanted.clone());
            }
            is_new
        };
        // Only now: a copy that came back between a look at the shelf and the wish would be missed.
        match self.book(&wanted.book_id).await {
            Ok(book) => {
                self.tell(&book);
                Response::ok(WaitForBookResponse::default())
            }
            Err(error) => {
                if is_new {
                    // Whoever calls hears that it was in vain.
                    self.kept().wishes.retain(|wish| *wish != wanted);
                }
                Err(match GetBook::of(&error) {
                    Some(GetBook::BOOK_NOT_FOUND) => {
                        let text = "The library has no book with this number. FindBooks gives those it has.";
                        WaitForBook::BOOK_NOT_FOUND.with(ConnectError::not_found(text))
                    }
                    None => error,
                })
            }
        }
    }

    async fn list_letters(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, ListLettersRequest>,
    ) -> ServiceResult<ListLettersResponse> {
        let reader = Caller::of(&call)?;
        let letters = &self.kept().letters;
        let (mut mark, mut events) = (letters.len(), Vec::new());
        if let Some(after) = request.after {
            let after = self.place(after).filter(|after| *after <= mark);
            let after = after.ok_or_else(|| {
                ConnectError::out_of_range("Nobody knows any more what came after this mark.")
            })?;
            let limit = usize::try_from(request.limit.unwrap_or(USUALLY)).unwrap_or_default();
            let chosen = letters.iter().zip(1..).skip(after);
            let theirs = chosen.filter(|((to, _), _)| *to == reader.id);
            for ((_, letter), place) in theirs.take(limit) {
                events.push(letter.clone());
                if events.len() == limit {
                    mark = place;
                }
            }
        }
        Response::ok(ListLettersResponse {
            events,
            mark: Some(format!("{}-{mark}", self.begun)),
            ..ListLettersResponse::default()
        })
    }
}
