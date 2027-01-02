//! The work of a call, and what becomes of it when nobody waits for the answer any more.
//!
//! Connect stops a call by dropping it, at whatever `await` it is. That is right for a method that
//! only reads. One that changes something would stay half done, so its work runs beside the call.

use std::{
    future::ready,
    panic::AssertUnwindSafe,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::body::Bytes;
use connectrpc::{
    CodecFormat, ConnectError, Dispatcher, EncodedResponse, IdempotencyLevel, Interceptor,
    MethodDescriptor, Payload, RequestContext, RequestHead, Response, Router,
    dispatcher::{RequestStream, StreamingResult, UnaryResult},
    interceptor::{UnaryRequest, UnaryResponse, run_chain},
};
use futures_util::FutureExt as _;
use tokio::time::timeout_at;
use tokio_util::sync::CancellationToken;
use tracing::Instrument as _;

use crate::{
    Extension, Method,
    current::{self, Call},
    follow::{Along, End, Followers},
    places::{Places, too_late},
    program::refused,
    weight::too_heavy,
};

/// Services with the interceptors that stand around their methods.
#[derive(Clone)]
pub(crate) struct Work {
    pub(crate) services: Arc<Router>,
    pub(crate) around: Arc<[Arc<dyn Interceptor>]>,
    /// Those of them that hear of a call that is refused here.
    pub(crate) extensions: Arc<[Arc<dyn Extension>]>,
    /// How long a call may take when whoever calls does not say it.
    pub(crate) usually: Duration,
    /// How many bytes the parts of its message may take in the memory.
    pub(crate) parts: usize,
    /// Those of the program.
    pub(crate) places: Places,
    /// Told when the streams end with the program.
    pub(crate) stops: CancellationToken,
}

impl Work {
    async fn answer(
        self,
        path: String,
        call: RequestContext,
        input: Payload,
        format: CodecFormat,
    ) -> Result<EncodedResponse, ConnectError> {
        let known = Call {
            known: call.extensions().clone(),
            until: call.deadline(),
        };
        let logic = |UnaryRequest { ctx, payload, .. }| {
            let answer = self.services.call_unary(&path, ctx, payload, format);
            async move { Ok(UnaryResponse::from_encoded(answer.await?, format)) }
        };
        let answer = run_chain(&self.around, UnaryRequest::from_parts(call, input), logic);
        let answer = current::during(known, answer).await?;
        Ok(Response {
            body: answer.body.encoded_as(format)?.into(),
            headers: answer.headers,
            trailers: answer.trailers,
            compress: answer.compress,
        })
    }

    /// The call has arrived as a whole. It is dropped when whoever calls hangs up or waits no longer,
    /// and until its work begins nothing has been done.
    async fn carry_out(
        self,
        path: String,
        mut call: RequestContext,
        input: Payload,
        format: CodecFormat,
    ) -> Result<EncodedResponse, ConnectError> {
        // From here on the work knows best how the call ends.
        let followers = call.extensions_mut().remove::<Along>().unwrap_or_default();
        let followers = followers.take().until(call.deadline());
        let time = match begin(&mut call, self.usually).await {
            // An extension may read the message before the logic does.
            Ok(_) if self.is_too_heavy(&call, &input) => Err(too_heavy()),
            begun => begun,
        };
        let time = match time {
            Ok(time) => time,
            Err(error) => return Err(self.goes_no_further(&call, followers, error).await),
        };
        let hung_up = CancellationToken::new();
        call.extensions_mut().insert(hung_up.clone());
        // It tells the logic when this is dropped.
        let waits = hung_up.drop_guard();
        let only_reads = call
            .spec()
            .is_some_and(|spec| spec.idempotency_level == IdempotencyLevel::NoSideEffects);
        if only_reads {
            let answer = self.answer(path, call, input, format).await;
            waits.disarm();
            followers.ended(End::from(&answer));
            return answer;
        }
        // Whoever calls says how long they wait, and not how long the work may take.
        let until = Instant::now() + time.max(self.usually);
        let call = call.with_deadline(Some(until));
        let work = timeout_at(until.into(), self.answer(path, call, input, format));
        // They go along with it: nobody else learns how it ends when the caller has gone.
        let work = async {
            let answer = match AssertUnwindSafe(work).catch_unwind().await {
                Ok(Ok(answer)) => answer,
                Ok(Err(_)) => Err(ConnectError::deadline_exceeded(
                    "The work took too long and was broken off.",
                )),
                // An extension has panicked, and the log says where.
                Err(_) => Err(broken()),
            };
            followers.ended(End::from(&answer));
            answer
        };
        let answer = tokio::spawn(work.in_current_span()).await;
        waits.disarm();
        answer.unwrap_or_else(|_| Err(broken()))
    }
}

impl Work {
    pub(crate) fn is_too_heavy(&self, call: &RequestContext, input: &Payload) -> bool {
        let method = call.extensions().get::<Arc<Method>>();
        method.is_some_and(|method| (method.limits.input_exceeds)(input, self.parts))
    }
}

impl Work {
    /// Tells the extensions of a call that they have let pass, and that is refused here.
    pub(crate) async fn goes_no_further(
        &self,
        call: &RequestContext,
        followers: Followers,
        error: ConnectError,
    ) -> ConnectError {
        let mut known = call.extensions().clone();
        let at = call.path().unwrap_or_default();
        let head = RequestHead::new(at, call.headers(), &mut known);
        let head = head.with_spec(call.spec());
        let until = call.deadline();
        let until = until.unwrap_or_else(|| Instant::now() + self.usually);
        refused(self.extensions.iter(), &head, until, &error).await;
        followers.ended(End::Failed(&error));
        error
    }
}

/// What whoever calls hears when an extension has panicked.
pub(crate) fn broken() -> ConnectError {
    ConnectError::internal("The call broke.")
}

/// Gives the call its place, and tells how much of its time is left.
async fn begin(call: &mut RequestContext, usually: Duration) -> Result<Duration, ConnectError> {
    // One from inside of the program, or over MCP, has its place already.
    if let Some(places) = call.extensions_mut().remove::<Places>() {
        let until = call.deadline();
        let until = until.unwrap_or_else(|| Instant::now() + usually);
        let place = places.take(until).await?;
        call.extensions_mut().insert(place);
    }
    match call.time_remaining().unwrap_or(usually) {
        Duration::ZERO => Err(too_late()),
        left => Ok(left),
    }
}

impl Dispatcher for Work {
    fn lookup(&self, path: &str) -> Option<MethodDescriptor> {
        self.services.lookup(path)
    }

    fn call_unary(
        &self,
        path: &str,
        call: RequestContext,
        input: Payload,
        format: CodecFormat,
    ) -> UnaryResult {
        Box::pin(self.clone().carry_out(path.to_owned(), call, input, format))
    }

    fn call_server_streaming(
        &self,
        path: &str,
        call: RequestContext,
        input: Bytes,
        format: CodecFormat,
    ) -> StreamingResult {
        Box::pin(self.clone().stream(path.to_owned(), call, input, format))
    }

    fn call_client_streaming(
        &self,
        _: &str,
        _: RequestContext,
        _: RequestStream,
        _: CodecFormat,
    ) -> UnaryResult {
        Box::pin(ready(Err(no_stream())))
    }

    fn call_bidi_streaming(
        &self,
        _: &str,
        _: RequestContext,
        _: RequestStream,
        _: CodecFormat,
    ) -> StreamingResult {
        Box::pin(ready(Err(no_stream())))
    }
}

fn no_stream() -> ConnectError {
    ConnectError::unimplemented("No method takes a stream.")
}
