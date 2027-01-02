use std::{
    future::{pending, ready},
    io,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::response::{IntoResponse as _, Response};
use books_api::{
    BooksServiceClient, GetOrderResponse, ListOrderDecisionsResponse, OrderBookResponse,
    WatchReturnsRequest, WatchReturnsResponse,
    books_service::WatchReturns,
    orders_service::{GetOrder, ListOrderDecisions, OrderBook},
};
use buffa::{ExtensionSet as _, Message as _};
use buffa_descriptor::generated::descriptor::{
    DescriptorProto, FileDescriptorProto, FileDescriptorSet, MethodDescriptorProto, MethodOptions,
    OneofDescriptorProto,
};
use buffa_types::google::protobuf::Timestamp;
use connectrpc::{ConnectError, RequestContext, Router, ServiceStream, streaming_handler_fn};
use futures_util::{FutureExt as _, StreamExt as _, future::BoxFuture, stream};
use http::{HeaderMap, StatusCode, Uri};
use loans_api::{
    LendBookRequest, LendBookResponse, ListLoansResponse, Loan,
    loans_service::{LendBook, ListLoans},
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tracing_subscriber::fmt::MakeWriter;
use unisono::{
    Contract, InputCheck, Neighbour, Program, Rpc as _, Subscriber, test_support::stand_in,
};
use unisono_auth::{
    Auth, OwnToken,
    test_support::{Issuer, Key},
};

mod pass;

use super::*;
use crate::{
    generated::Thing as On,
    test_support::{Asked, Rights},
};

/// A key is slow to make, so all tests share one.
static KEY: LazyLock<Key> = LazyLock::new(|| Key::new("current"));

const MAY_NOT: &str = "permission_denied: Whoever calls may not do this.";
const NOBODY_SAYS: &str = "unavailable: Nobody can say now whether whoever calls may do this, so \
                           nothing was done. Try again later.";
const WORDS: &str = "+words";
const NEWEST: &str = "2026-07-28";
/// As `(unisono.auth.v1.callers)` has it.
const SIGNED_IN: i32 = 2;

fn library() -> Thing {
    Thing::new("application", "library")
}

fn dracula() -> Thing {
    Thing::new("book", "dracula")
}

/// Carries out these options by doing nothing.
struct Keeps(&'static [&'static str]);

impl Interceptor for Keeps {}

impl Extension for Keeps {
    fn options(&self) -> &'static [&'static str] {
        self.0
    }
}

const JOURNAL: &str = "library.journal.v1.journaled";

/// The contract of the loans, with other words on what its methods need: that lends a book, and that
/// lists the loans.
fn contract(change: impl FnOnce(&mut MethodOptions, &mut MethodOptions)) -> Contract {
    changed(loans_api::CONTRACT, |mut methods, _| {
        // The others are not there in the programs of these tests.
        let [lend, returns, list, _] = &mut methods[..] else {
            panic!("the loans have other methods");
        };
        let [lend, returns, list] =
            [lend, returns, list].map(|one| one.options.get_or_insert_default());
        change(lend, list);
        if [&*lend, &*list]
            .iter()
            .all(|one| !one.has_extension(&TO_CALL))
        {
            returns.clear_extension(&TO_CALL);
        }
    })
}

/// That of the books, which itself says nothing of permissions, with the file that has the options for
/// it.
fn books() -> Contract {
    let set = |contract: Contract| {
        FileDescriptorSet::decode_from_slice(contract.descriptors)
            .unwrap()
            .file
    };
    let mut files = set(books_api::CONTRACT);
    let is_it =
        |file: &FileDescriptorProto| file.name.as_deref() == Some("unisono/authz/v1/authz.proto");
    files.extend(set(loans_api::CONTRACT).into_iter().filter(is_it));
    let files = FileDescriptorSet {
        file: files,
        ..FileDescriptorSet::default()
    };
    Contract {
        descriptors: files.encode_to_vec().leak(),
        ..books_api::CONTRACT
    }
}

/// A contract after a change of its methods, or of what goes in and out of them.
fn changed(
    given: Contract,
    change: impl FnOnce(Vec<&mut MethodDescriptorProto>, Vec<&mut DescriptorProto>),
) -> Contract {
    let mut files = FileDescriptorSet::decode_from_slice(given.descriptors).unwrap();
    // What it only imports has no services.
    let own = files.file.iter_mut();
    let own = own.filter(|file| !file.service.is_empty());
    let (mut methods, mut messages) = (Vec::new(), Vec::new());
    for file in own {
        methods.extend(file.service.iter_mut().flat_map(|one| &mut one.method));
        messages.extend(&mut file.message_type);
    }
    change(methods, messages);
    Contract {
        descriptors: files.encode_to_vec().leak(),
        ..given
    }
}

fn needs(permission: &str) -> ToCall {
    ToCall {
        right: Some(ToCallRight::Needs(permission.to_owned())),
        ..ToCall::default()
    }
}

fn on(kind: &str, field: &str) -> ToCall {
    let on = On {
        r#type: Some(kind.to_owned()),
        id: Some(field.to_owned()),
        ..On::default()
    };
    ToCall {
        on: on.into(),
        ..needs("loans.lend")
    }
}

fn sees(permission: &str) -> ToSee {
    ToSee {
        right: Some(ToSeeRight::Needs(permission.to_owned())),
        ..ToSee::default()
    }
}

fn all_see() -> ToSee {
    ToSee {
        right: Some(ToSeeRight::NeedsNothing(true)),
        ..ToSee::default()
    }
}

/// Leaves the contract as it is.
fn as_it_is(_: &mut MethodOptions, _: &mut MethodOptions) {}

/// A program with the loans.
struct Running {
    library: Program,
    nearby: Neighbour,
    address: String,
    issuer: Issuer,
    worked: Arc<AtomicUsize>,
}

/// What an answer says: `ok`, or the code and the words of the error.
type Said = String;

