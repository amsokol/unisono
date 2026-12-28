//! What is written, or refused, for code of openapi-to-rust that a test holds as a text, so
//! that the tests need no other tool. What it really writes stands in `generator/examples/`.

mod client;

use openapi_mcp_contract::Source;
use serde_json::{Value, json};

use crate::code::{ANSWERS, Code, INTERFACES, Numbered, ROUTER, TYPES, VALIDATION};
use crate::service::Service;
use crate::write::join;
use crate::{Failure, Files, Plan};

const SETTINGS: &str = r#"
document = "openapi.json"
output = "api"

[marks]
x-secret = "secret"
x-type = "pass"
x-2nd = "pass"
x-called = { inside = "inside" }
x-topics = "pass"
x-days = "pass"
x-kept = "pass"
"#;

/// The routes to these methods. The part of an address after its parameter is left out, as
/// openapi-to-rust does.
fn routes(methods: &str) -> String {
    let words = |line: &str, begin: &str, end: char| {
        let rest = line.trim().strip_prefix(begin)?;
        rest.split(end).next().map(ToOwned::to_owned)
    };
    let addresses = methods.lines().filter_map(|line| words(line, "/// `", '`'));
    let names = methods
        .lines()
        .filter_map(|line| words(line, "async fn ", '('));
    let routes = addresses.zip(names).map(|(address, name)| {
        let (method, path) = address.split_once(' ').unwrap_or_default();
        let path = path.replace(".json", "");
        let method = method.to_ascii_lowercase();
        format!(".route({path:?}, ::axum::routing::{method}({name}_handler::<T>))")
    });
    let routes: String = routes.collect();
    format!(
        "pub fn server_api_router<T>(api: T) -> ::axum::Router
         where T: ServerApi + Clone + Send + Sync + 'static,
         {{ ::axum::Router::new(){routes}.with_state(api) }}"
    )
}

/// A document with one operation, whose body is the schema `Book`, and these schemas.
fn document(schemas: &Value) -> Value {
    let body = json!({ "schema": { "$ref": "#/components/schemas/Book" } });
    json!({
        "openapi": "3.1.0",
        "info": { "title": "Library", "version": "1" },
        "paths": { "/books": { "post": {
            "operationId": "addBook",
            "requestBody": { "required": true, "content": { "application/json": body } },
            "responses": { "204": { "description": "The library has it." } },
        } } },
        "components": { "schemas": schemas },
    })
}

/// What is written when openapi-to-rust writes these methods and these types. A line of a
/// type that begins with `/// at` names the place of its schema below `components/schemas`.
fn written(document: &Value, methods: &str, types: &str) -> Result<Files, String> {
    written_as(SETTINGS, document, methods, types)
}

/// The same with other settings.
fn written_as(
    settings: &str,
    document: &Value,
    methods: &str,
    types: &str,
) -> Result<Files, String> {
    let whole = document.to_string();
    let source = |name, text| Source { name, text };
    let settings = source("openapi-mcp-rust.toml", settings);
    let plan = Plan::read(settings, source("openapi.json", &whole));
    let plan = plan.map_err(|refusal| refusal.to_string())?;
    let service = service(&plan, methods, types)?;
    join(&plan, service).map_err(said)
}

fn said(failure: Failure) -> String {
    match failure {
        Failure::Refused(refusal) => refusal.to_string(),
        Failure::Broken(what) => what,
    }
}

/// What openapi-to-rust would have written.
fn service(plan: &Plan, methods: &str, types: &str) -> Result<Service, String> {
    let numbered = Numbered::new(&plan.joined.document);
    let lines = types
        .lines()
        .map(|line| match line.trim().strip_prefix("/// at ") {
            Some(place) => {
                let place = format!("/components/schemas/{place}/description");
                let number = numbered.document.at(&place).and_then(Value::as_str);
                format!("///{}", number.unwrap_or_default())
            }
            None => line.to_owned(),
        });
    let types: Vec<_> = lines.collect();
    // The types after this line stand beside the interface.
    let types = types.join("\n");
    let (types, router) = types.split_once("// in the router").unwrap_or((&types, ""));
    let (types, beside) = types.split_once("// beside").unwrap_or((types, ""));
    let interface = format!("{beside}\npub trait ServerApi {{ {methods} }}");
    // The check knows neither what looks ahead nor `contentSchema`.
    let mut checked = numbered.document.at("/components").cloned();
    if let Some(book) = checked
        .as_mut()
        .and_then(|all| all.pointer_mut("/schemas/Book"))
    {
        let book = book.as_object_mut().unwrap();
        book.remove("contentSchema");
        if book
            .get("pattern")
            .is_some_and(|text| text.to_string().contains("(?"))
        {
            book.remove("pattern");
        }
        if let Some(Value::Object(names)) = book.get_mut("patternProperties") {
            let old = std::mem::take(names);
            let name = |name: String| {
                if name.contains("(?") {
                    ".*".to_owned()
                } else {
                    name
                }
            };
            names.extend(old.into_iter().map(|(key, value)| (name(key), value)));
        }
    }
    let checked = json!(checked).to_string();
    let validation = format!("const VALIDATION_SCHEMA: &str = {checked:?};");
    let files = [
        (TYPES, types.to_owned()),
        (INTERFACES, interface),
        (ANSWERS, String::new()),
        (ROUTER, routes(methods) + router),
        (VALIDATION, validation),
    ];
    let files: Files = files
        .into_iter()
        .map(|(path, text)| (path.to_owned(), text))
        .collect();
    let code = Code::read(&files, &numbered)?;
    Ok(Service { files, code })
}

