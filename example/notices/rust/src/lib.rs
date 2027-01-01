//! The logic of the letters to the readers. It hears what happens to the books and to the loans, and does
//! not know where they are.

#![expect(
    refining_impl_trait,
    reason = "the interface allows an answer that borrows, and this logic gives one of its own"
)]

mod keeper;

use std::{collections::BTreeSet, io, path::Path, sync::Arc, time::Duration};

use books_api::{
    Book, BooksServiceClient, GetBookRequest, ListReturnedBooksResponse,
    books_service::{GetBook, ListReturnedBooks},
};
use buffa_types::google::protobuf;
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use jiff::Timestamp;
use loans_api::{ListNewLoansResponse, loans_service::ListNewLoans};
use notices_api::{
    Letter, ListLettersRequest, ListLettersResponse, NoticesService, NoticesServiceExt, Subject,
    WaitForBookRequest, WaitForBookResponse, notices_service::WaitForBook,
};
use unisono::{Listener, Neighbour, problem::Problem as _};
use unisono_auth::Caller;

use crate::keeper::{Keeper, State, Wish, Written};

/// How many letters are told at once when whoever calls does not say it. The contract tells of it.
const USUALLY: i32 = 100;

/// The names of the marks. A listener that wants only some of the events has that in its name too, for with
/// another choice it begins anew.
const MARK_OF_RETURNED: &str = "book.returned";
const MARK_OF_NEW_LOANS: &str = "loan.begun";

/// The wishes and the letters.
pub struct Notices {
    books: BooksServiceClient<Neighbour>,
    kept: Keeper,
    /// How long both listeners wait before they ask for news again.
    every: Duration,
}

/// Why something was not done.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The folder cannot be read or written.
    #[error("what the notices keep: {0}")]
    Kept(#[from] io::Error),
    /// The books do not say what stands on the shelf.
    #[error(transparent)]
    Books(#[from] ConnectError),
}

impl From<Error> for ConnectError {
    fn from(error: Error) -> Self {
        match error {
            Error::Kept(_) => {
                Self::internal("The notices cannot be read or written.").with_source(error)
            }
            Error::Books(error) => error,
        }
    }
}

impl Notices {
    /// Takes up what stands in this folder, with the way to the books. So often it asks for news.
    ///
    /// # Errors
    ///
    /// When there is no such folder, and none can be made.
    pub async fn open(folder: &Path, books: &Neighbour, every: Duration) -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            books: books.client(BooksServiceClient::new),
            kept: Keeper::open(folder).await?,
            every,
        }))
    }

    /// The service for readers.
    pub fn notices(self: &Arc<Self>) -> Router {
        NoticesServiceExt::register(Arc::clone(self), Router::new())
    }

    async fn book(&self, number: &str) -> Result<Book, ConnectError> {
        let asked = GetBookRequest::default().with_id(number);
        let found = self.books.get_book(asked).await?;
        Ok(found.into_owned().book.into_option().unwrap_or_default())
    }

    async fn mark(&self, of: &str) -> Result<Option<String>, Error> {
        Ok(self.kept.now().await?.marks.remove(of))
    }

    /// Keeps this work together with the mark behind it, when the mark stands where the listener has asked
    /// from. If it does not, another copy of the program has done the work.
    async fn moves(
        &self,
        of: &str,
        after: Option<&str>,
        mark: &str,
        work: impl Fn(&mut State) + Send + Sync,
    ) -> Result<bool, Error> {
        let moved = self.kept.change(|now| {
            if now.marks.get(of).map(String::as_str) != after {
                return false;
            }
            now.marks.insert(of.to_owned(), mark.to_owned());
            work(now);
            true
        });
        Ok(moved.await?)
    }
}

impl State {
    /// Writes to everybody who waits for this book, when a copy of it is there. Their wishes end with it.
    fn tell(&mut self, book: &Book) {
        if book.copies.unwrap_or_default() == 0 {
            return;
        }
        let number = book.id.as_deref().unwrap_or_default();
        let (those, others) = std::mem::take(&mut self.wishes)
            .into_iter()
            .partition(|wish| wish.book_id == number);
        self.wishes = others;
        let those: Vec<Wish> = those;
        for wish in those {
            let letter = Letter::default().with_subject(Subject::SUBJECT_BOOK_IS_BACK);
            let title = book.title.as_deref().unwrap_or_default();
            self.write(wish.reader, letter.with_book_id(number).with_title(title));
        }
    }

    /// Writes a letter to a reader, with the next number.
    fn write(&mut self, reader: String, letter: Letter) {
        let now = protobuf::Timestamp {
            seconds: Timestamp::now().as_second(),
            ..protobuf::Timestamp::default()
        };
        let letter = Letter {
            event_id: Some(format!("letter-{}", self.letters.len() + 1)),
            happened_at: now.into(),
            ..letter
        };
        self.letters.push(Written { reader, letter });
    }
}

