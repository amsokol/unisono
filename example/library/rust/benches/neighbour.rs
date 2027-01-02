//! How long a component waits for another one in its own program: the whole call, with its packing,
//! the check of the limits and the unpacking. `mise run measure`.

use std::{
    error::Error,
    hint::black_box,
    sync::Arc,
    time::{Duration, Instant},
};

use books_api::{
    Book, BooksService, BooksServiceClient, BooksServiceExt, FindBooksRequest, FindBooksResponse,
    Genre, GetBookRequest, GetBookResponse, ListReturnedBooksRequest, ListReturnedBooksResponse,
    WatchReturnsRequest, WatchReturnsResponse,
};
use buffa::Message as _;
use connectrpc::{
    ConnectError, Interceptor, RequestContext, Response, Router, ServiceRequest, ServiceResult,
    ServiceStream,
};
use unisono::{Extension, InputCheck, Program};

/// Says that it carries out the options that are not measured.
struct Others;

impl Extension for Others {
    fn options(&self) -> &'static [&'static str] {
        &["library.journal.v1.journaled", "unisono.auth.v1.callers"]
    }
}

impl Interceptor for Others {}

/// Answers with these books, whatever is asked.
struct Shelf(Vec<Book>);

#[expect(
    refining_impl_trait,
    clippy::unused_async_trait_impl,
    reason = "the answer borrows nothing, and none of them waits for anything"
)]
impl BooksService for Shelf {
    async fn watch_returns(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchReturnsRequest>,
    ) -> ServiceResult<ServiceStream<WatchReturnsResponse>> {
        Err(ConnectError::unimplemented("This is not measured."))
    }

    async fn find_books(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, FindBooksRequest>,
    ) -> ServiceResult<FindBooksResponse> {
        Response::ok(self.answer())
    }

    async fn get_book(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetBookRequest>,
    ) -> ServiceResult<GetBookResponse> {
        Err(ConnectError::unimplemented("This is not measured."))
    }

    async fn list_returned_books(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListReturnedBooksRequest>,
    ) -> ServiceResult<ListReturnedBooksResponse> {
        Err(ConnectError::unimplemented("This is not measured."))
    }
}

impl Shelf {
    fn answer(&self) -> FindBooksResponse {
        FindBooksResponse {
            books: self.0.clone(),
            ..FindBooksResponse::default()
        }
    }
}

/// The middle one of many calls, one after the other.
const CALLS: usize = 5_000;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    println!("{:>8} {:>10} {:>12}", "books", "bytes", "microseconds");
    for many in [0, 1, 50, 500] {
        let book = Book::default()
            .with_id("a-book-with-a-number")
            .with_title("A title of a usual length for a book")
            .with_author("Somebody who writes")
            .with_copies(3)
            .with_genre(Genre::GENRE_NOVEL);
        let shelf = Shelf(vec![book; many]);
        let bytes = shelf.answer().encoded_len();
        let extensions: Vec<Arc<dyn Extension>> = vec![Arc::new(Others), Arc::new(InputCheck)];
        let program = Program::new("measure", "0", &[books_api::CONTRACT], extensions)?;
        let shelf = program.component(Arc::new(shelf).register(Router::new()))?;
        let books = program.nearby(&shelf).client(BooksServiceClient::new);
        let mut times: Vec<Duration> = Vec::with_capacity(CALLS);
        for _ in 0..CALLS {
            let asked = FindBooksRequest::default().with_title("a title");
            let begun = Instant::now();
            black_box(books.find_books(asked).await?.into_owned());
            times.push(begun.elapsed());
        }
        times.sort_unstable();
        let middle = times.get(CALLS / 2).map_or(0.0, Duration::as_secs_f64);
        println!("{many:>8} {bytes:>10} {:>12.1}", middle * 1_000_000.0);
    }
    Ok(())
}