const ADD: &str = "
    /// `POST /books`
    async fn add_book(&self, body: Book) -> AddBookResponse;
";

#[test]
fn a_default_of_a_type_that_is_not_known_is_refused() {
    let added = json!({
        "type": "string", "format": "date-time", "default": "2026-12-27T00:00:00Z",
    });
    let book = json!({ "type": "object", "properties": { "added": added } });
    let types = "
        /// at Book
        pub struct Book {
            /// at Book/properties/added
            pub added: Option<jiff::Timestamp>,
        }
    ";
    let expected = concat!(
        "openapi.json: #/components/schemas/Book/properties/added\n",
        "  The default \"2026-12-27T00:00:00Z\" of the type `jiff::Timestamp` ",
        "is not taken yet.\n",
        "  What to do: take it out, and say in the description what is done without the value.\n",
        "\n",
        "refused: 1 problem",
    );
    let said = written(&document(&json!({ "Book": book })), ADD, types);
    assert_eq!(said.unwrap_err(), expected);
}

#[test]
fn a_secret_that_no_type_could_hide_is_refused() {
    let secret = json!({ "type": "string", "x-secret": true });
    let book = json!({ "type": "object", "patternProperties": { "^key": secret } });
    let types = "
        /// at Book
        #[derive(Debug, Clone)]
        pub struct Book {
            #[serde(flatten)]
            pub additional_properties: BTreeMap<String, serde_json::Value>,
        }
    ";
    let said = written(&document(&json!({ "Book": book })), ADD, types).unwrap_err();
    let expected = concat!(
        "openapi.json: #/components/schemas/Book/patternProperties/^key\n",
        "  The code would show this secret: openapi-to-rust has no type that this program ",
        "could change.\n",
        "  What to do: take the mark of the secret from here and put it on a member of an ",
        "object.\n",
        "\n",
        "refused: 1 problem",
    );
    assert_eq!(said, expected);
}

#[test]
fn a_default_of_a_union_is_the_first_that_takes_it() {
    let one = |name: &str| {
        let member = json!({ "type": "integer", "format": "int32" });
        json!({ "type": "object", "required": [name], "properties": { name: member } })
    };
    let place = json!({
        "oneOf": [one("page"), one("line")], "default": { "line": 1_234_567 },
    });
    let book = json!({ "type": "object", "properties": {
        "place": { "$ref": "#/components/schemas/Place" },
        "extra": { "default": { "big": 5_000_000_000_i64, "part": 0.12345, "none": null } },
    } });
    let types = "
        /// at Book
        pub struct Book {
            pub place: Option<Place>,
            /// at Book/properties/extra
            pub extra: Option<serde_json::Value>,
        }
        /// at Place
        pub enum Place { Page(PlacePage), Line(PlaceLine) }
        /// at Place/oneOf/0
        pub struct PlacePage {
            /// at Place/oneOf/0/properties/page
            pub page: i32,
        }
        /// at Place/oneOf/1
        pub struct PlaceLine {
            /// at Place/oneOf/1/properties/line
            pub line: i32,
        }
    ";
    let schemas = json!({ "Book": book, "Place": place });
    let files = written(&document(&schemas), ADD, types).unwrap();
    let code = files
        .get("defaults.rs")
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for expected in [
        "service::Place::Line(service::PlaceLine { line: 1_234_567 })",
        r#"serde_json::json!( { "big" : 5_000_000_000_i64, "none" : null, "part" : 0.123_45_f64 } )"#,
    ] {
        let squeeze = |text: &str| text.replace([' ', ','], "");
        assert!(
            squeeze(&code).contains(&squeeze(expected)),
            "{expected}\nis not in\n{code}"
        );
    }
}

/// A document with one operation, `getBooks`, that takes this parameter in its query.
fn asking(parameter: &Value, schemas: &Value) -> Value {
    let mut parameter = parameter.clone();
    let members = parameter.as_object_mut().unwrap();
    members.insert("in".to_owned(), json!("query"));
    let answers = json!({ "204": { "description": "Nothing is there." } });
    let get = json!({ "operationId": "getBooks", "parameters": [parameter], "responses": answers });
    let mut whole = document(schemas);
    let members = whole.as_object_mut().unwrap();
    members.insert("paths".to_owned(), json!({ "/books": { "get": get } }));
    whole
}

#[test]
fn a_type_can_stand_beside_the_interface() {
    let sort = json!({
        "type": "string", "enum": ["by-name", "by-age"], "default": "by-age", "x-secret": true,
    });
    let methods = "
        /// `GET /books`
        async fn get_books(&self, sort: ::std::option::Option<GetBooksSort>) -> GetBooksResponse;
    ";
    let types = r#"
        // beside
#[derive(Debug, Clone)]
pub enum GetBooksSort {
    #[serde(rename = "by-name")]
    ByName,
    #[serde(rename = "by-age")]
    ByAge,
}
"#;
    let asked = json!({ "name": "sort", "schema": sort });
    let files = written(&asking(&asked, &json!({})), methods, types).unwrap();
    for (file, expected) in [
        ("defaults.rs", "sort: Option<service::GetBooksSort>"),
        (
            "defaults.rs",
            "sort.get_or_insert(service::GetBooksSort::ByAge);",
        ),
        ("secrets.rs", "impl fmt::Debug for service::GetBooksSort"),
        ("service/server/api.rs", "#[derive(Clone)]"),
    ] {
        let code = files.get(file).unwrap();
        assert!(code.contains(expected), "{expected}\nis not in\n{code}");
    }
}

