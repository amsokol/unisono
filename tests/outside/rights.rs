//! Who may do what, and who gets to see what there is. Somebody made up decides it, by the standard
//! `AuthZEN`.

use axum::{http::StatusCode, response::IntoResponse as _};
use connectrpc::{ErrorCode, client::CallOptions};
use loans_api::{LendBookRequest, ListLoansRequest, LoansServiceClient};
use serde_json::json;
use unisono_authz::Thing;

use crate::{
    LEND_BOOK, NOVEL, RARE,
    agent::Agent,
    programs::{FORMS, Form, Library},
    protocols::configs,
};

const MAY_NOT: &str = "permission_denied: Whoever calls may not do this.";

fn book(number: &str) -> Thing {
    Thing::new("book", number)
}

/// What the program calls everything.
fn library() -> Thing {
    Thing::new("application", "library")
}

#[tokio::test]
async fn a_book_is_lent_only_to_whoever_may_lend_it() {
    for form in FORMS {
        let library = Library::open(form).await;
        library.rights.take_all();
        library.rights.give("anna", "loans.lend", book(NOVEL));
        library.rights.give("anna", "loans.see", self::library());
        for (how, http, config) in configs(&library.loans) {
            let loans = LoansServiceClient::new(http, config);
            let by = |person: &str| {
                let token = format!("Bearer {}", library.token(person));
                CallOptions::default().with_header("authorization", token)
            };
            let wanted = |number| LendBookRequest::default().with_book_id(number);
            let lent = loans
                .lend_book_with_options(wanted(NOVEL), by("anna"))
                .await;
            lent.unwrap();
            for (person, number) in [("anna", RARE), ("ben", NOVEL)] {
                let refused = loans.lend_book_with_options(wanted(number), by(person));
                let refused = refused.await.unwrap_err();
                assert_eq!(refused.code, ErrorCode::PermissionDenied, "{form:?} {how}");
                let said = refused.message.as_deref();
                assert_eq!(
                    said,
                    Some("Whoever calls may not do this."),
                    "{form:?} {how}"
                );
            }
            // Whoever has signed in may read what is theirs.
            let theirs = loans.list_loans_with_options(ListLoansRequest::default(), by("ben"));
            theirs.await.unwrap();
        }
        let agent = Agent::connect(&library.loans, Some(&library.token("anna"))).await;
        agent
            .call("LendBook", &json!({ "bookId": NOVEL }))
            .await
            .unwrap();
        let refused = agent.call("LendBook", &json!({ "bookId": RARE })).await;
        assert_eq!(refused.unwrap_err(), MAY_NOT, "{form:?}");
        assert_eq!(library.times("COPY_TAKEN"), 7, "{form:?}");

        // Nobody keeps an answer.
        library.rights.take_all();
        let refused = agent.call("LendBook", &json!({ "bookId": NOVEL })).await;
        assert_eq!(refused.unwrap_err(), MAY_NOT, "{form:?}");
        assert_eq!(library.times("COPY_TAKEN"), 7, "{form:?}");
    }
}

/// Whoever collects the tools of all programs sees them and calls none, and a program that knows the
/// method calls it and finds it nowhere.
#[tokio::test]
async fn to_see_a_tool_and_to_call_it_are_two_rights() {
    for form in FORMS {
        let library = Library::open(form).await;
        library.rights.take_all();
        library.rights.give("sees", "loans.see", self::library());
        library.rights.give("calls", "loans.lend", book(NOVEL));
        for (person, sees, calls) in [
            ("sees", true, false),
            ("calls", false, true),
            ("nothing", false, false),
        ] {
            let token = library.token(person);
            let agent = Agent::connect(&library.loans, Some(&token)).await;
            assert_eq!(agent.has("LendBook"), sees, "{form:?} {person}");
            assert!(
                agent.has("ListLoans"),
                "{form:?} {person}: it needs nothing"
            );
            let input = json!({ "bookId": NOVEL });
            let lent = library.call(LEND_BOOK, Some(&token), &input).await;
            assert_eq!(lent.status == 200, calls, "{form:?} {person}");
        }
    }
}

#[tokio::test]
async fn no_answer_is_a_refusal() {
    let library = Library::open(Form::Together).await;
    let anna = library.token("anna");
    let input = json!({ "bookId": NOVEL });
    library.call(LEND_BOOK, Some(&anna), &input).await.good();
    library.rights.answer_with(|_| {
        let yes = axum::Json(json!({ "decision": true }));
        (StatusCode::INTERNAL_SERVER_ERROR, yes).into_response()
    });
    let refused = library.call(LEND_BOOK, Some(&anna), &input).await;
    assert_eq!(refused.refusal(), (503, "unavailable"));
    assert_eq!(library.times("COPY_TAKEN"), 1);
    library.rights.answer_as_before();
    library.call(LEND_BOOK, Some(&anna), &input).await.good();
}
