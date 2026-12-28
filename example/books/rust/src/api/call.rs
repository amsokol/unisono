// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! What happens around each call, over HTTP and over MCP.

use std::{
    fmt,
    future::{Future, poll_fn},
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
};

use axum::{
    Json,
    body::{Body, BodyDataStream, Bytes, to_bytes},
    extract::{Request, State},
    http::{Extensions, HeaderValue, Method, StatusCode, header::CONTENT_TYPE},
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt as _, stream::unfold};
use serde_json::json;
use tokio::sync::Mutex;

use super::{
    Operation,
    service::{InvalidParameter, ProblemDetails},
};

/// The way from the arguments of a call to its answer, once.
struct Run {
    request: Extensions,
    is_reached: AtomicBool,
}

tokio::task_local! {
    static RUN: Run;
}

/// What the host has put into the extensions of the request that is answered now, such as
/// who sent it or a transaction. There is nothing outside of a request and in a task of its
/// own.
#[must_use]
pub fn from_request<D: Clone + Send + Sync + 'static>() -> Option<D> {
    let found = RUN.try_with(|run| run.request.get::<D>().cloned());
    found.ok().flatten()
}

/// Notes that the arguments were good and the logic is called.
pub(super) fn reached() {
    // The program may call its logic outside of a request too.
    RUN.try_with(|run| run.is_reached.store(true, Ordering::Relaxed))
        .unwrap_or_default();
}

/// Stands around each call, over HTTP and over MCP. The program that uses this code has one:
/// there it decides who may call what, and does what belongs to every call.
pub trait Host: Clone + Send + Sync + 'static {
    /// Whether the caller finds the tool in the list of tools. It is asked for nothing else:
    /// a tool that is not shown can still be called, and then [`Host::call`] refuses it.
    fn shows(
        &self,
        operation: &'static Operation,
        request: &Extensions,
    ) -> impl Future<Output = bool> + Send;

    /// Answers a call. [`Proceed::run`] does the work and gives its answer; before it nothing
    /// was looked at, neither the arguments nor the body. Whoever may not call gets an answer
    /// that is made here.
    ///
    /// It runs in a task of its own and comes to its end even when the caller is gone. What
    /// a layer has said of its task, such as a span of `tracing`, is not there: hand it on in
    /// the extensions.
    ///
    /// `request` is what the program has put into the extensions of the request. The logic
    /// finds by [`from_request`] what is handed on to [`Proceed::run`].
    fn call(
        &self,
        operation: &'static Operation,
        request: Extensions,
        proceed: Proceed<'_>,
    ) -> impl Future<Output = Response> + Send;

    /// Makes the answer to a call that got none from the logic, in the form of the contract.
    /// [`Proceed::run`] gives it back like any other.
    fn refuse(&self, operation: &'static Operation, refusal: Refusal) -> Response;
}

/// Why the logic gave no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The status that it has without a contract that says another.
    pub status: StatusCode,
    /// What is wrong: `request_validation_failed`, `malformed_request`, `malformed_parameter`,
    /// `unsupported_media_type`, `request_body_too_large`, or for a mistake of the program,
    /// such as a panic, `internal_error` or `generated_contract_error`.
    pub code: String,
    /// The arguments that are wrong, when it is known which. No value stands in them. A place
    /// is named as the caller knows it: `/query/limit` in a request, `/limit` for a tool.
    pub errors: Vec<InvalidParameter>,
}

impl Refusal {
    fn new(status: StatusCode, code: &str) -> Self {
        Self {
            status,
            code: code.to_owned(),
            errors: Vec::new(),
        }
    }

    fn internal() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
    }

    /// Reads the answer of openapi-to-rust, which did not get to the logic.
    async fn read(response: Response) -> Self {
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await;
        match serde_json::from_slice::<ProblemDetails>(&body.unwrap_or_default()) {
            Ok(problem) => Self {
                status,
                code: problem.code,
                errors: problem.errors,
            },
            Err(_) if status == StatusCode::NOT_FOUND => Self::new(status, "not_found"),
            Err(_) if status.is_client_error() => Self::new(status, "malformed_request"),
            Err(_) => Self::internal(),
        }
    }
}

/// The plain form of RFC 9457, for a contract that promises no other.
impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let mut problem = json!({
            "type": "about:blank",
            "title": self.status.canonical_reason().unwrap_or("Refused"),
            "status": self.status.as_u16(),
            "code": self.code,
        });
        if let (false, Some(problem)) = (self.errors.is_empty(), problem.as_object_mut()) {
            problem.insert("errors".to_owned(), json!(self.errors));
        }
        let kind = HeaderValue::from_static("application/problem+json");
        (self.status, [(CONTENT_TYPE, kind)], Json(problem)).into_response()
    }
}

type Answer<'a> = Pin<Box<dyn Future<Output = Response> + Send + 'a>>;

/// The rest of a call: its arguments, the defaults and the logic.
pub struct Proceed<'a>(&'a (dyn Fn(Extensions) -> Answer<'a> + Send + Sync));

impl fmt::Debug for Proceed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Proceed").finish_non_exhaustive()
    }
}