impl Running {
    async fn start(
        authz: Authz,
        change: impl FnOnce(&mut MethodOptions, &mut MethodOptions),
    ) -> Self {
        let (issuer, auth) = signs_in().await;
        let extensions: Vec<Arc<dyn Extension>> = vec![
            Arc::new(unisono::log::Calls::new()),
            Arc::new(auth),
            Arc::new(Keeps(&[JOURNAL])),
            Arc::new(InputCheck),
            Arc::new(authz),
        ];
        Self::with(issuer, extensions, change).await
    }

    async fn with(
        issuer: Issuer,
        extensions: Vec<Arc<dyn Extension>>,
        change: impl FnOnce(&mut MethodOptions, &mut MethodOptions),
    ) -> Self {
        let worked = Arc::new(AtomicUsize::new(0));
        let services = services(&worked);
        Self::of(issuer, extensions, contract(change), services, worked).await
    }

    async fn of(
        issuer: Issuer,
        extensions: Vec<Arc<dyn Extension>>,
        contract: Contract,
        services: Router,
        worked: Arc<AtomicUsize>,
    ) -> Self {
        let program = Program::new("library", "0.0.0", &[contract], extensions).unwrap();
        let component = program.component(services).unwrap();
        let nearby = program.nearby(&component);
        let routes = program.open(&[component]).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let library = program.clone();
        tokio::spawn(async move { program.serve(listener, routes, pending()).await });
        Self {
            library,
            nearby,
            address,
            issuer,
            worked,
        }
    }

    fn token(&self, person: &str) -> String {
        let mut claims = self.issuer.claims();
        claims["sub"] = person.into();
        // What no log may hold.
        claims["email"] = format!("{person}@library.test").into();
        KEY.sign(&claims)
    }

    async fn sends(&self, person: &str, method: &str, body: Vec<u8>, kind: &str) -> Came {
        let address = format!("{}/library.loans.v1.LoansService/{method}", self.address);
        let call = reqwest::Client::new().post(address).body(body);
        let call = call.header("content-type", kind);
        let answer = call.bearer_auth(self.token(person)).send().await.unwrap();
        let status = answer.status();
        (status, answer.bytes().await.unwrap().to_vec())
    }

    /// Lends a book in each of the forms in which a call can come.
    async fn lends(&self, person: &str, book: &str) -> [(&'static str, Said); 3] {
        let asked = LendBookRequest {
            book_id: Some(book.to_owned()),
            ..LendBookRequest::default()
        };
        let written = asked.encode_to_vec();
        let proto = self
            .sends(person, "LendBook", written, "application/proto")
            .await;
        let written = json!({ "bookId": book }).to_string().into_bytes();
        let text = self
            .sends(person, "LendBook", written, "application/json")
            .await;
        let asked = json!({ "name": "LendBook", "arguments": { "bookId": book } });
        let (_, tool) = self.asks(&self.token(person), "tools/call", asked).await;
        let tool = &tool["result"];
        let tool = match tool["isError"].as_bool() {
            Some(true) => tool["content"][0]["text"].as_str().unwrap().to_owned(),
            _ => "ok".to_owned(),
        };
        [
            ("proto", said(&proto)),
            ("JSON", said(&text)),
            ("MCP", tool),
        ]
    }

    async fn lend(&self, person: &str, book: &str) -> Said {
        let [(_, first), others @ ..] = self.lends(person, book).await;
        for (form, other) in others {
            assert_eq!(first, other, "{form}");
        }
        first
    }

    async fn list(&self, person: &str) -> Said {
        said(
            &self
                .sends(person, "ListLoans", b"{}".to_vec(), "application/json")
                .await,
        )
    }

    /// Sends a message to the address of MCP, as a stranger when the token is empty.
    async fn asks(&self, token: &str, method: &str, mut params: Value) -> (StatusCode, Value) {
        // Only the newest MCP has them.
        let is_new = method.starts_with("events/");
        if is_new {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": NEWEST,
                "io.modelcontextprotocol/clientInfo": { "name": "agent", "version": "1" },
                "io.modelcontextprotocol/clientCapabilities": {},
            });
        }
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": &params });
        let call = reqwest::Client::new().post(format!("{}/mcp", self.address));
        let call = call.header("accept", "application/json, text/event-stream");
        let mut call = call.json(&message);
        if is_new {
            call = call
                .header("mcp-protocol-version", NEWEST)
                .header("mcp-method", method);
        }
        if let Some(name) = params["name"].as_str().filter(|_| is_new) {
            call = call.header("mcp-name", name);
        }
        let call = if token.is_empty() {
            call
        } else {
            call.bearer_auth(token)
        };
        let answer = call.send().await.unwrap();
        let status = answer.status();
        (status, answer.json().await.unwrap_or_default())
    }

    /// The names of the tools that somebody finds, and [`WORDS`] when they read what the service is
    /// about.
    async fn finds(&self, token: &str) -> String {
        let (_, list) = self.asks(token, "tools/list", json!({})).await;
        let tools = list["result"]["tools"].as_array().expect("a list").iter();
        let mut names: Vec<_> = tools
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        let greeting = json!({
            "protocolVersion": "2025-06-18",
            "clientInfo": { "name": "agent", "version": "1" },
            "capabilities": {},
        });
        let (_, said) = self.asks(token, "initialize", greeting).await;
        if said["result"]["instructions"].is_string() {
            names.push(WORDS.to_owned());
        }
        names.join(" ")
    }

    fn worked(&self) -> usize {
        self.worked.swap(0, Ordering::Relaxed)
    }
}

type Came = (StatusCode, Vec<u8>);

fn said((status, body): &Came) -> Said {
    if *status == StatusCode::OK {
        return "ok".to_owned();
    }
    let body: Value = serde_json::from_slice(body).unwrap();
    let text = |name: &str| body[name].as_str().unwrap().to_owned();
    format!("{}: {}", text("code"), text("message"))
}