#[test]
fn a_type_with_a_name_of_rust_is_one_of_the_service() {
    let book = json!({ "type": "object", "properties": {
        "extra": { "default": "a" }, "pages": { "$ref": "#/components/schemas/Value" },
    } });
    let value = json!({ "type": "object", "properties": {
        "count": { "type": "integer", "format": "int32", "default": 5 },
    } });
    let types = "
        /// at Book
        pub struct Book {
            /// at Book/properties/extra
            pub extra: Option<serde_json::Value>,
            pub pages: Option<Value>,
        }
        /// at Value
        pub struct Value {
            /// at Value/properties/count
            pub count: Option<i32>,
        }
        /// at Option
        pub struct OptionType {
            /// at Option/properties/count
            pub count: Option<i32>,
        }
    ";
    let schemas = json!({ "Book": book, "Value": value, "Option": value });
    let methods = "
        /// `POST /books`
        async fn add_book(&self, body: Book) -> AddBookResponse;
    ";
    let files = written(&document(&schemas), methods, types).unwrap();
    let code = files.get("defaults.rs").unwrap();
    for expected in [
        r#"serde_json::json!("a")"#,
        "self.pages.fill();",
        "impl Fill for service::Value",
    ] {
        assert!(code.contains(expected), "{expected}\nis not in\n{code}");
    }

    let methods = methods.replace("Book)", "super::super::types::OptionType)");
    let mut document = document(&schemas);
    let body = document
        .pointer_mut("/paths/~1books/post/requestBody/content/application~1json")
        .unwrap();
    *body = json!({ "schema": { "$ref": "#/components/schemas/Option" } });
    let files = written(&document, &methods, types).unwrap();
    let code = files.get("defaults.rs").unwrap();
    assert!(code.contains("mut body: service::OptionType"), "{code}");
}

/// What a file takes by name goes before the types, which it takes all together.
#[test]
fn a_type_that_something_else_hides_is_refused() {
    for name in ["StatusCode", "T"] {
        let types = format!(
            "
            /// at {name}
            pub struct {name} {{}}
            // in the router
            use ::axum::{{http::StatusCode, response::IntoResponse as _}};
            use super::super::types::*;
            "
        );
        let schemas = json!({ name: { "type": "object" } });
        let mut whole = document(&schemas);
        whole["paths"]["/books"]["post"]["requestBody"]["content"]["application/json"]["schema"]
            ["$ref"] = json!(format!("#/components/schemas/{name}"));
        let said = written(&whole, ADD, &types).unwrap_err();
        let expected = format!(
            "openapi.json: #/components/schemas/{name}\n  \
             openapi-to-rust gives the name `{name}` to something else too.\n"
        );
        assert!(said.starts_with(&expected), "{said}");
    }
}

#[test]
fn two_types_with_one_name_are_refused() {
    let types = "
        /// at GetBooksSort
        pub struct GetBooksSort {}
        // beside
        pub enum GetBooksSort { A }
    ";
    let methods = "
        /// `GET /books`
        async fn get_books(&self, sort: Option<GetBooksSort>) -> GetBooksResponse;
    ";
    let sort = json!({ "type": "string", "enum": ["a"] });
    let asked = json!({ "name": "sort", "schema": sort });
    let schemas = json!({ "GetBooksSort": { "type": "object" } });
    let said = written(&asking(&asked, &schemas), methods, types).unwrap_err();
    let expected = concat!(
        "openapi.json: #/components/schemas/GetBooksSort\n",
        "  openapi-to-rust gives the name `GetBooksSort` to something else too.\n",
        "  What to do: rename the schema.\n",
        "\n",
        "refused: 1 problem",
    );
    assert_eq!(said, expected);
}

/// openapi-to-rust looks at `type` alone. It would refuse the right values of another.
#[test]
fn a_parameter_of_another_type_than_its_schema_is_refused() {
    let number = json!({ "$ref": "#/components/schemas/Number" });
    let schemas = json!({ "Number": { "type": "integer" }, "Text": { "type": "string" } });
    let said = |kind: &str, schema: &Value| {
        let methods = format!(
            "/// `GET /books`
            async fn get_books(&self, page: Option<{kind}>) -> GetBooksResponse;"
        );
        let asked = json!({ "name": "page", "schema": schema });
        written(&asking(&asked, &schemas), &methods, "").map(|_| ())
    };
    let expected = |taken: &str| {
        format!(
            "openapi.json: #/paths/~1books/get/parameters/0\n  \
             openapi-to-rust takes this parameter for {taken}, and its schema does not say \
             that it is one.\n  \
             What to do: write in the schema itself the `type` that all values have.\n\n\
             refused: 1 problem"
        )
    };
    for schema in [
        number.clone(),
        json!({}),
        json!({ "allOf": [number] }),
        json!({ "anyOf": [number, { "type": "null" }] }),
        json!({ "oneOf": [number, { "type": "string" }] }),
        json!({ "enum": [1, 2] }),
        json!({ "const": true }),
    ] {
        let said = said("String", &schema).unwrap_err();
        assert_eq!(said, expected("a text"), "{schema}");
    }
    let both = json!({ "type": ["integer", "string"] });
    assert_eq!(said("i64", &both).unwrap_err(), expected("a whole number"));

    for (kind, schema) in [
        ("String", json!({ "$ref": "#/components/schemas/Text" })),
        ("String", json!({ "type": ["string", "null"] })),
        ("String", json!({ "const": "a" })),
        ("String", json!({ "enum": ["a", "b", null] })),
        (
            "String",
            json!({ "allOf": [{ "$ref": "#/components/schemas/Text" }, { "maxLength": 5 }] }),
        ),
        (
            "String",
            json!({ "anyOf": [{ "type": "string" }, { "type": "null" }] }),
        ),
        ("i32", number),
        ("f64", json!({ "type": "number" })),
        ("bool", json!({ "type": "boolean" })),
    ] {
        assert_eq!(said(kind, &schema), Ok(()), "{schema}");
    }
}

