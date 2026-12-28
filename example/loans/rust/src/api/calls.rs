// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The way from the arguments of each tool to the logic.

use axum::{http::StatusCode, response::IntoResponse};
use super::{
    Defaults, Logic, Operation, service::ServerApi as _,
    tools::{Answer, Arguments},
};

/// The name of the server.
pub(super) const NAME: &str = "Loans";

/// The version of the server.
pub(super) const VERSION: &str = "1";

/// What the server says of itself.
pub(super) const INSTRUCTIONS: &str = "Who has which book of the library, and until when.";

/// By these numbers `tools.json` is known, with either end of its lines.
pub(super) const SUMS: [u128; 2] = [
    0x0981_b312_457a_b5b4_0e2a_5fdd_4ff8_851a, 0xa1a6_10f5_2359_c4f7_a637_437e_fc4c_7d80,
];

/// The way to the logic. The functions beside it have the names of the operations.
pub(super) struct Calls;

impl Calls {
    /// Calls the logic with arguments that were checked.
    pub(super) async fn run<T: Logic>(
        logic: &Defaults<T>,
        operation: &Operation,
        arguments: Arguments,
    ) -> Answer {
        match operation.id {
            "ListLoans" => self::list_loans(logic, arguments).await,
            "LendBook" => self::lend_book(logic, arguments).await,
            _ => Ok(StatusCode::NOT_FOUND.into_response()),
        }
    }
}

async fn list_loans<T: Logic>(logic: &Defaults<T>, _: Arguments) -> Answer {
    Ok(logic.list_loans().await.into_response())
}

async fn lend_book<T: Logic>(logic: &Defaults<T>, arguments: Arguments) -> Answer {
    let body = arguments.rest()?;
    Ok(logic.lend_book(body).await.into_response())
}
