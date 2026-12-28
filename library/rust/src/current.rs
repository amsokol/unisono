//! The call that is being answered now, for the calls to neighbours that its answer needs.

use http::Extensions;

tokio::task_local! {
    static CURRENT: Extensions;
}

/// Runs the answer of a call. What the extensions know of the call is known for so long.
pub(crate) async fn during<Answer: Future>(call: Extensions, answer: Answer) -> Answer::Output {
    CURRENT.scope(call, answer).await
}

/// What the extensions know of the current call, and nothing when there is none.
pub(crate) fn current() -> Extensions {
    CURRENT.try_with(Clone::clone).unwrap_or_default()
}
