//! What the example does, seen from outside: over HTTP and MCP, by the address of the programs.
//! Everything holds in both forms, with the components in one program and in two, and for the
//! example in every language.

#[cfg(test)]
mod agent;
#[cfg(test)]
mod programs;
#[cfg(test)]
mod tokens;

use std::env;

use reqwest::Method;
use serde_json::{Value, json};

use crate::programs::{FORMS, Form, Library, ends, free};

const NOVEL: &str = "pride-and-prejudice";
/// The library has one copy of it.
const RARE: &str = "songs-of-innocence";

#[tokio::test]
async fn a_book_is_lent_and_a_copy_is_gone() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let book = format!("{}/books/{NOVEL}", library.books);
        let before = library.call(Method::GET, book.clone(), Some(&anna), None);
        let before = before.await;
        assert_eq!(before.status, 200, "{form:?}: {before:?}");

        let loans = format!("{}/loans", library.loans);
        let lent = json!({ "bookId": NOVEL, "days": 7 });
        let lent = library.call(Method::POST, loans.clone(), Some(&anna), Some(&lent));
        let lent = lent.await;
        assert_eq!(lent.status, 201, "{form:?}: {lent:?}");
        assert_eq!(lent.body["title"], "Pride and Prejudice");

        let after = library.call(Method::GET, book, Some(&anna), None).await;
        let copies = |body: &Value| body["copies"].as_i64().unwrap();
        assert_eq!(copies(&after.body), copies(&before.body) - 1, "{form:?}");

        let mine = library.call(Method::GET, loans.clone(), Some(&anna), None);
        assert_eq!(mine.await.body, json!({ "loans": [lent.body] }), "{form:?}");
        let ben = library.token("ben");
        let theirs = library.call(Method::GET, loans, Some(&ben), None).await;
        assert_eq!(theirs.body, json!({ "loans": [] }), "{form:?}");
    }
}

#[tokio::test]
async fn an_error_of_a_neighbour_becomes_one_of_the_own_contract() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let lend = async |book: &str| {
            let body = json!({ "bookId": book });
            let address = format!("{}/loans", library.loans);
            library
                .call(Method::POST, address, Some(&anna), Some(&body))
                .await
        };
        let unknown = lend("no-such-book").await;
        assert_eq!(unknown.refusal(), (409, "BOOK_NOT_THERE"), "{form:?}");
        assert_eq!(lend(RARE).await.status, 201, "{form:?}");
        let gone = lend(RARE).await;
        assert_eq!(gone.refusal(), (409, "BOOK_NOT_THERE"), "{form:?}");

        let address = format!("{}/books/no-such-book", library.books);
        let unknown = library.call(Method::GET, address, Some(&anna), None).await;
        assert_eq!(unknown.refusal(), (404, "BOOK_NOT_FOUND"), "{form:?}");
    }
}

#[tokio::test]
async fn an_input_that_breaks_a_limit_does_not_reach_the_logic() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        for (wrong, place) in [
            (json!({ "bookId": NOVEL, "days": 31 }), "days"),
            (json!({ "bookId": "NOT A NUMBER" }), "bookId"),
            (json!({}), "bookId"),
        ] {
            let address = format!("{}/loans", library.loans);
            let refused = library.call(Method::POST, address, Some(&anna), Some(&wrong));
            let refused = refused.await;
            assert_eq!(refused.refusal(), (400, "INVALID_INPUT"), "{form:?}");
            let detail = refused.body["detail"].as_str().unwrap();
            assert!(detail.contains(place), "{form:?}: {detail}");
        }
        let taken = library.journal();
        let taken = taken.iter().filter(|line| line["event"] == "COPY_TAKEN");
        assert_eq!(taken.count(), 0, "{form:?}");
    }
}

#[tokio::test]
async fn a_stranger_is_told_where_to_sign_in() {
    for form in FORMS {
        let library = Library::open(form).await;
        let loans = format!("{}/loans", library.loans);
        let refused = library.call(Method::GET, loans.clone(), None, None).await;
        assert_eq!(refused.refusal(), (401, "SIGN_IN_NEEDED"), "{form:?}");
        let challenge = refused.header("www-authenticate");
        let document = challenge.split('"').nth(1).unwrap();
        let document = library.call(Method::GET, document.to_owned(), None, None);
        let document = document.await;
        assert_eq!(document.status, 200, "{form:?}");
        assert_eq!(
            document.body["resource"],
            format!("{}/mcp", library.loans),
            "{form:?}"
        );

        let made_up = library.false_token();
        let refused = library.call(Method::GET, loans.clone(), Some(&made_up), None);
        let refused = refused.await;
        assert_eq!(refused.refusal(), (401, "SIGN_IN_NEEDED"), "{form:?}");
        assert!(refused.header("www-authenticate").contains("invalid_token"));

        // What is open to everybody is open to a stranger, but not to a token that is not good.
        let books = format!("{}/books?title=PRIDE", library.books);
        let found = library.call(Method::GET, books.clone(), None, None).await;
        assert_eq!(found.body["books"][0]["id"], NOVEL, "{form:?}: {found:?}");
        let refused = library.call(Method::GET, books, Some(&made_up), None).await;
        assert_eq!(refused.status, 401, "{form:?}");
    }
}

