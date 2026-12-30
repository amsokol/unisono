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
use connectrpc::{ConnectError, ConnectRpcService, ErrorCode, Protocol, RequestHead};
use http::{Extensions, HeaderMap, StatusCode, Uri};
use http_body_util::{BodyExt as _, Full};
use tower::Service;
use tracing::{Instrument as _, Span};

use crate::{Extension, contract::Methods, work::Work};

/// Stays with one call until its end. An extension gives one in [`Extension::follow`] for a call
/// that the program answers, and in [`Extension::follow_out`] for one that goes out to a neighbour.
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
        let form = form.map_or(Protocol::Connect, |form| form.protocol);
        let head = RequestHead::new(parts.uri.path(), &parts.headers, &mut parts.extensions);
        let mut head = head.with_protocol(form);
        let (followers, span) =
            Followers::begin(&self.extensions, |extension| extension.follow(&mut head));
        let on_the_way = OnTheWay(Along::new(followers));
        parts.extensions.insert(on_the_way.0.clone());
        let has_broken_off = Arc::new(AtomicBool::new(false));
        let sees = Arc::clone(&has_broken_off);
        let body = body.map_err(move |error| {
            sees.store(true, Relaxed);
            error
        });
        let answer = self.service.call(http::Request::from_parts(parts, body));
        let answer = async move {
            let Ok(answer) = answer.await;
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

/// What an answer says that connect-rust has made by itself. All of it is in the memory already.
async fn read<Output>(answer: http::Response<Output>) -> (Response, Result<(), ConnectError>)
where
    Output: http_body::Body<Data = Bytes, Error = Infallible> + Send,
{
    let (parts, body) = answer.into_parts();
    let Ok(body) = body.collect().await;
    let trailers = body.trailers().cloned();
    let body = body.to_bytes();
    let grpc = |headers: &HeaderMap| headers.get("grpc-status")?.to_str().ok()?.parse().ok();
    let grpc = grpc(&parts.headers).or_else(|| grpc(trailers.as_ref()?));
    // gRPC-Web has it in the body, and there is nothing else in this one.
    let grpc = grpc.or_else(|| {
        let text = String::from_utf8_lossy(&body);
        let (_, code) = text.split_once("grpc-status:")?;
        code.lines().next()?.trim().parse().ok()
    });
    let how = match grpc {
        Some(0) => Ok(()),
        Some(code) => Err(ConnectError::new(
            ErrorCode::from_grpc_code(code).unwrap_or(ErrorCode::Unknown),
            "",
        )),
        None => refusal(parts.status, &body),
    };
    let body = Body::new(Full::new(body).with_trailers(async { trailers.map(Ok) }));
    (Response::from_parts(parts, body), how)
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
    use super::*;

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
