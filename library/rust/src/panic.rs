//! What a panic does. It is a mistake in the code, and it ends only the call in which it
//! happened: what one caller sends must not stop the program for all.

use std::{
    future::poll_fn,
    panic::{AssertUnwindSafe, catch_unwind, set_hook},
    pin::pin,
    task::Poll,
};

use tracing::error;

#[cfg(not(panic = "unwind"))]
compile_error!(
    "a panic would stop the whole program: say `panic = \"unwind\"` in the profile, and nothing else in `CARGO_PROFILE_RELEASE_PANIC`"
);

/// Does the work. Nothing comes back when it panicked, and then it is never touched again, so
/// nobody sees what it left half done.
pub(crate) async fn caught<F: Future>(work: F) -> Option<F::Output> {
    let mut work = pin!(work);
    poll_fn(
        |context| match catch_unwind(AssertUnwindSafe(|| work.as_mut().poll(context))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(output)) => Poll::Ready(Some(output)),
            Err(_) => Poll::Ready(None),
        },
    )
    .await
}

/// From now on a panic is a line of the log that says where it happened. Its message is left
/// out: it often quotes the value that the code stumbled over.
pub(crate) fn log_the_place() {
    set_hook(Box::new(|panic| {
        let place = panic.location().map(ToString::to_string);
        error!(place, "a panic, which is a mistake in the code");
    }));
}