fn services(worked: &Arc<AtomicUsize>) -> Router {
    let (lends, lists) = (Arc::clone(worked), Arc::clone(worked));
    let lend = stand_in::<LendBook>(move |asked| {
        lends.fetch_add(1, Ordering::Relaxed);
        let loan = Loan {
            book_id: asked.book_id,
            title: Some("Dracula".to_owned()),
            due: Timestamp {
                seconds: 1,
                ..Timestamp::default()
            }
            .into(),
            ..Loan::default()
        };
        Ok(LendBookResponse {
            loan: loan.into(),
            ..LendBookResponse::default()
        })
    });
    lend.merge(stand_in::<ListLoans>(move |_| {
        lists.fetch_add(1, Ordering::Relaxed);
        Ok(ListLoansResponse::default())
    }))
}

/// The sign-in of a program for the people of this issuer.
async fn signs_in() -> (Issuer, Auth) {
    let issuer = Issuer::start("library", "an-agent").await;
    issuer.publish(Some(vec![KEY.published()]));
    let mcp = Uri::from_static("https://library.test/mcp");
    let settings = unisono_auth::Settings::new(&issuer.url, "library", mcp);
    (issuer, Auth::new(&settings).unwrap())
}

/// An extension that asks somebody made up, and that one.
async fn asked() -> (Authz, Rights) {
    let rights = Rights::start().await;
    let settings = Settings::new(&rights.url, library());
    (Authz::new(&settings).unwrap(), rights)
}

#[tokio::test]
async fn whoever_may_not_is_refused_before_the_work() {
    let (authz, rights) = asked().await;
    rights.give("anna", "loans.lend", dracula());
    // It is for another thing, or for another person.
    rights.give("boris", "loans.lend", library());
    rights.give("boris", "loans.see", dracula());
    let running = Running::start(authz, as_it_is).await;
    assert_eq!(running.lend("anna", "dracula").await, "ok");
    assert_eq!(running.worked(), 3);
    assert_eq!(running.lend("anna", "emma").await, MAY_NOT);
    assert_eq!(running.lend("boris", "dracula").await, MAY_NOT);
    assert_eq!(running.worked(), 0);
    // Whoever has signed in may do this, and nobody is asked.
    assert!(!rights.asked().is_empty());
    assert_eq!(running.list("boris").await, "ok");
    assert_eq!(rights.asked().len(), 0);
    rights.give_all();
    assert_eq!(running.lend("boris", "emma").await, "ok");
    rights.take_all();
    assert_eq!(running.lend("anna", "dracula").await, MAY_NOT);
}

#[tokio::test]
async fn the_question_is_that_of_authzen() {
    let (authz, rights) = asked().await;
    let running = Running::start(authz, as_it_is).await;
    let _ = running.lends("anna", "dracula").await;
    let asked = rights.asked();
    assert_eq!(asked.len(), 3);
    for Asked {
        path,
        headers,
        body,
    } in asked
    {
        assert_eq!(path, "/access/v1/evaluation");
        let expected = json!({
            "subject": {"type": "user", "id": "anna", "properties": {"client": "an-agent"}},
            "action": {"name": "loans.lend", "properties": {"to": "call"}},
            "resource": {"type": "book", "id": "dracula"},
        });
        assert_eq!(body, expected);
        assert_eq!(headers["x-request-id"].len(), 32);
        assert!(!headers.contains_key("authorization"));
    }
}

/// To see and to call are two rights, and each can be had without the other.
#[tokio::test]
async fn to_see_and_to_call_are_two_rights() {
    let (authz, rights) = asked().await;
    rights.give("anna", "loans.lend", dracula());
    rights.give("anna", "loans.see", library());
    rights.give("sees", "loans.see", library());
    rights.give("calls", "loans.lend", dracula());
    let running = Running::start(authz, as_it_is).await;
    for (person, finds, calls) in [
        ("anna", "LendBook ListLoans +words", "ok"),
        ("sees", "LendBook ListLoans +words", MAY_NOT),
        ("calls", "ListLoans +words", "ok"),
        ("nothing", "ListLoans +words", MAY_NOT),
    ] {
        assert_eq!(
            running.finds(&running.token(person)).await,
            finds,
            "{person}"
        );
        assert_eq!(running.lend(person, "dracula").await, calls, "{person}");
    }
}

/// Nothing is told of a service of which somebody finds nothing.
#[tokio::test]
async fn who_finds_nothing_reads_nothing() {
    let (authz, rights) = asked().await;
    rights.give("anna", "loans.list", library());
    let running = Running::start(authz, |_, list| {
        list.set_extension(&TO_CALL, needs("loans.list"));
    })
    .await;
    for (person, finds) in [("anna", "ListLoans +words"), ("boris", "")] {
        assert_eq!(
            running.finds(&running.token(person)).await,
            finds,
            "{person}"
        );
    }
}

#[tokio::test]
async fn a_permission_for_everything() {
    let (authz, rights) = asked().await;
    rights.give("anna", "loans.lend", library());
    let running = Running::start(authz, |lend, list| {
        lend.set_extension(&TO_CALL, needs("loans.lend"));
        lend.clear_extension(&TO_SEE);
        list.set_extension(&TO_CALL, needs("loans.lend"));
        list.set_extension(&TO_SEE, all_see());
    })
    .await;
    assert_eq!(running.lend("anna", "dracula").await, "ok");
    assert_eq!(running.lend("boris", "dracula").await, MAY_NOT);
    // It is asked before the call is read.
    let no_message = b"this is no message".to_vec();
    let refused = running.sends("boris", "LendBook", no_message, "application/json");
    assert_eq!(refused.await.0, StatusCode::FORBIDDEN);
    // What only reads can be asked with GET too.
    let read = async |person| {
        let address = format!(
            "{}/library.loans.v1.LoansService/ListLoans?connect=v1&encoding=json&message=%7B%7D",
            running.address
        );
        let call = reqwest::Client::new().get(address);
        let answer = call.bearer_auth(running.token(person)).send().await;
        answer.unwrap().status()
    };
    assert_eq!(read("anna").await, StatusCode::OK);
    assert_eq!(read("boris").await, StatusCode::FORBIDDEN);
    // Whoever may call it finds it, unless whoever decides says that they may only call it: the question
    // says that it is to see.
    rights.give_to_call("calls", "loans.lend", library());
    rights.give_to_see("sees", "loans.lend", library());
    assert_eq!(running.lend("calls", "dracula").await, "ok");
    assert_eq!(running.lend("sees", "dracula").await, MAY_NOT);
    let calls = running.finds(&running.token("calls")).await;
    assert_eq!(calls, "ListLoans +words");
    let sees = running.finds(&running.token("sees")).await;
    assert_eq!(sees, "LendBook ListLoans +words");
    let _ = rights.asked();
    for (person, finds) in [
        ("anna", "LendBook ListLoans +words"),
        ("boris", "ListLoans +words"),
    ] {
        assert_eq!(
            running.finds(&running.token(person)).await,
            finds,
            "{person}"
        );
        let asked = rights.asked();
        assert_eq!(asked.len(), 2);
        for one in asked {
            let expected = json!({
                "subject": {"type": "user", "id": person, "properties": {"client": "an-agent"}},
                "action": {"name": "loans.lend", "properties": {"to": "see"}},
                "resource": {"type": "application", "id": "library"},
            });
            assert_eq!(one.body, expected);
        }
    }
}

