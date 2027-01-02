//! What stays with a call from its first moment to its last, whatever becomes of it on the way.

use std::{
    convert::Infallible,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    task::{Context, Poll},
    thread,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, Bytes},
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use buffa::Message as _;
use connectrpc::{
    CompressionRegistry, ConnectError, ConnectRpcService, Dispatcher as _, ErrorCode, ErrorDetail,
    Interceptor, Protocol, RequestHead, Router, async_trait,
    envelope::{HEADER_SIZE, flags},
};
use connectrpc_types::google::rpc::Status;
use http::{
    Extensions, HeaderMap, HeaderName, HeaderValue, Method as Verb, StatusCode, Uri,
    header::CONTENT_TYPE, request::Parts,
};
use http_body_util::{BodyExt as _, Full};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use tower::Service;
use tracing::{Instrument as _, Span};

use crate::{
    Extension, Method, bounds::Bounds, contract::Methods, grpc::ENCODING_OF_A_STREAM,
    program::enter, waits, work::Work,
};

/// Stays with one call until its end. An extension gives one in [`Extension::follow`] for a call
/// that the program answers, in [`Extension::follow_out`] for one that goes out to a neighbour, and in
/// [`Extension::follow_delivery`] for what a subscriber does.
pub trait Follow: Send {
    /// All that is done for the call is done in this span. It is asked for once, at the beginning.
    /// None is said by whoever only wants to hear of the end: the span of the one before stays.
    fn span(&self) -> Option<Span> {
        None
    }

    /// Hears how the call has ended. Every call ends, and once.
    fn ended(self: Box<Self>, how: End<'_>);
}

/// How a call has ended.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum End<'call> {
    /// With an answer.
    Answered,
    /// With an error.
    Failed(&'call ConnectError),
    /// With neither: whoever called has hung up (`canceled`) or waited no longer
    /// (`deadline_exceeded`), and the work was stopped. Or an extension has panicked around a method
    /// that only reads (`internal`).
    Stopped(ErrorCode),
}

impl End<'_> {
    /// The code of the error, and none for an answer.
    #[must_use]
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::Answered => None,
            Self::Failed(error) => Some(error.code),
            Self::Stopped(code) => Some(*code),
        }
    }
}

impl<'call, Answer> From<&'call Result<Answer, ConnectError>> for End<'call> {
    fn from(answer: &'call Result<Answer, ConnectError>) -> Self {
        answer.as_ref().err().map_or(Self::Answered, Self::Failed)
    }
}

/// A call that goes out to a neighbour, before it is sent.
#[derive(Debug)]
#[non_exhaustive]
pub struct Outgoing<'call> {
    /// What the interceptors know of the call that is answered with it. It is empty when none is.
    pub answered: &'call Extensions,
    /// The path of the method, such as `/library.books.v1.BooksService/GetBook`.
    pub method: &'call str,
    /// Where the program of the neighbour is, and none when it is this one.
    pub address: Option<&'call Uri>,
    /// What goes along with it.
    pub headers: &'call mut HeaderMap,
    /// What an extension hands over to itself at a neighbour in this program: it stands there among the
    /// extensions of the call, from the first step on. For a neighbour in another program there is none,
    /// and what comes from outside never has it. So it is for what the extension finds out there in another
    /// way, such as by asking once more: to the component the result has to be the same. Of a type that
    /// only the extension knows, no logic sees it. Two programs in one process share their memory: what
    /// holds for one of them alone has to say for which.
    pub nearby: Option<&'call mut Extensions>,
}

/// One message of a stream, for one who has subscribed to it: [`Subscriber`](crate::Subscriber).
#[derive(Debug)]
#[non_exhaustive]
pub struct Delivery<'delivery> {
    /// The name of the message, `library.books.v1.WatchReturnsResponse`.
    pub data: &'static str,
    /// The type of the subscriber.
    pub subscriber: &'static str,
    /// What is known to the calls that the subscriber makes, where the next extension finds it too. At
    /// first it is empty: each message begins a chain of calls of its own.
    pub known: &'delivery mut Extensions,
}

/// All who follow one call. The last of them to begin is the first to hear of its end.
#[derive(Default)]
pub(crate) struct Followers {
    those: Vec<Box<dyn Follow>>,
    /// From then on it is because of the time when whoever calls waits no longer.
    until: Option<Instant>,
}

