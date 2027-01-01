//! The side that calls.

use std::pin::pin;

use axum::body::Bytes;
use connectrpc::{
    CodecFormat, ConnectError,
    client::{BoxFuture, ClientBody, ClientConfig, ClientTransport, full_body},
};
use futures_util::StreamExt as _;
use http::{
    HeaderName, HeaderValue, Request, Response, StatusCode, Uri,
    header::{ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE},
};
use http_body_util::{BodyExt as _, Full, LengthLimitError, Limited};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, json, value::RawValue};
use sse_stream::{Error as EventError, SseStream};

use crate::{ERROR, METHOD, TRACE};

/// The version of MCP that the calls speak. It needs no greeting before the first call.
const VERSION: &str = "2026-07-28";

/// The most bytes that an answer may bring, when the client does not say it.
const LARGEST_ANSWER: usize = 16 * 1024 * 1024;

/// Carries the calls of a client of Connect over MCP, on another transport that brings them to the
/// address of a server of MCP.
#[derive(Clone, Debug)]
pub struct McpTransport<Below> {
    below: Below,
    address: Uri,
    largest_answer: usize,
}

impl<Below> McpTransport<Below> {
    /// The address is that of the server itself, such as `http://books.test/mcp`. A tool has the
    /// name of its method, and a server of this crate calls also those methods that are no tools.
    pub const fn new(below: Below, address: Uri) -> Self {
        Self {
            below,
            address,
            largest_answer: LARGEST_ANSWER,
        }
    }

    /// Takes answers of up to so many bytes instead of 16 MiB. A larger one is `resource_exhausted`.
    /// An answer of MCP holds the message twice, as JSON and once more as a text of it, so it has three
    /// times the bytes of the message, or a little more.
    #[must_use]
    pub const fn with_largest_answer(mut self, bytes: usize) -> Self {
        self.largest_answer = bytes;
        self
    }

    /// What the client of Connect has to be made with: MCP carries JSON only.
    #[must_use]
    pub fn config(&self) -> ClientConfig {
        ClientConfig::new(self.address.clone()).with_codec_format(CodecFormat::Json)
    }
}

/// An answer of JSON-RPC.
#[derive(Deserialize)]
struct Answer<'a> {
    #[serde(borrow)]
    result: Option<ToolResult<'a>>,
    error: Option<Refusal>,
}

#[derive(Deserialize)]
struct Refusal {
    code: i32,
    message: String,
}

impl From<Refusal> for ConnectError {
    fn from(refusal: Refusal) -> Self {
        // What JSON-RPC has for a server that broke. All else says that it does not do such a call.
        if refusal.code == -32603 {
            Self::internal(refusal.message)
        } else {
            Self::unimplemented(refusal.message)
        }
    }
}

/// The error of JSON-RPC, when the message is one.
fn refusal(message: &[u8]) -> Option<ConnectError> {
    let answer: Answer<'_> = serde_json::from_slice(message).ok()?;
    answer.error.map(Into::into)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolResult<'a> {
    #[serde(borrow)]
    structured_content: Option<&'a RawValue>,
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    content: Vec<Value>,
    #[serde(default, rename = "_meta")]
    meta: Value,
}

impl<Below> ClientTransport for McpTransport<Below>
where
    Below: ClientTransport<Error = ConnectError>,
    <Below::ResponseBody as http_body::Body>::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    type ResponseBody = Full<Bytes>;
    type Error = ConnectError;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, ConnectError>> {
        let Self {
            below,
            address,
            largest_answer,
        } = self.clone();
        Box::pin(async move {
            let request = call(request, address).await?;
            let (mut parts, body) = below.send(request).await?.into_parts();
            let body = Limited::new(body, largest_answer).map_err(stopped);
            let form = parts.headers.get(CONTENT_TYPE).map(HeaderValue::as_bytes);
            let message = if form.is_some_and(|form| form.starts_with(b"text/event-stream")) {
                from_events(body).await?
            } else {
                body.collect().await?.to_bytes()
            };
            let output = if parts.status == StatusCode::OK {
                read(&message)?
            } else if let Some(refusal) = refusal(&message) {
                return Err(refusal);
            } else {
                // It is an error of Connect, and the client reads it itself.
                message
            };
            parts.headers.remove(CONTENT_LENGTH);
            Ok(Response::from_parts(parts, Full::new(output)))
        })
    }
}

