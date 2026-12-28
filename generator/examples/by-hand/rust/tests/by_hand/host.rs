//! What a host can do around a call: refuse it, look at its answer, make it anew.

use std::{
    future::ready,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use axum::{
    Json,
    http::{Extensions, StatusCode, header::WWW_AUTHENTICATE},
    response::{IntoResponse as _, Response},
};
use example_by_hand::api::{Host, Operation, Proceed, Refusal};
use reqwest::{Client, Method};
use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    join,
    net::TcpStream,
    sync::Notify,
    time::{sleep, timeout},
};

use super::{Checked, Failed, Room, call, call_with, http_with, mcp_with, text};

/// How long an answer is waited for.
const PATIENCE: Duration = Duration::from_secs(20);

/// Stands for a transaction of a database: what is written in it is kept or not.
#[derive(Clone)]
pub struct Work {
    number: usize,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Work {
    pub fn write(&self, line: &str) {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.push(format!("{} in {}", line, self.number));
    }

    fn lines(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.clone()
    }
}

/// A host with rights, a transaction for each call, and a journal.
#[derive(Clone, Default)]
struct Desk {
    /// Every call with its status, and what it has written.
    journal: Arc<Mutex<Vec<String>>>,
    /// Every call that got no answer from the logic.
    refused: Arc<Mutex<Vec<Refusal>>>,
}

impl Desk {
    fn journal(&self) -> Vec<String> {
        let journal = self.journal.lock().unwrap_or_else(PoisonError::into_inner);
        journal.clone()
    }
}

fn error(status: StatusCode, code: &str, fields: &[&str]) -> Response {
    let body = Json(json!({ "code": code, "fields": fields }));
    if status == StatusCode::UNAUTHORIZED {
        return (status, [(WWW_AUTHENTICATE, "Bearer")], body).into_response();
    }
    (status, body).into_response()
}

impl Host for Desk {
    fn shows(
        &self,
        operation: &'static Operation,
        _: &Extensions,
    ) -> impl Future<Output = bool> + Send {
        assert_ne!(operation.id, "putReader", "a host that panics");
        ready(operation.id != "changeNotes")
    }

    async fn call(
        &self,
        operation: &'static Operation,
        request: Extensions,
        proceed: Proceed<'_>,
    ) -> Response {
        assert_ne!(operation.id, "getNote", "a host that panics");
        let mut number = 1;
        let (answer, kept) = loop {
            if operation.id == "changeNotes" {
                let answer = error(StatusCode::UNAUTHORIZED, "NOT_KNOWN", &[]);
                break (answer, Vec::new());
            }
            let work = Work {
                number,
                lines: Arc::default(),
            };
            let mut request = request.clone();
            request.insert(work.clone());
            let answer = proceed.run(request).await;
            let lines = work.lines();
            // As a database that wants the first two transactions made anew.
            if number < 3 && lines.iter().any(|line| line.contains("busy")) {
                number += 1;
                continue;
            }
            let is_good = answer.status().is_success();
            break (answer, if is_good { lines } else { Vec::new() });
        };
        let mut journal = self.journal.lock().unwrap_or_else(PoisonError::into_inner);
        journal.push(format!("{} {} {kept:?}", operation.id, answer.status()));
        drop(journal);
        answer
    }

