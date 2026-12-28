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
        id: "FindBooks",
        method: "GET",
        path: "/books",
        over_http: true,
        tool: Some("find_books"),
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
            &[],
        ],
        marks: NO_MARKS,
        route: "/books",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "GetBook",
        method: "GET",
        path: "/books/{id}",
        over_http: true,
        tool: Some("get_book"),
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/books/{id}",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "TakeCopy",
        method: "POST",
        path: "/books/{id}/copies/taken",
        over_http: false,
        tool: None,
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/books/{id}/copies/taken",
        headers: &[],
        answer_apart: false,
    },
];

/// The other parts with marks, by their places.
pub static MARKED: &[Marked] = &[];
