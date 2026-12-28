//! One request: the number by which it is found in every log, and its body.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, Bytes},
    extract::{FromRequest as _, Request},
    http::{
        HeaderMap, HeaderName, HeaderValue, StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE},
    },
    middleware::Next,
    response::{IntoResponse as _, Response},
};
use tokio::time::timeout;
use tracing::{Instrument as _, debug, info_span};
use uuid::Uuid;

use crate::{
    panic::caught,
    problem::{INTERNAL_ERROR, INVALID_INPUT, NO_SUCH_ADDRESS, TOO_LARGE, TOO_SLOW},
};

pub(crate) const CORRELATION_ID: HeaderName = HeaderName::from_static("x-correlation-id");
pub(crate) const TRACEPARENT: HeaderName = HeaderName::from_static("traceparent");

/// The most bytes that a call may bring.
pub(crate) const LARGEST_BODY: usize = 1024 * 1024;

/// How long the body of a call may take to arrive. Less than a program that was told to stop
/// still waits.
const BODY_WITHIN: Duration = Duration::from_secs(15);

/// The most characters of what a stranger chooses, such as a path, that the log repeats.
const LONGEST_SHOWN: usize = 200;

/// What is known of a request before anybody looks at the call in it.
#[derive(Clone)]
pub(crate) struct Asked {
    /// The number by which it is found in the logs of all programs that it goes through.
    pub(crate) correlation_id: String,
    /// Where it belongs in a trace, in the form of W3C.
    pub(crate) traceparent: Option<HeaderValue>,
    pub(crate) headers: Arc<HeaderMap>,
}

/// A number for what has none.
pub(crate) fn new_correlation_id() -> String {
    Uuid::now_v7().to_string()
}

/// The number that came with the request, when it has a form that can stand in any log.
fn correlation_id(headers: &HeaderMap) -> Option<String> {
    let id = headers.get(CORRELATION_ID)?.to_str().ok()?;
    let valid = (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte));
    valid.then(|| id.to_owned())
}

/// The trace that came with the request, when it has the form of W3C.
fn traceparent(headers: &HeaderMap) -> Option<HeaderValue> {
    let trace = headers.get(TRACEPARENT)?;
    let hex = |part: &str| {
        part.bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    let parts: Vec<&str> = trace.to_str().ok()?.split('-').collect();
    let lengths: Vec<usize> = parts.iter().map(|part| part.len()).collect();
    (lengths == [2, 32, 16, 2] && parts.into_iter().all(hex)).then(|| trace.clone())
}

/// The text itself, or its beginning when it is long.
fn shown(text: &str) -> String {
    let mut shown: String = text.chars().take(LONGEST_SHOWN).collect();
    if shown.len() < text.len() {
        shown.push('…');
    }
    shown
}

/// Takes the whole body before anything looks at the call. Whoever sends it slowly holds up
/// nothing but this. How long it may be says the layer `DefaultBodyLimit` around this one.
pub(crate) async fn receive(request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let body = Bytes::from_request(Request::from_parts(parts.clone(), body), &());
    match timeout(BODY_WITHIN, body).await {
        Ok(Ok(body)) => next.run(Request::from_parts(parts, Body::from(body))).await,
        Ok(Err(refused)) if refused.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            TOO_LARGE.into_response()
        }
        Ok(Err(_)) => INVALID_INPUT.into_response(),
        Err(_) => TOO_SLOW.into_response(),
    }
}

/// Gives the request its number, and answers when the code around the logic breaks.
pub(crate) async fn observe(mut request: Request, next: Next) -> Response {
    let correlation_id = correlation_id(request.headers()).unwrap_or_else(new_correlation_id);
    let span = info_span!(parent: None, "request", correlation_id);
    let asked = Asked {
        correlation_id: correlation_id.clone(),
        traceparent: traceparent(request.headers()),
        headers: Arc::new(request.headers().clone()),
    };
    // The query is left out, because it may hold what the log must not.
    let (method, path) = (
        shown(request.method().as_str()),
        shown(request.uri().path()),
    );
    request.extensions_mut().insert(asked);
    async move {
        let started = Instant::now();
        let answer = caught(next.run(request)).await;
        let mut response = answer.unwrap_or_else(|| INTERNAL_ERROR.into_response());
        // Only what is no operation has no body: axum says it, and the routes of a component.
        if response.status() == StatusCode::NOT_FOUND
            && !response.headers().contains_key(CONTENT_TYPE)
        {
            response = NO_SUCH_ADDRESS.into_response();
        }
        if let Ok(id) = HeaderValue::from_str(&correlation_id) {
            response.headers_mut().insert(CORRELATION_ID, id);
        }
        // An answer is for its caller alone, not for whoever lies on the way.
        let headers = response.headers_mut();
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        let (status, ms) = (response.status().as_u16(), started.elapsed().as_millis());
        debug!(method, path, status, ms, "answered");
        response
    }
    .instrument(span)
    .await
}
