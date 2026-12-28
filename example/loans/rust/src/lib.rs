//! Who has which book. The contract is `loans.v1.smithy`, the logic is in `desk`, and `api`
//! between them is generated. So is `books`, which calls the component of the books by its
//! contract: nothing here depends on its code.

mod api;
mod books;
mod desk;

use unisono::Component;

use crate::desk::Desk;

unisono::service!(api, "../../openapi.json");

/// The component, for a program. It needs the books, wherever they are.
#[must_use]
pub fn component() -> Component {
    Component::new("loans", |neighbours| {
        service(Desk::new(neighbours.client()))
    })
}