impl Followers {
    /// Begins to follow a call, each in the span of the one before. The span of the last is the one
    /// for the work.
    pub(crate) fn begin(
        extensions: &[Arc<dyn Extension>],
        mut follow: impl FnMut(&dyn Extension) -> Option<Box<dyn Follow>>,
    ) -> (Self, Span) {
        let (mut those, mut span) = (Vec::new(), Span::current());
        for extension in extensions {
            if let Some(one) = span.in_scope(|| follow(&**extension)) {
                span = one.span().unwrap_or(span);
                those.push(one);
            }
        }
        let until = None;
        (Self { those, until }, span)
    }

    /// Whoever calls waits until then. They have begun to count before it is known here for how long,
    /// and on a busy machine that is more than a moment, so they may give up a little earlier.
    pub(crate) fn until(self, until: Option<Instant>) -> Self {
        let mut followers = self;
        followers.until = until.and_then(|until| {
            let time = until.saturating_duration_since(Instant::now());
            until.checked_sub((time / 20).min(Duration::from_millis(50)))
        });
        followers
    }

    /// Tells them. When nobody does, they hear that the call was stopped.
    pub(crate) fn ended(mut self, how: End<'_>) {
        self.tell(how);
    }

    fn tell(&mut self, how: End<'_>) {
        while let Some(one) = self.those.pop() {
            one.ended(how);
        }
    }
}

impl Drop for Followers {
    fn drop(&mut self) {
        let is_late = self.until.is_some_and(|until| until <= Instant::now());
        self.tell(End::Stopped(if thread::panicking() {
            ErrorCode::Internal
        } else if is_late {
            ErrorCode::DeadlineExceeded
        } else {
            ErrorCode::Canceled
        }));
    }
}

/// Those who follow a call, on its way to its work. Whoever knows first how it ends takes them.
#[derive(Clone, Default)]
pub(crate) struct Along(Arc<Mutex<Followers>>);

impl Along {
    fn new(followers: Followers) -> Self {
        Self(Arc::new(Mutex::new(followers)))
    }

    /// Nobody is left for whoever asks later.
    pub(crate) fn take(&self) -> Followers {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Takes them at the latest when the call is dropped, though something may still know the call.
struct OnTheWay(Along);

impl Drop for OnTheWay {
    fn drop(&mut self) {
        drop(self.0.take());
    }
}

/// The methods of a component with all that connect-rust does around them, which refuses some calls
/// by itself. Whichever way a call comes, it is followed from here.
#[derive(Clone)]
pub(crate) struct Followed {
    pub(crate) service: ConnectRpcService<Work>,
    pub(crate) services: Arc<Router>,
    pub(crate) bounds: Bounds,
    pub(crate) methods: Arc<Methods>,
    pub(crate) extensions: Arc<[Arc<dyn Extension>]>,
}

impl<Input> Service<http::Request<Input>> for Followed
where
    Input: http_body::Body<Data = Bytes, Error: std::error::Error + Send + Sync> + Send + 'static,
{
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<Input>) -> Self::Future {
        let (mut parts, body) = request.into_parts();
        if let Some(method) = self.methods.get(parts.uri.path()) {
            parts.extensions.insert(Arc::clone(method));
        }
        let form = Protocol::detect(&parts.headers);
        // connect-rust refuses any other by itself.
        let is_call = parts.method == Verb::GET || parts.method == Verb::POST && form.is_some();
        let form = form.filter(|_| parts.method != Verb::GET);
        let form = form.map_or(Protocol::Connect, |form| form.protocol);
        let until = waits::until(&parts.headers, form, &self.bounds);
        let head = RequestHead::new(parts.uri.path(), &parts.headers, &mut parts.extensions);
        let mut head = head.with_protocol(form);
        let (followers, span) =
            Followers::begin(&self.extensions, |extension| extension.follow(&mut head));
        let on_the_way = OnTheWay(Along::new(followers.until(Some(until))));
        parts.extensions.insert(on_the_way.0.clone());
        let has_broken_off = Arc::new(AtomicBool::new(false));
        let sees = Arc::clone(&has_broken_off);
        let body = body.map_err(move |error| {
            sees.store(true, Relaxed);
            error
        });
        let mut this = self.clone();
        let answer = async move {
            if is_call {
                match this.enter(&mut parts, form, until).await {
                    Ok(()) => waits::say_left(&mut parts.headers, form, until),
                    Err(error) => {
                        on_the_way.0.take().ended(End::Failed(&error));
                        parts.extensions.insert(Refused(error));
                    }
                }
            }
            let request = http::Request::from_parts(parts, body);
            let Ok(answer) = this.service.call(request).await;
            let followers = on_the_way.0.take();
            // connect-rust answers it as a mistake of the program, and nobody is there to read that.
            if followers.those.is_empty() || has_broken_off.load(Relaxed) {
                return Ok(answer.map(Body::new));
            }
            // Neither an extension nor the work has seen it.
            let (answer, how) = read(answer).await;
            followers.ended(End::from(&how));
            Ok(answer)
        };
        Box::pin(answer.instrument(span))
    }
}

impl Followed {
    /// Lets each extension see the head of a call, before anything else of it is read. connect-rust
    /// would do it too, but counts the time of the call only from then on.
    async fn enter(
        &self,
        parts: &mut Parts,
        form: Protocol,
        until: Instant,
    ) -> Result<(), ConnectError> {
        let path = parts.uri.path();
        if parts.extensions.get::<Arc<Method>>().is_none() {
            return Err(ConnectError::unimplemented("There is no such method."));
        }
        let method = self.services.lookup(path.trim_start_matches('/'));
        let head = RequestHead::new(path, &parts.headers, &mut parts.extensions);
        let head = head.with_spec(method.and_then(|method| method.spec));
        enter(&self.extensions, &mut head.with_protocol(form), until).await
    }
}

/// Why a call goes no further than its head.
#[derive(Clone)]
struct Refused(ConnectError);

/// Tells connect-rust of it, which answers in the way of each protocol.
pub(crate) struct Entry;

#[async_trait]
impl Interceptor for Entry {
    async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
        let refused = head.extensions_mut().remove::<Refused>();
        refused.map_or(Ok(()), |refused| Err(refused.0))
    }
}

