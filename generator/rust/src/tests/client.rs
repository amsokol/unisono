//! The client of a component, for another one that calls it.

use openapi_mcp_contract::{Actions, Document, Source};
use serde_json::{Value, json};

use super::{said, service};
use crate::Files;
use crate::client::{Wanted, join, plan};

/// The document of the shelf with these paths and schemas.
fn shelf(paths: &Value, schemas: &Value) -> Value {
    json!({
        "openapi": "3.1.0",
        "info": { "title": "Shelf", "version": "1", "description": "Where the books stand." },
        "paths": paths,
        "components": { "schemas": schemas },
    })
}

/// The client for these operations.
fn client(
    document: &Value,
    operations: &[&str],
    methods: &str,
    types: &str,
) -> Result<Files, String> {
    let text = document.to_string();
    let source = Source {
        name: "openapi.json",
        text: &text,
    };
    let whole = Document::read(source, "", "").map_err(|problem| problem.to_string())?;
    let operations: Vec<_> = operations.iter().map(ToString::to_string).collect();
    let wanted = Wanted {
        component: "book-shelf",
        operations: &operations,
        said_in: "component.toml",
    };
    let plan = plan(("openapi.json", whole), &Actions::new(), wanted);
    let plan = plan.map_err(|refusal| refusal.to_string())?;
    join(&plan, service(&plan, methods, types)?, wanted).map_err(said)
}

fn parameter(name: &str, within: &str) -> Value {
    let schema = json!({ "type": "string" });
    json!({ "name": name, "in": within, "required": within == "path", "schema": schema })
}

fn answer(schema: &str) -> Value {
    let schema = json!({ "$ref": format!("#/components/schemas/{schema}") });
    json!({ "description": "So.", "content": { "application/json": { "schema": schema } } })
}

/// An error with a name.
fn error(code: &str) -> Value {
    json!({ "type": "object", "required": ["code"], "properties": { "code": { "const": code } } })
}

const ERRORS: &str = "
    /// at Gone
    pub struct Gone {
        /// at Gone/properties/code
        pub code: serde_json::Value,
    }
    /// at Lent
    pub struct Lent {
        /// at Lent/properties/code
        pub code: serde_json::Value,
    }
    /// at Conflict
    pub enum Conflict { Gone(Gone), Lent(Lent) }
";

