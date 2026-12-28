//! Opens the library at `http://127.0.0.1:8080`, with the tools of MCP at `/mcp`.

use std::{collections::HashMap, error::Error, sync::Arc, time::Duration};

use example_library::{
    Caller, Card, Desk, Library,
    api::{
        Service,
        service::{Book, Genre, RemindReadersRequestContent, ServerApi as _},
    },
    app,
};
use jiff::{SignedDuration, Timestamp};
use tokio::{net::TcpListener, time::interval};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let books = vec![
        book(
            "9780141439518",
            "Pride and Prejudice",
            "Jane Austen",
            Genre::History,
        ),
        book("9780141439846", "Dracula", "Bram Stoker", Genre::Crime),
        book(
            "9780140424393",
            "Songs of Innocence",
            "William Blake",
            Genre::Poetry,
        ),
    ];
    let card = Card {
        number: "12345678".to_owned(),
        pin: 1234,
    };
    let anna = Caller {
        name: "Anna".to_owned(),
        is_staff: false,
    };
    let callers = Arc::new(HashMap::from([("token-of-anna".to_owned(), anna)]));

    let service = Service::new(
        Library::new(books, vec![card], Timestamp::now),
        Desk::default(),
    );
    let app = app(&service, callers);
    // An operation "only inside" is called by the program itself.
    tokio::spawn(async move {
        let mut days = interval(Duration::from_hours(24));
        loop {
            days.tick().await;
            let now = Timestamp::now();
            let due_by = now
                .checked_add(SignedDuration::from_hours(3 * 24))
                .unwrap_or(now);
            let body = RemindReadersRequestContent { due_by };
            service.inside().remind_readers(body).await;
        }
    });
    let listener = TcpListener::bind("127.0.0.1:8080").await?;
    axum::serve(listener, app).await?;
    Ok(())
}

fn book(isbn: &str, title: &str, author: &str, genre: Genre) -> Book {
    Book {
        added: Timestamp::UNIX_EPOCH,
        authors: vec![author.to_owned()],
        details: None,
        genres: vec![genre],
        isbn: isbn.to_owned(),
        lent: 0,
        title: title.to_owned(),
    }
}
