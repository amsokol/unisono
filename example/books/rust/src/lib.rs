//! The logic of the books. They stand in memory: how a component keeps its data is its own
//! affair.

#![expect(
    refining_impl_trait,
    reason = "the interface allows an answer that borrows, and this logic gives one of its own"
)]
#![expect(
    clippy::unused_async_trait_impl,
    reason = "the interface lets the logic wait, and here is nothing to wait for"
)]

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use books_api::{
    Book, BooksService, BooksServiceExt, CopiesService, CopiesServiceExt, FindBooksRequest,
    FindBooksResponse, Genre, GetBookRequest, GetBookResponse, TakeCopyRequest, TakeCopyResponse,
};
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use unisono::problem::problem;

/// The shelf with the books.
pub struct Shelf(Mutex<Vec<Book>>);

impl Shelf {
    /// A shelf with a few of them.
    #[must_use]
    pub fn new() -> Arc<Self> {
        let book = |id: &str, title: &str, author: &str, genre: Genre, copies| {
            let book = Book::default().with_id(id).with_title(title);
            book.with_author(author)
                .with_genre(genre)
                .with_copies(copies)
        };
        Arc::new(Self(Mutex::new(vec![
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
        ])))
    }

    /// The service for readers.
    pub fn books(self: &Arc<Self>) -> Router {
        BooksServiceExt::register(Arc::clone(self), Router::new())
    }

    /// The service for those who lend the books.
    pub fn copies(self: &Arc<Self>) -> Router {
        CopiesServiceExt::register(Arc::clone(self), Router::new())
    }

    fn all(&self) -> MutexGuard<'_, Vec<Book>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn not_found() -> ConnectError {
    let text = "The library has no book with this number. FindBooks gives those it has.";
    problem("BOOK_NOT_FOUND", ConnectError::not_found(text))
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
            books: self.all().iter().filter(has_it).cloned().collect(),
            ..FindBooksResponse::default()
        })
    }

    async fn get_book(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetBookRequest>,
    ) -> ServiceResult<GetBookResponse> {
        let books = self.all();
        let book = books.iter().find(|book| book.id.as_deref() == request.id);
        Response::ok(GetBookResponse {
            book: book.cloned().ok_or_else(not_found)?.into(),
            ..GetBookResponse::default()
        })
    }
}

impl CopiesService for Shelf {
    async fn take_copy(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, TakeCopyRequest>,
    ) -> ServiceResult<TakeCopyResponse> {
        let mut books = self.all();
        let book = books
            .iter_mut()
            .find(|book| book.id.as_deref() == request.id);
        let book = book.ok_or_else(not_found)?;
        let left = book.copies.unwrap_or_default();
        if left == 0 {
            let error = ConnectError::failed_precondition("All copies are lent.");
            return Err(problem("NO_COPY_LEFT", error));
        }
        book.copies = Some(left - 1);
        Response::ok(TakeCopyResponse {
            book: book.clone().into(),
            ..TakeCopyResponse::default()
        })
    }
}
