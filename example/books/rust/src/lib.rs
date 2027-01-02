//! The logic of the books and of the wishes for more of them. They stand in memory: how a component
//! keeps its data is its own affair.

#![expect(
    refining_impl_trait,
    reason = "the interface allows an answer that borrows, and this logic gives one of its own"
)]
#![expect(
    clippy::unused_async_trait_impl,
    reason = "the interface lets the logic wait, and here is nothing to wait for"
)]

mod news;
mod orders;

use std::{
    future::ready,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use books_api::{
    Book, BooksService, BooksServiceExt, CopiesService, CopiesServiceExt, FindBooksRequest,
    FindBooksResponse, Genre, GetBookRequest, GetBookResponse, ListReturnedBooksRequest,
    ListReturnedBooksResponse, ReturnCopyRequest, ReturnCopyResponse, ReturnedBook,
    TakeCopyRequest, TakeCopyResponse, WatchReturnsRequest, WatchReturnsResponse,
    books_service::{GetBook, ListReturnedBooks},
    copies_service::{ReturnCopy, TakeCopy},
};
use connectrpc::{
    ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult, ServiceStream,
};
use futures_util::StreamExt as _;
use unisono::{Publisher, problem::Problem};

use crate::news::News;
pub use crate::orders::Orders;

/// The shelf with the books.
pub struct Shelf {
    stock: Mutex<Stock>,
    returned: Publisher<ReturnedBook>,
}

struct Stock {
    books: Vec<Book>,
    /// The books that came back, for an agent that asks for them.
    told: News<ReturnedBook>,
}

impl Stock {
    fn find(&mut self, number: Option<&str>) -> Option<&mut Book> {
        let mut books = self.books.iter_mut();
        books.find(|book| book.id.as_deref() == number)
    }
}

impl Shelf {
    /// A shelf with a few of them. It publishes each book that comes back.
    #[must_use]
    pub fn new(returned: Publisher<ReturnedBook>) -> Arc<Self> {
        let book = |id: &str, title: &str, author: &str, genre: Genre, copies| {
            let book = Book::default().with_id(id).with_title(title);
            book.with_author(author)
                .with_genre(genre)
                .with_copies(copies)
        };
        let books = vec![
            book("dracula", "Dracula", "Bram Stoker", Genre::GENRE_NOVEL, 2),
            book(
                "pride-and-prejudice",
                "Pride and Prejudice",
                "Jane Austen",
                Genre::GENRE_NOVEL,
                1000,
            ),
            book(
                "songs-of-innocence",
                "Songs of Innocence",
                "William Blake",
                Genre::GENRE_POETRY,
                1,
            ),
        ];
        let told = News::new();
        let stock = Mutex::new(Stock { books, told });
        Arc::new(Self { stock, returned })
    }

    /// The service for readers.
    pub fn books(self: &Arc<Self>) -> Router {
        BooksServiceExt::register(Arc::clone(self), Router::new())
    }

    /// The service for those who lend the books.
    pub fn copies(self: &Arc<Self>) -> Router {
        CopiesServiceExt::register(Arc::clone(self), Router::new())
    }

    fn all(&self) -> MutexGuard<'_, Stock> {
        self.stock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put_back(&self, number: Option<&str>) -> Result<ReturnedBook, ConnectError> {
        let mut stock = self.all();
        let book = stock.find(number);
        let book = book.ok_or_else(|| not_found(ReturnCopy::BOOK_NOT_FOUND))?;
        book.copies = Some(book.copies.unwrap_or_default() + 1);
        let book = book.clone();
        Ok(stock.told.add(|number, now| ReturnedBook {
            event_id: Some(format!("return-{number}")),
            happened_at: now.into(),
            book: book.into(),
            ..ReturnedBook::default()
        }))
    }
}

/// Each method that asks for a book gives it the name from its own contract.
fn not_found(problem: impl Problem) -> ConnectError {
    let text = "The library has no book with this number. FindBooks gives those it has.";
    problem.with(ConnectError::not_found(text))
}

impl BooksService for Shelf {
    async fn find_books(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, FindBooksRequest>,
    ) -> ServiceResult<FindBooksResponse> {
        let part = request.title.unwrap_or_default().to_lowercase();
        let has_it = |book: &&Book| {
            let title = book.title.as_deref().unwrap_or_default();
            let of_genre = request.genre.is_none() || book.genre == request.genre;
            of_genre && title.to_lowercase().contains(&part)
        };
        Response::ok(FindBooksResponse {
            books: self.all().books.iter().filter(has_it).cloned().collect(),
            ..FindBooksResponse::default()
        })
    }

    async fn get_book(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetBookRequest>,
    ) -> ServiceResult<GetBookResponse> {
        let mut stock = self.all();
        let book = stock.find(request.id);
        let book = book.ok_or_else(|| not_found(GetBook::BOOK_NOT_FOUND))?;
        Response::ok(GetBookResponse {
            book: book.clone().into(),
            ..GetBookResponse::default()
        })
    }

    async fn watch_returns(
        &self,
        _: RequestContext,
        asked: ServiceRequest<'_, WatchReturnsRequest>,
    ) -> ServiceResult<ServiceStream<WatchReturnsResponse>> {
        let book = asked.book_id.map(str::to_owned);
        let fits = move |one: &ReturnedBook| book.is_none() || one.book.id == book;
        let all = self.returned.all().filter(move |one| ready(fits(one)));
        Response::stream_ok(all.map(|one| {
            Ok(WatchReturnsResponse {
                returned: one.into(),
                ..WatchReturnsResponse::default()
            })
        }))
    }

    async fn list_returned_books(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ListReturnedBooksRequest>,
    ) -> ServiceResult<ListReturnedBooksResponse> {
        let mut stock = self.all();
        // Whoever waits for a book that is not there would wait for ever.
        if request.book_id.is_some() && stock.find(request.book_id).is_none() {
            return Err(not_found(ListReturnedBooks::BOOK_NOT_FOUND));
        }
        let fits = |one: &ReturnedBook| {
            request.book_id.is_none() || one.book.id.as_deref() == request.book_id
        };
        let (events, mark) = stock.told.since(request.after, request.limit, fits)?;
        Response::ok(ListReturnedBooksResponse {
            events: events.into_iter().cloned().collect(),
            mark: Some(mark),
            ..ListReturnedBooksResponse::default()
        })
    }
}

impl CopiesService for Shelf {
    async fn take_copy(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, TakeCopyRequest>,
    ) -> ServiceResult<TakeCopyResponse> {
        let mut stock = self.all();
        let book = stock.find(request.id);
        let book = book.ok_or_else(|| not_found(TakeCopy::BOOK_NOT_FOUND))?;
        let left = book.copies.unwrap_or_default();
        if left == 0 {
            let error = ConnectError::failed_precondition("All copies are lent.");
            return Err(TakeCopy::NO_COPY_LEFT.with(error));
        }
        book.copies = Some(left - 1);
        Response::ok(TakeCopyResponse {
            book: book.clone().into(),
            ..TakeCopyResponse::default()
        })
    }

    async fn return_copy(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ReturnCopyRequest>,
    ) -> ServiceResult<ReturnCopyResponse> {
        let returned = self.put_back(request.id)?;
        let book = returned.book.clone();
        // Only now: whoever gets it may call the shelf, and finds the copy there.
        self.returned.publish(returned);
        Response::ok(ReturnCopyResponse {
            book,
            ..ReturnCopyResponse::default()
        })
    }
}
