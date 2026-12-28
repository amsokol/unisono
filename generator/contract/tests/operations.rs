//! What is read of an operation and what a client of MCP is told of it, by the rules that
//! the documents of `generator/examples/` do not show.

use openapi_mcp_contract::{Actions, Document, Marks, Operation, Refusal, operations};
use serde_json::{Value, json};

const SETTINGS: &str = r#"{
    "x-readonly": "read-only",
    "x-idempotent": "idempotent",
    "x-only": { "web": "http", "tool": "mcp", "none": "inside" },
    "x-input": "input",
    "x-words": "values"
}"#;

/// The only operation of a document with these schemas.
fn operation(method: &str, operation: &Value, schemas: &Value) -> Result<Operation, Refusal> {
    operation_with(SETTINGS, method, operation, schemas)
}

/// The same with other settings.
fn operation_with(
    settings: &str,
    method: &str,
    operation: &Value,
    schemas: &Value,
) -> Result<Operation, Refusal> {
    let mut operation = operation.clone();
    operation["operationId"] = json!("doIt");
    let document = Document::from(json!({
        "openapi": "3.1.0",
        "info": { "title": "Library", "version": "1" },
        "paths": { "/books": { method: operation } },
        "security": [{ "card": [] }],
        "components": { "schemas": schemas },
    }));
    let actions: Actions = serde_json::from_str(settings).unwrap_or_default();
    let marks = Marks::read(("openapi.json", &document), ("settings.toml", &actions))?;
    let operations = operations(("openapi.json", &document), &marks)?;
    let first = operations.into_iter().next();
    first.ok_or_else(|| Refusal::from(Vec::new()))
}

/// What a client is told of the operation, under one key.
fn told(operation: &Operation, key: &str) -> Value {
    let tool = operation.tool.as_ref();
    let told = tool.and_then(|tool| tool.told.get(key));
    told.cloned().unwrap_or_default()
}

fn answer(schema: &Value) -> Value {
    json!({ "description": "Done.", "content": { "application/json": { "schema": schema } } })
}

fn body(schema: &Value, required: bool) -> Value {
    json!({ "required": required, "content": { "application/json": { "schema": schema } } })
}

#[test]
fn the_effect_follows_from_the_method_unless_a_mark_says_it() {
    let reads = json!({ "readOnlyHint": true });
    let changes = |repeated| json!({ "readOnlyHint": false, "idempotentHint": repeated });
    for (method, marks, expected) in [
        ("get", json!({}), reads.clone()),
        ("put", json!({}), changes(true)),
        ("delete", json!({}), changes(true)),
        ("post", json!({}), changes(false)),
        ("patch", json!({}), changes(false)),
        ("post", json!({ "x-readonly": true }), reads),
        ("post", json!({ "x-idempotent": true }), changes(true)),
        ("put", json!({ "x-idempotent": false }), changes(false)),
        ("get", json!({ "x-readonly": false }), changes(true)),
    ] {
        let mut whole = marks.clone();
        whole["responses"] = json!({ "204": { "description": "Done." } });
        let operation = operation(method, &whole, &json!({})).unwrap();
        assert_eq!(
            told(&operation, "annotations"),
            expected,
            "{method} {marks}"
        );
    }
}

#[test]
fn a_result_is_described_when_every_good_answer_has_one() {
    let book = json!({ "type": "object", "properties": { "title": { "type": "string" } } });
    let queue = json!({ "type": "object", "properties": { "place": { "type": "integer" } } });
    let nothing = json!({ "description": "Done." });
    let refusal = answer(&json!({ "type": "string" }));
    for (answers, expected) in [
        (
            json!({ "200": answer(&book), "404": refusal }),
            book.clone(),
        ),
        (
            json!({ "200": answer(&book), "202": answer(&queue) }),
            json!({ "anyOf": [book, queue] }),
        ),
        (json!({ "200": answer(&book), "204": nothing }), json!(null)),
        (json!({ "204": nothing }), json!(null)),
    ] {
        let operation = operation("get", &json!({ "responses": answers }), &json!({})).unwrap();
        assert_eq!(told(&operation, "outputSchema"), expected, "{answers}");
    }
}

