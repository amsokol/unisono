//! What the example does, seen from outside, by the address of the programs. Everything holds in
//! every form, with the components in one program and in two, over every protocol, and for the
//! example in every language.

#[cfg(test)]
mod agent;
#[cfg(test)]
mod events;
#[cfg(test)]
mod orders;
#[cfg(test)]
mod programs;
#[cfg(test)]
mod protocols;
#[cfg(test)]
mod strangers;
#[cfg(test)]
mod telemetry;
#[cfg(test)]
mod tokens;

use std::{
    env,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::time::sleep;

use crate::programs::{FORMS, Form, Library, Reply, ends, free};

const FIND_BOOKS: &str = "library.books.v1.BooksService/FindBooks";
const GET_BOOK: &str = "library.books.v1.BooksService/GetBook";
const TAKE_COPY: &str = "library.books.v1.CopiesService/TakeCopy";
const LEND_BOOK: &str = "library.loans.v1.LoansService/LendBook";
const LIST_LOANS: &str = "library.loans.v1.LoansService/ListLoans";
const ORDER_BOOK: &str = "library.books.v1.OrdersService/OrderBook";
const GET_ORDER: &str = "library.books.v1.OrdersService/GetOrder";
const LIST_ORDER_DECISIONS: &str = "library.books.v1.OrdersService/ListOrderDecisions";
const DECIDE_ORDER: &str = "library.books.v1.OrdersService/DecideOrder";

const NOVEL: &str = "pride-and-prejudice";
/// The library has one copy of it.
const RARE: &str = "songs-of-innocence";

#[tokio::test]
async fn a_book_is_lent_and_a_copy_is_gone() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let copies = async || {
            let input = json!({ "id": NOVEL });
            let book = library.call(GET_BOOK, Some(&anna), &input).await.good();
            book["book"]["copies"].as_i64().unwrap()
        };
        let before = copies().await;
        let input = json!({ "bookId": NOVEL, "days": 7 });
        let lent = library.call(LEND_BOOK, Some(&anna), &input).await.good();
        assert_eq!(lent["loan"]["title"], "Pride and Prejudice", "{form:?}");
        assert_eq!(copies().await, before - 1, "{form:?}");

        let mine = library.call(LIST_LOANS, Some(&anna), &json!({})).await;
        assert_eq!(mine.good(), json!({ "loans": [lent["loan"]] }), "{form:?}");
        let ben = library.token("ben");
        let theirs = library.call(LIST_LOANS, Some(&ben), &json!({})).await;
        assert_eq!(theirs.good(), json!({}), "{form:?}");
    }
}

/// The contract tells of it, and it is not the same as a zero, which breaks a limit.
#[tokio::test]
async fn what_is_not_said_is_not_a_zero() {
    let library = Library::open(Form::Together).await;
    let anna = library.token("anna");
    let due = async |days: Value| {
        let mut input = json!({ "bookId": NOVEL });
        if !days.is_null() {
            input["days"] = days;
        }
        let lent = library.call(LEND_BOOK, Some(&anna), &input).await;
        let due = lent.good()["loan"]["due"].as_str().unwrap().to_owned();
        due.parse::<jiff::Timestamp>().unwrap()
    };
    let (usually, week) = (due(Value::Null).await, due(json!(7)).await);
    let hours = usually.duration_since(week).as_hours();
    assert!((167..=168).contains(&hours), "{hours}");
}

/// A field that is there and is zero has to arrive, or whoever calls takes it for missing.
#[tokio::test]
async fn a_zero_in_an_answer_is_told() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let input = json!({ "bookId": RARE });
        library.call(LEND_BOOK, Some(&anna), &input).await.good();
        let input = json!({ "id": RARE });
        let book = library.call(GET_BOOK, Some(&anna), &input).await.good();
        assert_eq!(book["book"]["copies"], 0, "{form:?}");
    }
}

#[tokio::test]
async fn an_error_of_a_neighbour_becomes_one_of_the_own_contract() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let lend = async |book: &str| {
            let input = json!({ "bookId": book });
            library.call(LEND_BOOK, Some(&anna), &input).await
        };
        let not_there = |refused: &Reply| {
            assert_eq!(refused.refusal(), (400, "failed_precondition"), "{form:?}");
            let problem = refused.problem();
            assert_eq!(problem.as_deref(), Some("BOOK_NOT_THERE"), "{form:?}");
        };
        not_there(&lend("no-such-book").await);
        lend(RARE).await.good();
        not_there(&lend(RARE).await);

        let input = json!({ "id": "no-such-book" });
        let unknown = library.call(GET_BOOK, Some(&anna), &input).await;
        assert_eq!(unknown.refusal(), (404, "not_found"), "{form:?}");
        let problem = unknown.problem();
        assert_eq!(problem.as_deref(), Some("BOOK_NOT_FOUND"), "{form:?}");
        // In the standard form, so that a program in any language can read it.
        let detail = &unknown.body["details"][0];
        assert_eq!(detail["type"], "google.rpc.ErrorInfo", "{form:?}");
        let info = json!({ "reason": "BOOK_NOT_FOUND", "domain": "library.books.v1.BooksService" });
        assert_eq!(detail["debug"], info, "{form:?}");
    }
}