/// openapi-to-rust counts the parameters whose names are one in Rust.
#[test]
fn names_that_are_one_in_rust_are_told_apart() {
    let one = |name: &str, within: &str, rest: &Value| {
        let mut one = json!({ "name": name, "in": within, "schema": { "type": "string" } });
        one.as_object_mut()
            .unwrap()
            .extend(rest.as_object().unwrap().clone());
        one
    };
    let mut document = asking(&one("page-key", "query", &json!({})), &json!({}));
    let get = document.pointer_mut("/paths/~1books/get").unwrap();
    get["parameters"] = json!([
        one("page-key", "query", &json!({})),
        one("pageKey", "query", &json!({ "x-secret": true })),
        one("Page_Key", "header", &json!({})),
    ]);
    let methods = "
        /// `GET /books`
        async fn get_books(
            &self,
            page_key: Option<String>,
            page_key_2: Option<String>,
            page_key_3: Option<String>,
        ) -> GetBooksResponse;
    ";
    let query = "
/// Of `GET /books`.
#[derive(Debug, Clone)]
pub struct GetBooksQuery {
    pub page_key: Option<String>,
    pub page_key_2: Option<String>,
}
";
    let files = written(&document, methods, &format!("// in the router{query}")).unwrap();
    let calls = files.get("calls.rs").unwrap();
    for expected in [
        r#"let page_key = arguments.take("page-key")?;"#,
        r#"let page_key_2 = arguments.take("pageKey")?;"#,
        r#"let page_key_3 = arguments.take("Page_Key")?;"#,
    ] {
        assert!(calls.contains(expected), "{expected}\nis not in\n{calls}");
    }
    // Either could be the secret one, so neither is printed.
    let secrets = files.get("secrets.rs").unwrap();
    for field in ["page_key", "page_key_2"] {
        let expected = format!(r#".field("{field}", &hidden(&self.{field}))"#);
        assert!(
            secrets.contains(&expected),
            "{expected}\nis not in\n{secrets}"
        );
    }
}

/// openapi-to-rust would stop with words that name neither the operation nor the reason, or
/// write calls that lead to something else.
#[test]
fn an_operation_that_rust_cannot_name_is_refused() {
    for (id, what) in [
        ("type", "`type`, which Rust does not take"),
        ("Self", "`self`, which Rust does not take"),
        ("2fast", "`2fast`, which Rust does not take"),
        ("clone", "`clone`, as one that Rust itself brings"),
        ("tryInto", "`try_into`, as one that Rust itself brings"),
    ] {
        let mut document = document(&json!({ "Book": { "type": "string" } }));
        document["paths"]["/books"]["post"]["operationId"] = json!(id);
        let whole = document.to_string();
        let source = |name, text| Source { name, text };
        let settings = source("openapi-mcp-rust.toml", SETTINGS);
        let plan = Plan::read(settings, source("openapi.json", &whole));
        let expected = format!(
            "openapi.json: #/paths/~1books/post\n  \
             The method of the interface would be named {what}.\n  \
             What to do: give the operation another `operationId`.\n\n\
             refused: 1 problem"
        );
        assert_eq!(plan.unwrap_err().to_string(), expected);
    }
}

#[test]
fn an_operation_can_have_the_name_of_something_in_the_code() -> Result<(), String> {
    for name in ["run", "logic", "arguments", "operation"] {
        let mut document = document(&json!({ "Book": { "type": "string" } }));
        document["paths"]["/books"]["post"]["operationId"] = json!(name);
        let methods = format!(
            "/// `POST /books`
             async fn {name}(&self, body: Book) -> AddBookResponse;"
        );
        let files = written(&document, &methods, "/// at Book\npub type Book = String;")?;
        let calls = &files["calls.rs"];
        let call = format!("\"{name}\" => self::{name}(logic, arguments).await,");
        assert!(calls.contains(&call), "{calls}");
        let functions = calls
            .lines()
            .filter(|line| line.contains(" fn ") && !line.starts_with(' '));
        assert_eq!(functions.count(), 1, "{calls}");
    }
    Ok(())
}

/// openapi-to-rust makes names of types from the words of a description. So the code comes
/// from the document with numbers, and only its comments from the words.
#[test]
fn the_words_of_a_document_stand_only_in_comments() -> Result<(), String> {
    let schemas = json!({ "Book": {
        "description": "A document.\r\n\nIt has \"pages\".\rAnd a cover.  \n",
        "type": "object",
        "properties": { "title": { "type": "string" } },
    } });
    let source = Source {
        name: "openapi.json",
        text: &document(&schemas).to_string(),
    };
    let plan = Plan::read(
        Source {
            name: "openapi-mcp-rust.toml",
            text: SETTINGS,
        },
        source,
    );
    let plan = plan.map_err(|refusal| refusal.to_string())?;
    let numbered = Numbered::new(&plan.joined.document);
    let number = |place: &str| {
        numbered
            .document
            .at(&format!("{place}/description"))
            .cloned()
    };
    let book = number("/components/schemas/Book").unwrap_or_default();
    let title = number("/components/schemas/Book/properties/title").unwrap_or_default();
    let code = |book: &str, title: &str| {
        let text = format!("{book}pub struct Book {{\n{title}    pub title: String,\n}}\n");
        Files::from([(TYPES.to_owned(), text)])
    };
    let numbers = [book, title].map(|number| number.as_str().unwrap_or_default().to_owned());
    let told = numbered.told(code(
        &format!("///{}\n", numbers[0]),
        &format!("    ///{}\n", numbers[1]),
    ))?;
    let words = "/// A document.\n///\n/// It has \"pages\".\n/// And a cover.\n";
    assert_eq!(told, code(words, ""));

    let odd = code(&format!("/// Of {}.\n", numbers[0]), "");
    let expected =
        "a description stands where this program does not look for one, in server/types.rs";
    assert_eq!(
        numbered.told(odd).unwrap_err(),
        expected.replace("server/types.rs", TYPES)
    );
    Ok(())
}

/// openapi-to-rust would write both as one variant when they stand in a parameter itself.
#[test]
fn values_that_are_one_in_rust_are_refused() {
    let methods = "
        /// `GET /books`
        async fn get_books(&self, sort: Option<GetBooksSort>) -> GetBooksResponse;
    ";
    let types = r#"
        // beside
        pub enum GetBooksSort {
            #[serde(rename = "name")]
            Name,
            #[serde(rename = "NAME")]
            Name,
        }
    "#;
    let sort = json!({ "type": "string", "enum": ["name", "NAME"] });
    let asked = json!({ "name": "sort", "schema": sort });
    let said = written(&asking(&asked, &json!({})), methods, types).unwrap_err();
    let expected = concat!(
        "openapi.json: #/paths/~1books/get/parameters/0/schema\n",
        "  The values `name` and `NAME` would get one name in the code, `Name`.\n",
        "  What to do: rename one of them, or move the schema to `components/schemas`.\n",
        "\n",
        "refused: 1 problem",
    );
    assert_eq!(said, expected);
}

#[test]
fn a_contract_without_tools_gives_code_without_a_warning() {
    let mut document = document(&json!({ "Book": { "type": "string", "default": "" } }));
    document["paths"]["/books"]["post"]["x-called"] = json!("inside");
    let types = "
        /// at Book
        pub type Book = String;
    ";
    let files = written(&document, ADD, types).unwrap();
    let code = files.get("calls.rs").unwrap();
    assert!(code.contains("fn run<T: Logic>("), "{code}");
    for unused in [
        "arguments: Arguments",
        "logic: &Defaults",
        "use super::service",
    ] {
        assert!(!code.contains(unused), "{unused}\nis in\n{code}");
    }
}

#[test]
fn an_empty_text_is_written_as_rust_likes_it() {
    let title = json!({ "type": "string", "default": "" });
    let book = json!({ "type": "object", "properties": { "title": title } });
    let types = "
        /// at Book
        pub struct Book {
            /// at Book/properties/title
            pub title: Option<String>,
        }
    ";
    let files = written(&document(&json!({ "Book": book })), ADD, types).unwrap();
    let code = files.get("defaults.rs").unwrap();
    assert!(
        code.contains("self.title.get_or_insert_default();"),
        "{code}"
    );
}

#[test]
fn a_default_can_stand_behind_all_of() {
    let limit = json!({ "type": "integer", "format": "int32", "default": 20 });
    let book = json!({ "type": "object", "properties": {
        "pages": { "allOf": [{ "$ref": "#/components/schemas/Limit" }] },
    } });
    let types = "
        /// at Book
        pub struct Book {
            /// at Book/properties/pages
            pub pages: Option<Limit>,
        }
        /// at Limit
        pub type Limit = i32;
    ";
    let schemas = json!({ "Book": book, "Limit": limit });
    let files = written(&document(&schemas), ADD, types).unwrap();
    let code = files.get("defaults.rs").unwrap();
    assert!(code.contains("self.pages.get_or_insert(20);"), "{code}");
}

/// A body with nothing in it takes the place of one that was left out only when the contract
/// takes such a body.
#[test]
fn only_a_body_that_may_be_empty_is_made_when_it_was_left_out() {
    let types = "
        /// at Book
        pub struct Book {
            /// at Book/properties/pages
            pub pages: Option<i32>,
            #[serde(flatten)]
            pub additional_properties: BTreeMap<String, serde_json::Value>,
        }
    ";
    let is_made = |change: &Value| {
        let pages = json!({ "type": "integer", "format": "int32", "default": 20 });
        let mut book = json!({ "type": "object", "properties": { "pages": pages } });
        let members = book.as_object_mut().unwrap();
        members.extend(change.as_object().unwrap().clone());
        let mut document = document(&json!({ "Book": book }));
        document["paths"]["/books"]["post"]["requestBody"]["required"] = json!(false);
        let methods = ADD.replace("body: Book", "body: Option<Book>");
        let files = written(&document, &methods, types).unwrap();
        let code = files.get("defaults.rs").unwrap();
        assert!(code.contains("body.fill();"), "{code}");
        code.contains("if body.is_none() {")
    };
    assert!(is_made(&json!({})));
    assert!(is_made(&json!({ "minProperties": 0, "required": [] })));
    for change in [
        json!({ "minProperties": 1 }),
        json!({ "required": ["title"] }),
        json!({ "anyOf": [{ "required": ["pages"] }, { "required": ["title"] }] }),
        json!({ "allOf": [{ "required": ["title"] }] }),
        json!({ "not": { "maxProperties": 0 } }),
    ] {
        assert!(!is_made(&change), "{change}");
    }
}

/// Each stands where no member of a structure is written for it.
#[test]
fn a_default_that_nothing_puts_in_is_refused() {
    let five = json!({ "type": "integer", "default": 5 });
    let types = "
        /// at Book
        pub struct Book {
            /// at Book/properties/pages
            pub pages: Option<serde_json::Value>,
        }
    ";
    let at = "#/components/schemas/Book/properties/pages";
    for (pages, place) in [
        (json!({ "anyOf": [five, { "type": "null" }] }), "/anyOf/0"),
        (json!({ "allOf": [five, { "default": 6 }] }), "/allOf/0"),
        (
            json!({ "prefixItems": [{ "properties": { "from": five } }] }),
            "/prefixItems/0/properties/from",
        ),
        (
            json!({ "if": { "type": "object" }, "then": { "properties": { "from": five } } }),
            "/then/properties/from",
        ),
        (
            json!({ "additionalProperties": { "properties": { "from": five } } }),
            "/additionalProperties/properties/from",
        ),
    ] {
        let book = json!({ "type": "object", "properties": { "pages": pages } });
        let said = written(&document(&json!({ "Book": book })), ADD, types).unwrap_err();
        let expected = format!(
            "openapi.json: {at}{place}\n  \
             The default 5 stands where this program cannot put it in.\n  \
             What to do: take it out, and say in the description what is done without the \
             value."
        );
        assert!(said.starts_with(&expected), "{said}\nis not\n{expected}");
    }

    // A value of a list and one that has to be there are never left out.
    let line = json!({ "type": "object", "required": ["from"], "properties": { "from": five } });
    for pages in [
        json!({ "type": "array", "items": five }),
        json!({ "not": five }),
        json!({ "anyOf": [line, { "type": "null" }] }),
        json!({ "anyOf": [{ "type": "integer", "default": null }] }),
    ] {
        let book = json!({ "type": "object", "properties": { "pages": pages } });
        let said = written(&document(&json!({ "Book": book })), ADD, types);
        assert!(said.is_ok(), "{pages}\n{said:?}");
    }
}

/// openapi-to-rust would write `type Book = Vec<Book>`, which Rust does not take.
#[test]
fn a_type_that_is_nothing_but_itself_is_refused() {
    let types = "
        /// at Book
        pub type Book = Vec<Book>;
    ";
    let book = json!({ "type": "array", "items": { "$ref": "#/components/schemas/Book" } });
    let said = written(&document(&json!({ "Book": book })), ADD, types).unwrap_err();
    let expected = concat!(
        "openapi.json: #/components/schemas/Book\n",
        "  The type `Book` would be nothing but itself again.\n",
        "  What to do: put what it holds into a member of an object.\n",
        "\n",
        "refused: 1 problem",
    );
    assert_eq!(said, expected);
}

/// openapi-to-rust leaves out in silence what its check cannot do.
#[test]
fn a_limit_that_nothing_checks_is_refused() {
    let said = |book: &Value| {
        let types = "
            /// at Book
            pub type Book = String;
        ";
        written(&document(&json!({ "Book": book })), ADD, types).map(|_| ())
    };
    let pattern = |pattern: &str| {
        format!(
            "openapi.json: #/components/schemas/Book\n  \
             Rust does not take the pattern `{pattern}`, and nothing would check it.\n  \
             What to do: write a simpler one, without looking ahead or back and without \
             references to a group.\n\n\
             refused: 1 problem"
        )
    };
    let ahead = "^(?!the)[a-z]+$";
    // The next two are fine for Rust, but not as the check reads them, and the last one is too
    // large. With one of them a program would answer no request at all.
    for odd in [ahead, "^[a--b]$", r"^\a$", r"^(\w{1000}){1000}$"] {
        let text = json!({ "type": "string", "pattern": odd });
        assert_eq!(said(&text).unwrap_err(), pattern(odd));
    }
    let names = json!({ "type": "object", "patternProperties": { ahead: {}, "^[a-z]+$": {} } });
    assert_eq!(said(&names).unwrap_err(), pattern(ahead));

    let whole = json!({ "type": "string", "contentSchema": { "type": "integer" } });
    let expected = concat!(
        "openapi.json: #/components/schemas/Book\n",
        "  openapi-to-rust leaves out the key `contentSchema`, and nothing would check it.\n",
        "  What to do: take it out, and say in the description what it demands.\n",
        "\n",
        "refused: 1 problem",
    );
    assert_eq!(said(&whole).unwrap_err(), expected);

    let right = json!({ "type": "string", "pattern": "^[a-z]+$", "maxLength": 5 });
    assert_eq!(said(&right), Ok(()));
}

#[test]
fn code_that_is_not_known_stops_the_program() {
    let book = json!({ "type": "object", "properties": { "title": { "type": "string" } } });
    let mut document = document(&json!({ "Book": book }));
    let types = "
        /// at Book
        pub struct Book {
            /// at Book/properties/title
            pub title: Option<String>,
        }
    ";
    let other = ADD.replace("body: Book", "body: Book, colour: String");
    let without = ADD.replace("body: Book", "");
    let elsewhere = ADD.replace("/books", "/book");
    for (methods, expected) in [
        (
            other.as_str(),
            "the argument `colour` of addBook is not known",
        ),
        (&without, "the method for addBook takes no body"),
        (&elsewhere, "it wrote no method for addBook, `POST /books`"),
    ] {
        let said = written(&document, methods, types).unwrap_err();
        let expected =
            format!("The code of openapi-to-rust is not what this program knows: {expected}.");
        assert_eq!(said, expected);
    }

    let shelf = json!([{ "name": "shelf", "in": "query", "schema": { "type": "integer" } }]);
    let operation = document
        .pointer_mut("/paths/~1books/post")
        .unwrap()
        .as_object_mut()
        .unwrap();
    operation.insert("parameters".to_owned(), shelf);
    let said = written(&document, ADD, types).unwrap_err();
    assert!(
        said.contains("the method for addBook takes no `shelf`"),
        "{said}"
    );
}

/// axum stops the program on two such addresses.
#[test]
fn addresses_that_a_request_cannot_tell_apart_are_refused() {
    let operation = |id: &str, name: &str| {
        let name =
            json!({ "name": name, "in": "path", "required": true, "schema": { "type": "string" } });
        let answers = json!({ "204": { "description": "Done." } });
        json!({ "operationId": id, "parameters": [name], "responses": answers })
    };
    let mut document = document(&json!({}));
    let methods = "
        /// `GET /books/{isbn}.json`
        async fn get_book(&self, isbn: String) -> GetBookResponse;
        /// `PUT /books/{id}`
        async fn put_book(&self, id: String) -> PutBookResponse;
        /// `GET /books/{id}/loans`
        async fn get_loans(&self, id: String) -> GetLoansResponse;
    ";
    let mut paths = json!({
        "/books/{isbn}.json": { "get": operation("getBook", "isbn") },
        "/books/{id}": { "put": operation("putBook", "id") },
        "/books/{id}/loans": { "get": operation("getLoans", "id") },
    });
    document
        .as_object_mut()
        .unwrap()
        .insert("paths".to_owned(), paths.clone());
    let expected = concat!(
        "openapi.json: #/paths/~1books~1{isbn}.json/get\n",
        "  A request cannot tell this address from `/books/{id}`: only the name of a ",
        "parameter is another.\n",
        "  What to do: give the parameter one name in both.\n",
        "\n",
        "refused: 1 problem",
    );
    assert_eq!(written(&document, methods, "").unwrap_err(), expected);

    // A route that nobody can ask for is not there.
    let hidden = paths.pointer_mut("/~1books~1{isbn}.json/get").unwrap();
    hidden
        .as_object_mut()
        .unwrap()
        .insert("x-called".to_owned(), json!("inside"));
    document
        .as_object_mut()
        .unwrap()
        .insert("paths".to_owned(), paths);
    let files = written(&document, methods, "").unwrap();
    let router = files.get("service/server/router.rs").unwrap();
    assert!(!router.contains("get_book_handler"), "{router}");
    assert!(!files.contains_key("neighbours.rs"));

    // A neighbour can ask for it, so there it is, and there the addresses have to differ.
    let settings = format!("neighbours = true\n{SETTINGS}");
    let said = written_as(&settings, &document, methods, "").unwrap_err();
    assert_eq!(said, expected);
}

#[test]
fn neighbours_have_routes_of_their_own_to_every_operation() {
    let answers = json!({ "204": { "description": "Done." } });
    let mut document = document(&json!({}));
    let paths = json!({
        "/books": { "get": { "operationId": "countBooks", "responses": answers } },
        "/shelf": { "get": {
            "operationId": "clearShelf", "responses": answers, "x-called": "inside",
        } },
    });
    document
        .as_object_mut()
        .unwrap()
        .insert("paths".to_owned(), paths);
    let methods = "
        /// `GET /books`
        async fn count_books(&self) -> CountBooksResponse;
        /// `GET /shelf`
        async fn clear_shelf(&self) -> ClearShelfResponse;
    ";
    let settings = format!("neighbours = true\n{SETTINGS}");
    let files = written_as(&settings, &document, methods, "").unwrap();
    let router = files.get("service/server/router.rs").unwrap();
    let (outside, neighbours) = router
        .split_once("pub fn server_api_router_to_neighbours<T>(api: T)")
        .unwrap();
    assert!(outside.contains("count_books_handler::<T>"), "{outside}");
    assert!(!outside.contains("clear_shelf_handler::<T>"), "{outside}");
    assert!(neighbours.contains("count_books_handler::<T>"));
    assert!(neighbours.contains("clear_shelf_handler::<T>"));

    let defaults = files.get("defaults.rs").unwrap();
    assert!(defaults.contains("service::server_api_router_to_neighbours("));
    assert!(files.contains_key("neighbours.rs"));
    let whole = files.get("mod.rs").unwrap();
    assert!(whole.contains("mod neighbours;"), "{whole}");
}

#[test]
fn a_route_is_the_one_of_axum() {
    let mut whole = document(&json!({}));
    let name =
        json!([{ "name": "isbn", "in": "path", "required": true, "schema": { "type": "string" } }]);
    let answers = json!({ "204": { "description": "Done." } });
    let get = json!({ "operationId": "getBook", "parameters": name, "responses": answers });
    let paths = json!({ "/books/{isbn}.json": { "get": get } });
    whole
        .as_object_mut()
        .unwrap()
        .insert("paths".to_owned(), paths);
    let methods = "
        /// `GET /books/{isbn}.json`
        async fn get_book(&self, isbn: String) -> GetBookResponse;
    ";
    let files = written(&whole, methods, "").unwrap();
    let code = files.get("contract.rs").unwrap();
    for expected in [
        r#"path: "/books/{isbn}.json","#,
        r#"route: "/books/{isbn}","#,
    ] {
        assert!(code.contains(expected), "{expected}\nis not in\n{code}");
    }
}

#[test]
fn a_mark_gets_a_name_that_rust_takes() {
    let book = json!({
        "type": "object", "x-type": ["paper", 1], "x-2nd": true, "properties": {},
    });
    let types = "
        /// at Book
        pub struct Book {}
    ";
    let files = written(&document(&json!({ "Book": book })), ADD, types).unwrap();
    let code = files.get("contract.rs").unwrap();
    for expected in [
        "pub r#type: Option<&'static str>,",
        "pub _2nd: Option<bool>,",
        r#"r#type: Some("[\"paper\",1]"),"#,
    ] {
        assert!(code.contains(expected), "{expected}\nis not in\n{code}");
    }
}

/// A list of texts, of numbers or of booleans is one in the code too. All else that is no
/// plain value stands there as JSON.
#[test]
fn a_mark_with_a_list_has_a_type() {
    let schemas = json!({
        "Book": {
            "type": "object", "properties": {},
            "x-topics": ["paper", "ink"], "x-days": [1, -20000], "x-kept": { "for": [1] },
        },
        "Card": { "type": "string", "x-topics": [], "x-days": [], "x-kept": ["a", 1] },
    });
    let types = "
        /// at Book
        pub struct Book {}
    ";
    let files = written(&document(&schemas), ADD, types).unwrap();
    let code = files.get("contract.rs").unwrap();
    for expected in [
        "/// The mark `x-topics`.\n    pub topics: Option<&'static [&'static str]>,",
        "/// The mark `x-days`.\n    pub days: Option<&'static [i64]>,",
        "/// The mark `x-kept`, as JSON.\n    pub kept: Option<&'static str>,",
        r#"topics: Some(&["paper", "ink"]),"#,
        "days: Some(&[1, -20_000]),",
        r#"kept: Some("{\"for\":[1]}"),"#,
        "topics: Some(&[]),",
        "days: Some(&[]),",
        r#"kept: Some("[\"a\",1]"),"#,
    ] {
        assert!(code.contains(expected), "{expected}\nis not in\n{code}");
    }
}

/// openapi-to-rust writes a long reader for each `oneOf`. One that is only in answers is read
/// by nobody, and neither is what holds it.
#[test]
fn only_what_a_request_holds_can_be_read() {
    let text = json!({ "type": "string" });
    let choice = |name: &str| json!({ "$ref": format!("#/components/schemas/{name}") });
    let one = json!({ "oneOf": [text, { "type": "integer" }] });
    let schemas = json!({
        "Book": { "type": "object", "properties": { "liked": choice("Liked") } },
        "Liked": one,
        "Lost": one,
        "Card": { "type": "object", "properties": { "lost": choice("Lost") } },
        "Cards": { "type": "object", "properties": { "all": { "type": "array", "items": choice("Card") } } },
        "Desk": { "type": "object", "properties": { "row": text } },
    });
    let types = "
        /// at Book
        #[derive(Debug, Clone, Deserialize, Serialize)]
        pub struct Book { pub liked: Option<Box<Liked>> }
        /// at Liked
        #[derive(Debug, Clone)]
        pub enum Liked { Text(String), Number(i64) }
        impl<'de> Deserialize<'de> for Liked { fn read_liked() {} }
        /// at Lost
        #[derive(Debug, Clone)]
        pub enum Lost { Text(String), Number(i64) }
        impl Serialize for Lost { fn write_lost() {} }
        impl<'de> Deserialize<'de> for Lost { fn read_lost() {} }
        /// at Card
        #[derive(Debug, Clone, Deserialize, Serialize)]
        pub struct Card { pub lost: Option<Lost> }
        pub type Pile = Vec<Card>;
        /// at Cards
        #[derive(Debug, Deserialize, Clone)]
        pub struct Cards { pub all: Option<Pile> }
        /// at Desk
        #[derive(Debug, Clone, Deserialize, Serialize)]
        pub struct Desk { pub row: Option<String> }
    ";
    let types: Vec<_> = types.lines().map(str::trim).collect();
    let files = written(&document(&schemas), ADD, &types.join("\n")).unwrap();
    let code = files.get("service/types.rs").unwrap();
    let lines: Vec<_> = code.lines().map(str::trim).collect();
    let before = |name: &str| {
        let at = lines
            .iter()
            .position(|line| line.starts_with(name))
            .unwrap();
        *lines.get(at - 1).unwrap()
    };
    // What a program may keep somewhere stays as it was, when it costs nothing.
    let read = "#[derive(Debug, Clone, Deserialize, Serialize)]";
    assert_eq!(before("pub struct Book"), read);
    assert_eq!(before("pub struct Desk"), read);
    assert_eq!(
        before("pub struct Card "),
        "#[derive(Debug, Clone, Serialize)]"
    );
    assert_eq!(before("pub struct Cards"), "#[derive(Debug, Clone)]");
    assert!(
        code.contains("read_liked") && code.contains("write_lost"),
        "{code}"
    );
    assert!(!code.contains("read_lost"), "{code}");
    assert!(!code.contains("Deserialize<'de> for Lost"), "{code}");
}
