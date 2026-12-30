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

/// Does this work with one more thing known of the call that it belongs to. An extension reads it when
/// the work calls a neighbour: it stands in what [`Extension::send`](crate::Extension::send) and
/// [`Extension::follow_out`](crate::Extension::follow_out) get of the call that is answered.
///
/// Work in a task of its own, such as a job of the night, belongs to no call, and nothing else is
/// known there. A task that this work begins knows nothing of it.
pub async fn knowing<Known, Work>(known: Known, work: Work) -> Work::Output
where
    Known: Clone + Send + Sync + 'static,
    Work: Future,
{
    let mut call = current();
    call.known.insert(known);
    during(call, work).await
}

pub(crate) fn current() -> Call {
    CURRENT.try_with(Clone::clone).unwrap_or_default()
}
