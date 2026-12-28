//! The logic of the books. They stand in memory: how a component keeps its data is its own
//! affair.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::api::service::{
    Book, BookNotFoundResponseContent, BookNotFoundResponseContentCode, FindBooksResponse,
    FindBooksResponseContent, GetBookResponse, NoCopyLeftResponseContent,
    NoCopyLeftResponseContentCode, ServerApi, TakeCopyResponse,
};

/// The shelf with the books. A copy of it is the same shelf.
#[derive(Clone)]
pub(crate) struct Shelf(Arc<Mutex<Vec<Book>>>);

impl Shelf {
    pub(crate) fn new() -> Self {
        let book = |id: &str, title: &str, author: &str, copies| Book {
            id: id.to_owned(),
            title: title.to_owned(),
            author: author.to_owned(),
            copies,
        };
        Self(Arc::new(Mutex::new(vec![
            book("dracula", "Dracula", "Bram Stoker", 2),
            book(
                "pride-and-prejudice",
                "Pride and Prejudice",
                "Jane Austen",
                1000,
            ),
            book(
                "songs-of-innocence",
                "Songs of Innocence",
                "William Blake",
                1,
            ),
        ])))
    }

    fn books(&self) -> MutexGuard<'_, Vec<Book>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn not_found() -> BookNotFoundResponseContent {
    BookNotFoundResponseContent {
        code: BookNotFoundResponseContentCode::default(),
        detail: "The library has no book with this number. FindBooks gives those it has."
            .to_owned(),
    }
}

#[async_trait::async_trait]
impl ServerApi for Shelf {
    async fn find_books(&self, title: Option<String>) -> FindBooksResponse {
        let part = title.unwrap_or_default().to_lowercase();
        let books = self.books();
        let found = books
            .iter()
            .filter(|book| book.title.to_lowercase().contains(&part));
        FindBooksResponse::Ok(FindBooksResponseContent {
            books: found.cloned().collect(),
        })
    }

    async fn get_book(&self, id: String) -> GetBookResponse {
        match self.books().iter().find(|book| book.id == id) {
            Some(book) => GetBookResponse::Ok(book.clone()),
            None => GetBookResponse::NotFound(not_found()),
        }
    }

    async fn take_copy(&self, id: String) -> TakeCopyResponse {
        match self.books().iter_mut().find(|book| book.id == id) {
            None => TakeCopyResponse::NotFound(not_found()),
            Some(book) if book.copies == 0 => {
                TakeCopyResponse::Conflict(NoCopyLeftResponseContent {
                    code: NoCopyLeftResponseContentCode::default(),
                    detail: "All copies are lent. Try again when one is back.".to_owned(),
                })
            }
            Some(book) => {
                book.copies -= 1;
                TakeCopyResponse::Ok(book.clone())
            }
        }
    }
}
