// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The way from the arguments of each tool to the logic.

use axum::{http::StatusCode, response::IntoResponse};
use super::{
    Defaults, Logic, Operation, service::ServerApi as _,
    tools::{Answer, Arguments},
};

/// The name of the server.
pub(super) const NAME: &str = "Books";

/// The version of the server.
pub(super) const VERSION: &str = "1";

/// What the server says of itself.
pub(super) const INSTRUCTIONS: &str = "The books of the library, and how many copies of each stand on the shelf.";

/// By these numbers `tools.json` is known, with either end of its lines.
pub(super) const SUMS: [u128; 2] = [
    0x010f_4971_0636_6beb_1a16_7166_7b29_d38c, 0x5929_31d2_38fb_0d2c_90e8_9832_3946_3c85,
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
            "FindBooks" => self::find_books(logic, arguments).await,
            "GetBook" => self::get_book(logic, arguments).await,
            _ => Ok(StatusCode::NOT_FOUND.into_response()),
        }
    }
}

async fn find_books<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let title = arguments.take("title")?;
    Ok(logic.find_books(title).await.into_response())
}

async fn get_book<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let id = arguments.take("id")?;
    Ok(logic.get_book(id).await.into_response())
}