fn broken_off(error: impl std::fmt::Display) -> ConnectError {
    ConnectError::unavailable(format!("The answer of MCP broke off: {error}"))
}

/// Why no more of the answer comes. One that is too large is the same error as over Connect: it would
/// not help to come again.
fn stopped(error: Box<dyn std::error::Error + Send + Sync>) -> ConnectError {
    if error.is::<LengthLimitError>() {
        ConnectError::resource_exhausted("The answer of MCP is larger than the client takes.")
    } else {
        broken_off(error)
    }
}

/// The answer among the events of a stream. Others may come before it, such as one that tells of
/// progress, and the server may leave the stream open after it.
async fn from_events<Body>(body: Body) -> Result<Bytes, ConnectError>
where
    Body: http_body::Body<Data: Send, Error = ConnectError>,
{
    #[derive(Deserialize)]
    struct Message {
        method: Option<IgnoredAny>,
    }
    let mut events = pin!(SseStream::new(body));
    while let Some(event) = events.next().await {
        let event = event.map_err(|error| match error {
            EventError::Body(error) => match error.downcast() {
                Ok(error) => *error,
                Err(error) => broken_off(error),
            },
            error => broken_off(error),
        });
        let data = event?.data.unwrap_or_default();
        let message = serde_json::from_str(&data);
        if matches!(message, Ok(Message { method: None })) {
            return Ok(data.into());
        }
    }
    Err(broken_off("it has no answer"))
}

/// The call of the method as a call of a tool.
async fn call(
    request: Request<ClientBody>,
    address: Uri,
) -> Result<Request<ClientBody>, ConnectError> {
    let (mut parts, body) = request.into_parts();
    let input = body.collect().await?.to_bytes();
    let input: Value = serde_json::from_slice(&input).map_err(|error| {
        ConnectError::internal("Over MCP a client has to write JSON.").with_source(error)
    })?;
    // The client of Connect puts the method behind the address.
    let path = parts.uri.path();
    let path = path
        .strip_prefix(address.path().trim_end_matches('/'))
        .unwrap_or(path);
    let tool = path.rsplit_once('/').map_or(path, |(_, name)| name);
    let mut message = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": input,
            "_meta": {
                METHOD: path,
                "io.modelcontextprotocol/protocolVersion": VERSION,
                "io.modelcontextprotocol/clientInfo": {
                    "name": env!("CARGO_PKG_NAME"),
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "io.modelcontextprotocol/clientCapabilities": {},
            },
        },
    });
    let [parent, state] = TRACE;
    let meta = &mut message["params"]["_meta"];
    if let Some(Ok(value)) = parts.headers.get(parent).map(HeaderValue::to_str) {
        meta[parent] = value.into();
    }
    // Several headers of this name are one, and the server takes what the message says for all of them.
    let states = parts.headers.get_all(state).iter();
    let states = states.filter_map(|one| one.to_str().ok().filter(|one| !one.is_empty()));
    let states: Vec<_> = states.collect();
    if !states.is_empty() {
        meta[state] = states.join(",").into();
    }
    for of_the_message in [ACCEPT_ENCODING, CONTENT_LENGTH] {
        parts.headers.remove(of_the_message);
    }
    let name = HeaderValue::from_str(tool).map_err(|error| {
        ConnectError::internal("A tool of this name cannot be.").with_source(error)
    })?;
    let said = HeaderValue::from_static;
    let own = [
        (ACCEPT, said("application/json, text/event-stream")),
        (CONTENT_TYPE, said("application/json")),
        (
            HeaderName::from_static("mcp-protocol-version"),
            said(VERSION),
        ),
        (HeaderName::from_static("mcp-method"), said("tools/call")),
        (HeaderName::from_static("mcp-name"), name),
    ];
    for (header, value) in own {
        // The client of Connect has said the form of its message already, and `extend` would say it twice.
        parts.headers.insert(header, value);
    }
    parts.uri = address;
    Ok(Request::from_parts(
        parts,
        full_body(message.to_string().into()),
    ))
}

