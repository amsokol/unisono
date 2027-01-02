//! A method that answers with a stream: how it begins, and how it ends.

use std::{
    future::ready,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    task::{Context, Poll, ready},
};

use axum::body::Bytes;
use connectrpc::{
    CodecFormat, ConnectError, Dispatcher as _, EncodedBody, EncodedStream, Payload,
    RequestContext, Response,
    interceptor::{UnaryRequest, UnaryResponse, run_chain},
};
use futures_util::{FutureExt as _, Stream, StreamExt as _, stream};
use tokio::sync::oneshot;
use tokio_util::{sync::WaitForCancellationFutureOwned, task::TaskTracker};
use tracing::Span;

use crate::{
    Method,
    current::{self, Call},
    follow::{Along, End, Followers},
    places::{Place, PlaceToListen, Places},
    problem::as_declared,
    weight::too_heavy,
    work::{Work, broken},
};

/// How the stream of one call ends when its method does not say it.
#[derive(Default)]
pub(crate) struct Ending {
    /// To how many [publishers](crate::Publisher) the method listens.
    listens: AtomicUsize,
    why: OnceLock<ConnectError>,
    /// Counts what waits for a subscriber of this program, and is none for anybody else who listens.
    pub(crate) at_work: Option<TaskTracker>,
}

impl Ending {
    fn is(&self, why: ConnectError) {
        // Only the first one counts.
        let _ = self.why.set(why);
    }
}

/// That a method listens to one publisher.
pub(crate) struct Listens(Arc<Ending>);

impl Listens {
    pub(crate) fn of(stream: Arc<Ending>) -> Self {
        stream.listens.fetch_add(1, Relaxed);
        Self(stream)
    }

    /// Something is missing now, so nothing more of the stream goes out.
    pub(crate) fn misses(&self, why: ConnectError) {
        self.0.is(why);
    }
}

impl Drop for Listens {
    fn drop(&mut self) {
        self.0.listens.fetch_sub(1, Relaxed);
    }
}

pub(crate) fn stops() -> ConnectError {
    ConnectError::unavailable("The program stops. Ask again.")
}

impl Work {
    /// The extensions stand around the beginning of it: what one of them holds while the others work,
    /// such as a transaction, would else be held for days.
    pub(crate) async fn stream(
        self,
        path: String,
        mut call: RequestContext,
        input: Bytes,
        format: CodecFormat,
    ) -> Result<Response<EncodedStream>, ConnectError> {
        let until = call.deadline();
        let known = call.extensions_mut();
        let followers = known.remove::<Along>().unwrap_or_default();
        let followers = followers.take().until(until);
        let heard = known.remove::<Arc<Heard>>();
        let is_from_outside = known.remove::<Places>().is_some();
        // It is no call, and nobody waits for its end.
        known.remove::<Place>();
        let input = Payload::new(input, format);
        let place = match self.places.listens(is_from_outside) {
            Ok(_) if self.is_too_heavy(&call, &input) => Err(too_heavy()),
            place => place,
        };
        let place = match place {
            Ok(place) => place,
            Err(error) => return Err(self.goes_no_further(&call, followers, error).await),
        };
        let at_work = heard.is_some().then(|| self.places.messages());
        let ending = Arc::new(Ending {
            at_work,
            ..Ending::default()
        });
        call.extensions_mut().insert(Arc::clone(&ending));
        let method = call.extensions().get::<Arc<Method>>().cloned();
        // connect-rust watches over the time for its beginning, and the rest of it has none.
        let call = call.with_deadline(None);
        let known = call.extensions().clone();
        let known = Arc::new(Call { known, until: None });
        let streams = Mutex::new(None);
        let logic = |UnaryRequest { ctx, payload, .. }| {
            let (services, path, streams) = (&self.services, &path, &streams);
            async move {
                let answer = services.call_server_streaming(path, ctx, payload.encoded()?, format);
                let mut answer = answer.await?;
                let body = std::mem::replace(&mut answer.body, stream::empty().boxed());
                *streams.lock().unwrap_or_else(PoisonError::into_inner) = Some(body);
                let nothing = answer.map_body(|_| EncodedBody::from(Bytes::new()));
                Ok(UnaryResponse::from_encoded(nothing, format))
            }
        };
        let begins = run_chain(&self.around, UnaryRequest::from_parts(call, input), logic);
        let begins = AssertUnwindSafe(current::during(Call::clone(&known), begins));
        let begun = begins.catch_unwind().await;
        let begun = match begun.unwrap_or_else(|_| Err(broken())) {
            Ok(begun) => begun.into_encoded()?,
            Err(error) => {
                followers.ended(End::Failed(&error));
                return Err(error);
            }
        };
        let body = streams.into_inner().unwrap_or_else(PoisonError::into_inner);
        let streamed = Streamed {
            // An extension may have answered without the method.
            body: body.unwrap_or_else(|| stream::empty().boxed()),
            method,
            known,
            span: Span::current(),
            ending,
            stops: Box::pin(self.stops.cancelled_owned()),
            followers: Some(followers.until(None)),
            _place: place,
        };
        let body = match heard {
            Some(heard) => heard.takes(streamed),
            None => streamed.boxed(),
        };
        Ok(begun.map_body(|_| body))
    }
}