#[tokio::test]
async fn an_input_that_breaks_a_limit_does_not_reach_the_logic() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        for (wrong, place) in [
            (json!({ "bookId": NOVEL, "days": 31 }), "days"),
            (json!({ "bookId": NOVEL, "days": 0 }), "days"),
            (json!({ "bookId": "NOT A NUMBER" }), "book_id"),
            (json!({}), "book_id"),
        ] {
            let refused = library.call(LEND_BOOK, Some(&anna), &wrong).await;
            assert_eq!(refused.refusal(), (400, "invalid_argument"), "{form:?}");
            let message = refused.body["message"].as_str().unwrap();
            assert!(message.contains(place), "{form:?}: {message}");
            // A program reads the same from the detail that protovalidate has for it.
            let detail = &refused.body["details"][0]["type"];
            assert_eq!(detail, "buf.validate.Violations", "{form:?}");
        }
        assert_eq!(library.times("COPY_TAKEN"), 0, "{form:?}");
    }
}

#[tokio::test]
async fn an_enum_takes_the_names_that_it_has() {
    for form in FORMS {
        let library = Library::open(form).await;
        let find = async |genre: Value| {
            let input = json!({ "genre": genre });
            library.call(FIND_BOOKS, None, &input).await
        };
        let poetry = find(json!("GENRE_POETRY")).await.good();
        assert_eq!(poetry["books"].as_array().unwrap().len(), 1, "{form:?}");
        assert_eq!(poetry["books"][0]["genre"], "GENRE_POETRY", "{form:?}");
        for wrong in [json!("GENRE_UNSPECIFIED"), json!("GENRE_OTHER"), json!(99)] {
            let refused = find(wrong).await;
            assert_eq!(refused.refusal(), (400, "invalid_argument"), "{form:?}");
        }
    }
}

/// As Connect has it, for whoever wants to keep the answer for a while.
#[tokio::test]
async fn a_method_that_only_reads_answers_a_get_too() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let get = async |method: &str, message: &str| {
            let query = format!("connect=v1&encoding=json&message={message}");
            let address = format!("{}?{query}", library.address(method));
            let call = library.http.get(address).bearer_auth(&anna);
            call.send().await.unwrap()
        };
        let found = Reply::read(get(FIND_BOOKS, "%7B%22title%22%3A%22dra%22%7D").await).await;
        assert_eq!(found.good()["books"][0]["id"], "dracula", "{form:?}");
        let lent = get(LEND_BOOK, "%7B%22bookId%22%3A%22dracula%22%7D").await;
        assert_eq!(lent.status(), 405, "{form:?}");
        assert_eq!(library.times("BOOK_LENT"), 0, "{form:?}");
    }
}

#[tokio::test]
async fn a_stranger_is_told_where_to_sign_in() {
    for form in FORMS {
        let library = Library::open(form).await;
        let refused = library.call(LIST_LOANS, None, &json!({})).await;
        assert_eq!(refused.refusal(), (401, "unauthenticated"), "{form:?}");
        let challenge = refused.header("www-authenticate");
        assert!(!challenge.contains("error="), "{form:?}: {challenge}");
        let document = challenge.split('"').nth(1).unwrap();
        let document = library.http.get(document).send().await.unwrap();
        let document = Reply::read(document).await.good();
        let resource = format!("{}/mcp", library.loans);
        assert_eq!(document["resource"], resource, "{form:?}");
        let issuers = json!([library.issuer.url]);
        assert_eq!(document["authorization_servers"], issuers, "{form:?}");

        let made_up = library.false_token();
        let refused = library.call(LIST_LOANS, Some(&made_up), &json!({})).await;
        assert_eq!(refused.refusal(), (401, "unauthenticated"), "{form:?}");
        assert!(refused.header("www-authenticate").contains("invalid_token"));

        // What is open to everybody is open to a stranger, but not to a token that is not good.
        let pride = json!({ "title": "PRIDE" });
        let found = library.call(FIND_BOOKS, None, &pride).await.good();
        assert_eq!(found["books"][0]["id"], NOVEL, "{form:?}");
        let refused = library.call(FIND_BOOKS, Some(&made_up), &pride).await;
        assert_eq!(refused.status, 401, "{form:?}");
    }
}

#[tokio::test]
async fn without_the_issuer_nobody_gets_in() {
    for form in FORMS {
        let library = Library::open(form).await;
        library.lose_the_issuer();
        let anna = library.token("anna");
        let refused = library.call(LIST_LOANS, Some(&anna), &json!({})).await;
        assert_eq!(refused.refusal(), (503, "unavailable"), "{form:?}");
    }
}

