//! The errors that a method declares in its contract: `(unisono.problem.v1.problems)`.

use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use buffa::{Message as _, MessageName as _};
use connectrpc::{
    ConnectError, ErrorCode, ErrorDetail, Interceptor, Next, async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use connectrpc_types::google::rpc::ErrorInfo;
use tracing::error;

use crate::{Extension, Method, neighbour};

#[allow(
    warnings,
    clippy::all,
    clippy::pedantic,
    missing_docs,
    reason = "it is generated"
)]
mod generated {
    include!("generated/unisono.problem.v1.rs");
}

use generated::__buffa::ext::PROBLEMS;

/// Gives the error the name under which the contract declares it. Of an error of a neighbour the
/// code and the words stay, and nothing else.
#[must_use]
pub fn problem(name: &str, mut error: ConnectError) -> ConnectError {
    if neighbour::has_made(&error) {
        error = ConnectError::new(error.code, error.message.unwrap_or_default());
    }
    let info = ErrorInfo {
        reason: name.to_owned(),
        ..ErrorInfo::default()
    };
    error.with_detail(detail(&info))
}

/// The name under which a contract declares the error, when it has one.
#[must_use]
pub fn name(error: &ConnectError) -> Option<String> {
    find(error).map(|(_, info)| info.reason)
}

fn detail(info: &ErrorInfo) -> ErrorDetail {
    ErrorDetail {
        // The same in JSON, for a person who looks at the answer.
        debug: serde_json::to_value(info).ok(),
        ..ErrorDetail::from_message(ErrorInfo::FULL_NAME, info)
    }
}

/// The name of the error and whose it is, with its place among the details.
fn find(error: &ConnectError) -> Option<(usize, ErrorInfo)> {
    let mut details = error.details.iter().enumerate();
    details.find_map(|(place, detail)| {
        // Over gRPC the type has a prefix.
        if !detail.type_url.ends_with(ErrorInfo::FULL_NAME) {
            return None;
        }
        let value = detail.value.as_deref()?.trim_end_matches('=');
        let info = ErrorInfo::decode_from_slice(&STANDARD_NO_PAD.decode(value).ok()?);
        Some((place, info.ok()?))
    })
}

/// Lets only those names out that the method declares, and says of which service they are. An error
/// of a neighbour that the logic gives on goes out in other words: what it says, its details and its
/// headers, such as where to sign in, are for the program that has called the neighbour.
pub(crate) struct Problems;

impl Extension for Problems {
    fn options(&self) -> &'static [&'static str] {
        &["unisono.problem.v1.problems"]
    }
}

#[async_trait]
impl Interceptor for Problems {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let method = request.ctx.extensions().get::<Arc<Method>>().cloned();
        let mut answer = next.run(request).await;
        let Err(error) = &mut answer else {
            return answer;
        };
        if neighbour::has_made(error) {
            let (code, name) = (error.code.as_str(), name(error));
            error!(code, name, "the logic gave on an error of a neighbour");
            return Err(match error.code {
                ErrorCode::Unavailable => {
                    ConnectError::unavailable("Something that the method needs does not answer.")
                }
                ErrorCode::DeadlineExceeded => ConnectError::deadline_exceeded(
                    "Something that the method needs took too long.",
                ),
                _ => ConnectError::internal("Something that the method needs failed."),
            });
        }
        let Some((place, mut info)) = find(error) else {
            return answer;
        };
        // One that names a service already has come from it.
        let own = method.filter(|method| {
            info.domain.is_empty() && method.option(&PROBLEMS).contains(&info.reason)
        });
        let Some(method) = own else {
            error!(
                name = info.reason,
                of = info.domain,
                "the contract does not declare this problem"
            );
            return Err(ConnectError::internal(
                "The method failed in a way that its contract does not name.",
            ));
        };
        method.service().clone_into(&mut info.domain);
        error.details[place] = detail(&info);
        answer
    }
}