#[tokio::test]
async fn without_the_issuer_nobody_gets_in() {
    for form in FORMS {
        let library = Library::open(form).await;
        library.lose_the_issuer();
        let loans = format!("{}/loans", library.loans);
        let anna = library.token("anna");
        let refused = library.call(Method::GET, loans, Some(&anna), None).await;
        assert_eq!(refused.refusal(), (503, "SIGN_IN_UNAVAILABLE"), "{form:?}");
    }
}

#[tokio::test]
async fn both_calls_have_one_number_and_one_caller_in_the_journal() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let body = json!({ "bookId": NOVEL });
        let lent = library.lend_as_number("call-7", &anna, &body).await;
        assert_eq!(lent.status, 201, "{form:?}: {lent:?}");
        assert_eq!(lent.header("x-correlation-id"), "call-7", "{form:?}");

        let mut journal = library.journal();
        journal.sort_by_key(|line| line["event"].to_string());
        let line = |event, status| json!({ "event": event, "caller": "anna", "status": status, "call": "call-7" });
        let expected = [line("BOOK_LENT", 201), line("COPY_TAKEN", 200)];
        assert_eq!(journal, expected, "{form:?}");

        // The journal stands around the check of who calls, so it sees who was refused too.
        let refused = library.lend_as_number("call-8", "nonsense", &body).await;
        assert_eq!(refused.status, 401, "{form:?}");
        let journal = library.journal();
        let refused = journal.iter().find(|line| line["call"] == "call-8");
        let expected =
            json!({ "event": "BOOK_LENT", "caller": null, "status": 401, "call": "call-8" });
        assert_eq!(refused, Some(&expected), "{form:?}");
    }
}

#[tokio::test]
async fn a_neighbour_that_gives_no_answer_is_an_answer_too() {
    let mut library = Library::open(Form::Apart).await;
    let anna = library.token("anna");
    let body = json!({ "bookId": NOVEL });
    library.stop("books");
    let refused = library.lend_as_number("call-1", &anna, &body).await;
    assert_eq!(refused.refusal(), (503, "NEIGHBOUR_UNAVAILABLE"));
    // What needs no neighbour works, and the rest does again when the neighbour is back.
    let loans = format!("{}/loans", library.loans);
    let mine = library.call(Method::GET, loans, Some(&anna), None).await;
    assert_eq!(mine.body, json!({ "loans": [] }));
    library.start_again("books").await;
    let lent = library.lend_as_number("call-2", &anna, &body).await;
    assert_eq!(lent.status, 201, "{lent:?}");
}

#[tokio::test]
async fn an_operation_for_neighbours_is_not_there_for_anybody_else() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let path = format!("/books/{NOVEL}/copies/taken");
        let address = format!("{}{path}", library.books);
        for method in [Method::POST, Method::GET] {
            let hidden = library.call(method, address.clone(), Some(&anna), None);
            let hidden = hidden.await;
            assert_eq!(hidden.refusal(), (404, "NO_SUCH_ADDRESS"), "{form:?}");
        }
        let Some(neighbours) = &library.books_for_neighbours else {
            continue;
        };
        // At their own address neighbours find it, and they have to say in whose name they come.
        let address = format!("{neighbours}{path}");
        let taken = library.call(Method::POST, address.clone(), Some(&anna), None);
        assert_eq!(taken.await.status, 200);
        let refused = library.call(Method::POST, address, None, None).await;
        assert_eq!(refused.refusal(), (401, "SIGN_IN_NEEDED"));
    }
}

#[tokio::test]
async fn only_what_the_application_opens_is_open() {
    let open_to_agents = Library::open_with(Form::Together, &["--open", "mcp"]).await;
    let books = format!("{}/books", open_to_agents.books);
    let closed = open_to_agents.call(Method::GET, books, None, None).await;
    assert_eq!(closed.refusal(), (404, "NO_SUCH_ADDRESS"));
    let anna = open_to_agents.token("anna");
    let agent = agent::Agent::connect(&open_to_agents.books, &anna).await;
    let lent = agent.call("lend_book", json!({ "bookId": NOVEL })).await;
    assert_eq!(lent.unwrap()["title"], "Pride and Prejudice");

    let open_to_programs = Library::open_with(Form::Together, &["--open", "http"]).await;
    let mcp = format!("{}/mcp", open_to_programs.books);
    let nothing = json!({});
    let closed = open_to_programs.call(Method::POST, mcp, None, Some(&nothing));
    assert_eq!(closed.await.refusal(), (404, "NO_SUCH_ADDRESS"));
    let books = format!("{}/books", open_to_programs.books);
    let open = open_to_programs.call(Method::GET, books, None, None).await;
    assert_eq!(open.status, 200);
}

#[test]
fn without_a_neighbour_a_program_does_not_start() {
    let address = free().to_string();
    let journal = env::temp_dir().join("unisono-tests-no-neighbour.jsonl");
    let arguments = [
        ("--listen", address.as_str()),
        ("--public-address", "http://library.test"),
        ("--issuer", "http://issuer.test"),
        ("--audience", "library"),
        ("--journal", journal.to_str().unwrap()),
    ];
    let arguments: Vec<_> = arguments
        .iter()
        .flat_map(|&(name, value)| [name, value])
        .collect();
    let (code, said) = ends("loans", &arguments);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("the component loans needs books"), "{said}");
}