/// Finds in a stream of Connect what it says at its end, which is the last of its envelopes:
/// <https://connectrpc.com/docs/protocol/#error-end-stream>. That of gRPC stands in the trailers.
#[derive(Default)]
pub(crate) struct LastWord {
    /// The head of an envelope, as far as it has come, and how much of its message has not.
    head: Vec<u8>,
    left: usize,
    flags: u8,
    said: Vec<u8>,
    encoding: Option<HeaderValue>,
}

impl LastWord {
    /// What a stream says has the status of a good answer, and this form.
    pub(crate) fn of(status: StatusCode, head: &HeaderMap) -> Option<Self> {
        let form = head.get(CONTENT_TYPE)?.as_bytes();
        let is_stream = status == StatusCode::OK && form.starts_with(b"application/connect+");
        is_stream.then(|| Self {
            encoding: head.get(ENCODING_OF_A_STREAM).cloned(),
            ..Self::default()
        })
    }

    /// Gives how the stream has ended, as soon as all of its last word has come.
    pub(crate) fn hears(&mut self, mut data: &[u8]) -> Option<Result<(), ConnectError>> {
        while !data.is_empty() {
            if self.left > 0 {
                let (now, rest) = data.split_at(self.left.min(data.len()));
                if self.is_last() && self.said.len() + now.len() <= LONGEST_ERROR {
                    self.said.extend_from_slice(now);
                }
                (self.left, data) = (self.left - now.len(), rest);
                continue;
            }
            let (now, rest) = data.split_at(data.len().min(HEADER_SIZE - self.head.len()));
            self.head.extend_from_slice(now);
            data = rest;
            if let &[flags, a, b, c, d] = &*self.head {
                self.left = u32::from_be_bytes([a, b, c, d]) as usize;
                self.flags = flags;
                self.head.clear();
            }
        }
        (self.is_last() && self.left == 0).then(|| self.how())
    }

    fn is_last(&self) -> bool {
        self.flags & flags::END_STREAM != 0
    }

    fn how(&mut self) -> Result<(), ConnectError> {
        #[derive(Deserialize)]
        struct Last {
            error: Option<ConnectError>,
        }
        let mut said = Bytes::from(std::mem::take(&mut self.said));
        if self.flags & flags::COMPRESSED != 0 {
            let encoding = self.encoding.as_ref().and_then(|one| one.to_str().ok());
            let all = CompressionRegistry::default();
            let encoding = encoding.unwrap_or_default();
            said = all.decompress_with_limit(encoding, said, LONGEST_ERROR)?;
        }
        let last = serde_json::from_slice::<Last>(&said);
        let unknown = |_| ConnectError::unknown("");
        last.map_err(unknown)?.error.map_or(Ok(()), Err)
    }
}

/// An error that is longer is known by its status alone.
pub(crate) const LONGEST_ERROR: usize = 64 * 1024;

