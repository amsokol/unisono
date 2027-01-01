//! The letters alone. Stand-ins publish the books and the loans, and answer for the books.

#![allow(clippy::unwrap_used, reason = "a test fails by them")]

use std::{path::Path, sync::Arc, time::Duration};

use books_api::{Book, Genre, GetBookResponse, ReturnedBook, books_service::GetBook};
use buffa_types::google::protobuf::Timestamp;
use connectrpc::{ConnectError, ErrorCode, Router, client::CallOptions};
use http::Uri;
use journal::Journal;
use letters::Letters;
use letters_api::{
    Letter, LettersServiceClient, ListLettersRequest, ListLettersResponse, Subject,
    WaitForBookRequest, letters_service::WaitForBook,
};
use loans_api::{Loan, NewLoan};
use unisono::{
    Extension, InputCheck, Neighbour, Program, Publisher, problem::Problem as _,
    test_support::stand_in,
};
use unisono_auth::{
    Auth, Settings,
    test_support::{Issuer, Key},
};

/// The letters in a program, and what publishes for them.
struct Post {
    program: Program,
    returned: Publisher<ReturnedBook>,
    lent: Publisher<NewLoan>,
    letters: LettersServiceClient<Neighbour>,
    issuer: Issuer,
    key: Key,
}

fn book(id: &str, copies: i32) -> Book {
    let book = Book::default().with_id(id).with_copies(copies);
    let book = book.with_title(format!("The title of {id}"));
    book.with_author("Somebody").with_genre(Genre::GENRE_NOVEL)
}

impl Post {
    async fn begins(name: &str) -> Self {
        let (issuer, key) = (Issuer::start("test", "a-program").await, Key::new("one"));
        issuer.publish(Some(vec![key.published()]));
        let mcp = Uri::from_static("http://library.test/mcp");
        let journal = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("letters-{name}.jsonl"));
        let extensions: Vec<Arc<dyn Extension>> = vec![
            Arc::new(Auth::new(&Settings::new(&issuer.url, "test", mcp)).unwrap()),
            Arc::new(Journal::open(&journal).await.unwrap()),
            Arc::new(InputCheck),
        ];
        let contracts = [books_api::CONTRACT, letters_api::CONTRACT];
        let program = Program::new("letters", "0.0.0", &contracts, extensions).unwrap();
        // It has a book of each number, but for `none`, and one copy of each, but for `lent`.
        let books = stand_in::<GetBook>(|wanted| match wanted.id.as_deref().unwrap() {
            "none" => Err(GetBook::BOOK_NOT_FOUND.with(ConnectError::not_found("There is none."))),
            id => Ok(GetBookResponse {
                book: book(id, i32::from(id != "lent")).into(),
                ..GetBookResponse::default()
            }),
        });
        let (returned, lent) = (program.publisher().unwrap(), program.publisher().unwrap());
        let books = program.nearby(&program.component(books).unwrap());
        let letters = Letters::new(&books, Duration::ZERO);
        let service = program.component(letters.letters()).unwrap();
        program
            .subscribe::<ReturnedBook>(&books, Arc::clone(&letters))
            .unwrap();
        // Nobody asks the loans anything here: only the way to them is needed.
        let loans = program.nearby(&program.component(Router::new()).unwrap());
        program.subscribe::<NewLoan>(&loans, letters).unwrap();
        let letters = program.nearby(&service).client(LettersServiceClient::new);
        Self {
            program,
            returned,
            lent,
            letters,
            issuer,
            key,
        }
    }

    fn by(&self, reader: &str) -> CallOptions {
        let mut claims = self.issuer.claims();
        claims["sub"] = reader.into();
        let token = format!("Bearer {}", self.key.sign(&claims));
        CallOptions::default().with_header("authorization", token)
    }

    async fn waits(&self, reader: &str, id: &str) -> Result<(), ConnectError> {
        let wish = WaitForBookRequest::default().with_book_id(id);
        let noted = self
            .letters
            .wait_for_book_with_options(wish, self.by(reader));
        noted.await.map(drop)
    }

    /// Publishes a book as the shelf does, and lets the letters do their work.
    async fn comes_back(&self, id: &str) {
        let returned = ReturnedBook {
            book: book(id, 1).into(),
            ..ReturnedBook::default()
        };
        self.returned.publish(returned).await;
        self.program.delivered().await;
    }

    /// The letters to a reader since this mark, and without one the mark of now.
    async fn since(
        &self,
        reader: &str,
        after: Option<&str>,
    ) -> Result<ListLettersResponse, ConnectError> {
        let asked = ListLettersRequest {
            after: after.map(str::to_owned),
            ..ListLettersRequest::default()
        };
        let now = self
            .letters
            .list_letters_with_options(asked, self.by(reader));
        Ok(now.await?.into_owned())
    }

    async fn mark(&self, reader: &str) -> String {
        let now = self.since(reader, None).await.unwrap();
        assert_eq!(now.events, []);
        now.mark.unwrap()
    }
}