/// What a method streams, for as long as somebody listens.
struct Streamed {
    body: EncodedStream,
    method: Option<Arc<Method>>,
    known: Arc<Call>,
    span: Span,
    ending: Arc<Ending>,
    stops: Pin<Box<WaitForCancellationFutureOwned>>,
    /// They hear of its end once, and nobody is left behind it.
    followers: Option<Followers>,
    _place: PlaceToListen,
}

impl Streamed {
    /// Why it ends, though its method says nothing of it.
    fn is_over(&mut self, context: &mut Context<'_>) -> Option<Result<EncodedBody, ConnectError>> {
        // When the program stops, all to whom the method listens still give what was published.
        let listens = self.ending.listens.load(Relaxed) > 0;
        if !listens && self.stops.as_mut().poll(context).is_ready() {
            self.ending.is(stops());
        }
        Some(Err(self.ending.why.get()?.clone()))
    }

    fn asks(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<EncodedBody, ConnectError>>> {
        if let Some(why) = self.is_over(context) {
            return Poll::Ready(Some(why));
        }
        let body = &mut self.body;
        let asks = AssertUnwindSafe(|| body.poll_next_unpin(context));
        let asks = || self.span.in_scope(|| catch_unwind(asks));
        match current::within(&self.known, asks) {
            Ok(Poll::Ready(Some(one))) => {
                let declared = |error| as_declared(self.method.as_deref(), error);
                Poll::Ready(Some(one.map_err(declared)))
            }
            Ok(nothing) => {
                let why = self.is_over(context);
                why.map_or(nothing, |why| Poll::Ready(Some(why)))
            }
            Err(_) => Poll::Ready(Some(Err(ConnectError::internal("The method broke.")))),
        }
    }
}

impl Stream for Streamed {
    type Item = Result<EncodedBody, ConnectError>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.followers.is_none() {
            return Poll::Ready(None);
        }
        let next = ready!(this.asks(context));
        let how = match &next {
            Some(Ok(_)) => return Poll::Ready(next),
            Some(Err(error)) => End::Failed(error),
            None => End::Answered,
        };
        if let Some(followers) = this.followers.take() {
            followers.ended(how);
        }
        // It listens no more, though whoever has asked may keep this for a while.
        this.body = stream::empty().boxed();
        Poll::Ready(next)
    }
}

/// Where a subscription of the same program gets the stream as the method makes it. connect-rust would pack
/// each message into an envelope and read it again, and that is twice the time of all the rest.
#[derive(Default)]
pub(crate) struct Heard(Mutex<Option<Own>>);

/// The stream, for the one who has subscribed.
pub(crate) struct Own {
    body: Streamed,
    says: Option<oneshot::Sender<ConnectError>>,
}

impl Heard {
    /// Takes the stream, and gives what goes by connect-rust in its place: nothing, and then its end.
    fn takes(&self, body: Streamed) -> EncodedStream {
        let (says, said) = oneshot::channel();
        *self.own() = Some(Own {
            body,
            says: Some(says),
        });
        let why = said.map(|said| said.ok().map(Err));
        stream::once(why).filter_map(ready).boxed()
    }

    /// Gives it once, and none when the method has refused it.
    pub(crate) fn take(&self) -> Option<Own> {
        self.own().take()
    }

    fn own(&self) -> MutexGuard<'_, Option<Own>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Own {
    pub(crate) async fn next(&mut self) -> Option<Bytes> {
        match self.body.next().await {
            Some(Ok(one)) => Some(one.into_contiguous()),
            end => {
                if let (Some(says), Some(Err(why))) = (self.says.take(), end) {
                    // Whoever has subscribed looks there next.
                    let _ = says.send(why);
                }
                None
            }
        }
    }
}
