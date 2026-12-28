//! What stands around every call and belongs to no component: the check of who calls, a
//! journal, a limit. An extension is a file in Smithy with its marks and errors, and code that
//! answers for them. Those of the framework and those of an application are made the same way.

use std::{fmt, pin::Pin, sync::Arc};

use async_trait::async_trait;
use axum::{
    Router,
    http::{Extensions, HeaderMap},
    response::Response,
};

use crate::{
    contract::Operation,
    neighbour::{Answer, Unavailable},
};

/// An extension. Each of its functions does nothing unless it is written.
#[async_trait]
pub trait Extension: Send + Sync + 'static {
    /// The marks of a contract that it answers for, as the document has them: `x-journaled` for
    /// `@journaled`. A way to sign in counts as one, under its name in `securitySchemes`. A mark
    /// that nobody answers for keeps the program from starting.
    fn marks(&self) -> &'static [&'static str] {
        &[]
    }

    /// Looks at an operation when the program starts, at each one once.
    ///
    /// # Errors
    ///
    /// What is wrong with its marks. Then the program does not start.
    fn read(&self, _operation: &Operation) -> Result<(), String> {
        Ok(())
    }

    /// Addresses of its own beside those of the components, where everybody can call them.
    fn routes(&self) -> Router {
        Router::new()
    }

    /// Stands around a call that was received. [`Next::run`] does the rest of it: the
    /// extensions after this one, then the check of the input, then the logic. Whoever must not
    /// call gets an answer that is made here, and the rest is never done.
    async fn received(&self, call: &mut Received, next: Next<'_>) -> Response {
        next.run(call).await
    }

    /// Stands around a call that a component sends to another one.
    async fn sent(&self, call: &mut Sent, next: NextSent<'_>) -> Result<Answer, Unavailable> {
        next.run(call).await
    }
}

/// A call that was received.
pub struct Received {
    /// The operation, or nothing when an agent asks what there is and calls none yet.
    pub operation: Option<Arc<Operation>>,
    /// The headers of the request.
    pub headers: HeaderMap,
    /// What is known of the call, such as who makes it. An extension puts in what it has found
    /// out, and those around it, the logic and the calls to neighbours find it here.
    pub known: Extensions,
    /// The number by which the call is found in the logs of all programs that it goes through.
    pub correlation_id: String,
}

/// A call that a component sends to a neighbour.
pub struct Sent {
    /// The neighbour.
    pub component: &'static str,
    /// The operation of it.
    pub operation: &'static str,
    /// The headers of the request.
    pub headers: HeaderMap,
    /// What is known of the call that the component answers now. Empty when it answers none.
    pub known: Extensions,
}

impl fmt::Debug for Received {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The headers may hold what no log may.
        formatter
            .debug_struct("Received")
            .field("operation", &self.operation)
            .field("correlation_id", &self.correlation_id)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Sent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Sent")
            .field("component", &self.component)
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

pub(crate) type Answering<'a> = Pin<Box<dyn Future<Output = Response> + Send + 'a>>;
pub(crate) type Sending<'a> =
    Pin<Box<dyn Future<Output = Result<Answer, Unavailable>> + Send + 'a>>;

/// What is left of a call that was received.
#[derive(Clone, Copy)]
pub struct Next<'a> {
    pub(crate) extensions: &'a [Arc<dyn Extension>],
    pub(crate) last: &'a (dyn Fn(Extensions) -> Answering<'a> + Send + Sync),
}

impl Next<'_> {
    /// Does it and gives the answer. A copy of this can do it once more, from the beginning and
    /// with the same input.
    pub async fn run(self, call: &mut Received) -> Response {
        match self.extensions.split_first() {
            Some((first, extensions)) => first.received(call, Next { extensions, ..self }).await,
            None => (self.last)(call.known.clone()).await,
        }
    }
}

/// What is left of a call to a neighbour.
#[derive(Clone, Copy)]
pub struct NextSent<'a> {
    pub(crate) extensions: &'a [Arc<dyn Extension>],
    pub(crate) last: &'a (dyn Fn(HeaderMap) -> Sending<'a> + Send + Sync),
}

impl NextSent<'_> {
    /// Does it and gives the answer. A copy of this can do it once more.
    ///
    /// # Errors
    ///
    /// When the neighbour gives no answer.
    pub async fn run(self, call: &mut Sent) -> Result<Answer, Unavailable> {
        match self.extensions.split_first() {
            Some((first, extensions)) => first.sent(call, NextSent { extensions, ..self }).await,
            None => (self.last)(call.headers.clone()).await,
        }
    }
}

impl fmt::Debug for Next<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Next").finish_non_exhaustive()
    }
}

impl fmt::Debug for NextSent<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("NextSent").finish_non_exhaustive()
    }
}
