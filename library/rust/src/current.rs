//! The call that is being answered now, for the calls to neighbours that its answer needs.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use http::Extensions;
use tokio::time::{error::Elapsed, timeout};

tokio::task_local! {
    static CURRENT: Arc<Call>;
}

/// What is known of a call while it is answered. A task of its own answers none, and has nothing here.
#[derive(Clone, Default)]
pub(crate) struct Call {
    /// What the extensions know of it.
    pub(crate) known: Extensions,
    /// When its work is broken off.
    pub(crate) until: Option<Instant>,
}

/// Polls a part of it, such as the next message of a stream.
pub(crate) fn within<Answer>(call: &Arc<Call>, poll: impl FnOnce() -> Answer) -> Answer {
    CURRENT.sync_scope(Arc::clone(call), poll)
}

/// Runs the answer of a call, which is known for so long.
pub(crate) async fn during<Answer: Future>(call: Call, answer: Answer) -> Answer::Output {
    CURRENT.scope(Arc::new(call), answer).await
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

/// Does this work for the call that it is begun in, but with so much time of its own. So an answer that
/// other calls wait for too, which an extension asks for once and gives to all of them, does not depend on
/// how long the first of them waits. All else that is known of the call stays, also when a task of its own
/// does the work.
///
/// Only the extensions of this repository need it until now, so it is no part of the interface.
///
/// # Errors
///
/// When the time is over. The work is dropped then, and a neighbour that it asks knows how long it has.
#[doc(hidden)]
pub fn unhurried<Work: Future>(
    time: Duration,
    work: Work,
) -> impl Future<Output = Result<Work::Output, Elapsed>> {
    let call = current();
    async move {
        let until = Some(Instant::now() + time);
        timeout(time, during(Call { until, ..call }, work)).await
    }
}

pub(crate) fn current() -> Call {
    CURRENT
        .try_with(|call| Call::clone(call))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use http::Extensions;

    use super::{Call, current, during, unhurried};

    /// One answer for several calls is asked for in a task of its own, or ends with the first of them.
    #[tokio::test]
    async fn a_task_works_in_a_time_of_its_own_for_the_call_that_began_it() {
        const ITS_OWN: Duration = Duration::from_secs(60);
        let mut known = Extensions::new();
        known.insert("anna");
        let call = Call {
            known,
            until: Some(Instant::now()),
        };
        let works = async {
            let whose = || async { (current().known.get().copied(), current().until) };
            tokio::spawn(unhurried(ITS_OWN, whose())).await
        };
        let (whose, until) = during(call, works).await.unwrap().unwrap();
        assert_eq!(whose, Some("anna"));
        let has = until.unwrap().saturating_duration_since(Instant::now());
        assert!(has > ITS_OWN / 2 && has <= ITS_OWN, "{has:?}");
    }
}
