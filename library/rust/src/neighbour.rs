//! How a component calls another one. The client of a contract makes a request of the call and
//! reads the answer; here the request is brought to the neighbour. In the same program it goes
//! straight to the routes of the neighbour, in memory, and to another program over HTTP. It is
//! the same request, so the answer does not depend on the way.

use std::{
    collections::HashMap,
    convert::Infallible,
    error::Error,
    fmt::{self, Write as _},
    sync::{Arc, OnceLock},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header::CONTENT_TYPE},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::time::timeout;
use tower::ServiceExt as _;
use url::{Url, form_urlencoded::Serializer};

use crate::{
    current::current,
    extension::{Extension, NextSent, Sending, Sent},
    request::{CORRELATION_ID, TRACEPARENT, new_correlation_id},
};

/// How long a component waits for the answer of a neighbour.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// How long it takes at most to reach another program.
const REACHED_WITHIN: Duration = Duration::from_secs(3);

/// How long a connection to another program is kept without a call. The other side ends one that
/// is silent for 15 seconds.
const KEPT_FOR: Duration = Duration::from_secs(10);

/// The most bytes of an answer.
const LARGEST_ANSWER: usize = 8 * 1024 * 1024;

/// The calls of a contract, for the components that make them. The generator writes it.
pub trait Client: Sized {
    /// The name of the component that is called.
    const COMPONENT: &'static str;

    /// A client that calls this neighbour.
    fn new(neighbour: Neighbour) -> Self;
}

/// Gives a component the clients of its neighbours when the program is put together.
#[derive(Debug)]
pub struct Neighbours<'app> {
    pub(crate) known: &'app Arc<Known>,
    /// The names of those that were asked for.
    pub(crate) needed: Vec<&'static str>,
}

impl Neighbours<'_> {
    /// The client of a neighbour. Where the neighbour lives is known when the program starts, and
    /// one that lives nowhere keeps the program from starting.
    pub fn client<C: Client>(&mut self) -> C {
        self.needed.push(C::COMPONENT);
        C::new(Neighbour {
            component: C::COMPONENT,
            known: Arc::clone(self.known),
        })
    }
}

/// Where a neighbour lives.
pub(crate) enum Place {
    /// In this program: its routes.
    Here(Router),
    /// In another program, below this address.
    There(Url, reqwest::Client),
}

/// What the calls to neighbours need. The places are known once every component is made.
pub(crate) struct Known {
    pub(crate) extensions: Arc<[Arc<dyn Extension>]>,
    pub(crate) places: OnceLock<HashMap<&'static str, Place>>,
}

impl fmt::Debug for Known {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Known").finish_non_exhaustive()
    }
}

/// The way to one neighbour.
#[derive(Clone, Debug)]
pub struct Neighbour {
    component: &'static str,
    known: Arc<Known>,
}

impl Neighbour {
    /// Sends a call and waits for the answer, whatever it is.
    ///
    /// # Errors
    ///
    /// When there is no answer: the neighbour is not reached, or not in time.
    pub async fn call(&self, request: Request) -> Result<Answer, Unavailable> {
        let unavailable = |why| Unavailable {
            component: self.component,
            operation: request.operation,
            why,
        };
        if let Some(wrong) = &request.wrong {
            return Err(unavailable(Why::NotSent(wrong.clone())));
        }
        let current = current();
        let current = current.as_deref();
        let mut sent = Sent {
            component: self.component,
            operation: request.operation,
            headers: request.headers.clone(),
            known: current.map_or_default(|current| current.known.clone()),
        };
        let id = current.map_or_else(new_correlation_id, |current| {
            current.asked.correlation_id.clone()
        });
        if let Ok(id) = HeaderValue::from_str(&id) {
            sent.headers.insert(CORRELATION_ID, id);
        }
        if let Some(trace) = current.and_then(|current| current.asked.traceparent.clone()) {
            sent.headers.insert(TRACEPARENT, trace);
        }
        if request.body.is_some() {
            let json = HeaderValue::from_static("application/json");
            sent.headers.insert(CONTENT_TYPE, json);
        }
        let deliver = |headers| -> Sending<'_> {
            Box::pin(async {
                let answer = self.deliver(&request, headers).await;
                answer.map_err(unavailable)
            })
        };
        let next = NextSent {
            extensions: &self.known.extensions,
            last: &deliver,
        };
        let answer = timeout(ANSWER_WITHIN, next.run(&mut sent)).await;
        answer.unwrap_or_else(|_| Err(unavailable(Why::TooLate)))
    }

    async fn deliver(&self, request: &Request, headers: HeaderMap) -> Result<Answer, Why> {
        let places = self.known.places.get();
        let place = places.and_then(|places| places.get(self.component));
        let place = place.ok_or_else(|| Why::NotReached("nobody says where it lives".into()))?;
        let not_sent = |error: &dyn Error| Why::NotSent(error.to_string());
        let body = request.body.clone().unwrap_or_default();
        let answer = match place {
            Place::Here(routes) => {
                let mut sent = axum::http::Request::builder()
                    .method(request.method)
                    .uri(&request.address)
                    .body(Body::from(body))
                    .map_err(|error| not_sent(&error))?;
                *sent.headers_mut() = headers;
                let answer: Result<_, Infallible> = routes.clone().oneshot(sent).await;
                let Ok(answer) = answer;
                answer
            }
            Place::There(below, http) => {
                let below = below.as_str().trim_end_matches('/');
                let mut sent = axum::http::Request::builder()
                    .method(request.method)
                    .uri(format!("{below}{}", request.address))
                    .body(body)
                    .map_err(|error| not_sent(&error))?;
                *sent.headers_mut() = headers;
                let sent = reqwest::Request::try_from(sent).map_err(|error| not_sent(&error))?;
                let answer = http.execute(sent).await;
                let answer = answer.map_err(|error| Why::NotReached(told(&error)))?;
                axum::http::Response::from(answer).map(Body::new)
            }
        };
        let (parts, body) = answer.into_parts();
        let body = to_bytes(body, LARGEST_ANSWER).await;
        Ok(Answer {
            component: self.component,
            operation: request.operation,
            status: parts.status,
            headers: parts.headers,
            body: body.map_err(|error| Why::NotUnderstood(error.to_string()))?,
        })
    }
}

