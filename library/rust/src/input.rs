//! What was wrong with an input. The generated code holds it against the contract, and here it
//! is put into words.

use axum::{
    http::StatusCode,
    response::{IntoResponse as _, Response},
};

use crate::problem::{INTERNAL_ERROR, INVALID_INPUT, Problem};

/// The most characters of what is said: a name in it may be one that the caller made up.
const LONGEST_DETAIL: usize = 2000;

/// What is wrong with one value.
#[derive(Clone, Debug)]
pub struct Fault {
    /// Where it stands: `/bookId` over MCP, `/query/title` at an address.
    pub place: String,
    /// What is wrong. It never repeats the value.
    pub message: String,
}

/// The answer when the logic was not called, or broke. Everything that is wrong is told at once.
pub(crate) fn refused(status: StatusCode, faults: &[Fault]) -> Response {
    if !status.is_client_error() {
        return INTERNAL_ERROR.into_response();
    }
    if faults.is_empty() {
        return INVALID_INPUT.into_response();
    }
    let said = faults
        .iter()
        .map(|fault| match fault.place.trim_start_matches('/') {
            "" => format!("{}.", fault.message),
            place => format!("`{place}`: {}.", fault.message),
        });
    let said = said.collect::<Vec<_>>().join(" ");
    let detail: String = said.chars().take(LONGEST_DETAIL).collect();
    Problem {
        detail: detail.into(),
        ..INVALID_INPUT
    }
    .into_response()
}
