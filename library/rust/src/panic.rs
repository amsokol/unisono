//! What a panic does. It is a mistake in the code, and it ends only the call in which it happened,
//! with an error like any other: the extensions see it, and so does whoever calls, over every
//! protocol.

use std::panic::{AssertUnwindSafe, set_hook};

use connectrpc::{
    ConnectError, Interceptor, Next, async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use futures_util::FutureExt as _;
use tracing::error;

#[cfg(not(panic = "unwind"))]
compile_error!(
    "a panic would stop the whole program: say `panic = \"unwind\"` in the profile, and see that no \
     variable such as CARGO_PROFILE_RELEASE_PANIC says something else"
);

/// Stands inside of the extensions.
pub(crate) struct Panics;

#[async_trait]
impl Interceptor for Panics {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        // After a panic the call is never touched again, so nobody sees what it left half done.
        let answer = AssertUnwindSafe(next.run(request)).catch_unwind().await;
        answer.unwrap_or_else(|_| Err(ConnectError::internal("The method broke.")))
    }
}

/// From now on a panic is a line of the log that says where it happened. Its message is left
/// out: it often quotes the value that the code stumbled over.
pub(crate) fn log_the_place() {
    set_hook(Box::new(|panic| {
        let place = panic.location().map(ToString::to_string);
        error!(place, "a panic, which is a mistake in the code");
    }));
}
