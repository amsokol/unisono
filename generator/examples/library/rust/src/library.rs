//! The logic: what the library does. It knows nothing of HTTP or of MCP.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jiff::{SignedDuration, Timestamp};

use crate::api::{
    from_request,
    service::{
        Book, BookLentResponseContent, BookLentResponseContentCode, BookNotFound, BookNotFoundCode,
        BookNotFoundResponseContent, BookNotFoundResponseContentCode,
        BorrowBook404ErrorResponseContent, BorrowBookRequestContent, BorrowBookResponse,
        BorrowBookResponseContent, CardNotFound, CardNotFoundCode, Genre, GetBookResponse,
        ListBooksResponse, ListBooksResponseContent, LoanNotFoundResponseContent,
        LoanNotFoundResponseContentCode, Order, RemindReadersRequestContent, RemindReadersResponse,
        RemindReadersResponseContent, Reminder, ReturnBookResponse, ReturnBookResponseContent,
        ServerApi, Subject, SuggestBooksRequestContent, SuggestBooksResponse,
        SuggestBooksResponseContent,
    },
};
use crate::rights::Caller;

const NO_BOOK: &str = "The library has no such book.";
/// For how long a book is lent.
const TIME_TO_READ: SignedDuration = SignedDuration::from_hours(28 * 24);

/// The card of a reader.
#[derive(Clone)]
pub struct Card {
    /// Its number.
    pub number: String,
    /// Its secret number.
    pub pin: i32,
}

/// A book that was lent.
#[derive(Clone, Debug)]
pub struct Loan {
    /// The name of the loan.
    pub id: String,
    /// The number of the book.
    pub isbn: String,
    /// Who has it.
    pub reader: String,
    /// The day by which it has to be back.
    pub due: Timestamp,
    /// How the reader wants to be told of that day.
    pub reminder: Option<Reminder>,
    /// Whether the book is back.
    pub is_back: bool,
}

/// The library. A copy of it is the same library.
#[derive(Clone)]
pub struct Library {
    books: Arc<[Book]>,
    cards: Arc<[Card]>,
    loans: Arc<Mutex<Vec<Loan>>>,
    clock: fn() -> Timestamp,
}

impl Library {
    /// Opens a library with these books and cards, which tells the time by the clock.
    #[must_use]
    pub fn new(books: Vec<Book>, cards: Vec<Card>, clock: fn() -> Timestamp) -> Self {
        Self {
            books: books.into(),
            cards: cards.into(),
            loans: Arc::default(),
            clock,
        }
    }

    /// All books that were ever lent.
    #[must_use]
    pub fn loans(&self) -> Vec<Loan> {
        self.lent().clone()
    }

    fn lent(&self) -> MutexGuard<'_, Vec<Loan>> {
        self.loans.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn book(&self, isbn: &str) -> Option<&Book> {
        self.books.iter().find(|book| book.isbn == isbn)
    }
}

/// The name of whoever calls. The desk lets nobody borrow or return without one.
fn reader() -> String {
    from_request::<Caller>().map_or_else(String::new, |caller| caller.name)
}

#[async_trait::async_trait]
impl ServerApi for Library {
    async fn list_books(
        &self,
        author: Option<String>,
        genre: Option<Genre>,
        available: Option<bool>,
        order: Option<Order>,
        limit: Option<i32>,
    ) -> ListBooksResponse {
        let loans = self.loans();
        let is_lent = |book: &Book| {
            let mut loans = loans.iter();
            loans.any(|loan| loan.isbn == book.isbn && !loan.is_back)
        };
        let fits = |book: &&Book| {
            author
                .as_ref()
                .is_none_or(|author| book.authors.contains(author))
                && genre
                    .as_ref()
                    .is_none_or(|genre| book.genres.contains(genre))
                && !(available == Some(true) && is_lent(book))
        };
        let mut books: Vec<Book> = self.books.iter().filter(fits).cloned().collect();
        match order {
            Some(Order::Added) => books.sort_by_key(|book| std::cmp::Reverse(book.added)),
            Some(Order::Title) | None => books.sort_by(|a, b| a.title.cmp(&b.title)),
        }
        books.truncate(count(limit));
        ListBooksResponse::Ok(ListBooksResponseContent { books })
    }