#[test]
fn headers_stand_in_a_result_beside_the_body_or_apart_from_it() {
    let headers = json!({
        "X-Left": { "required": true, "description": "How many are left.", "schema": { "type": "integer" } },
        "Content-Type": { "schema": { "type": "string" } },
    });
    let left = json!({ "type": "integer", "description": "How many are left." });
    let title = json!({ "type": "string" });
    let open =
        json!({ "type": "object", "properties": { "title": title }, "additionalProperties": true });
    let taken = json!({ "type": "object", "properties": { "X-Left": title } });
    let apart = |body: &Value| {
        json!({
            "type": "object",
            "properties": { "body": body, "X-Left": left },
            "required": ["body", "X-Left"],
        })
    };
    for (schema, is_apart, expected) in [
        (
            json!({ "type": "object", "properties": { "title": title }, "required": ["title"] }),
            false,
            json!({
                "type": "object",
                "properties": { "title": title, "X-Left": left },
                "required": ["title", "X-Left"],
            }),
        ),
        (open.clone(), true, apart(&open)),
        (taken.clone(), true, apart(&taken)),
        (title.clone(), true, apart(&title)),
    ] {
        let mut good = answer(&schema);
        good["headers"] = headers.clone();
        let operation =
            operation("get", &json!({ "responses": { "200": good } }), &json!({})).unwrap();
        assert_eq!(told(&operation, "outputSchema"), expected, "{schema}");
        let tool = operation.tool.unwrap();
        assert_eq!(tool.answer_apart, is_apart, "{schema}");
        let names: Vec<_> = tool.headers.iter().map(|header| &*header.name).collect();
        assert_eq!(names, ["X-Left"], "{schema}");
    }
}

#[test]
fn the_members_of_a_body_are_arguments_unless_something_would_be_lost() {
    let text = json!({ "type": "string" });
    let limit = json!([{ "name": "limit", "in": "query", "schema": { "type": "integer" } }]);
    let title = json!({ "type": "object", "properties": { "title": text } });
    let needed =
        json!({ "type": "object", "properties": { "title": text }, "required": ["title"] });
    let same = json!({ "type": "object", "properties": { "limit": text } });
    let free = json!({ "type": "object" });
    let closed = json!({ "type": "object", "additionalProperties": false });
    let open = json!({ "type": "object", "additionalProperties": text });
    let either = json!({ "type": "object", "properties": { "title": text }, "minProperties": 1 });
    for (schema, required, is_apart) in [
        (&title, true, false),
        (&title, false, false),
        (&closed, true, false),
        // Any member may stand in it, and none is known.
        (&free, true, true),
        (&needed, true, false),
        // Without the body its title may be missing, and with it not.
        (&needed, false, true),
        (&same, true, true),
        (&open, true, true),
        (&either, true, true),
        (&text, true, true),
    ] {
        let whole = json!({
            "parameters": limit,
            "requestBody": body(schema, required),
            "responses": { "204": { "description": "Done." } },
        });
        let operation = operation("post", &whole, &json!({})).unwrap();
        let input = told(&operation, "inputSchema");
        let is_there = input["properties"].get("body").is_some();
        assert_eq!(is_there, is_apart, "{schema} {required}");
        assert_eq!(operation.tool.unwrap().body_apart, is_apart, "{schema}");
        let listed = input["required"]
            .as_array()
            .is_some_and(|names| names.contains(&json!("body")));
        assert_eq!(listed, is_apart && required, "{schema} {required}");
        assert_eq!(input["additionalProperties"], json!(false));
    }
}

#[test]
fn a_schema_brings_all_that_it_refers_to_and_nothing_that_mcp_does_not_know() {
    let schemas = json!({
        "Book": {
            "type": "object",
            "properties": {
                "author": { "$ref": "#/components/schemas/Person" },
                "genre": { "type": "string", "example": "crime", "xml": { "name": "g" } },
            },
        },
        "Person": {
            "type": "object",
            "properties": { "teacher": { "$ref": "#/components/schemas/Person" } },
        },
        "Other": { "type": "string" },
    });
    let book = json!({ "$ref": "#/components/schemas/Book", "description": "The book." });
    let operation = operation(
        "get",
        &json!({ "responses": { "200": answer(&book) } }),
        &schemas,
    )
    .unwrap();
    let person = json!({ "$ref": "#/$defs/Person" });
    let expected = json!({
        "type": "object",
        "description": "The book.",
        "properties": { "author": person, "genre": { "type": "string", "examples": ["crime"] } },
        "$defs": { "Person": { "type": "object", "properties": { "teacher": person } } },
    });
    assert_eq!(told(&operation, "outputSchema"), expected);
}

