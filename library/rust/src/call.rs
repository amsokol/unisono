//! How a call that was received is answered. It is the same whatever way the call came, over
//! HTTP, over MCP or from a neighbour: the extensions stand around it one inside of the other,
//! then the generated code checks the input and calls the logic.

use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use axum::{
    body::{Body, to_bytes},
    http::{Extensions, StatusCode, header::WWW_AUTHENTICATE},
    response::{IntoResponse as _, Response},
};
use tokio_util::task::TaskTracker;
use tracing::{Instrument as _, error, info, info_span};

use crate::{
    contract::Contract,
    current::Current,
    extension::{Answering, Extension, Next, Received},
    input::{Fault, refused},
    problem::INTERNAL_ERROR,
    request::Asked,
};

/// The framework around the calls of one component. The generated code hands every call to it.
#[derive(Clone)]
pub struct Host(Arc<Around>);

pub(crate) struct Around {
    pub(crate) component: &'static str,
    pub(crate) contract: Contract,
    pub(crate) extensions: Arc<[Arc<dyn Extension>]>,
    /// The calls that have begun, of all components.
    pub(crate) begun: TaskTracker,
}

/// The answer to a caller who has to show who they are, when the call came over MCP. The tool
/// can say it only in words, but a client looks for it in the answer to the request itself.
#[derive(Clone, Default)]
pub(crate) struct Challenge(Arc<Mutex<Option<Response>>>);

impl Challenge {
    pub(crate) fn take(&self) -> Option<Response> {
        let mut challenge = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        challenge.take()
    }

    /// Notes the answer when it is such a one.
    async fn note(&self, answer: Response) -> Response {
        if !answer.headers().contains_key(WWW_AUTHENTICATE) {
            return answer;
        }
        let (parts, body) = answer.into_parts();
        let body = to_bytes(body, usize::MAX).await.unwrap_or_default();
        let answer = || Response::from_parts(parts.clone(), Body::from(body.clone()));
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer());
        answer()
    }
}

impl Host {
    pub(crate) fn new(around: Around) -> Self {
        Self(Arc::new(around))
    }

    /// Answers a call. `rest` checks the input, calls the logic and makes the answer; it can be
    /// done again.
    pub async fn call<Rest>(
        &self,
        operation: &str,
        request: Extensions,
        rest: impl Fn(Extensions) -> Rest + Send + Sync,
    ) -> Response
    where
        Rest: Future<Output = Response> + Send,
    {
        let Around {
            component,
            contract,
            extensions,
            begun,
        } = &*self.0;
        let _begun = begun.token();
        let (Some(described), Some(asked)) =
            (contract.operation(operation), request.get::<Asked>())
        else {
            error!(operation, "a call came past the framework");
            return INTERNAL_ERROR.into_response();
        };
        let mut call = Received {
            operation: Some(Arc::clone(described)),
            headers: (*asked.headers).clone(),
            known: Extensions::new(),
            correlation_id: asked.correlation_id.clone(),
        };
        let logic = |known: Extensions| -> Answering<'_> {
            let current = Current::new(asked.clone(), known);
            let work = rest(request.clone());
            Box::pin(async move {
                let answer = Arc::clone(&current).during(work).await;
                let failure = current.take_failure();
                failure.map_or(answer, |failure| failure.answer())
            })
        };
        let next = Next {
            extensions,
            last: &logic,
        };
        // It names the call by itself, so that the log reads the same whether the caller is a
        // neighbour in this program or comes from outside.
        let correlation_id = &call.correlation_id;
        let span = info_span!(parent: None, "call", correlation_id, component, operation);
        async {
            let started = Instant::now();
            let answer = next.run(&mut call).await;
            let ms = started.elapsed().as_millis();
            info!(status = answer.status().as_u16(), ms, "called");
            match request.get::<Challenge>() {
                Some(challenge) => challenge.note(answer).await,
                None => answer,
            }
        }
        .instrument(span)
        .await
    }

    /// The answer to an input that is wrong, or to code that broke.
    #[must_use]
    pub fn refuse(&self, status: StatusCode, faults: &[Fault]) -> Response {
        refused(status, faults)
    }
}

impl fmt::Debug for Host {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Host")
            .field("component", &self.0.component)
            .finish_non_exhaustive()
    }
}