impl NoticesService for Notices {
    async fn wait_for_book(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, WaitForBookRequest>,
    ) -> ServiceResult<WaitForBookResponse> {
        let wanted = Wish {
            reader: Caller::of(&call)?.id.clone(),
            book_id: request.book_id.unwrap_or_default().to_owned(),
        };
        let is_new = self.kept.change(|now| {
            let is_new = !now.wishes.contains(&wanted);
            if is_new {
                now.wishes.push(wanted.clone());
            }
            is_new
        });
        let is_new = is_new.await.map_err(Error::Kept)?;
        // Only now: a copy that came back between a look at the shelf and the wish would be missed.
        match self.book(&wanted.book_id).await {
            Ok(book) => {
                let told = self.kept.change(|now| {
                    let all = now.letters.len();
                    now.tell(&book);
                    now.letters.len() > all
                });
                told.await.map_err(Error::Kept)?;
                Response::ok(WaitForBookResponse::default())
            }
            Err(error) => {
                if is_new {
                    // Whoever calls hears that it was in vain.
                    let forgotten = self.kept.change(|now| {
                        let all = now.wishes.len();
                        now.wishes.retain(|wish| *wish != wanted);
                        now.wishes.len() < all
                    });
                    forgotten.await.map_err(Error::Kept)?;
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
        let letters = self.kept.now().await.map_err(Error::Kept)?.letters;
        let (mut mark, mut events) = (letters.len(), Vec::new());
        if let Some(after) = request.after {
            let after = after.parse().ok().filter(|after| *after <= mark);
            let after = after.ok_or_else(|| {
                ConnectError::out_of_range("Nobody knows what came after this mark.")
            })?;
            let limit = usize::try_from(request.limit.unwrap_or(USUALLY)).unwrap_or_default();
            let chosen = letters.into_iter().zip(1..).skip(after);
            let theirs = chosen.filter(|(one, _)| one.reader == reader.id);
            for (one, place) in theirs.take(limit) {
                events.push(one.letter);
                if events.len() == limit {
                    mark = place;
                }
            }
        }
        Response::ok(ListLettersResponse {
            events,
            mark: Some(mark.to_string()),
            ..ListLettersResponse::default()
        })
    }
}

/// Writes to those who wait for a book that has come back.
impl Listener<ListReturnedBooks> for Notices {
    type Error = Error;

    fn every(&self) -> Duration {
        self.every
    }

    async fn mark(&self) -> Result<Option<String>, Error> {
        self.mark(MARK_OF_RETURNED).await
    }

    async fn heard(&self, after: &str, news: ListReturnedBooksResponse) -> Result<bool, Error> {
        let mark = news.mark.as_deref().unwrap_or_default();
        let work = |now: &mut State| {
            for event in &news.events {
                now.tell(&event.book);
            }
        };
        self.moves(MARK_OF_RETURNED, Some(after), mark, work).await
    }

    /// What came back before the mark of now nobody tells any more, so it looks at the shelf.
    async fn begin(&self, after: Option<&str>, mark: &str) -> Result<bool, Error> {
        let wishes = self.kept.now().await?.wishes;
        let wanted: BTreeSet<_> = wishes.into_iter().map(|wish| wish.book_id).collect();
        let mut there = Vec::new();
        for number in wanted {
            match self.book(&number).await {
                Ok(book) => there.push(book),
                // The library does not have it any more. It may come again.
                Err(error) if GetBook::of(&error) == Some(GetBook::BOOK_NOT_FOUND) => {}
                Err(error) => return Err(error.into()),
            }
        }
        let work = |now: &mut State| {
            for book in &there {
                now.tell(book);
            }
        };
        self.moves(MARK_OF_RETURNED, after, mark, work).await
    }
}

/// Writes to each reader until when they have the book that they have just got.
impl Listener<ListNewLoans> for Notices {
    type Error = Error;

    fn every(&self) -> Duration {
        self.every
    }

    async fn mark(&self) -> Result<Option<String>, Error> {
        self.mark(MARK_OF_NEW_LOANS).await
    }

    async fn heard(&self, after: &str, news: ListNewLoansResponse) -> Result<bool, Error> {
        let mark = news.mark.as_deref().unwrap_or_default();
        let work = |now: &mut State| {
            for event in &news.events {
                let loan = &event.loan;
                let letter = Letter {
                    subject: Some(Subject::SUBJECT_BOOK_IS_LENT.into()),
                    book_id: loan.book_id.clone(),
                    title: loan.title.clone(),
                    due: loan.due.clone(),
                    ..Letter::default()
                };
                now.write(event.reader.clone().unwrap_or_default(), letter);
            }
        };
        self.moves(MARK_OF_NEW_LOANS, Some(after), mark, work).await
    }

    /// Who has got a book before hears nothing: the loans tell nobody what all readers have.
    async fn begin(&self, after: Option<&str>, mark: &str) -> Result<bool, Error> {
        self.moves(MARK_OF_NEW_LOANS, after, mark, |_| {}).await
    }
}