impl Proceed<'_> {
    /// Does it and gives the answer: that of the logic, or that of [`Host::refuse`] when the
    /// arguments are wrong or something panics. It can be run again, and then all of it is
    /// done from the beginning, with the same arguments.
    ///
    /// The logic finds what is in `request` by [`from_request`].
    pub async fn run(&self, request: Extensions) -> Response {
        (self.0)(request).await
    }
}

/// Runs the future to its end, or to its panic. A function that gives a future can panic
/// before it does, so it is called inside of this one.
async fn unless_it_panics<F: Future>(call: F) -> Option<F::Output> {
    let mut call = Box::pin(call);
    // What a panic leaves half done is dropped with the future, and nobody looks at it.
    poll_fn(
        move |context| match catch_unwind(AssertUnwindSafe(|| call.as_mut().poll(context))) {
            Ok(Poll::Ready(answer)) => Poll::Ready(Some(answer)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(_) => Poll::Ready(None),
        },
    )
    .await
}

/// Whether the host shows the tool.
pub(super) async fn is_shown<H: Host>(
    host: &H,
    operation: &'static Operation,
    request: &Extensions,
) -> bool {
    let shown = unless_it_panics(async { host.shows(operation, request).await }).await;
    shown.unwrap_or_default()
}

/// Has the host answer a call. `way` leads from the arguments to the answer of the logic.
pub(super) async fn answer<H: Host, F>(
    host: &H,
    operation: &'static Operation,
    request: Extensions,
    way: impl Fn() -> F + Send + Sync,
) -> Response
where
    F: Future<Output = Result<Response, Refusal>> + Send,
{
    let refuse = |refusal| {
        let refused = catch_unwind(AssertUnwindSafe(|| host.refuse(operation, refusal)));
        refused.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    };
    let once = |request: Extensions| -> Answer<'_> {
        let run = Run {
            request,
            is_reached: AtomicBool::new(false),
        };
        let way = &way;
        let call = RUN.scope(run, async move { way().await });
        Box::pin(async move {
            let answer = unless_it_panics(call).await;
            answer
                .unwrap_or_else(|| Err(Refusal::internal()))
                .unwrap_or_else(refuse)
        })
    };
    let call = async { host.call(operation, request, Proceed(&once)).await };
    let answer = unless_it_panics(call).await;
    answer.unwrap_or_else(|| refuse(Refusal::internal()))
}

/// The body of a request, read piece by piece as far as somebody asks for it. What was read
/// is kept, since a call can be run again.
struct Kept {
    coming: Option<BodyDataStream>,
    read: Vec<Bytes>,
    is_broken: bool,
}

impl Kept {
    /// The piece with this number, or nothing after the last one.
    async fn piece(&mut self, number: usize) -> Option<Result<Bytes, axum::Error>> {
        if let Some(piece) = self.read.get(number) {
            return Some(Ok(piece.clone()));
        }
        if let Some(coming) = &mut self.coming {
            match coming.next().await {
                Some(Ok(piece)) => {
                    self.read.push(piece.clone());
                    return Some(Ok(piece));
                }
                Some(Err(_)) => self.is_broken = true,
                None => {}
            }
            self.coming = None;
        }
        // One that broke off is not taken for a whole one by the next run either.
        let broken = || Err(axum::Error::new("the body broke off"));
        self.is_broken.then(broken)
    }
}

/// The body from its beginning.
fn again(kept: &Arc<Mutex<Kept>>) -> Body {
    let kept = Arc::clone(kept);
    // Two runs may read at the same time, so they take turns.
    Body::from_stream(unfold(0, move |number| {
        let kept = Arc::clone(&kept);
        async move {
            let piece = kept.lock().await.piece(number).await?;
            Some((piece, number.saturating_add(1)))
        }
    }))
}

/// Has the host answer a request.
pub(super) async fn enter<H: Host>(
    State((operation, host)): State<(&'static Operation, H)>,
    request: Request,
    next: Next,
) -> Response {
    let (mut parts, body) = request.into_parts();
    if parts.method == Method::HEAD {
        // A route for GET answers it too. The body is taken off outside, and here it says
        // why a call was refused.
        parts.method = Method::from_bytes(operation.method.as_bytes()).unwrap_or(Method::HEAD);
    }
    let kept = Arc::new(Mutex::new(Kept {
        coming: Some(body.into_data_stream()),
        read: Vec::new(),
        is_broken: false,
    }));
    // A caller who goes away takes the future of the request along. In a task of its own the
    // call comes to its end all the same, as over MCP.
    let call = tokio::spawn(async move {
        let way = || async {
            let request = Request::from_parts(parts.clone(), again(&kept));
            let response = next.clone().run(request).await;
            if RUN.with(|run| run.is_reached.load(Ordering::Relaxed)) {
                Ok(response)
            } else {
                Err(Refusal::read(response).await)
            }
        };
        answer(&host, operation, parts.extensions.clone(), way).await
    });
    let answer = call.await;
    answer.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
