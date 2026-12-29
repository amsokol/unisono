//! What carries out the options of the contracts.

use connectrpc::{ConnectError, Interceptor, RequestHead, async_trait};
use http::{Extensions, HeaderMap};

use crate::Method;

/// An interceptor of Connect that carries out options of its own.
///
/// A read whose caller hangs up is dropped at an `await`, and what `intercept_unary` does after the
/// work does not happen then. What has to happen all the same stands in a `Drop`.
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

    /// Adds headers to a call that goes out to a neighbour. The call that is answered with it is
    /// known by what the interceptors have put into its extensions.
    fn send(&self, answered: &Extensions, headers: &mut HeaderMap) {
        let _ = (answered, headers);
    }

    /// Hears that a call which this one has let pass goes no further: an extension further inside has
    /// refused it in its `intercept_head`, or there was no place for it. Such a call comes to no
    /// `intercept_unary`.
    async fn refused(&self, head: &RequestHead<'_>, error: &ConnectError) {
        let _ = (head, error);
    }
}
