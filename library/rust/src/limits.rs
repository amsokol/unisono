//! The limits that a contract sets for the fields. The logic never sees an input that breaks one,
//! and nobody gets an answer that does.

use std::{fmt, sync::Arc};

use buffa::{Message, MessageName as _};
use connectrpc::{
    ConnectError, ErrorDetail, Interceptor, JsonDeserialize, JsonSerialize, Next, Payload,
    async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use protovalidate_buffa::{Validate, ValidationError, proto::Violations};
use tracing::error;

use crate::Method;

/// The limits of a method: those of its input and those of its answer.
#[derive(Clone, Copy)]
pub struct Limits {
    pub(crate) path: &'static str,
    input: Check,
    answer: Check,
}

type Check = fn(&Payload) -> Result<(), Broken>;

enum Broken {
    /// It is no such message at all.
    Unreadable(ConnectError),
    Limit(ValidationError),
}

impl Limits {
    /// The limits of a method that takes and gives these messages.
    #[must_use]
    pub const fn of<Input, Answer>(path: &'static str) -> Self
    where
        Input: Message + JsonSerialize + JsonDeserialize + Validate + 'static,
        Answer: Message + JsonSerialize + JsonDeserialize + Validate + 'static,
    {
        Self {
            path,
            input: check::<Input>,
            answer: check::<Answer>,
        }
    }
}

impl fmt::Debug for Limits {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Limits").field(&self.path).finish()
    }
}

fn check<Checked>(payload: &Payload) -> Result<(), Broken>
where
    Checked: Message + JsonSerialize + JsonDeserialize + Validate + 'static,
{
    let message: &Checked = payload.message().map_err(Broken::Unreadable)?;
    message.validate().map_err(Broken::Limit)
}

/// Stands next to the logic.
pub(crate) struct KeepLimits;

#[async_trait]
impl Interceptor for KeepLimits {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let method = request.ctx.extensions().get::<Arc<Method>>().cloned();
        let method = method.ok_or_else(|| ConnectError::internal("The method is not known."))?;
        (method.limits.input)(&request.payload).map_err(wrong_input)?;
        let answer = next.run(request).await?;
        match (method.limits.answer)(&answer.body) {
            Ok(()) => Ok(answer),
            Err(broken) => {
                let why = match broken {
                    Broken::Unreadable(error) => error.to_string(),
                    Broken::Limit(error) => says(&error),
                };
                error!(method = method.path, why, "an answer breaks the contract");
                Err(ConnectError::internal("The answer breaks the contract."))
            }
        }
    }
}

fn wrong_input(broken: Broken) -> ConnectError {
    match broken {
        Broken::Unreadable(error) => error,
        Broken::Limit(error) if error.violations.is_empty() => {
            ConnectError::internal("The input could not be checked.").with_source(error)
        }
        Broken::Limit(error) => ConnectError::invalid_argument(says(&error)).with_detail(
            ErrorDetail::from_message(Violations::FULL_NAME, &error.to_proto()),
        ),
    }
}

fn says(error: &ValidationError) -> String {
    let violations = error.violations.iter();
    let texts = violations.map(|one| format!("{}: {}", one.field, one.message));
    texts.collect::<Vec<_>>().join("; ")
}
