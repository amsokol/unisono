// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The way from the arguments of each tool to the logic.

use axum::{http::StatusCode, response::IntoResponse};
use super::{
    Defaults, Logic, Operation, service::ServerApi as _,
    tools::{Answer, Arguments},
};

/// The name of the server.
pub(super) const NAME: &str = "Library";

/// The version of the server.
pub(super) const VERSION: &str = "2026-12-27";

/// What the server says of itself.
pub(super) const INSTRUCTIONS: &str = "Lends the books of a small town library.";

/// By these numbers `tools.json` is known, with either end of its lines.
pub(super) const SUMS: [u128; 2] = [
    0x45b5_c950_714f_6339_b541_4e9b_ba63_86c9, 0x6560_df23_d4ab_5f04_326c_15aa_a059_7efb,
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
            "ListBooks" => self::list_books(logic, arguments).await,
            "GetBook" => self::get_book(logic, arguments).await,
            "BorrowBook" => self::borrow_book(logic, arguments).await,
            "ReturnBook" => self::return_book(logic, arguments).await,
            "SuggestBooks" => self::suggest_books(logic, arguments).await,
            _ => Ok(StatusCode::NOT_FOUND.into_response()),
        }
    }
}

async fn list_books<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let author = arguments.take("author")?;
    let genre = arguments.take("genre")?;
    let available = arguments.take("available")?;
    let order = arguments.take("order")?;
    let limit = arguments.take("limit")?;
    Ok(logic.list_books(author, genre, available, order, limit).await.into_response())
}

async fn get_book<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let isbn = arguments.take("isbn")?;
    Ok(logic.get_book(isbn).await.into_response())
}

async fn borrow_book<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let isbn = arguments.take("isbn")?;
    let body = arguments.rest()?;
    Ok(logic.borrow_book(isbn, body).await.into_response())
}

async fn return_book<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let loan = arguments.take("loan")?;
    Ok(logic.return_book(loan).await.into_response())
}

async fn suggest_books<T: Logic>(logic: &Defaults<T>, arguments: Arguments) -> Answer {
    let body = arguments.rest()?;
    Ok(logic.suggest_books(body).await.into_response())
}