    fn refuse(&self, _: &'static Operation, refusal: Refusal) -> Response {
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        refused.push(refusal.clone());
        drop(refused);
        let status = match refusal.status {
            StatusCode::UNPROCESSABLE_ENTITY => StatusCode::BAD_REQUEST,
            status => status,
        };
        let fields: Vec<_> = refusal
            .errors
            .iter()
            .map(|error| &*error.location)
            .collect();
        let mut errors = refusal.errors.iter();
        let is_word = errors.any(|error| ["malformed", "type"].contains(&&*error.code));
        assert!(!is_word, "a host that panics");
        error(status, &refusal.code, &fields)
    }
}

/// A request without its answer yet.
struct Asked {
    method: Method,
    path: &'static str,
    body: Vec<u8>,
    kind: &'static str,
}

fn asked(method: Method, path: &'static str, body: impl Into<Vec<u8>>) -> Asked {
    Asked {
        method,
        path,
        body: body.into(),
        kind: "application/json",
    }
}

/// The answer over HTTP as a tool would tell it.
async fn over_http(host: &Desk, asked: Asked) -> Result<String, Failed> {
    let address = http_with(&Room::default(), host.clone()).await?;
    let request = Client::new().request(asked.method, format!("{address}{}", asked.path));
    let request = request.header("Content-Type", asked.kind).body(asked.body);
    let answer = timeout(PATIENCE, request.send()).await??;
    let status = answer.status();
    let shown = answer.headers().get(WWW_AUTHENTICATE);
    let shown = shown.map(|shown| format!("\nwww-authenticate: {}", shown.to_str().unwrap_or("")));
    let (shown, body) = (shown.unwrap_or_default(), answer.text().await?);
    let line = if body.is_empty() { "" } else { "\n" };
    Ok(format!("{status}{shown}{line}{body}"))
}

async fn over_mcp(host: &Desk, tool: &'static str, arguments: &Value) -> Result<String, Failed> {
    let client = mcp_with(&Room::default(), host.clone()).await?;
    let arguments = arguments.as_object().cloned().unwrap_or_default();
    let call = CallToolRequestParams::new(tool).with_arguments(arguments);
    let result = timeout(PATIENCE, client.call_tool(call)).await??;
    Ok(text(&result).to_owned())
}

#[tokio::test]
async fn a_refusal_has_the_form_that_the_host_gives_it() -> Checked {
    let host = Desk::default();
    let status = "400 Bad Request";
    let wrong = |field: &str| {
        let body = json!({ "code": "request_validation_failed", "fields": [field] });
        format!("{status}\n{body}")
    };
    let answer = over_http(&host, asked(Method::GET, "/readers?limit=51", "")).await?;
    assert_eq!(answer, wrong("/query/limit"));
    let answer = over_mcp(&host, "list_readers", &json!({ "limit": 51 })).await?;
    assert_eq!(answer, wrong("/limit"));

    // What openapi-to-rust refuses before it looks at a limit, each in a way of its own.
    // One byte more than is taken: so the service has read all of it when it answers. Of a longer
    // one a part would be left, and Windows then breaks the connection before the answer is read.
    let long = format!("[{}]", " ".repeat(2 * 1024 * 1024 - 1));
    let text = Asked {
        kind: "text/plain",
        ..asked(Method::POST, "/notes", "[]")
    };
    for (asked, status, code) in [
        (
            asked(Method::POST, "/notes", "["),
            status,
            "malformed_request",
        ),
        (
            asked(Method::DELETE, "/readers/%FF", ""),
            status,
            "malformed_request",
        ),
        (text, "415 Unsupported Media Type", "unsupported_media_type"),
        (
            asked(Method::POST, "/notes", long),
            "413 Payload Too Large",
            "request_body_too_large",
        ),
    ] {
        let body = json!({ "code": code, "fields": [] });
        assert_eq!(over_http(&host, asked).await?, format!("{status}\n{body}"));
    }

    // The host's own, with a header.
    let body = json!({ "code": "NOT_KNOWN", "fields": [] });
    let expected = format!("401 Unauthorized\nwww-authenticate: Bearer\n{body}");
    let answer = over_http(&host, asked(Method::PATCH, "/notes", "[")).await?;
    assert_eq!(answer, expected);
    let answer = over_mcp(&host, "change_notes", &json!({ "days": "many" })).await?;
    assert_eq!(answer, expected);
    Ok(())
}

#[tokio::test]
async fn the_host_sees_every_call_and_its_answer() -> Checked {
    let host = Desk::default();
    for _ in 0..2 {
        over_http(&host, asked(Method::DELETE, "/readers/1", "")).await?;
        over_http(&host, asked(Method::DELETE, "/readers/2", "")).await?;
        over_http(&host, asked(Method::GET, "/readers?limit=51", "")).await?;
        over_http(&host, asked(Method::PATCH, "/notes", "{}")).await?;
        let over_http = host.journal();
        host.journal.lock().map_err(|_| "poisoned")?.clear();

        over_mcp(&host, "delete_reader", &json!({ "id": "1" })).await?;
        over_mcp(&host, "delete_reader", &json!({ "id": "2" })).await?;
        over_mcp(&host, "list_readers", &json!({ "limit": 51 })).await?;
        over_mcp(&host, "change_notes", &json!({})).await?;
        let over_mcp = host.journal();
        host.journal.lock().map_err(|_| "poisoned")?.clear();

        let expected = [
            "delete-reader 204 No Content [\"1 is out in 1\"]",
            "delete-reader 404 Not Found []",
            "listReaders 400 Bad Request []",
            "changeNotes 401 Unauthorized []",
        ];
        assert_eq!(over_http, expected);
        assert_eq!(over_mcp, expected);
    }

    // The list of the tools is no call.
    let client = mcp_with(&Room::default(), host.clone()).await?;
    let tools = timeout(PATIENCE, client.list_all_tools()).await??;
    let names: Vec<_> = tools.iter().map(|tool| &*tool.name).collect();
    assert!(names.contains(&"delete_reader"), "{names:?}");
    for hidden in ["change_notes", "put_reader"] {
        assert!(!names.contains(&hidden), "{names:?}");
    }
    assert_eq!(host.journal(), Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn a_call_can_be_made_anew_with_the_same_arguments() -> Checked {
    let host = Desk::default();
    let body = json!([{ "text": "busy" }]);
    let answer = over_http(&host, asked(Method::POST, "/notes", body.to_string())).await?;
    assert_eq!(answer, "204 No Content");
    let answer = over_mcp(&host, "add_notes", &json!({ "body": body })).await?;
    assert_eq!(answer, "204 No Content");
    let journal = host.journal();
    let [one, other] = journal.as_slice() else {
        return Err(format!("{journal:?}").into());
    };
    assert_eq!(one, other);
    // The third try, and nothing of the first two.
    assert_eq!(one.matches("busy").count(), 1, "{one}");
    assert!(one.ends_with(" in 3\"]"), "{one}");
    Ok(())
}

#[tokio::test]
async fn a_panic_is_an_answer() -> Checked {
    let host = Desk::default();
    let expected = format!(
        "500 Internal Server Error\n{}",
        json!({ "code": "internal_error", "fields": [] })
    );
    // In the logic.
    let answer = over_http(&host, asked(Method::DELETE, "/readers/panic", "")).await?;
    assert_eq!(answer, expected);
    let answer = over_mcp(&host, "delete_reader", &json!({ "id": "panic" })).await?;
    assert_eq!(answer, expected);
    let seen = "delete-reader 500 Internal Server Error []";
    assert_eq!(host.journal(), [seen, seen]);
    // In the host around a call.
    let answer = over_http(&host, asked(Method::GET, "/notes/1.json", "")).await?;
    assert_eq!(answer, expected);
    let answer = over_mcp(&host, "get_note", &json!({ "id": 1 })).await?;
    assert_eq!(answer, expected);
    // And where it makes an answer.
    let expected = "500 Internal Server Error";
    let word = asked(Method::GET, "/readers?limit=many", "");
    assert_eq!(over_http(&host, word).await?, expected);
    let answer = over_mcp(&host, "list_readers", &json!({ "limit": "many" })).await?;
    assert_eq!(answer, expected);
    Ok(())
}

/// What comes to the address when only these bytes are sent and no end of the body.
async fn begin_of_answer(address: &str, sent: &[u8]) -> Result<String, Failed> {
    let mut stream = TcpStream::connect(address.trim_start_matches("http://")).await?;
    stream.write_all(sent).await?;
    let mut begin = [0; 12];
    timeout(PATIENCE, stream.read_exact(&mut begin)).await??;
    Ok(String::from_utf8_lossy(&begin).into_owned())
}

/// Somebody whom the host sends away could else make the program read, and keep, whatever
/// they send.
#[tokio::test]
async fn a_body_is_read_only_as_far_as_it_is_needed() -> Checked {
    let address = http_with(&Room::default(), Desk::default()).await?;
    let head = |method: &str| {
        format!("{method} /notes HTTP/1.1\r\nHost: a\r\nContent-Type: application/json\r\n")
    };
    let sent = format!("{}Content-Length: 100\r\n\r\n{{", head("PATCH"));
    let answer = begin_of_answer(&address, sent.as_bytes()).await?;
    assert_eq!(answer, "HTTP/1.1 401");

    // Nor is one read to its end that is too long.
    let long = " ".repeat(2_097_153);
    let sent = format!("{}Content-Length: 9000000\r\n\r\n{long}", head("POST"));
    let answer = begin_of_answer(&address, sent.as_bytes()).await?;
    assert_eq!(answer, "HTTP/1.1 413");
    Ok(())
}

/// What stands in the way of a body is told without it, and what has no body needs none.
#[tokio::test]
async fn nobody_waits_for_a_body_that_is_not_needed() -> Checked {
    let address = http_with(&Room::default(), Desk::default()).await?;
    let head = "Host: a\r\nContent-Length: 10\r\n";
    let sent = format!("GET /readers HTTP/1.1\r\n{head}\r\n");
    let answer = begin_of_answer(&address, sent.as_bytes()).await?;
    assert_eq!(answer, "HTTP/1.1 200");
    let sent = format!("POST /notes HTTP/1.1\r\n{head}Content-Type: text/plain\r\n\r\n");
    let answer = begin_of_answer(&address, sent.as_bytes()).await?;
    assert_eq!(answer, "HTTP/1.1 415");
    Ok(())
}

/// The address is there and the method is not: that is a call of no operation.
#[tokio::test]
async fn the_host_is_not_asked_for_a_method_without_an_operation() -> Checked {
    let host = Desk::default();
    for (method, path) in [
        (Method::POST, "/readers/1"),
        (Method::OPTIONS, "/readers"),
        (Method::PUT, "/notes"),
    ] {
        let answer = over_http(&host, asked(method, path, "")).await?;
        assert_eq!(answer, "405 Method Not Allowed");
    }
    assert_eq!(host.journal(), Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn a_request_for_the_head_alone_is_refused_for_the_same_reason() -> Checked {
    let host = Desk::default();
    for method in [Method::GET, Method::HEAD] {
        over_http(&host, asked(method, "/readers?limit=51", "")).await?;
    }
    let refused = host.refused.lock().map_err(|_| "poisoned")?.clone();
    let [get, head] = refused.as_slice() else {
        return Err(format!("{refused:?}").into());
    };
    assert_eq!(get.code, "request_validation_failed");
    assert_eq!(get, head);
    Ok(())
}

/// A host whose work goes on after the logic, as the end of a transaction does.
#[derive(Clone, Default)]
struct Slow {
    logic_is_done: Arc<Notify>,
    all_is_done: Arc<Notify>,
}

impl Host for Slow {
    fn shows(&self, _: &'static Operation, _: &Extensions) -> impl Future<Output = bool> + Send {
        ready(true)
    }

    async fn call(
        &self,
        _: &'static Operation,
        request: Extensions,
        proceed: Proceed<'_>,
    ) -> Response {
        let answer = proceed.run(request).await;
        self.logic_is_done.notify_one();
        sleep(Duration::from_millis(200)).await;
        self.all_is_done.notify_one();
        answer
    }

    fn refuse(&self, _: &'static Operation, refusal: Refusal) -> Response {
        refusal.into_response()
    }
}

#[tokio::test]
async fn a_call_comes_to_its_end_when_the_caller_is_gone() -> Checked {
    let host = Slow::default();
    let address = http_with(&Room::default(), host.clone()).await?;
    let mut stream = TcpStream::connect(address.trim_start_matches("http://")).await?;
    let sent = b"DELETE /readers/1 HTTP/1.1\r\nHost: a\r\n\r\n";
    stream.write_all(sent).await?;
    timeout(PATIENCE, host.logic_is_done.notified()).await?;
    drop(stream);
    timeout(Duration::from_secs(5), host.all_is_done.notified()).await?;
    Ok(())
}

/// A host that keeps some calls until somebody has agreed to them.
#[derive(Clone)]
struct Careful;

impl Host for Careful {
    fn shows(&self, _: &'static Operation, _: &Extensions) -> impl Future<Output = bool> + Send {
        ready(true)
    }

    async fn call(
        &self,
        operation: &'static Operation,
        request: Extensions,
        proceed: Proceed<'_>,
    ) -> Response {
        if operation.marks.needs_approval == Some(true) {
            let body = json!({ "requestId": "r-1", "approvalUrl": "https://example.com/r-1" });
            return (StatusCode::ACCEPTED, Json(body)).into_response();
        }
        proceed.run(request).await
    }

    fn refuse(&self, _: &'static Operation, refusal: Refusal) -> Response {
        refusal.into_response()
    }
}

/// A client holds a result against the schema of the tool, so there must be none that the
/// answer of the host does not fit.
#[tokio::test]
async fn the_host_can_answer_with_something_of_its_own() -> Checked {
    let room = Room::default();
    let result = call_with(&room, Careful, "renew_card", json!({ "id": "1" })).await?;
    let expected = json!({ "requestId": "r-1", "approvalUrl": "https://example.com/r-1" });
    assert_eq!(result.is_error, Some(false));
    assert_eq!(result.structured_content.as_ref(), Some(&expected));
    // The logic was not asked, and for others it answers as before.
    assert_eq!(room.last(), "");
    let result = call(&room, "renew_card", json!({ "id": "1" })).await?;
    let expected = json!({ "months": 12, "number": "7", "pin": "Zed-0" });
    assert_eq!(result.structured_content.as_ref(), Some(&expected));

    let client = mcp_with(&room, Careful).await?;
    let tools = client.list_all_tools().await?;
    let has_schema = |name: &str| {
        let tool = tools.iter().find(|tool| tool.name == name);
        tool.map(|tool| tool.output_schema.is_some())
    };
    assert_eq!(has_schema("renew_card"), Some(false));
    // One that says no, and one without the mark.
    assert_eq!(has_schema("get_card"), Some(true));
    assert_eq!(has_schema("replace_card"), Some(true));
    Ok(())
}

/// A host that does each call twice at the same time.
#[derive(Clone)]
struct Twice;

impl Host for Twice {
    fn shows(&self, _: &'static Operation, _: &Extensions) -> impl Future<Output = bool> + Send {
        ready(true)
    }

    async fn call(
        &self,
        _: &'static Operation,
        request: Extensions,
        proceed: Proceed<'_>,
    ) -> Response {
        let (one, other) = join!(proceed.run(request.clone()), proceed.run(request));
        assert_eq!(one.status(), other.status());
        one
    }

    fn refuse(&self, _: &'static Operation, refusal: Refusal) -> Response {
        refusal.into_response()
    }
}

#[tokio::test]
async fn both_of_two_runs_at_once_get_the_whole_body() -> Checked {
    let room = Room::default();
    let address = http_with(&room, Twice).await?;
    let mut stream = TcpStream::connect(address.trim_start_matches("http://")).await?;
    let head = "POST /notes HTTP/1.1\r\nHost: a\r\nContent-Type: application/json\r\n";
    let sent = format!("{head}Content-Length: 15\r\n\r\n[{{\"text\"");
    stream.write_all(sent.as_bytes()).await?;
    sleep(Duration::from_millis(100)).await;
    stream.write_all(b":\"Hi\"}]").await?;
    let mut begin = [0; 12];
    timeout(PATIENCE, stream.read_exact(&mut begin)).await??;
    assert_eq!(&begin, b"HTTP/1.1 204");
    assert_eq!(room.count("Hi"), 2);

    // A body that breaks off does so for both, though all that is needed has come.
    let mut stream = TcpStream::connect(address.trim_start_matches("http://")).await?;
    let sent = format!("{head}Transfer-Encoding: chunked\r\n\r\nf\r\n[{{\"text\":\"Ho\"}}]\r\nno");
    stream.write_all(sent.as_bytes()).await?;
    timeout(PATIENCE, stream.read_exact(&mut begin)).await??;
    assert_eq!(&begin, b"HTTP/1.1 400");
    Ok(())
}