/// The output of the tool, or the error that the method has made.
fn read(answer: &[u8]) -> Result<Bytes, ConnectError> {
    let answer: Answer<'_> = serde_json::from_slice(answer).map_err(|error| {
        ConnectError::internal("The answer of MCP cannot be read.").with_source(error)
    })?;
    if let Some(refusal) = answer.error {
        return Err(refusal.into());
    }
    let result = answer
        .result
        .ok_or_else(|| ConnectError::internal("The answer of MCP is empty."))?;
    if result.is_error {
        let whole = result.meta.get(ERROR).cloned();
        let error = whole.and_then(|whole| serde_json::from_value(whole).ok());
        return Err(error.unwrap_or_else(|| {
            let texts = result.content.iter().filter_map(|one| one["text"].as_str());
            ConnectError::unknown(texts.collect::<Vec<_>>().join("\n"))
        }));
    }
    let output = result
        .structured_content
        .ok_or_else(|| ConnectError::internal("The tool gave no JSON."))?;
    Ok(Bytes::copy_from_slice(output.get().as_bytes()))
}

#[cfg(test)]
mod tests {
    use std::{convert::Infallible, future::ready};

    use axum::body::{Body, Bytes};
    use connectrpc::{
        ConnectError, ErrorCode,
        client::{BoxFuture, ClientBody, ClientTransport, full_body},
    };
    use futures_util::{FutureExt as _, StreamExt as _, stream};
    use http::{Request, Response, StatusCode, Uri, header::CONTENT_TYPE};
    use http_body::Frame;
    use http_body_util::{BodyExt as _, StreamBody, combinators::UnsyncBoxBody};
    use serde_json::{Value, json};
    use tower::ServiceExt as _;

    use super::{McpTransport, call, read};
    use crate::{ERROR, agent};

    fn refused(answer: &Value) -> (ErrorCode, String) {
        let error = read(answer.to_string().as_bytes()).unwrap_err();
        (error.code, error.message.unwrap_or_default())
    }

    /// Whoever carries MCP over something else than HTTP has no headers.
    #[test]
    fn the_place_in_a_chain_of_calls_stands_in_the_message_too() {
        let parent = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        for (headers, expected) in [
            (vec![], json!([null, null])),
            (vec![("traceparent", parent)], json!([parent, null])),
            (
                vec![("traceparent", parent), ("tracestate", "a=1,b=2")],
                json!([parent, "a=1,b=2"]),
            ),
            // W3C lets it stand in several headers, which mean the same as one.
            (
                vec![
                    ("traceparent", parent),
                    ("tracestate", "a=1,b=2"),
                    ("tracestate", "c=3"),
                ],
                json!([parent, "a=1,b=2,c=3"]),
            ),
            // An empty one says nothing.
            (
                vec![
                    ("traceparent", parent),
                    ("tracestate", ""),
                    ("tracestate", "c=3"),
                ],
                json!([parent, "c=3"]),
            ),
        ] {
            let mut request = Request::post("http://books.test/mcp/library.books.v1.A/B");
            for (name, value) in &headers {
                request = request.header(*name, *value);
            }
            let request = request.body(full_body("{}".into())).unwrap();
            let sent = call(request, Uri::from_static("http://books.test/mcp"));
            let (parts, body) = sent.now_or_never().unwrap().unwrap().into_parts();
            for (name, value) in headers {
                let mut sent = parts.headers.get_all(name).iter();
                assert!(sent.any(|sent| sent == value), "{name}: {value}");
            }
            let body = body.collect().now_or_never().unwrap().unwrap().to_bytes();
            let message: Value = serde_json::from_slice(&body).unwrap();
            let meta = &message["params"]["_meta"];
            assert_eq!(json!([meta["traceparent"], meta["tracestate"]]), expected);
        }
    }

