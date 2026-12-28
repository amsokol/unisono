// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! What the contract says of each operation.

use super::{Marked, Operation, Requirement};

/// The marks of the contract that the settings hand to the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Marks {}

const NO_MARKS: Marks = Marks {};

/// The operations, by their addresses.
pub static OPERATIONS: &[Operation] = &[
    Operation {
        id: "ListLoans",
        method: "GET",
        path: "/loans",
        over_http: true,
        tool: Some("list_loans"),
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/loans",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "LendBook",
        method: "POST",
        path: "/loans",
        over_http: true,
        tool: Some("lend_book"),
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/loans",
        headers: &[],
        answer_apart: false,
    },
];

/// The other parts with marks, by their places.
pub static MARKED: &[Marked] = &[];
