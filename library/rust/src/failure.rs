//! Why the logic could not answer.

use std::{error::Error, fmt, iter::successors, panic::resume_unwind};

use axum::response::{IntoResponse as _, Response};
use tracing::{error, warn};

use crate::{
    current::current,
    neighbour::Unavailable,
    problem::{INTERNAL_ERROR, NEIGHBOUR_UNAVAILABLE},
};

/// Why the logic could not answer: a neighbour, a library, a mistake in the code. Whoever calls
/// learns only that something broke, or that a neighbour gives no answer; the rest is in the
/// log. An error of the contract is no failure but an answer.
#[derive(Debug)]
pub struct Failure(Box<dyn Error + Send + Sync>);

impl<E: Error + Send + Sync + 'static> From<E> for Failure {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl Failure {
    /// The errors behind it, itself first.
    fn causes(&self) -> impl Iterator<Item = &(dyn Error + 'static)> {
        let first: &(dyn Error + 'static) = &*self.0;
        successors(Some(first), |&error| error.source())
    }

    /// The answer in place of the logic.
    pub(crate) fn answer(&self) -> Response {
        if self.causes().any(<dyn Error>::is::<Unavailable>) {
            warn!(why = self.to_string(), "a neighbour gave no answer");
            NEIGHBOUR_UNAVAILABLE.into_response()
        } else {
            error!(why = self.to_string(), "the logic failed");
            INTERNAL_ERROR.into_response()
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A library quotes a value that it cannot read, and the log must not.
        if self.causes().any(<dyn Error>::is::<serde_json::Error>) {
            return formatter.write_str("a value in JSON cannot be read");
        }
        fmt::Display::fmt(&self.0, formatter)
    }
}

/// The answer of an operation. A function of the logic consists of this, so that `?` works in
/// it. After a failure nothing comes back from here, and the framework answers.
pub async fn answer<Answer>(logic: impl Future<Output = Result<Answer, Failure>>) -> Answer {
    match logic.await {
        Ok(answer) => answer,
        Err(failure) => {
            if let Some(current) = current() {
                current.failed(failure);
            } else {
                error!(
                    why = failure.to_string(),
                    "the logic failed outside of a call"
                );
            }
            // The generated code ends a call whose logic goes like this, as after a panic.
            resume_unwind(Box::new("the logic failed"))
        }
    }
}
