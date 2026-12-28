//! Errors that no component makes by itself. They look like those of a contract: their fields and
//! the codes of the first three stand in `calls.v1.smithy`.

use std::borrow::Cow;

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

/// An error that whoever calls is told, by the framework or by an extension.
#[derive(Clone, Debug)]
pub struct Problem {
    /// The status over HTTP.
    pub status: StatusCode,
    /// The name of the error, on which a program can rely.
    pub code: &'static str,
    /// What went wrong and what the caller can do next.
    pub detail: Cow<'static, str>,
}

impl Problem {
    /// An error that always says the same.
    #[must_use]
    pub const fn new(status: StatusCode, code: &'static str, detail: &'static str) -> Self {
        Self {
            status,
            code,
            detail: Cow::Borrowed(detail),
        }
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let body = Json(json!({ "code": self.code, "detail": self.detail }));
        (self.status, body).into_response()
    }
}

/// The input breaks a limit of the contract, or cannot be read.
pub(crate) const INVALID_INPUT: Problem = Problem::new(
    StatusCode::BAD_REQUEST,
    "INVALID_INPUT",
    "The call cannot be read, so nothing was done. Look at what it takes and send it again.",
);

/// The code broke.
pub(crate) const INTERNAL_ERROR: Problem = Problem::new(
    StatusCode::INTERNAL_SERVER_ERROR,
    "INTERNAL_ERROR",
    "Something broke inside. If it happens again, report it with the number of the call.",
);

/// A component that is needed for the answer gives none.
pub(crate) const NEIGHBOUR_UNAVAILABLE: Problem = Problem::new(
    StatusCode::SERVICE_UNAVAILABLE,
    "NEIGHBOUR_UNAVAILABLE",
    "A part of the program that is needed for this gives no answer now. Try again later.",
);

// The rest is in no contract: such a call never gets to an operation.

/// The body is longer than any call needs.
pub(crate) const TOO_LARGE: Problem = Problem::new(
    StatusCode::PAYLOAD_TOO_LARGE,
    "PAYLOAD_TOO_LARGE",
    "The body of a call may have up to 1 MB. Send less in one call.",
);

/// The body did not come in time.
pub(crate) const TOO_SLOW: Problem = Problem::new(
    StatusCode::REQUEST_TIMEOUT,
    "REQUEST_TIMEOUT",
    "The body of the call did not arrive in time, so nothing was done. Repeat the call.",
);

/// Something answers at this address, but not to this method.
pub(crate) const METHOD_NOT_ALLOWED: Problem = Problem::new(
    StatusCode::METHOD_NOT_ALLOWED,
    "METHOD_NOT_ALLOWED",
    "This address does not answer to this method. The header `Allow` names those that it answers to.",
);

/// Nothing answers at this address.
pub(crate) const NO_SUCH_ADDRESS: Problem = Problem::new(
    StatusCode::NOT_FOUND,
    "NO_SUCH_ADDRESS",
    "Nothing answers at this address.",
);