/// What an answer says that connect-rust has made by itself. All of it is in the memory already.
async fn read<Output>(answer: http::Response<Output>) -> (Response, Result<(), ConnectError>)
where
    Output: http_body::Body<Data = Bytes, Error = Infallible> + Send,
{
    let (parts, body) = answer.into_parts();
    let Ok(body) = body.collect().await;
    let trailers = body.trailers().cloned();
    let body = body.to_bytes();
    let grpc = of_grpc(&parts.headers).or_else(|| of_grpc(trailers.as_ref()?));
    // gRPC-Web has it in the body, and there is nothing else in this one.
    let grpc = grpc.or_else(|| {
        let text = String::from_utf8_lossy(&body);
        let (_, code) = text.split_once("grpc-status:")?;
        let code = HeaderValue::from_str(code.lines().next()?.trim()).ok()?;
        of_grpc(&HeaderMap::from_iter([(GRPC_STATUS, code)]))
    });
    let stream = || {
        let mut last = LastWord::of(parts.status, &parts.headers)?;
        last.hears(&body)
    };
    let how = grpc.or_else(stream);
    let how = how.unwrap_or_else(|| refusal(parts.status, &body));
    let body = Body::new(Full::new(body).with_trailers(async { trailers.map(Ok) }));
    (Response::from_parts(parts, body), how)
}

const GRPC_STATUS: HeaderName = HeaderName::from_static("grpc-status");
const GRPC_MESSAGE: HeaderName = HeaderName::from_static("grpc-message");
const GRPC_DETAILS: HeaderName = HeaderName::from_static("grpc-status-details-bin");

/// By these gRPC says how a call has ended.
pub(crate) const SAYS_THE_END: [HeaderName; 3] = [GRPC_STATUS, GRPC_MESSAGE, GRPC_DETAILS];

/// How a call over gRPC has ended, when it stands in this head or in these trailers.
pub(crate) fn of_grpc(said: &HeaderMap) -> Option<Result<(), ConnectError>> {
    let text = |name| said.get(name)?.to_str().ok();
    let code = said.get(GRPC_STATUS)?.to_str().ok();
    let code = match code.and_then(|code| code.parse().ok()) {
        Some(0) => return Some(Ok(())),
        Some(code) => ErrorCode::from_grpc_code(code),
        None => None,
    };
    let message = text(GRPC_MESSAGE).unwrap_or_default();
    let message = percent_decode_str(message).decode_utf8_lossy();
    let mut error = ConnectError::new(code.unwrap_or(ErrorCode::Unknown), message);
    let status = text(GRPC_DETAILS).and_then(|status| {
        let status = STANDARD_NO_PAD.decode(status.trim_end_matches('='));
        Status::decode_from_slice(&status.ok()?).ok()
    });
    let details = status.unwrap_or_default().details.into_iter();
    error.details = details
        .map(|detail| ErrorDetail {
            type_url: detail.type_url,
            value: Some(STANDARD_NO_PAD.encode(detail.value)),
            debug: None,
        })
        .collect();
    Some(Err(error))
}

/// The error that stands in an answer of this status.
pub(crate) fn refusal(status: StatusCode, body: &[u8]) -> Result<(), ConnectError> {
    if !status.is_client_error() && !status.is_server_error() {
        return Ok(());
    }
    Err(serde_json::from_slice(body).unwrap_or_else(|_| {
        let code = match status {
            StatusCode::UNAUTHORIZED => ErrorCode::Unauthenticated,
            StatusCode::FORBIDDEN => ErrorCode::PermissionDenied,
            status if status.is_client_error() => ErrorCode::InvalidArgument,
            _ => ErrorCode::Internal,
        };
        ConnectError::new(code, "").with_http_status(status)
    }))
}

#[cfg(test)]
mod tests {
    use buffa_types::google::protobuf::Any;

    use super::*;