/// A list is one question, however many permissions stand in it, and each of them once.
#[tokio::test]
async fn a_list_is_asked_for_at_once() {
    let (authz, rights) = asked().await;
    rights.give("anna", "loans.list", library());
    let running = Running::start(authz, |_, list| {
        list.set_extension(&TO_CALL, needs("loans.list"));
    })
    .await;
    let anna = running.token("anna");
    let (_, list) = running.asks(&anna, "tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "ListLoans");
    let asked_for = rights.asked();
    assert_eq!(asked_for.len(), 1);
    assert_eq!(asked_for[0].path, "/access/v1/evaluations");
    let expected = json!({
        "subject": {"type": "user", "id": "anna", "properties": {"client": "an-agent"}},
        "resource": {"type": "application", "id": "library"},
        "evaluations": [
            {"action": {"name": "loans.see", "properties": {"to": "see"}}},
            {"action": {"name": "loans.list", "properties": {"to": "see"}}},
        ],
    });
    assert_eq!(asked_for[0].body, expected);

    // Not everybody who decides knows that part of the standard.
    rights.one_by_one();
    assert_eq!(running.finds(&anna).await, "ListLoans +words");

    let (authz, rights) = asked().await;
    let running = Running::start(authz, |lend, list| {
        lend.set_extension(&TO_SEE, sees("loans.list"));
        list.set_extension(&TO_CALL, needs("loans.list"));
    })
    .await;
    let anna = running.token("anna");
    running.asks(&anna, "tools/list", json!({})).await;
    let asked = rights.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].path, "/access/v1/evaluation");
}

/// A stranger finds what needs no permission: so an agent has something by which it learns that it has
/// to sign in.
#[tokio::test]
async fn a_stranger_has_no_permission() {
    let (authz, rights) = asked().await;
    // The program has something for strangers, so they may ask for the list.
    let running = Running::start(authz, |_, list| {
        list.set_extension(&CALLERS, ANYONE);
        list.clear_extension(&TO_CALL);
    })
    .await;
    assert_eq!(running.finds("").await, "ListLoans +words");
    assert_eq!(rights.asked().len(), 0);
}

fn with(status: u16, body: &'static str) -> impl Fn(&Asked) -> Response + Send + Sync {
    move |_| {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "application/json".parse().unwrap());
        headers.insert("location", "/elsewhere".parse().unwrap());
        let status = StatusCode::from_u16(status).unwrap();
        (status, headers, body).into_response()
    }
}