#[test]
fn a_client_reads_the_words_of_the_operation_and_of_its_parameters() {
    let whole = json!({
        "summary": "Find books",
        "description": "Finds books by their author.",
        "deprecated": true,
        "parameters": [{
            "name": "author", "in": "query", "description": "Who wrote it.", "deprecated": true,
            "schema": { "type": "string", "description": "A name." },
        }],
        "responses": { "204": { "description": "Done." } },
    });
    let found = operation("get", &whole, &json!({})).unwrap();
    assert_eq!(told(&found, "name"), json!("do_it"));
    assert_eq!(told(&found, "title"), json!("Find books"));
    let words = json!("Finds books by their author.\n\nDeprecated.");
    assert_eq!(told(&found, "description"), words);
    let author = json!({ "type": "string", "description": "Who wrote it.", "deprecated": true });
    assert_eq!(told(&found, "inputSchema")["properties"]["author"], author);

    let short = json!({ "summary": "Find", "responses": { "204": { "description": "Done." } } });
    let found = operation("get", &short, &json!({})).unwrap();
    assert_eq!(told(&found, "description"), json!("Find"));
}

#[test]
fn a_client_reads_what_is_said_of_an_input_as_a_whole() {
    let done = json!({ "204": { "description": "Done." } });
    let words = json!({ "title": "Search", "description": "What to find.", "deprecated": true });
    let marked = json!({ "x-input": words, "responses": done });
    let mut book = words.clone();
    book["type"] = json!("object");
    book["properties"] = json!({ "title": { "type": "string" } });
    let with_body = json!({ "requestBody": body(&book, true), "responses": done });
    for whole in [marked, with_body] {
        let found = operation("post", &whole, &json!({})).unwrap();
        let input = told(&found, "inputSchema");
        for (key, value) in words.as_object().unwrap() {
            assert_eq!(input[key], *value, "{key} of {input}");
        }
    }
}

#[test]
fn a_client_reads_what_is_said_of_the_values_of_an_enum() {
    let genre = json!({
        "type": "string",
        "description": "What the book is about.",
        "enum": ["crime", "poetry", "history", "travel"],
        "x-words": {
            "crime": { "title": "Crime", "description": "For the night." },
            "poetry": { "title": "Poetry", "deprecated": true },
            "history": { "description": "What was.", "deprecated": false },
            "travel": {},
        },
    });
    let whole = json!({
        "parameters": [{ "name": "genre", "in": "query", "schema": genre }],
        "responses": { "204": { "description": "Done." } },
    });
    let found = operation("get", &whole, &json!({})).unwrap();
    let genre = &told(&found, "inputSchema")["properties"]["genre"];
    let expected = concat!(
        "What the book is about.\n\n",
        "- `crime` (Crime): For the night.\n",
        "- `history`: What was.\n",
        "- `poetry`: Poetry. Deprecated.",
    );
    assert_eq!(genre["description"], json!(expected));
}

#[test]
fn the_answer_for_all_others_is_a_good_one_when_nothing_else_is() {
    let book = json!({ "type": "object", "properties": { "title": { "type": "string" } } });
    let refusal = answer(&json!({ "type": "object", "properties": {} }));
    for (answers, expected) in [
        (json!({ "default": answer(&book) }), book.clone()),
        (
            json!({ "default": refusal, "200": answer(&book) }),
            book.clone(),
        ),
        (json!({ "default": answer(&book), "404": refusal }), book),
    ] {
        let found = operation("get", &json!({ "responses": answers }), &json!({})).unwrap();
        assert_eq!(told(&found, "outputSchema"), expected, "{answers}");
    }
}

