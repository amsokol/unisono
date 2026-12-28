//! The books of the library. The contract is `books.v1.smithy`, the logic is in `shelf`, and
//! `api` between them is generated.

mod api;
mod shelf;

use unisono::Component;

use crate::shelf::Shelf;

unisono::service!(api, "../../openapi.json");

/// The component, for a program.
#[must_use]
pub fn component() -> Component {
    Component::new("books", |_| service(Shelf::new()))
}
