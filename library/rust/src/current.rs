//! The call that a task answers now. The logic gets nothing of it as an argument: what an
//! extension has found out it asks for here, and a call to a neighbour takes along what has to
//! go on.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::http::Extensions;

use crate::{failure::Failure, request::Asked};

pub(crate) struct Current {
    pub(crate) asked: Asked,
    pub(crate) known: Extensions,
    /// Why the logic gave no answer.
    failure: Mutex<Option<Failure>>,
}

tokio::task_local! {
    static CURRENT: Arc<Current>;
}

impl Current {
    pub(crate) fn new(asked: Asked, known: Extensions) -> Arc<Self> {
        Arc::new(Self {
            asked,
            known,
            failure: Mutex::default(),
        })
    }

    /// Does the work as a part of this call.
    pub(crate) async fn during<Work: Future>(self: Arc<Self>, work: Work) -> Work::Output {
        CURRENT.scope(self, work).await
    }

    pub(crate) fn failed(&self, failure: Failure) {
        *self.failure() = Some(failure);
    }

    pub(crate) fn take_failure(&self) -> Option<Failure> {
        self.failure().take()
    }

    /// Nothing breaks while it is locked, so what is in it is whole.
    fn failure(&self) -> MutexGuard<'_, Option<Failure>> {
        self.failure.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Nothing outside of a call, and in a task that was started from one.
pub(crate) fn current() -> Option<Arc<Current>> {
    CURRENT.try_with(Arc::clone).ok()
}

/// What an extension has found out about the call that is answered now, such as who makes it.
/// Nothing outside of a call, and in a task of its own.
#[must_use]
pub fn known<Found: Clone + Send + Sync + 'static>() -> Option<Found> {
    current()?.known.get().cloned()
}

/// The number of the call that is answered now.
#[must_use]
pub fn correlation_id() -> Option<String> {
    Some(current()?.asked.correlation_id.clone())
}