#[tokio::test]
async fn no_answer_is_a_refusal() {
    const YES: &str = r#"{"decision":true}"#;
    let (authz, rights) = asked().await;
    rights.give("anna", "loans.lend", dracula());
    rights.give("anna", "loans.see", library());
    let running = Running::start(authz, |_, list| {
        list.set_extension(&TO_SEE, sees("loans.list"));
    })
    .await;
    let anna = running.token("anna");
    for (what, status, body) in [
        ("an error", 500, YES),
        ("a refusal of the question", 403, YES),
        ("a way elsewhere", 302, YES),
        ("something else", 202, YES),
        ("a page", 200, "<html>"),
        ("nothing", 200, ""),
        ("no decision", 200, "{}"),
        (
            "no word",
            200,
            r#"{"decision":null,"evaluations":[{"decision":null},{}]}"#,
        ),
        (
            "another word",
            200,
            r#"{"decision":"true","evaluations":[{"decision":"true"},{"decision":1}]}"#,
        ),
        (
            "another name",
            200,
            r#"{"Decision":true,"evaluations":[{"Decision":true},{"DECISION":true}]}"#,
        ),
        (
            "two words",
            200,
            r#"{"decision":false,"decision":true,"evaluations":[{"decision":false,"decision":true},{"decision":true}]}"#,
        ),
        ("half of it", 200, r#"{"decision":"#),
        ("too few", 200, r#"{"evaluations":[{"decision":true}]}"#),
        (
            "too many",
            200,
            r#"{"evaluations":[{"decision":true},{"decision":true},{"decision":true}]}"#,
        ),
    ] {
        rights.answer_with(with(status, body));
        assert_eq!(running.lend("anna", "dracula").await, NOBODY_SAYS, "{what}");
        let (status, list) = running.asks(&anna, "tools/list", json!({})).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{what}: {list}");
        assert!(!list.to_string().contains("LendBook"), "{what}: {list}");
    }
    assert_eq!(running.worked(), 0);
    rights.answer_with(with(200, YES));
    assert_eq!(running.lend("anna", "dracula").await, "ok", "the control");
    // After a refusal of the question those of the list are asked for one at a time.
    rights.answer_with(with(
        200,
        r#"{"decision":true,"evaluations":[{"decision":true},{"decision":true}]}"#,
    ));
    let (_, list) = running.asks(&anna, "tools/list", json!({})).await;
    assert!(list.to_string().contains("LendBook"), "the control: {list}");

    rights.answer_as_before();
    rights.answer_after(Duration::from_secs(60));
    let begun = Instant::now();
    let late = json!({ "bookId": "dracula" }).to_string().into_bytes();
    let late = running.sends("anna", "LendBook", late, "application/json");
    assert_eq!(said(&late.await), NOBODY_SAYS);
    assert!(begun.elapsed() < Duration::from_secs(20));

    let gone = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", gone.local_addr().unwrap());
    drop(gone);
    let nobody = Authz::new(&Settings::new(address, library())).unwrap();
    let running = Running::start(nobody, as_it_is).await;
    assert_eq!(running.lend("anna", "dracula").await, NOBODY_SAYS);
}

/// The program says to whoever decides who it is, and takes a new token when they refuse the old one.
#[tokio::test]
async fn the_program_says_who_it_is() {
    let issuer = Issuer::start("library", "an-agent").await;
    issuer.know("library", "a secret", &KEY, Duration::from_hours(1));
    let rights = Rights::start().await;
    rights.give("anna", "loans.lend", dracula());
    let mut settings = Settings::new(&rights.url, library());
    settings.own = Some(OwnToken::new(&issuer.url, "library", "a secret").unwrap());
    let running = Running::start(Authz::new(&settings).unwrap(), as_it_is).await;
    assert_eq!(running.lend("anna", "dracula").await, "ok");
    for asked in rights.asked() {
        let token = asked.headers["authorization"].to_str().unwrap().to_owned();
        assert!(token.starts_with("Bearer ey"), "{token}");
        assert_ne!(token, format!("Bearer {}", running.token("anna")));
    }
    let refuses = |_: &Asked| (StatusCode::UNAUTHORIZED, "who are you?").into_response();
    rights.answer_with(refuses);
    // A token younger than a second is kept, as the issuer has nothing better.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(running.lend("anna", "dracula").await, NOBODY_SAYS);
    // Whoever sends back what they were sent gets it into no log.
    rights.answer_with(|asked| {
        let token = asked.headers["authorization"].to_str().unwrap();
        axum::Json(json!({ "decision": true, "context": { "you": token } })).into_response()
    });
    assert_eq!(running.lend("anna", "dracula").await, NOBODY_SAYS);
    rights.answer_as_before();
    assert_eq!(running.lend("anna", "dracula").await, "ok");
    assert_eq!(issuer.asked_for_tokens(), 2);

    issuer.know_nobody();
    rights.answer_with(refuses);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(running.lend("anna", "dracula").await, NOBODY_SAYS);
    rights.answer_as_before();
    let _ = rights.asked();
    assert_eq!(running.lend("anna", "dracula").await, NOBODY_SAYS);
    assert_eq!(rights.asked().len(), 0, "without a token nobody is asked");
}

/// The application may answer itself, and no contract is another one for it.
#[tokio::test]
async fn the_application_decides_itself() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let writes = Arc::clone(&heard);
    let authz = Authz::by(move |question| {
        let writes = Arc::clone(&writes);
        async move {
            let is_it =
                question.to_see || question.on.as_ref().is_some_and(|on| on.id == "dracula");
            let person = question.caller.id.clone();
            let permissions = question.permissions.clone();
            writes.lock().unwrap().push(question);
            match &*person {
                "nobody knows" => Err("the directory is not there"),
                "breaks" => panic!("the directory is broken"),
                "anna" if is_it => Ok(permissions),
                _ => Ok(Vec::new()),
            }
        }
    });
    let running = Running::start(authz, as_it_is).await;
    assert_eq!(running.lend("anna", "dracula").await, "ok");
    assert_eq!(running.lend("anna", "emma").await, MAY_NOT);
    assert_eq!(running.lend("boris", "dracula").await, MAY_NOT);
    assert_eq!(running.lend("nobody knows", "dracula").await, NOBODY_SAYS);
    let broken = running.lend("breaks", "dracula").await;
    assert!(broken.starts_with("internal: "), "{broken}");
    assert_eq!(running.worked(), 3);
    {
        let heard = heard.lock().unwrap();
        let first: &Question = &heard[0];
        assert_eq!(first.caller.id, "anna");
        assert_eq!(first.caller.client.as_deref(), Some("an-agent"));
        assert_eq!(first.permissions, ["loans.lend"]);
        assert_eq!((&first.on, first.to_see), (&Some(dracula()), false));
    }
    heard.lock().unwrap().clear();
    let anna = running.token("anna");
    assert_eq!(running.finds(&anna).await, "LendBook ListLoans +words");
    let boris = running.token("boris");
    assert_eq!(running.finds(&boris).await, "ListLoans +words");
    let heard = heard.lock().unwrap();
    assert_eq!(heard[0].caller.id, "anna");
    assert_eq!(heard[0].permissions, ["loans.see"]);
    assert_eq!((&heard[0].on, heard[0].to_see), (&None, true));
}

/// What somebody else has written may never end, or may end with a yes that comes too late.
#[tokio::test]
async fn a_function_that_is_late_has_not_answered() {
    let asks = || {
        Authz::by(async |question| {
            if question.caller.id == "waits" {
                pending::<()>().await;
            }
            tokio::time::sleep(Duration::from_secs(4)).await;
            Ok::<_, &str>(question.permissions)
        })
    };
    let for_everything = Running::start(asks(), |lend, _| {
        lend.set_extension(&TO_CALL, needs("loans.lend"));
    });
    let running = [Running::start(asks(), as_it_is).await, for_everything.await];
    let begun = Instant::now();
    let asked = running
        .iter()
        .flat_map(|running| ["late", "waits"].map(|person| (running, person)));
    let answers = asked.map(async |(running, person)| {
        let token = running.token(person);
        let list = running.asks(&token, "tools/list", json!({}));
        let (lent, (list, _)) = tokio::join!(running.lends(person, "dracula"), list);
        for (form, said) in lent {
            assert_eq!(said, NOBODY_SAYS, "{person}, {form}");
        }
        assert_eq!(list, StatusCode::SERVICE_UNAVAILABLE, "{person}");
        assert_eq!(running.worked(), 0, "{person}");
    });
    let answers = futures_util::future::join_all(answers);
    let in_time = tokio::time::timeout(Duration::from_secs(20), answers).await;
    assert!(
        in_time.is_ok(),
        "after {:?} not all have one",
        begun.elapsed()
    );
}

/// An event is found and heard of as a tool is.
#[tokio::test]
async fn whoever_may_not_hear_of_an_event_does_not_find_it() {
    let (authz, rights) = asked().await;
    rights.give("anna", "orders.hear", library());
    let (issuer, auth) = signs_in().await;
    let extensions: Vec<Arc<dyn Extension>> = vec![
        Arc::new(auth),
        Arc::new(Keeps(&[JOURNAL])),
        Arc::new(InputCheck),
        Arc::new(authz),
    ];
    let contract = changed(books(), |methods, _| {
        for method in methods {
            let is_event = method.name.as_deref() == Some("ListOrderDecisions");
            let needs = if is_event {
                needs("orders.hear")
            } else {
                ToCall {
                    right: Some(ToCallRight::NeedsNothing(true)),
                    ..ToCall::default()
                }
            };
            let options = method.options.get_or_insert_default();
            options.set_extension(&TO_CALL, needs);
        }
    });
    let orders = stand_in::<OrderBook>(|_| Ok(OrderBookResponse::default()))
        .merge(stand_in::<GetOrder>(|_| Ok(GetOrderResponse::default())))
        .merge(stand_in::<ListOrderDecisions>(|_| {
            Ok(ListOrderDecisionsResponse {
                mark: Some("now".to_owned()),
                ..ListOrderDecisionsResponse::default()
            })
        }));
    let running = Running::of(issuer, extensions, contract, orders, Arc::default()).await;
    for (person, finds, hears) in [("anna", 1, true), ("boris", 0, false)] {
        let token = running.token(person);
        let (_, list) = running.asks(&token, "events/list", json!({})).await;
        let events = list["result"]["events"].as_array().expect("a list");
        assert_eq!(events.len(), finds, "{person}: {list}");
        let asked = json!({ "name": "order.decided", "arguments": {}, "cursor": null });
        let (_, heard) = running.asks(&token, "events/poll", asked).await;
        assert_eq!(heard["result"].is_object(), hears, "{person}: {heard}");
        let (_, tools) = running.asks(&token, "tools/list", json!({})).await;
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 2);
    }
}