    #[tokio::test]
    async fn all_of_the_place_comes_to_the_method() {
        let tool = json!({ "tools": [{
            "name": "B",
            "inputSchema": { "type": "object" },
            "_meta": { "io.github.amsokol.unisono/method": "/library.books.v1.A/B" },
        }] });
        let methods = &["/library.books.v1.A/B"];
        let (routes, calls) = agent::server(&tool, methods, |_, _| (200, json!({}))).unwrap();
        let request = Request::post("http://books.test/library.books.v1.A/B");
        let request = request.header("host", "books.test");
        let request = request.header("traceparent", agent::TRACEPARENT);
        let request = request.header("tracestate", "a=1,b=2");
        let request = request.header("tracestate", "c=3");
        let request = request.body(full_body("{}".into())).unwrap();
        let sent = call(request, Uri::from_static("http://books.test/")).await;
        let answer = routes.oneshot(sent.unwrap().map(Body::new)).await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
        let calls = calls.lock().unwrap();
        let states = calls[0].2.get_all("tracestate").iter();
        assert_eq!(states.collect::<Vec<_>>(), ["a=1,b=2,c=3"]);
    }

    #[test]
    fn an_answer_is_the_json_of_the_tool() {
        let answer = json!({ "result": {
            "content": [{ "type": "text", "text": "ignored" }],
            "structuredContent": { "copies": 0 },
        } });
        let output = read(answer.to_string().as_bytes()).unwrap();
        assert_eq!(output, br#"{"copies":0}"#.as_slice());
    }

    /// A server that others have made says an error with a text and nothing else.
    #[test]
    fn an_error_arrives_whole_or_as_its_text() {
        let content = json!([{ "type": "text", "text": "no such book" }]);
        let whole = json!({ "code": "not_found", "message": "No book." });
        let ours = json!({ "result": {
            "isError": true, "content": content, "_meta": { ERROR: whole },
        } });
        assert_eq!(refused(&ours), (ErrorCode::NotFound, "No book.".to_owned()));
        let theirs = json!({ "result": { "isError": true, "content": content } });
        let expected = (ErrorCode::Unknown, "no such book".to_owned());
        assert_eq!(refused(&theirs), expected);
    }

    #[test]
    fn what_is_no_answer_of_a_tool_is_an_error() {
        let refusal = |code: i32| json!({ "error": { "code": code, "message": "Why." } });
        for (code, expected) in [
            (-32602, ErrorCode::Unimplemented),
            (-32603, ErrorCode::Internal),
        ] {
            let said = refused(&refusal(code));
            assert_eq!(said, (expected, "Why.".to_owned()), "{code}");
        }
        let only_text = json!({ "result": { "content": [{ "type": "text", "text": "{}" }] } });
        assert_eq!(refused(&only_text).0, ErrorCode::Internal);
        assert_eq!(refused(&json!({})).0, ErrorCode::Internal);
        assert_eq!(refused(&json!("nothing")).0, ErrorCode::Internal);
    }

    /// A server that gives every call this answer, and then keeps the connection open.
    #[derive(Clone)]
    struct Gives(u16, &'static str, String);

    impl ClientTransport for Gives {
        type ResponseBody = UnsyncBoxBody<Bytes, Infallible>;
        type Error = ConnectError;

        fn send(
            &self,
            _: Request<ClientBody>,
        ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, ConnectError>> {
            let Self(status, form, text) = self.clone();
            // In pieces, as a network brings it.
            let pieces = text.into_bytes();
            let pieces: Vec<_> = pieces.chunks(7).map(Bytes::copy_from_slice).collect();
            let pieces = stream::iter(pieces).map(|piece| Ok(Frame::data(piece)));
            let body = if form == "text/event-stream" {
                StreamBody::new(pieces.chain(stream::pending())).boxed_unsync()
            } else {
                StreamBody::new(pieces).boxed_unsync()
            };
            let answer = Response::builder()
                .status(status)
                .header(CONTENT_TYPE, form);
            Box::pin(ready(Ok(answer.body(body).unwrap())))
        }
    }

    fn answer(server: Gives) -> Result<(StatusCode, Value), ConnectError> {
        answer_up_to(None, server)
    }

    fn answer_up_to(
        most: Option<usize>,
        server: Gives,
    ) -> Result<(StatusCode, Value), ConnectError> {
        let address = Uri::from_static("http://books.test/mcp");
        let request = Request::post("http://books.test/mcp/library.books.v1.BooksService/GetBook");
        let request = request.body(full_body("{}".into())).unwrap();
        let answer = async {
            let mut client = McpTransport::new(server, address);
            if let Some(most) = most {
                client = client.with_largest_answer(most);
            }
            let answer = client.send(request).await?;
            let status = answer.status();
            let body = answer.into_body().collect().await.unwrap().to_bytes();
            Ok((status, serde_json::from_slice(&body).unwrap()))
        };
        let answer = answer.now_or_never();
        answer.expect("all of it is there, and nothing more has to be waited for")
    }

    /// The server chooses the form, and a client has to read both.
    #[test]
    fn an_answer_may_come_as_a_stream_of_events() {
        let events = [
            ": this is a comment",
            "",
            "id: 0",
            "data:",
            "",
            "event: message",
            r#"data: {"jsonrpc":"2.0","method":"notifications/progress","params":{}}"#,
            "",
            "event: message",
            r#"data: {"jsonrpc":"2.0","id":1,"#,
            r#"data: "result":{"content":[],"structuredContent":{"copies":0}}}"#,
            "",
            "",
        ];
        for end in ["\n", "\r\n"] {
            let server = Gives(200, "text/event-stream", events.join(end));
            let expected = (StatusCode::OK, json!({ "copies": 0 }));
            assert_eq!(answer(server).unwrap(), expected);
        }
    }

    /// Whoever calls must not take it for a neighbour that is away for a moment, and come again.
    #[test]
    fn an_answer_that_is_too_large_is_told_as_such() {
        let told = json!({ "result": { "structuredContent": { "copies": 0 } } }).to_string();
        for (form, text) in [
            ("application/json", told.clone()),
            ("text/event-stream", format!("data: {told}\n\n")),
        ] {
            let length = text.len();
            let server = Gives(200, form, text);
            answer_up_to(Some(length), server.clone()).expect("the control: it is no larger");
            let refused = answer_up_to(Some(length - 1), server).unwrap_err();
            assert_eq!(refused.code, ErrorCode::ResourceExhausted, "{form}");
        }
        let huge = Gives(200, "application/json", " ".repeat(16 << 20) + &told);
        assert_eq!(
            answer(huge.clone()).unwrap_err().code,
            ErrorCode::ResourceExhausted
        );
        assert!(answer_up_to(Some(usize::MAX), huge).is_ok());
    }

    /// A server of others refuses with a status of its own, and says why in the way of JSON-RPC.
    #[test]
    fn an_error_that_is_no_answer_is_read_too() {
        let refusal = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32022,"message":"Too new."}}"#;
        let refused = answer(Gives(400, "application/json", refusal.to_owned()));
        let refused = refused.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Unimplemented);
        assert_eq!(refused.message.as_deref(), Some("Too new."));
        // One of Connect goes on to the client of Connect as it is.
        let ours = json!({ "code": "unauthenticated", "message": "Sign in." });
        let passed = answer(Gives(401, "application/json", ours.to_string()));
        assert_eq!(passed.unwrap(), (StatusCode::UNAUTHORIZED, ours));
    }
}