/// The error with those behind it: the first one alone says only that something went wrong.
fn told(error: &dyn Error) -> String {
    let mut told = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        told = format!("{told}: {error}");
        cause = error.source();
    }
    told
}

/// The client for other programs.
pub(crate) fn http() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .connect_timeout(REACHED_WITHIN)
        .pool_idle_timeout(KEPT_FOR)
        .redirect(reqwest::redirect::Policy::none())
        // A neighbour is reached directly, whatever proxy the system has for the outside.
        .no_proxy()
        .build()
}

/// A call as a request. A client makes it of its arguments.
#[derive(Clone, Debug)]
pub struct Request {
    operation: &'static str,
    method: &'static str,
    /// The path and the query.
    address: String,
    headers: HeaderMap,
    body: Option<Bytes>,
    /// Why it cannot be sent.
    wrong: Option<String>,
}

impl Request {
    /// A call of this operation at this address. The names of its parameters stand in braces.
    #[must_use]
    pub fn new(operation: &'static str, method: &'static str, address: &str) -> Self {
        Self {
            operation,
            method,
            address: address.to_owned(),
            headers: HeaderMap::new(),
            body: None,
            wrong: None,
        }
    }

    /// Puts a value in place of the name in the path.
    #[must_use]
    pub fn path(mut self, name: &str, value: &impl Serialize) -> Self {
        match self.texts(value).first().map(String::as_str) {
            // In an address these lead to another place, however they are written.
            None | Some("" | "." | "..") => {
                self.wrong = Some(format!("`{name}` cannot stand in an address"));
            }
            Some(value) => {
                let value = segment(value);
                self.address = self.address.replace(&format!("{{{name}}}"), &value);
            }
        }
        self
    }

    /// Adds a parameter to the query, when it is there. All of them come after the path.
    #[must_use]
    pub fn query(mut self, name: &str, value: &impl Serialize) -> Self {
        for value in self.texts(value) {
            let mut pair = Serializer::new(String::new());
            pair.append_pair(name, &value);
            let sign = if self.address.contains('?') { '&' } else { '?' };
            self.address = format!("{}{sign}{}", self.address, pair.finish());
        }
        self
    }

    /// Adds a header, when its value is there.
    #[must_use]
    pub fn header(mut self, name: &'static str, value: &impl Serialize) -> Self {
        for value in self.texts(value) {
            match (HeaderName::try_from(name), HeaderValue::from_str(&value)) {
                (Ok(name), Ok(value)) => {
                    self.headers.append(name, value);
                }
                _ => self.wrong = Some(format!("`{name}` cannot stand in a header")),
            }
        }
        self
    }

    /// The body.
    #[must_use]
    pub fn body(mut self, body: &impl Serialize) -> Self {
        match serde_json::to_vec(body) {
            Ok(body) => self.body = Some(body.into()),
            Err(error) => self.wrong = Some(error.to_string()),
        }
        self
    }

    /// A value as it stands in an address: one text, none when it is not there, or one for each
    /// item of a list.
    fn texts(&mut self, value: &impl Serialize) -> Vec<String> {
        let text = |value: Value| match value {
            Value::Null => None,
            Value::String(text) => Some(text),
            other => Some(other.to_string()),
        };
        match serde_json::to_value(value) {
            Ok(Value::Array(items)) => items.into_iter().filter_map(text).collect(),
            Ok(value) => text(value).into_iter().collect(),
            Err(error) => {
                self.wrong = Some(error.to_string());
                Vec::new()
            }
        }
    }
}