/// Does nothing with what it gets.
struct Hears;

impl Subscriber<WatchReturnsResponse> for Hears {
    type Error = ConnectError;

    fn receive(
        &self,
        _: &WatchReturnsResponse,
    ) -> impl Future<Output = Result<(), ConnectError>> + Send {
        ready(Ok(()))
    }
}

/// A stream is refused before it begins, as a call is.
#[tokio::test]
async fn whoever_may_not_hear_of_a_book_hears_nothing() {
    const NO_TOKEN: &str =
        "unauthenticated: The call needs a valid access token. Sign in and repeat it.";
    let (authz, rights) = asked().await;
    rights.give("anna", "books.hear", library());
    let (issuer, auth) = signs_in().await;
    let extensions: Vec<Arc<dyn Extension>> = vec![
        Arc::new(auth),
        Arc::new(Keeps(&[JOURNAL])),
        Arc::new(InputCheck),
        Arc::new(authz),
    ];
    let contract = changed(books(), |methods, _| {
        for method in methods {
            let is_it = method.name.as_deref() == Some("WatchReturns");
            let options = method.options.get_or_insert_default();
            if is_it {
                options.set_extension(&CALLERS, SIGNED_IN);
                options.set_extension(&TO_CALL, needs("books.hear"));
            } else {
                let nothing = ToCall {
                    right: Some(ToCallRight::NeedsNothing(true)),
                    ..ToCall::default()
                };
                options.set_extension(&TO_CALL, nothing);
            }
        }
    });
    let tells = |_: RequestContext, _: WatchReturnsRequest| {
        let one = stream::iter([Ok(WatchReturnsResponse::default())]);
        let all: ServiceStream<_> = Box::pin(one.chain(stream::pending()));
        ready(connectrpc::Response::ok(all))
    };
    let (service, method) = WatchReturns::SPEC.procedure[1..].split_once('/').unwrap();
    let books = Router::new().route_server_stream(service, method, streaming_handler_fn(tells));
    let books = books.with_spec(WatchReturns::SPEC);
    let running = Running::of(issuer, extensions, contract, books, Arc::default()).await;
    let library = &running.library;
    let to = || library.at(running.address.parse().unwrap()).unwrap();
    let question = WatchReturnsRequest::default;
    for (person, expected) in [("anna", "ok"), ("boris", MAY_NOT), ("", NO_TOKEN)] {
        let issuer = &running.issuer;
        issuer.know(person, "secret", &KEY, Duration::from_hours(1));
        let own = OwnToken::new(&issuer.url, person, "secret").unwrap();
        let by = async |work: BoxFuture<'_, Result<(), ConnectError>>| {
            let said = if person.is_empty() {
                work.await
            } else {
                own.during(work).await
            };
            words_of(said)
        };
        for (how, way) in [
            ("memory", running.nearby.clone()),
            ("HTTP/1.1", to()),
            ("HTTP/2", to().over_http2().unwrap()),
            ("gRPC", to().over_grpc().unwrap()),
        ] {
            let client = way.client(BooksServiceClient::new);
            let hears = async {
                let mut heard = client.watch_returns(question()).await?;
                let first = heard.message::<WatchReturnsResponse>().await?;
                assert!(first.is_some(), "{how}, {person}");
                Ok(())
            };
            assert_eq!(by(hears.boxed()).await, expected, "{how}, {person}");
        }
        // The program itself subscribes with a token of its own.
        let subscribes = library.subscribe::<WatchReturns>(&running.nearby, question(), Hears);
        assert_eq!(by(subscribes.boxed()).await, expected, "{person}");
    }
}

fn words_of(heard: Result<(), ConnectError>) -> Said {
    let why = |error: ConnectError| {
        let words = error.message.unwrap_or_default();
        format!("{}: {words}", error.code.as_str())
    };
    heard.map_or_else(why, |()| "ok".to_owned())
}

type Change = Box<dyn FnOnce(&mut MethodOptions, &mut MethodOptions)>;

