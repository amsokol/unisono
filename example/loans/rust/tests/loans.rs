//! The loans alone. Somebody else writes the books, so nothing here needs their code: a stand-in answers
//! for them, and the program holds it to their contract, as it will hold the books.

#![allow(clippy::unwrap_used, reason = "a test fails by them")]

use std::{path::Path, sync::Arc};

use books_api::{Book, Genre, TakeCopyResponse, copies_service::TakeCopy};
use connectrpc::{ConnectError, ErrorCode, Router, client::CallOptions};
use http::Uri;
use journal::Journal;
use loans::Desk;
use loans_api::{LendBookRequest, ListLoansRequest, LoansServiceClient, loans_service::LendBook};
use unisono::{
    Extension, InputCheck, Neighbour, Program, Publisher, problem::Problem as _,
    test_support::stand_in,
};
use unisono_auth::{
    Auth, Settings,
    test_support::{Issuer, Key},
};
use unisono_authz::Authz;

/// The way to the loans in a program with these books, and what a call needs so that a reader makes it.
async fn loans(
    name: &str,
    books: Router,
) -> (LoansServiceClient<Neighbour>, impl Fn(&str) -> CallOptions) {
    let (issuer, key) = (Issuer::start("test", "a-program").await, Key::new("one"));
    issuer.publish(Some(vec![key.published()]));
    let mcp = Uri::from_static("http://library.test/mcp");
    let journal = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("loans-{name}.jsonl"));
    let extensions: Vec<Arc<dyn Extension>> = vec![
        Arc::new(Auth::new(&Settings::new(&issuer.url, "test", mcp)).unwrap()),
        Arc::new(Journal::open(&journal).await.unwrap()),
        Arc::new(InputCheck),
        // Everybody but Carl may lend a book.
        Arc::new(Authz::by(async |asked| {
            Ok::<_, &str>(match &*asked.caller.id {
                "carl" => Vec::new(),
                _ => asked.permissions,
            })
        })),
    ];
    let contracts = [books_api::CONTRACT, loans_api::CONTRACT];
    let program = Program::new("loans", "0.0.0", &contracts, extensions).unwrap();
    let books = program.component(books).unwrap();
    let desk = Desk::new(&program.nearby(&books), Publisher::default());
    let loans = program.component(desk.loans()).unwrap();
    let by = move |reader: &str| {
        let mut claims = issuer.claims();
        claims["sub"] = reader.into();
        let token = format!("Bearer {}", key.sign(&claims));
        CallOptions::default().with_header("authorization", token)
    };
    (program.nearby(&loans).client(LoansServiceClient::new), by)
}

fn dracula() -> LendBookRequest {
    LendBookRequest::default().with_book_id("dracula")
}

#[tokio::test]
async fn a_book_is_lent_to_whoever_calls() {
    let books = stand_in::<TakeCopy>(|wanted| {
        let book = Book::default()
            .with_id(wanted.id.unwrap())
            .with_title("Dracula");
        let book = book.with_author("Bram Stoker").with_copies(1);
        Ok(TakeCopyResponse {
            book: book.with_genre(Genre::GENRE_NOVEL).into(),
            ..TakeCopyResponse::default()
        })
    });
    let (loans, by) = loans("lent", books).await;
    let lent = loans.lend_book_with_options(dracula(), by("anna"));
    let lent = lent.await.unwrap().into_owned();
    for (reader, has) in [
        ("anna", vec![lent.loan.into_option().unwrap()]),
        ("ben", vec![]),
    ] {
        let all = loans.list_loans_with_options(ListLoansRequest::default(), by(reader));
        assert_eq!(all.await.unwrap().into_owned().loans, has, "{reader}");
    }
}

#[tokio::test]
async fn no_copy_is_taken_for_whoever_may_not_lend() {
    let books = stand_in::<TakeCopy>(|_| panic!("a copy is taken"));
    let (loans, by) = loans("refused", books).await;
    let refused = loans.lend_book_with_options(dracula(), by("carl")).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::PermissionDenied);
}

#[tokio::test]
async fn a_book_without_a_copy_is_not_there() {
    let books = stand_in::<TakeCopy>(|_| {
        let none = ConnectError::failed_precondition("All copies are lent.");
        Err(TakeCopy::NO_COPY_LEFT.with(none))
    });
    let (loans, by) = loans("without-a-copy", books).await;
    let refused = loans.lend_book_with_options(dracula(), by("anna")).await;
    let refused = LendBook::of(&refused.unwrap_err());
    assert_eq!(refused, Some(LendBook::BOOK_NOT_THERE));
}
