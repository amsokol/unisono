//! What the generated code does with each mark of a contract.

use std::collections::BTreeMap;

use openapi_mcp_contract::{Action, Actions, Called, Document, is_mark, parts};

/// The marks that the code itself obeys.
fn known() -> Actions {
    let called = [
        ("http", Called::Http),
        ("mcp", Called::Mcp),
        ("neighbours", Called::Inside),
    ];
    let called: BTreeMap<_, _> = called.map(|(said, from)| (said.to_owned(), from)).into();
    let known = [
        ("x-enum-values", Action::Values),
        ("x-idempotent", Action::Idempotent),
        ("x-input", Action::Input),
        ("x-only", Action::Called(called)),
        ("x-readonly", Action::ReadOnly),
        ("x-sensitive", Action::Secret),
    ];
    known.map(|(mark, action)| (mark.to_owned(), action)).into()
}

/// What is done with the marks of this document. One that the code does not obey is left to the
/// extension that answers for it: a program does not start when there is none.
pub(crate) fn of(document: &Document) -> Actions {
    let mut actions = known();
    for (place, _) in parts(document) {
        for mark in document.keys(&place).into_iter().filter(|key| is_mark(key)) {
            actions.entry(mark).or_insert(Action::Ignore);
        }
    }
    actions
}