fn to_call(said: ToCall) -> Change {
    Box::new(|lend, _| lend.set_extension(&TO_CALL, said))
}

/// Why no program starts with this contract, and nothing when one does.
async fn why_not(contract: Contract) -> String {
    let extensions: Vec<Arc<dyn Extension>> = vec![
        Arc::new(Keeps(&[JOURNAL, "unisono.auth.v1.callers"])),
        Arc::new(InputCheck),
        Arc::new(asked().await.0),
    ];
    let program = Program::new("library", "0.0.0", &[contract], extensions);
    let why = program.err();
    why.map_or_else(String::new, |error| error.to_string())
}

#[tokio::test]
async fn what_a_contract_may_not_say() {
    const LEND: &str = "/library.loans.v1.LoansService/LendBook: ";
    const LIST: &str = "/library.loans.v1.LoansService/ListLoans: ";
    let changes: Vec<(&str, &str, Change)> = vec![
        (
            LIST,
            "it does not say what whoever calls needs, and /library.loans.v1.LoansService/LendBook \
             does: (unisono.authz.v1.to_call)",
            Box::new(|_, list| list.clear_extension(&TO_CALL)),
        ),
        (
            LIST,
            "it says what whoever calls needs, and /library.loans.v1.LoansService/LendBook does not: \
             (unisono.authz.v1.to_call)",
            Box::new(|lend, _| {
                lend.clear_extension(&TO_CALL);
                lend.clear_extension(&TO_SEE);
            }),
        ),
        (
            LEND,
            "it says who sees it, and not what whoever calls needs: (unisono.authz.v1.to_call)",
            Box::new(|lend, _| lend.clear_extension(&TO_CALL)),
        ),
        (
            LEND,
            "it names no permission: (unisono.authz.v1.to_call)",
            to_call(ToCall::default()),
        ),
        (
            LEND,
            "it names no permission: (unisono.authz.v1.to_see)",
            Box::new(|lend, _| lend.set_extension(&TO_SEE, ToSee::default())),
        ),
        (
            LEND,
            "it needs a permission and lets everybody in, also who has none",
            Box::new(|lend, _| lend.set_extension(&CALLERS, ANYONE)),
        ),
        (
            LEND,
            "it needs nothing, and says on what: (unisono.authz.v1.to_call)",
            to_call(ToCall {
                right: Some(ToCallRight::NeedsNothing(true)),
                ..on("book", "book_id")
            }),
        ),
        (
            LEND,
            "it needs a permission on \"book\", and its input has no such text or whole number that \
             always counts",
            to_call(on("book", "book")),
        ),
        (
            LEND,
            "it needs a permission on a thing and does not say of which kind it is",
            to_call(on("", "book_id")),
        ),
        (
            LEND,
            "it needs a permission on one thing, and does not say who sees it: \
             (unisono.authz.v1.to_see)",
            Box::new(|lend, _| lend.clear_extension(&TO_SEE)),
        ),
    ];
    for (path, expected, change) in changes {
        let said = why_not(contract(change)).await;
        assert!(said.contains(path.trim_end_matches(": ")), "{said}");
        assert!(said.ends_with(expected), "{said}");
    }
    // A contract that says nothing at all has methods that need nothing.
    let (authz, rights) = asked().await;
    let running = Running::start(authz, |lend, list| {
        for one in [lend, list] {
            one.clear_extension(&TO_CALL);
            one.clear_extension(&TO_SEE);
        }
    })
    .await;
    assert_eq!(running.lend("anna", "dracula").await, "ok");
    let anna = running.token("anna");
    assert_eq!(running.finds(&anna).await, "LendBook ListLoans +words");
    assert_eq!(rights.asked().len(), 0);
}

/// And what it may not leave open.
#[tokio::test]
async fn what_a_contract_has_to_say() {
    // Another field could take its place, and the extension would ask about one thing and the logic
    // work on another.
    let chosen = changed(loans_api::CONTRACT, |_, messages| {
        let mut messages = messages.into_iter();
        let input = messages.find(|one| one.name.as_deref() == Some("LendBookRequest"));
        let input = input.unwrap();
        input.oneof_decl.push(OneofDescriptorProto {
            name: Some("what".to_owned()),
            ..OneofDescriptorProto::default()
        });
        input.field[0].oneof_index = Some(0);
    });
    let said = why_not(chosen).await;
    let expected = "it needs a permission on \"book_id\", and its input has no such text or whole \
                    number that always counts";
    assert!(said.ends_with(expected), "{said}");
    let heard = changed(books(), |methods, _| {
        for method in methods {
            let is_event = method.name.as_deref() == Some("ListOrderDecisions");
            let options = method.options.get_or_insert_default();
            if is_event {
                options.set_extension(&TO_CALL, on("order", "order_id"));
            }
        }
    });
    let said = why_not(heard).await;
    let expected = "/library.books.v1.OrdersService/ListOrderDecisions: it needs a permission on one \
                    thing, and does not say who sees it: (unisono.authz.v1.to_see)";
    assert!(said.ends_with(expected), "{said}");
    // Somebody has begun to say it, so the others may have been forgotten.
    let begun = contract(|lend, list| {
        lend.clear_extension(&TO_CALL);
        lend.clear_extension(&TO_SEE);
        list.set_extension(&CALLERS, ANYONE);
        list.clear_extension(&TO_CALL);
        list.set_extension(&TO_SEE, all_see());
    });
    let said = why_not(begun).await;
    assert!(said.contains("whoever calls needs, and"), "{said}");
}

