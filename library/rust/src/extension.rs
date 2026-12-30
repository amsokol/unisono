//! What carries out the options of the contracts.

use connectrpc::{ConnectError, Interceptor, RequestHead, async_trait};
use http::{Extensions, HeaderMap};

use crate::{Follow, Method, Outgoing};

/// An interceptor of Connect that carries out options of its own.
///
/// A read whose caller hangs up is dropped at an `await`, and what `intercept_unary` does after the
/// work does not happen then. What has to happen all the same is done by whoever
/// [follows](Extension::follow) the call.
///
/// `intercept_head` runs also for the address of MCP, with its path. Among the extensions of the
/// call there is then no [`Method`] but [`Open`](crate::Open): a tool that is called comes after
/// it as a call of its method.
#[async_trait]
pub trait Extension: Interceptor {
    /// The full names of the options that it carries out.
    fn options(&self) -> &'static [&'static str] {
        &[]
    }

    /// Looks at each method when the program starts.
    ///
    /// # Errors
    ///
    /// What is wrong, when the contract does not say of the method what it has to.
    fn check(&self, method: &Method) -> Result<(), String> {
        let _ = method;
        Ok(())
    }

    /// Begins to follow a call that has come, before any `intercept_head`, and hears of its end
    /// whatever becomes of it: refused, broken off before its work, or carried to its end though
    /// nobody waits any more. The first of the extensions begins first and hears last. It is asked
    /// also for the address of MCP, as `intercept_head` is, and the extensions of the call hold
    /// there the verb of HTTP too.
    fn follow(&self, head: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
        let _ = head;
        None
    }

    /// Begins to follow a call that goes out to a neighbour, before `send` of any extension.
    fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
        let _ = call;
        None
    }

    /// Adds headers to a call that goes out to a neighbour. The call that is answered with it is
    /// known by what the interceptors have put into its extensions, and by what
    /// [`knowing`](crate::knowing) adds. When something has to be fetched for it, the time for that is
    /// a part of the time of the call.
    ///
    /// # Errors
    ///
    /// When it cannot be added. The call does not go out, and whoever made it gets this error as one
    /// of the way to the neighbour.
    async fn send(
        &self,
        answered: &Extensions,
        headers: &mut HeaderMap,
    ) -> Result<(), ConnectError> {
        let _ = (answered, headers);
        Ok(())
    }

    /// Hears that a call which this one has let pass goes no further: an extension further inside has
    /// refused it in its `intercept_head`, or there was no place for it. Such a call comes to no
    /// `intercept_unary`.
    async fn refused(&self, head: &RequestHead<'_>, error: &ConnectError) {
        let _ = (head, error);
    }
}
