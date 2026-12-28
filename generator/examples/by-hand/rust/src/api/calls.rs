// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The way from the arguments of each tool to the logic.

use axum::{http::StatusCode, response::IntoResponse};
use super::{
    Defaults, Logic, Operation, service::{NotesApi as _, ReadersApi as _},
    tools::{Answer, Arguments},
};

/// The name of the server.
pub(super) const NAME: &str = "Reading room";

/// The version of the server.
pub(super) const VERSION: &str = "1.4";

/// What the server says of itself.
pub(super) const INSTRUCTIONS: &str = "Keeps the readers of a library and their notes.";

/// By these numbers `tools.json` is known, with either end of its lines.
pub(super) const SUMS: [u128; 2] = [
    0xcf54_46d1_9ffb_7df3_031c_d3f7_e447_1860, 0x46a1_bc6a_1fc7_c669_ad4c_f294_6d12_a605,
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
            "countNotes" => self::count_notes(logic, arguments).await,
            "changeNotes" => self::change_notes(logic, arguments).await,
            "addNotes" => self::add_notes(logic, arguments).await,
            "getNote" => self::get_note(logic, arguments).await,
            "listReaders" => self::list_readers(logic, arguments).await,
            "delete-reader" => self::delete_reader(logic, arguments).await,
            "putReader" => self::put_reader(logic, arguments).await,
            "getCard" => self::get_card(logic, arguments).await,
            "replaceCard" => self::replace_card(logic, arguments).await,
            "renewCard" => self::renew_card(logic, arguments).await,
            _ => Ok(StatusCode::NOT_FOUND.into_response()),
        }
    }
}

async fn count_notes<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let by = arguments.take("by")?;
    Ok(logic.count_notes(by).await.into_response())
}

async fn change_notes<T: Logic>(logic: &Defaults<T>, arguments: Arguments) -> Answer {
    let body = arguments.rest_if_any()?;
    Ok(logic.change_notes(body).await.into_response())
}

async fn add_notes<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let body = arguments.take("body")?;
    Ok(logic.add_notes(body).await.into_response())
}

async fn get_note<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let id = arguments.take("id")?;
    Ok(logic.get_note(id).await.into_response())
}

async fn list_readers<T: Logic>(
    logic: &Defaults<T>,
    mut arguments: Arguments,
) -> Answer {
    let page_key = arguments.take("page-key")?;
    let limit = arguments.take("limit")?;
    let x_trace_id = arguments.take("X-Trace-Id")?;
    let lang = arguments.take("lang")?;
    Ok(logic.list_readers(page_key, limit, x_trace_id, lang).await.into_response())
}

async fn delete_reader<T: Logic>(
    logic: &Defaults<T>,
    mut arguments: Arguments,
) -> Answer {
    let id = arguments.take("id")?;
    Ok(logic.delete_reader(id).await.into_response())
}

async fn put_reader<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let id = arguments.take("id")?;
    let body = arguments.take("body")?;
    Ok(logic.put_reader(id, body).await.into_response())
}

async fn get_card<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let id = arguments.take("id")?;
    Ok(logic.get_card(id).await.into_response())
}

async fn replace_card<T: Logic>(
    logic: &Defaults<T>,
    mut arguments: Arguments,
) -> Answer {
    let id = arguments.take("id")?;
    let body = arguments.take("body")?;
    Ok(logic.replace_card(id, body).await.into_response())
}

async fn renew_card<T: Logic>(logic: &Defaults<T>, mut arguments: Arguments) -> Answer {
    let id = arguments.take("id")?;
    let body = arguments.rest_if_any()?;
    Ok(logic.renew_card(id, body).await.into_response())
}
