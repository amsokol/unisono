//! What becomes of a panic in code that is not ours.

use std::panic::AssertUnwindSafe;

use connectrpc::{ConnectError, ErrorCode};
use futures_util::FutureExt as _;

/// Makes an error of a panic, without its words. Left alone it would end the task that answers the
/// message: an older rmcp says nothing then, and whoever asks waits for ever. A newer one answers
/// with an error of the protocol, which an agent need not be shown.
pub async fn whole<Answer>(
    work: impl Future<Output = Result<Answer, ConnectError>>,
) -> Result<Answer, ConnectError> {
    let done = AssertUnwindSafe(work).catch_unwind().await;
    done.unwrap_or_else(|_| Err(ConnectError::new(ErrorCode::Internal, "")))
}
