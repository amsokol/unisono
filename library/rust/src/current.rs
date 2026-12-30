//! The call that is being answered now, for the calls to neighbours that its answer needs.

use std::time::Instant;

use http::Extensions;

tokio::task_local! {
    static CURRENT: Call;
}

/// What is known of a call while it is answered. A task of its own answers none, and has nothing here.
#[derive(Clone, Default)]
pub(crate) struct Call {
    /// What the extensions know of it.
    pub(crate) known: Extensions,
    /// When its work is broken off.
    pub(crate) until: Option<Instant>,
}

/// Runs the answer of a call, which is known for so long.
pub(crate) async fn during<Answer: Future>(call: Call, answer: Answer) -> Answer::Output {
    CURRENT.scope(call, answer).await
}

pub(crate) fn current() -> Call {
    CURRENT.try_with(Clone::clone).unwrap_or_default()
}
