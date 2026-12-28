// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! What the contract says of each operation.

use super::{Marked, Operation, Requirement};

/// The marks of the contract that the settings hand to the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Marks {
    /// The mark `x-audit`, as JSON.
    pub audit: Option<&'static str>,
    /// The mark `x-hidden`.
    pub hidden: Option<bool>,
    /// The mark `x-needs-approval`.
    pub needs_approval: Option<bool>,
    /// The mark `x-owner`.
    pub owner: Option<&'static str>,
    /// The mark `x-topics`.
    pub topics: Option<&'static [&'static str]>,
    /// The mark `x-weight`.
    pub weight: Option<i64>,
}

const NO_MARKS: Marks = Marks {
    audit: None,
    hidden: None,
    needs_approval: None,
    owner: None,
    topics: None,
    weight: None,
};

/// The operations, by their addresses.
pub static OPERATIONS: &[Operation] = &[
    Operation {
        id: "countNotes",
        method: "GET",
        path: "/notes",
        over_http: true,
        tool: Some("count_notes"),
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/notes",
        headers: &[("X-Total", true)],
        answer_apart: true,
    },
    Operation {
        id: "changeNotes",
        method: "PATCH",
        path: "/notes",
        over_http: true,
        tool: Some("change_notes"),
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/notes",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "addNotes",
        method: "POST",
        path: "/notes",
        over_http: true,
        tool: Some("add_notes"),
        security: &[],
        marks: NO_MARKS,
        route: "/notes",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "getNote",
        method: "GET",
        path: "/notes/{id}",
        over_http: true,
        tool: Some("get_note"),
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/notes/{id}",
        headers: &[("ETag", false)],
        answer_apart: false,
    },
    Operation {
        id: "listReaders",
        method: "GET",
        path: "/readers",
        over_http: true,
        tool: Some("list_readers"),
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: Marks {
            weight: Some(3),
            ..NO_MARKS
        },
        route: "/readers",
        headers: &[("X-Next-Key", false), ("X-Total", true)],
        answer_apart: true,
    },
    Operation {
        id: "forgetReaders",
        method: "HEAD",
        path: "/readers",
        over_http: false,
        tool: None,
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/readers",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "deleteAllReaders",
        method: "DELETE",
        path: "/readers/all",
        over_http: false,
        tool: None,
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/readers/all",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "delete-reader",
        method: "DELETE",
        path: "/readers/{id}",
        over_http: true,
        tool: Some("delete_reader"),
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: Marks {
            hidden: Some(true),
            ..NO_MARKS
        },
        route: "/readers/{id}",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "putReader",
        method: "PUT",
        path: "/readers/{id}",
        over_http: true,
        tool: Some("put_reader"),
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
                Requirement {
                    scheme: "desk",
                    scopes: &["readers:write"],
                },
            ],
            &[
                Requirement {
                    scheme: "key",
                    scopes: &[],
                },
            ],
        ],
        marks: Marks {
            audit: Some("{\"keep\":\"30 days\"}"),
            topics: Some(&["people", "keys"]),
            weight: Some(5),
            ..NO_MARKS
        },
        route: "/readers/{id}",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "getCard",
        method: "GET",
        path: "/readers/{id}/card",
        over_http: true,
        tool: Some("get_card"),
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: Marks {
            needs_approval: Some(false),
            ..NO_MARKS
        },
        route: "/readers/{id}/card",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "replaceCard",
        method: "POST",
        path: "/readers/{id}/card/loss",
        over_http: true,
        tool: Some("replace_card"),
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/readers/{id}/card/loss",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "renewCard",
        method: "POST",
        path: "/readers/{id}/card/renewal",
        over_http: true,
        tool: Some("renew_card"),
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: Marks {
            needs_approval: Some(true),
            ..NO_MARKS
        },
        route: "/readers/{id}/card/renewal",
        headers: &[],
        answer_apart: false,
    },
    Operation {
        id: "readLetter",
        method: "GET",
        path: "/readers/{id}/letter",
        over_http: true,
        tool: None,
        security: &[
            &[
                Requirement {
                    scheme: "card",
                    scopes: &[],
                },
            ],
        ],
        marks: NO_MARKS,
        route: "/readers/{id}/letter",
        headers: &[],
        answer_apart: false,
    },
];

/// The other parts with marks, by their places.
pub static MARKED: &[Marked] = &[
    Marked {
        place: "/components/schemas/Reader",
        marks: Marks {
            owner: Some("desk"),
            ..NO_MARKS
        },
    },
];
