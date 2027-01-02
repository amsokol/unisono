//! An agent that asks by hand, and a component that answers as a test wants it.

use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
};

use axum::{Router, body::Body};
use http::{HeaderMap, Request, Response, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use tower::{ServiceExt as _, service_fn};

use crate::{Server, Streams, ToolError};

/// The calls that came to the component, each with the path, the input and the headers. An input that
/// is no JSON is null.
pub type Calls = Arc<Mutex<Vec<(String, Value, HeaderMap)>>>;

/// A server with this description and these methods. The component gives a status and an answer for the
/// path and the input of a call.
pub fn server<Answers>(
    description: &Value,
    methods: &[&str],
    answers: Answers,
) -> Result<(Router, Calls), ToolError>
where
    Answers: Fn(&str, &Value) -> (u16, Value) + Send + Sync + 'static,
{
    with_streams(None, description, methods, answers)
}

/// The same, and its agents may hear events over streams.
pub fn with_streams<Answers>(
    streams: Option<Arc<dyn Streams>>,
    description: &Value,
    methods: &[&str],
    answers: Answers,
) -> Result<(Router, Calls), ToolError>
where
    Answers: Fn(&str, &Value) -> (u16, Value) + Send + Sync + 'static,
{
    let (calls, answers) = (Calls::default(), Arc::new(answers));
    let seen = Arc::clone(&calls);
    let service = service_fn(move |call: Request<Body>| {
        let (seen, answers) = (Arc::clone(&seen), Arc::clone(&answers));
        async move {
            let (parts, body) = call.into_parts();
            let body = body.collect().await.unwrap().to_bytes();
            let input = serde_json::from_slice(&body).unwrap_or_default();
            let path = parts.uri.path().to_owned();
            let (status, answer) = answers(&path, &input);
            seen.lock().unwrap().push((path, input, parts.headers));
            let body = Body::from(answer.to_string());
            let answer = Response::builder().status(status).body(body);
            Ok::<_, Infallible>(answer.unwrap())
        }
    });
    let methods = methods.iter().map(|path| &path[1..]);
    let server = Server::new("test", "0.0.0");
    let server = match streams {
        Some(streams) => server.with_event_streams(streams),
        None => server,
    };
    let server = server.with_service(&description.to_string(), methods, service)?;
    Ok((server.into_router(), calls))
}

/// Sends a message of an agent that has these extensions. `name` goes into the header.
pub async fn send(
    routes: &Router,
    method: &str,
    name: &str,
    params: Value,
    extensions: &[&str],
) -> (StatusCode, Value) {
    let names = if name.is_empty() { &[][..] } else { &[name] };
    send_as(routes, "2026-07-28", method, names, params, extensions).await
}

/// The same from an agent that speaks this version, with so many names in the headers.
pub async fn send_as(
    routes: &Router,
    version: &str,
    method: &str,
    names: &[&str],
    params: Value,
    extensions: &[&str],
) -> (StatusCode, Value) {
    let call = message(version, method, names, params, extensions);
    let answer = routes.clone().oneshot(call).await.unwrap();
    let status = answer.status();
    let answer = answer.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&answer).unwrap())
}

/// A message as such an agent sends it.
pub fn message(
    version: &str,
    method: &str,
    names: &[&str],
    mut params: Value,
    extensions: &[&str],
) -> Request<Body> {
    let can = extensions
        .iter()
        .map(|name| ((*name).to_owned(), json!({})));
    let meta = params["_meta"].as_object().cloned().unwrap_or_default();
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": version,
        "io.modelcontextprotocol/clientCapabilities": { "extensions": Value::Object(can.collect()) },
        "traceparent": TRACEPARENT,
    });
    params["_meta"].as_object_mut().unwrap().extend(meta);
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let call = Request::post("/")
        .header("host", "library.test")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", version)
        .header("mcp-method", method)
        .header("authorization", "Bearer of-anna");
    let call = names
        .iter()
        .fold(call, |call, name| call.header("mcp-name", *name));
    call.body(Body::from(message.to_string())).unwrap()
}

pub const TRACEPARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

/// That the call came in the name of the agent, as a part of its chain.
pub fn is_of_the_agent(headers: &HeaderMap) {
    assert_eq!(headers["authorization"], "Bearer of-anna");
    assert_eq!(headers["traceparent"], TRACEPARENT);
    assert_eq!(headers["connect-protocol-version"], "1");
}