#[tokio::test]
async fn settings_that_cannot_be_used() {
    for address in [
        "",
        "rights.example",
        "ftp://rights.example",
        "https://",
        "https://rights.example?a=b",
        "https://rights.example#a",
        "https://a:secret@rights.example",
        "https://secret@rights.example",
    ] {
        let refused = Authz::new(&Settings::new(address, library())).unwrap_err();
        assert!(matches!(refused, SettingsError::Address), "{address}");
        assert!(!refused.to_string().contains("secret"), "{refused}");
    }
    for everything in [
        Thing::new("", ""),
        Thing::new("application", ""),
        Thing::new("", "library"),
    ] {
        let refused = Authz::new(&Settings::new("https://rights.example", everything));
        assert!(matches!(refused, Err(SettingsError::Everything)));
    }
    // Some have more behind one host.
    let rights = Rights::start().await;
    let address = format!("{}/realms/library/", rights.url);
    let authz = Authz::new(&Settings::new(address, library())).unwrap();
    let running = Running::start(authz, as_it_is).await;
    assert_eq!(running.lend("anna", "dracula").await, NOBODY_SAYS);
    for asked in rights.asked() {
        assert_eq!(asked.path, "/realms/library/access/v1/evaluation");
    }
}

/// Without the sign-in before it nobody would be known. Then nobody may do anything.
#[tokio::test]
async fn nobody_is_known_without_the_sign_in() {
    let (authz, rights) = asked().await;
    let (issuer, _) = signs_in().await;
    let extensions: Vec<Arc<dyn Extension>> = vec![
        Arc::new(Keeps(&[JOURNAL, "unisono.auth.v1.callers"])),
        Arc::new(InputCheck),
        Arc::new(authz),
    ];
    let running = Running::with(issuer, extensions, as_it_is).await;
    let said = running.lend("anna", "dracula").await;
    assert!(said.starts_with("internal: "), "{said}");
    assert_eq!((running.worked(), rights.asked().len()), (0, 0));
}

/// Whoever decides could take a question without a number for one about everything.
#[tokio::test]
async fn a_call_that_names_no_thing_is_refused() {
    let (authz, rights) = asked().await;
    rights.give("anna", "loans.lend", library());
    let (issuer, auth) = signs_in().await;
    // Nobody looks at what comes in before.
    let extensions: Vec<Arc<dyn Extension>> = vec![
        Arc::new(auth),
        Arc::new(Keeps(&[JOURNAL])),
        Arc::new(authz),
        Arc::new(InputCheck),
    ];
    let running = Running::with(issuer, extensions, as_it_is).await;
    for body in [b"".as_slice(), b"\x0a\0"] {
        let refused = running.sends("anna", "LendBook", body.to_vec(), "application/proto");
        assert_eq!(said(&refused.await), MAY_NOT);
    }
    assert_eq!(rights.asked().len(), 0);
}

/// Keeps the log of one test.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<u8>>>);

impl Kept {
    fn take(&self) -> String {
        String::from_utf8(std::mem::take(&mut self.0.lock().unwrap())).unwrap()
    }
}

impl io::Write for Kept {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(line);
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl MakeWriter<'_> for Kept {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

/// Why, and nothing of what was called with. The log is that of all tests, so this one has a permission
/// of its own.
#[tokio::test]
async fn the_log_says_why() {
    let kept = Kept::default();
    let log = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(kept.clone());
    tracing::subscriber::set_global_default(log.finish()).unwrap();
    let (authz, rights) = asked().await;
    let running = Running::start(authz, |lend, list| {
        let said = on("book", "book_id");
        let right = Some(ToCallRight::Needs("the.log".to_owned()));
        lend.set_extension(&TO_CALL, ToCall { right, ..said });
        lend.set_extension(&TO_SEE, sees("the.sight"));
        list.set_extension(&TO_SEE, sees("the.other.sight"));
    })
    .await;
    for (status, body, level, expected) in [
        (
            200,
            r#"{"decision":false,"context":{ "reason_admin": {"403":"no reader"} }}"#,
            "INFO",
            r#"refused permission="the.log" caller.id="anna" caller.client="an-agent" why="{\"reason_admin\":{\"403\":\"no reader\"}}""#
                .to_owned(),
        ),
        (
            200,
            r#"{"decision":false}"#,
            "INFO",
            r#"refused permission="the.log" caller.id="anna" caller.client="an-agent" why="""#.to_owned(),
        ),
        (
            500,
            "the rights are away\n",
            "WARN",
            format!(
                "nobody can say who may do this permission=\"the.log\" \
                 caller.id=\"anna\" caller.client=\"an-agent\" \
                 why=\"{}/access/v1/evaluation answered 500: the rights are away\"",
                rights.url
            ),
        ),
    ] {
        rights.answer_with(with(status, body));
        let _ = kept.take();
        assert_ne!(running.lend("anna", "a-book-of-hers").await, "ok");
        let said = kept.take();
        assert!(!said.contains("a-book-of-hers"), "{said}");
        let lines: Vec<_> = said
            .lines()
            .filter(|line| line.contains("the.log"))
            .collect();
        assert_eq!(lines.len(), 3, "{said}");
        for line in lines {
            assert!(line.ends_with(&expected), "{line}");
            assert!(
                line.contains(level) && line.contains("unisono_authz"),
                "{line}"
            );
            assert!(!line.contains('@'), "{line}");
        }
    }
    // Else nobody could find out why an agent lacks a tool. One without a reason has no line.
    let list = r#"{"evaluations":[{"decision":false,"context":{"error":{"message":"no such permission"}}},{"decision":false}]}"#;
    rights.answer_with(with(200, list));
    let _ = kept.take();
    assert_eq!(running.finds(&running.token("anna")).await, "");
    let said = kept.take();
    let lines = said.lines().filter(|line| line.contains("not shown"));
    let lines: Vec<_> = lines.collect();
    // One for the tools, and one for what the program is about.
    assert_eq!(lines.len(), 2, "{said}");
    for line in lines {
        let expected = r#" INFO call{method="/mcp"#;
        assert!(line.contains(expected), "{line}");
        let expected = r#"not shown permission="the.sight" caller.id="anna" caller.client="an-agent" why="{\"error\":{\"message\":\"no such permission\"}}""#;
        assert!(line.ends_with(expected), "{line}");
    }
    rights.answer_with(with(500, ""));
    let _ = kept.take();
    let anna = running.token("anna");
    let (status, _) = running.asks(&anna, "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let said = kept.take();
    let expected = r#"nobody can say who may do this permission="the.sight the.other.sight" caller.id="anna" caller.client="an-agent" why="#;
    assert!(said.contains(expected) && !said.contains('@'), "{said}");
}