fn about(letters: &[Letter]) -> Vec<(Option<Subject>, &str, &str)> {
    let said = letters.iter().map(|one| {
        let (id, title) = (one.book_id.as_deref(), one.title.as_deref());
        let subject = one.subject.and_then(|subject| subject.as_known());
        (subject, id.unwrap(), title.unwrap())
    });
    said.collect()
}

const BACK: Option<Subject> = Some(Subject::SUBJECT_BOOK_IS_BACK);
const LENT: Option<Subject> = Some(Subject::SUBJECT_BOOK_IS_LENT);

#[tokio::test]
async fn a_book_that_comes_back_is_a_letter_to_whoever_waits_for_it() {
    let post = Post::begins("back").await;
    let mark = post.mark("anna").await;
    post.waits("anna", "lent").await.unwrap();
    // The wish has ended with the letter.
    for id in ["another", "lent", "lent"] {
        post.comes_back(id).await;
    }
    let to_anna = post.since("anna", Some(&mark)).await.unwrap().events;
    assert_eq!(about(&to_anna), [(BACK, "lent", "The title of lent")]);
    assert_eq!(post.since("ben", Some(&mark)).await.unwrap().events, []);
}

#[tokio::test]
async fn a_book_that_is_there_is_a_letter_at_once() {
    let post = Post::begins("there").await;
    let mark = post.mark("anna").await;
    post.waits("anna", "there").await.unwrap();
    let to_anna = post.since("anna", Some(&mark)).await.unwrap().events;
    assert_eq!(about(&to_anna), [(BACK, "there", "The title of there")]);
}

#[tokio::test]
async fn a_book_that_the_library_does_not_have_is_not_awaited() {
    let post = Post::begins("none").await;
    let mark = post.mark("anna").await;
    let error = post.waits("anna", "none").await.unwrap_err();
    assert_eq!(WaitForBook::of(&error), Some(WaitForBook::BOOK_NOT_FOUND));
    post.comes_back("none").await;
    assert_eq!(post.since("anna", Some(&mark)).await.unwrap().events, []);
}

#[tokio::test]
async fn a_new_loan_is_a_letter_to_whoever_has_the_book() {
    let post = Post::begins("loan").await;
    let mark = post.mark("ben").await;
    let due = Timestamp {
        seconds: 1_800_000_000,
        ..Timestamp::default()
    };
    for id in ["dracula", "emma"] {
        let loan = Loan::default().with_book_id(id).with_title("A title");
        let lent = NewLoan {
            reader: Some("ben".to_owned()),
            loan: Loan {
                due: due.clone().into(),
                ..loan
            }
            .into(),
            ..NewLoan::default()
        };
        post.lent.publish(lent).await;
    }
    post.program.delivered().await;
    let to_ben = post.since("ben", Some(&mark)).await.unwrap();
    let expected = [(LENT, "dracula", "A title"), (LENT, "emma", "A title")];
    assert_eq!(about(&to_ben.events), expected);
    assert_eq!(to_ben.events[0].due, due.into());
    let behind = to_ben.mark;
    let again = post.since("ben", behind.as_deref()).await.unwrap();
    assert_eq!(again.events, [], "they come again");
    let of_another_time = post.since("ben", Some("1-0")).await.unwrap_err();
    assert_eq!(of_another_time.code, ErrorCode::OutOfRange);
}