/// A text as one segment of a path.
fn segment(text: &str) -> String {
    let mut segment = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            segment.push(byte.into());
        } else {
            // Writing into a text never fails.
            let _ = write!(segment, "%{byte:02X}");
        }
    }
    segment
}

/// What a neighbour answered: what the contract promises, one of its errors, or something else.
#[derive(Clone, Debug)]
pub struct Answer {
    component: &'static str,
    operation: &'static str,
    /// The status.
    pub status: StatusCode,
    /// The headers.
    pub headers: HeaderMap,
    /// The body.
    pub body: Bytes,
}

impl Answer {
    /// Reads the body.
    ///
    /// # Errors
    ///
    /// When it is not what the contract promises.
    pub fn read<Content: DeserializeOwned>(&self) -> Result<Content, Unavailable> {
        serde_json::from_slice(&self.body).map_err(|error| {
            // Its words may quote a value, so only the place is told.
            self.not_understood(format!(
                "the body cannot be read at {}:{}",
                error.line(),
                error.column()
            ))
        })
    }

    /// The name of the error, when the answer is one that has a name.
    #[must_use]
    pub fn code(&self) -> Option<String> {
        #[derive(Deserialize)]
        struct Named {
            code: String,
        }
        if self.status.is_success() {
            return None;
        }
        let named = serde_json::from_slice::<Named>(&self.body);
        named.ok().map(|named| named.code)
    }

    /// What is told of an answer that is neither what the contract promises nor an error that a
    /// caller could mend: the neighbour broke, or cannot answer now.
    #[must_use]
    pub fn unexpected(&self) -> Unavailable {
        if self.status.is_server_error() {
            let why = self.code().unwrap_or_else(|| self.status.to_string());
            return Unavailable {
                why: Why::Failed(why),
                ..self.not_understood(String::new())
            };
        }
        self.not_understood(format!(
            "the contract has no answer {} like this one",
            self.status
        ))
    }

    const fn not_understood(&self, what: String) -> Unavailable {
        Unavailable {
            component: self.component,
            operation: self.operation,
            why: Why::NotUnderstood(what),
        }
    }
}

/// A neighbour gave no answer that its contract knows. Any call of a neighbour can end like
/// this, also of one that lives in the same program today.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{component} gives no answer to {operation}: {why}")]
pub struct Unavailable {
    /// The neighbour.
    pub component: &'static str,
    /// The operation that was called.
    pub operation: &'static str,
    /// Why there is no answer.
    pub why: Why,
}

/// Why there is no answer of a neighbour.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Why {
    /// No request can be made of the call, so it was not sent.
    #[error("the call cannot be sent: {0}")]
    NotSent(String),
    /// The connection could not be made, or broke. The neighbour may have done its work.
    #[error("it is not reached: {0}")]
    NotReached(String),
    /// It takes too long. The neighbour may still do its work.
    #[error("it takes too long")]
    TooLate,
    /// It says itself that it cannot answer. This is the name of its error.
    #[error("it says {0}")]
    Failed(String),
    /// The answer is none of the contract.
    #[error("the answer is not understood: {0}")]
    NotUnderstood(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_stand_in_an_address_as_the_other_side_reads_them() {
        let nothing: Option<&str> = None;
        let request = Request::new("Find", "GET", "/books/{id}/copies")
            .path("id", &"a/b c?é")
            .query("title", &"Pride & Prejudice")
            .query("author", &nothing)
            .query("limit", &Some(20))
            .query("genre", &["crime", "poetry"])
            .header("X-Trace", &7)
            .header("X-Nothing", &nothing);
        let trace = request.headers.get("x-trace");
        assert_eq!(trace, Some(&HeaderValue::from_static("7")));
        assert_eq!(request.headers.len(), 1);
        assert_eq!(
            request.address,
            "/books/a%2Fb%20c%3F%C3%A9/copies?title=Pride+%26+Prejudice&limit=20&genre=crime&genre=poetry"
        );
        assert_eq!(request.wrong, None);
    }

    #[test]
    fn a_value_that_would_lead_to_another_address_is_not_sent() {
        for value in ["", ".", ".."] {
            let request = Request::new("Find", "GET", "/books/{id}/copies").path("id", &value);
            assert!(request.wrong.is_some(), "{value:?}");
        }
        let request = Request::new("Find", "GET", "/books").header("X-A", &"a\nX-B: b");
        assert!(
            request.wrong.is_some(),
            "a line break would begin another header"
        );
    }
}