    async fn get_book(&self, isbn: String) -> GetBookResponse {
        match self.book(&isbn) {
            Some(book) => GetBookResponse::Ok(book.clone()),
            None => GetBookResponse::NotFound(BookNotFoundResponseContent {
                code: BookNotFoundResponseContentCode::default(),
                message: NO_BOOK.to_owned(),
            }),
        }
    }

    async fn borrow_book(
        &self,
        isbn: String,
        body: BorrowBookRequestContent,
    ) -> BorrowBookResponse {
        if self.book(&isbn).is_none() {
            let error = BookNotFound {
                code: BookNotFoundCode::default(),
                message: NO_BOOK.to_owned(),
            };
            return BorrowBookResponse::NotFound(BorrowBook404ErrorResponseContent::BookNotFound(
                error,
            ));
        }
        let mut cards = self.cards.iter();
        if !cards.any(|card| card.number == body.card && card.pin == body.pin) {
            let error = CardNotFound {
                code: CardNotFoundCode::default(),
                message: "There is no such card, or its secret number is another.".to_owned(),
            };
            return BorrowBookResponse::NotFound(BorrowBook404ErrorResponseContent::CardNotFound(
                error,
            ));
        }
        let mut loans = self.lent();
        if let Some(loan) = loans.iter().find(|loan| loan.isbn == isbn && !loan.is_back) {
            return BorrowBookResponse::Conflict(BookLentResponseContent {
                code: BookLentResponseContentCode::default(),
                due: Some(loan.due),
                message: "Someone else has the book.".to_owned(),
            });
        }
        let now = (self.clock)();
        let loan = Loan {
            id: format!("loan{:08}", loans.len() + 1),
            isbn,
            reader: reader(),
            due: now.checked_add(TIME_TO_READ).unwrap_or(now),
            reminder: body.reminder,
            is_back: false,
        };
        let answer = BorrowBookResponseContent {
            due: loan.due,
            loan: loan.id.clone(),
        };
        loans.push(loan);
        BorrowBookResponse::Created(answer)
    }

    async fn return_book(&self, loan: String) -> ReturnBookResponse {
        let reader = reader();
        let mut loans = self.lent();
        let mut own = loans.iter_mut().filter(|other| other.reader == reader);
        let Some(loan) = own.find(|other| other.id == loan) else {
            return ReturnBookResponse::NotFound(LoanNotFoundResponseContent {
                code: LoanNotFoundResponseContentCode::default(),
                message: "There is no such loan.".to_owned(),
            });
        };
        loan.is_back = true;
        ReturnBookResponse::Ok(ReturnBookResponseContent {
            late: loan.due < (self.clock)(),
        })
    }

    async fn suggest_books(&self, body: SuggestBooksRequestContent) -> SuggestBooksResponse {
        let is_like = |book: &&Book| {
            body.liked.iter().any(|subject| match subject {
                Subject::SubjectVariant(liked) => self.book(&liked.book).is_some_and(|liked| {
                    let mut genres = liked.genres.iter();
                    liked.isbn != book.isbn && genres.any(|genre| book.genres.contains(genre))
                }),
                Subject::SubjectVariant2(liked) => book.authors.contains(&liked.author),
                Subject::SubjectVariant3(liked) => book.genres.contains(&liked.genre),
            })
        };
        let books = self.books.iter().filter(is_like).take(count(body.limit));
        SuggestBooksResponse::Ok(SuggestBooksResponseContent {
            books: books.cloned().collect(),
        })
    }

    async fn remind_readers(&self, body: RemindReadersRequestContent) -> RemindReadersResponse {
        let loans = self.lent();
        let due = loans
            .iter()
            .filter(|loan| !loan.is_back && loan.due <= body.due_by);
        // Here a real library would send the letters.
        RemindReadersResponse::Ok(RemindReadersResponseContent {
            reminded: i32::try_from(due.count()).unwrap_or(i32::MAX),
        })
    }
}

/// How many books to give. The contract has a default, so there is always a number.
fn count(limit: Option<i32>) -> usize {
    limit
        .and_then(|limit| usize::try_from(limit).ok())
        .unwrap_or_default()
}
