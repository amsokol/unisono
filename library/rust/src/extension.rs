//! What carries out the options of the contracts.

use connectrpc::{ConnectError, Interceptor, RequestHead, async_trait};
use http::{Extensions, HeaderMap};

use crate::Method;

/// An interceptor of Connect that carries out options of its own.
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

    /// Hears that an extension further inside has refused a call in its `intercept_head`. Such a
    /// call comes to no `intercept_unary`, and this one has let it pass.
    async fn refused(&self, head: &RequestHead<'_>, error: &ConnectError) {
        let _ = (head, error);
    }
}
