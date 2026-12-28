// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! What the contract says of each operation.

use super::{Marked, Operation, Requirement};

/// The marks of the contract that the settings hand to the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Marks {
    /// The mark `x-allowed-to`.
    pub allowed_to: Option<&'static str>,
    /// The mark `x-retryable`, as JSON.
    pub retryable: Option<&'static str>,
}

const NO_MARKS: Marks = Marks {
    allowed_to: None,
    retryable: None,
};

/// The operations, by their addresses.
pub static OPERATIONS: &[Operation] = &[
    Operation {
        id: "ListBooks",
        method: "GET",
        path: "/books",
        over_http: true,
        tool: Some("list_books"),
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
            &[],
        ],
        marks: Marks {
            allowed_to: Some("anyone"),
            ..NO_MARKS
        },
        route: "/books",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "GetBook",
        method: "GET",
        path: "/books/{isbn}",
        over_http: true,
        tool: Some("get_book"),
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
            &[],
        ],
        marks: Marks {
            allowed_to: Some("anyone"),
            ..NO_MARKS
        },
        route: "/books/{isbn}",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "BorrowBook",
        method: "POST",
        path: "/books/{isbn}/loans",
        over_http: true,
        tool: Some("borrow_book"),
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
        ],
        marks: Marks {
            allowed_to: Some("reader"),
            ..NO_MARKS
        },
        route: "/books/{isbn}/loans",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "ReturnBook",
        method: "PUT",
        path: "/loans/{loan}/return",
        over_http: true,
        tool: Some("return_book"),
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
        ],
        marks: Marks {
            allowed_to: Some("reader"),
            ..NO_MARKS
        },
        route: "/loans/{loan}/return",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "RemindReaders",
        method: "POST",
        path: "/reminders",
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
        marks: Marks {
            allowed_to: Some("staff"),
            ..NO_MARKS
        },
        route: "/reminders",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "SuggestBooks",
        method: "POST",
        path: "/suggestions",
        over_http: false,
        tool: Some("suggest_books"),
        security: &[
            &[
                Requirement {
                    scheme: "smithy.api.httpBearerAuth",
                    scopes: &[],
                },
            ],
            &[],
        ],
        marks: Marks {
            allowed_to: Some("anyone"),
            ..NO_MARKS
        },
        route: "/suggestions",
        headers: &[],
        answer_apart: false,
    },
];

/// The other parts with marks, by their places.
pub static MARKED: &[Marked] = &[
    Marked {
        place: "/components/schemas/TooManyRequestsResponseContent",
        marks: Marks {
            retryable: Some("{\"throttling\":true}"),
            ..NO_MARKS
        },
    },
];