#[test]
fn every_argument_goes_to_its_place() {
    let responses = json!({ "204": { "description": "Done." } });
    let note = json!({ "schema": { "$ref": "#/components/schemas/Note" } });
    let paths = json!({ "/shelves/{shelf}/books": { "put": {
        "operationId": "moveBook",
        "summary": "Moves a book.",
        "parameters": [
            parameter("X-Trace", "header"),
            parameter("toShelf", "query"),
            parameter("shelf", "path"),
        ],
        "requestBody": { "content": { "application/json": note } },
        "responses": responses,
    } } });
    let schemas = json!({ "Note": { "type": "object" } });
    let methods = "
        /// `PUT /shelves/{shelf}/books`
        async fn move_book(
            &self,
            shelf: String,
            to_shelf: ::std::option::Option<String>,
            x_trace: ::std::option::Option<String>,
            body: Option<Note>,
        ) -> MoveBookResponse;
    ";
    let types = "
        /// at Note
        pub struct Note {}
    ";
    let files = client(&shelf(&paths, &schemas), &["moveBook"], methods, types).unwrap();
    let text = files.get("client.rs").unwrap();
    for line in [
        "/// Where the books stand.",
        "pub struct BookShelf(Neighbour);",
        "const COMPONENT: &'static str = \"book-shelf\";",
        "/// Moves a book.",
        "body: Option<service::Note>,",
        ") -> Result<(), MoveBookError> {",
        "Request::new(\"moveBook\", \"PUT\", \"/shelves/{shelf}/books\")",
        "request.path(\"shelf\", &shelf)",
        "request.query(\"toShelf\", &to_shelf)",
        "request.header(\"X-Trace\", &x_trace)",
        "Some(body) => request.body(body)",
        "if answer.status == 204 {",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert!(files.get("service.rs").unwrap().contains("struct Note"));
}

#[test]
fn an_error_is_known_by_its_name_or_else_by_its_status() {
    let paths = json!({ "/books": { "post": {
        "operationId": "take",
        "responses": {
            "200": answer("Book"),
            "404": answer("Book"),
            "409": answer("Conflict"),
            "500": answer("Gone"),
            "503": answer("Book"),
        },
    } } });
    let several = json!([
        { "$ref": "#/components/schemas/Gone" }, { "$ref": "#/components/schemas/Lent" },
    ]);
    let schemas = json!({
        "Book": { "type": "object", "properties": {} },
        "Gone": error("IS_GONE"),
        "Lent": error("IS_LENT"),
        "Conflict": { "oneOf": several },
    });
    let methods = "
        /// `POST /books`
        async fn take(&self) -> TakeResponse;
    ";
    let types = format!(
        "{ERRORS}
        /// at Book
        pub struct Book {{}}"
    );
    let files = client(&shelf(&paths, &schemas), &["take"], methods, &types).unwrap();
    let text = files.get("client.rs").unwrap();
    let (_, arms) = text.split_once("match answer.code()").unwrap();
    let arms: Vec<_> = arms.lines().skip(1).take(4).map(str::trim).collect();
    let expected = [
        "Some(\"IS_GONE\") => Err(TakeError::IsGone(answer.read()?)),",
        "Some(\"IS_LENT\") => Err(TakeError::IsLent(answer.read()?)),",
        "_ if answer.status == 404 => Err(TakeError::Status404(answer.read()?)),",
        "_ => Err(answer.unexpected().into()),",
    ];
    // That the component itself breaks is all the same to the caller, whatever it says of it.
    assert_eq!(arms, expected, "{text}");
}

#[test]
fn what_a_client_is_not_written_for_is_refused() {
    let text = json!({ "description": "So.", "content": { "text/plain": {} } });
    let paths = json!({ "/books": {
        "get": { "operationId": "list", "responses": { "200": answer("Book") } },
        "put": {
            "operationId": "change",
            "parameters": [parameter("lang", "cookie")],
            "responses": { "200": text, "202": answer("Book"), "4XX": answer("Book") },
        },
    } });
    let document = shelf(&paths, &json!({ "Book": { "type": "object" } }));
    let expected = concat!(
        "component.toml\n",
        "  The contract of `book-shelf` has no operation `take`.\n",
        "  What to do: name some of these: list, change.\n",
        "\n",
        "openapi.json: #/paths/~1books/put/parameters/0\n",
        "  A client is not written yet for a parameter in this form.\n",
        "  What to do: put it into the path, the query or a header, each value for itself.\n",
        "\n",
        "openapi.json: #/paths/~1books/put/responses/200\n",
        "  A client is not written yet for such an answer.\n",
        "  What to do: give it one status, JSON and no headers of its own.\n",
        "\n",
        "openapi.json: #/paths/~1books/put/responses/4XX\n",
        "  A client is not written yet for such an answer.\n",
        "  What to do: give it one status, JSON and no headers of its own.\n",
        "\n",
        "refused: 4 problems",
    );
    let refused = client(&document, &["take", "change"], "", "").unwrap_err();
    assert_eq!(refused, expected);

    let refused = client(&document, &[], "", "").unwrap_err();
    assert!(refused.contains("No operation of `book-shelf` is named."));
}

#[test]
fn errors_that_nothing_tells_apart_are_refused() {
    let paths = json!({ "/books": { "post": {
        "operationId": "take",
        "responses": { "204": { "description": "Done." }, "409": answer("Conflict") },
    } } });
    let several = json!([
        { "$ref": "#/components/schemas/Gone" }, { "$ref": "#/components/schemas/Lent" },
    ]);
    let schemas = json!({
        "Gone": error("IS_GONE"),
        "Lent": { "type": "object", "properties": { "code": { "type": "string" } } },
        "Conflict": { "oneOf": several },
    });
    let methods = "
        /// `POST /books`
        async fn take(&self) -> TakeResponse;
    ";
    let refused = client(&shelf(&paths, &schemas), &["take"], methods, ERRORS).unwrap_err();
    assert!(
        refused.starts_with("openapi.json: #/components/schemas/Lent\n  Nothing tells this"),
        "{refused}"
    );
}