#[tokio::test]
async fn both_calls_have_one_number_and_one_caller_in_the_journal() {
    const NUMBER: &str = "0af7651916cd43dd8448eb211c80319c";
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let lend = async |book: &str| {
            let request = library.http.post(library.address(LEND_BOOK));
            let request = request.bearer_auth(&anna).json(&json!({ "bookId": book }));
            let parent = format!("00-{NUMBER}-b7ad6b7169203331-01");
            let answer = request.header("traceparent", parent).send().await;
            Reply::read(answer.unwrap()).await
        };
        lend(NOVEL).await.good();
        lend("no-such-book").await;

        let mut journal = library.journal();
        // Each program has a journal of its own, and a neighbour is through before its caller.
        journal.sort_by_key(|line| (line["how"] != "ok", line["event"].to_string()));
        let line =
            |event, how| json!({ "event": event, "caller": "anna", "how": how, "call": NUMBER });
        let expected = [
            line("BOOK_LENT", "ok"),
            line("COPY_TAKEN", "ok"),
            line("BOOK_LENT", "failed_precondition"),
            line("COPY_TAKEN", "not_found"),
        ];
        assert_eq!(journal, expected, "{form:?}");
    }
}

#[tokio::test]
async fn a_neighbour_that_gives_no_answer_is_an_answer_too() {
    for form in [Form::Apart, Form::ApartOverMcp] {
        let mut library = Library::open(form).await;
        let anna = library.token("anna");
        let novel = json!({ "bookId": NOVEL });
        library.stop("books");
        let refused = library.call(LEND_BOOK, Some(&anna), &novel).await;
        assert_eq!(refused.refusal(), (503, "unavailable"), "{form:?}");
        // What needs no neighbour works, and the rest does again when the neighbour is back.
        let mine = library.call(LIST_LOANS, Some(&anna), &json!({})).await;
        assert_eq!(mine.good(), json!({}), "{form:?}");
        library.start_again("books").await;
        library.call(LEND_BOOK, Some(&anna), &novel).await.good();
    }
}

#[tokio::test]
async fn a_component_that_the_program_does_not_open_is_not_there() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let input = json!({ "id": NOVEL });
        let taken = library.call(TAKE_COPY, Some(&anna), &input).await;
        if form == Form::Together {
            assert_eq!(taken.refusal(), (404, "unimplemented"));
            assert_eq!(library.times("COPY_TAKEN"), 0);
        } else {
            // The loans live elsewhere, so the program with the books has it open.
            taken.good();
        }
        let nothing = "library.books.v1.BooksService/NoSuch";
        let nothing = library.call(nothing, None, &json!({})).await;
        assert_eq!(nothing.refusal(), (404, "unimplemented"), "{form:?}");
    }
}

/// Nobody has to sign in for any of this, so anybody could make each stop of a program long.
#[cfg(unix)]
#[tokio::test]
async fn strangers_do_not_hold_up_the_end() {
    let mut held_up = Vec::new();
    for stranger in strangers::strangers() {
        let mut library = Library::open(Form::Together).await;
        let who = stranger.who;
        let address = library.books.strip_prefix("http://").unwrap();
        let there = stranger.come(address.parse().unwrap()).await;
        let there = tokio::spawn(there.stay());
        sleep(Duration::from_millis(200)).await;
        assert!(!there.is_finished(), "{who}: the program lets them stay");
        let told = Instant::now();
        assert!(library.tell_to_stop("library").await.success(), "{who}");
        let took = told.elapsed();
        if took > Duration::from_secs(5) {
            held_up.push((who, took));
        }
        there.await.expect(who);
    }
    assert!(held_up.is_empty(), "{held_up:?}");
}

/// Nobody has told the program how many may come. Elsewhere a test has often not enough files itself.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn strangers_who_only_connect_keep_nobody_out() {
    let library = Library::open(Form::Together).await;
    let (stay, log) = library.with_silent_ones(600).await;
    // One is that of whoever has called.
    assert_eq!(stay, 499);
    let told = log.matches("there are as many connections as may be");
    assert_eq!(told.count(), 1, "{log}");
}

/// Each connection is a file, and the system may give the program fewer than it would take.
#[cfg(unix)]
#[tokio::test]
async fn strangers_who_use_up_all_files_keep_nobody_out() {
    let mut library = Library::open(Form::Together).await;
    library.start_with_files("library", 64).await;
    let (stay, log) = library.with_silent_ones(100).await;
    assert!(stay < 64, "{stay}");
    let told = log.matches("the system gives no connection");
    assert_eq!(told.count(), 1, "{log}");
}

#[test]
fn a_program_that_cannot_call_its_neighbour_does_not_start() {
    let address = free().to_string();
    let journal = env::temp_dir().join("unisono-tests-no-neighbour.jsonl");
    let arguments = |books| {
        [
            ["--listen", address.as_str()],
            ["--mcp-address", "http://library.test/mcp"],
            ["--issuer", "http://issuer.test"],
            ["--audience", "library"],
            ["--journal", journal.to_str().unwrap()],
            ["--books", books],
        ]
        .concat()
    };
    for wrong in ["https://books.test", "books.test:9001", "/books"] {
        let (code, said) = ends("loans", &arguments(wrong));
        assert_eq!(code, Some(1), "{said}");
        assert!(said.contains("http://…"), "{said}");
    }
}