/// Without the settings that name such a mark nothing is said, and then a client takes every
/// tool that changes something for one that destroys, and every tool for one that reaches out.
#[test]
fn what_a_mark_can_say_of_a_tool_is_said_of_each_when_the_settings_name_it() {
    let settings = r#"{
        "x-readonly": "read-only", "x-destroys": "destructive", "x-outside": "open-world"
    }"#;
    let changes = |destroys, repeated, outside| {
        json!({
            "readOnlyHint": false,
            "destructiveHint": destroys,
            "idempotentHint": repeated,
            "openWorldHint": outside,
        })
    };
    let reads = |outside| json!({ "readOnlyHint": true, "openWorldHint": outside });
    for (method, marks, expected) in [
        ("get", json!({}), reads(false)),
        ("get", json!({ "x-outside": true }), reads(true)),
        ("get", json!({ "x-destroys": false }), reads(false)),
        ("delete", json!({ "x-readonly": true }), reads(false)),
        ("post", json!({}), changes(false, false, false)),
        (
            "post",
            json!({ "x-destroys": true }),
            changes(true, false, false),
        ),
        (
            "put",
            json!({ "x-outside": true }),
            changes(false, true, true),
        ),
        ("delete", json!({}), changes(true, true, false)),
        (
            "delete",
            json!({ "x-destroys": false }),
            changes(false, true, false),
        ),
    ] {
        let mut whole = marks.clone();
        whole["responses"] = json!({ "204": { "description": "Done." } });
        let operation = operation_with(settings, method, &whole, &json!({})).unwrap();
        assert_eq!(
            told(&operation, "annotations"),
            expected,
            "{method} {marks}"
        );
    }
}

/// A mark without a value of its own, as `true`, says it by being there.
#[test]
fn a_mark_that_is_no_text_can_say_from_where_too() {
    let settings = r#"{ "x-inner": { "true": "inside", "false": "everywhere", "2": "mcp" } }"#;
    for (value, over_http, over_mcp) in [
        (json!(true), false, false),
        (json!(false), true, true),
        (json!(2), false, true),
        (json!("2"), false, true),
    ] {
        let whole = json!({ "x-inner": value, "responses": { "204": { "description": "Done." } } });
        let operation = operation_with(settings, "post", &whole, &json!({})).unwrap();
        assert_eq!(operation.called.over_http(), over_http, "{value}");
        assert_eq!(operation.called.over_mcp(), over_mcp, "{value}");
    }
}

#[test]
fn an_operation_is_called_from_where_its_mark_says() {
    for (mark, over_http, over_mcp) in [
        (None, true, true),
        (Some("web"), true, false),
        (Some("tool"), false, true),
        (Some("none"), false, false),
    ] {
        let mut whole = json!({ "responses": { "204": { "description": "Done." } } });
        if let Some(mark) = mark {
            whole["x-only"] = json!(mark);
        }
        let operation = operation("post", &whole, &json!({})).unwrap();
        assert_eq!(operation.called.over_http(), over_http, "{mark:?}");
        assert_eq!(operation.called.over_mcp(), over_mcp, "{mark:?}");
        assert_eq!(operation.tool.is_some(), over_mcp, "{mark:?}");
    }
}

#[test]
fn who_may_call_is_said_by_the_operation_or_for_all_of_them() {
    for (said, expected) in [
        (json!(null), vec![vec!["card"]]),
        (json!([]), vec![]),
        // Someone who shows nothing meets the second.
        (json!([{ "card": [] }, {}]), vec![vec!["card"], vec![]]),
        (
            json!([{ "card": [], "key": [] }]),
            vec![vec!["card", "key"]],
        ),
    ] {
        let mut whole = json!({ "responses": { "204": { "description": "Done." } } });
        if !said.is_null() {
            whole["security"] = said.clone();
        }
        let operation = operation("get", &whole, &json!({})).unwrap();
        let read: Vec<Vec<&str>> = operation
            .security
            .iter()
            .map(|all| all.iter().map(|one| &*one.scheme).collect())
            .collect();
        assert_eq!(read, expected, "{said}");
    }
}