    /// The name that a contract gives an error stands in the details.
    #[test]
    fn an_error_over_grpc_is_read_as_a_whole() {
        let said = |said: &[(&'static str, &str)]| {
            let said = said.iter().map(|&(name, value)| {
                let value = HeaderValue::from_str(value).unwrap();
                (HeaderName::from_static(name), value)
            });
            of_grpc(&said.collect()).map(|how| how.map_err(|error| (error.code, error.message)))
        };
        let error = |code, message: &str| Some(Err((code, Some(message.to_owned()))));
        assert_eq!(said(&[("grpc-message", "no status")]), None);
        assert_eq!(said(&[("grpc-status", "0")]), Some(Ok(())));
        let full = [("grpc-status", "9"), ("grpc-message", "100%25 %E2%80%A6")];
        assert_eq!(said(&full), error(ErrorCode::FailedPrecondition, "100% …"));
        for none in ["99", "nine", "-1"] {
            let none = said(&[("grpc-status", none)]);
            assert_eq!(none, error(ErrorCode::Unknown, ""));
        }

        let detail = Any {
            type_url: "type.test/a.Detail".to_owned(),
            value: vec![1, 2, 3].into(),
            ..Any::default()
        };
        let status = Status {
            code: 5,
            details: vec![detail],
            ..Status::default()
        };
        let status = STANDARD_NO_PAD.encode(status.encode_to_vec());
        for status in [status.clone(), format!("{status}=="), "%%%".to_owned()] {
            let mut head = HeaderMap::new();
            head.insert(GRPC_STATUS, HeaderValue::from_static("5"));
            head.insert(GRPC_DETAILS, status.parse().unwrap());
            let error = of_grpc(&head).unwrap().unwrap_err();
            assert_eq!(error.code, ErrorCode::NotFound);
            let details = error.details.iter();
            let details = details.map(|one| (one.type_url.as_str(), one.value.as_deref()));
            let expected = [("type.test/a.Detail", Some("AQID"))];
            let expected = &expected[..usize::from(status != "%%%")];
            assert_eq!(details.collect::<Vec<_>>(), expected, "{status}");
        }
    }

    /// An envelope of Connect.
    fn envelope(flags: u8, said: &[u8]) -> Vec<u8> {
        let length = u32::try_from(said.len()).unwrap().to_be_bytes();
        [&[flags][..], &length, said].concat()
    }

    /// The network cuts a stream anywhere.
    #[test]
    fn the_last_word_of_a_stream_is_heard_as_soon_as_it_is_there() {
        const REFUSED: &str = r#"{"error":{"code":"unavailable","message":"It goes."}}"#;
        let long = format!(
            r#"{{"error":{{"code":"aborted","message":"{}"}}}}"#,
            "x".repeat(LONGEST_ERROR)
        );
        let small = CompressionRegistry::default().compress("gzip", REFUSED.as_bytes());
        let small = small.unwrap();
        let (end, packed) = (flags::END_STREAM, flags::END_STREAM | flags::COMPRESSED);
        let error = |code, message: &str| Err((code, Some(message.to_owned())));
        let mut head = HeaderMap::new();
        head.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/connect+proto"),
        );
        head.insert(ENCODING_OF_A_STREAM, HeaderValue::from_static("gzip"));
        for (flags, said, expected) in [
            (end, &b"{}"[..], Ok(())),
            (end, br#"{"metadata":{"x-one":["1"]}}"#, Ok(())),
            (
                end,
                REFUSED.as_bytes(),
                error(ErrorCode::Unavailable, "It goes."),
            ),
            (packed, &small, error(ErrorCode::Unavailable, "It goes.")),
            (end, b"no JSON", error(ErrorCode::Unknown, "")),
            (end, long.as_bytes(), error(ErrorCode::Unknown, "")),
        ] {
            // An envelope may be empty, and the last word of one message is none of the stream.
            let before = [envelope(0, b""), envelope(0, REFUSED.as_bytes())].concat();
            let all = [before, envelope(flags, said)].concat();
            for piece in [1, 4, 7, all.len() - 1, all.len()] {
                let mut last = LastWord::of(StatusCode::OK, &head).unwrap();
                let said: Vec<_> = all.chunks(piece).map(|piece| last.hears(piece)).collect();
                let (ends, before) = said.split_last().unwrap();
                assert!(before.iter().all(Option::is_none), "{piece}");
                let ends = ends.clone().expect("the last word");
                let ends = ends.map_err(|error| (error.code, error.message));
                assert_eq!(ends, expected, "{piece}");
            }
        }
        // Another form says it in another way.
        assert!(LastWord::of(StatusCode::UNAUTHORIZED, &head).is_none());
        head.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/grpc+proto"),
        );
        assert!(LastWord::of(StatusCode::OK, &head).is_none());
    }

    struct Hears(Arc<Mutex<Option<ErrorCode>>>);

    impl Follow for Hears {
        fn ended(self: Box<Self>, how: End<'_>) {
            *self.0.lock().unwrap() = how.code();
        }
    }

    /// On a busy machine the moment is long.
    #[test]
    fn a_call_is_late_also_when_its_caller_began_to_count_a_moment_before() {
        const TIME: Duration = Duration::from_secs(1);
        for (after, code) in [
            (Duration::from_millis(965), ErrorCode::DeadlineExceeded),
            (Duration::ZERO, ErrorCode::Canceled),
        ] {
            let heard = Arc::default();
            let mut followers = Followers::default();
            followers.those.push(Box::new(Hears(Arc::clone(&heard))));
            let followers = followers.until(Some(Instant::now() + TIME));
            thread::sleep(after);
            drop(followers);
            assert_eq!(*heard.lock().unwrap(), Some(code), "{after:?}");
        }
    }
}
