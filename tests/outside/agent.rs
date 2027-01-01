//! The same over MCP, as an agent calls it.

use std::collections::BTreeMap;

use reqwest::header::ACCEPT;
use rmcp::{
    RoleClient,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, ContentBlock,
        Implementation, Tool,
    },
    service::{ClientLifecycleMode, ClientServiceExt as _, RunningService},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};

use crate::{
    GET_BOOK, LEND_BOOK, LIST_LOANS, NOVEL, RARE,
    programs::{FORMS, Form, Library, Reply},
};

pub struct Agent {
    pub session: RunningService<RoleClient, ClientConfig>,
    tools: BTreeMap<String, Tool>,
}

impl Agent {
    pub async fn connect(program: &str, token: Option<&str>) -> Self {
        let can = ClientCapabilities::default();
        Self::connect_as(program, token, can, ClientLifecycleMode::Initialize).await
    }

    /// One that says what else it can do, and by which way of MCP it comes.
    pub async fn connect_as(
        program: &str,
        token: Option<&str>,
        can: ClientCapabilities,
        way: ClientLifecycleMode,
    ) -> Self {
        let mut config = StreamableHttpClientTransportConfig::with_uri(format!("{program}/mcp"));
        if let Some(token) = token {
            config = config.auth_header(token);
        }
        let transport = StreamableHttpClientTransport::from_config(config);
        let agent = ClientConfig::new(can, Implementation::new("agent", "0.0.0"));
        let session = agent.serve_with_lifecycle(transport, way).await.unwrap();
        let tools = session.list_all_tools().await.unwrap().into_iter();
        let tools = tools.map(|tool| (tool.name.to_string(), tool)).collect();
        Self { session, tools }
    }

    /// Whether it finds this tool.
    pub fn has(&self, tool: &str) -> bool {
        self.tools.contains_key(tool)
    }

    /// The output of the tool, or the text of its error.
    pub async fn call(&self, tool: &'static str, input: &Value) -> Result<Value, String> {
        let result = self.session.call_tool(ask(tool, input)).await;
        self.read(tool, result.map_err(|error| error.to_string())?)
    }

    /// The output has to be what the schema of the tool says.
    pub fn read(&self, tool: &str, result: CallToolResult) -> Result<Value, String> {
        let texts = result.content.iter().filter_map(ContentBlock::as_text);
        let text: String = texts.map(|text| text.text.as_str()).collect();
        if result.is_error == Some(true) {
            return Err(text);
        }
        let output = result.structured_content.unwrap();
        let schema = self.tools[tool].output_schema.as_ref().unwrap();
        let schema = Value::Object((**schema).clone());
        jsonschema::validate(&schema, &output).unwrap();
        Ok(output)
    }
}

pub fn ask(tool: &'static str, input: &Value) -> CallToolRequestParams {
    CallToolRequestParams::new(tool).with_arguments(input.as_object().unwrap().clone())
}

#[tokio::test]
async fn an_agent_finds_the_methods_that_are_open() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let books = Agent::connect(&library.books, Some(&anna)).await;
        let loans = Agent::connect(&library.loans, Some(&anna)).await;
        let names = |agent: &Agent| agent.tools.keys().cloned().collect::<Vec<_>>();
        if form == Form::Together {
            let all = [
                "FindBooks",
                "GetBook",
                "GetOrder",
                "LendBook",
                "ListLoans",
                "OrderBook",
                "ReturnBook",
                "WaitForBook",
            ];
            assert_eq!(names(&books), all);
        } else {
            // The loans call it here over MCP too, but it is no task of an agent.
            let of_books = ["FindBooks", "GetBook", "GetOrder", "OrderBook"];
            assert_eq!(names(&books), of_books);
            assert_eq!(names(&loans), ["LendBook", "ListLoans", "ReturnBook"]);
        }
        // What each program is about, by the services that it has for an agent. The copies are none.
        let (of_books, of_loans, of_letters) = (
            "The books of the library, and how many copies of each stand on the shelf.\n\n\
             The wishes for books that the library does not have yet.",
            "Who has which book of the library, and until when.",
            "The letters of the library to its readers: a book that they wait for is back, or how long \
             they have\none. The library writes them by itself, also when nobody asks for a long time.",
        );
        let about = |agent: &Agent| agent.session.peer_info().unwrap().instructions.clone();
        if form == Form::Together {
            let all = [of_books, of_loans, of_letters].join("\n\n");
            assert_eq!(about(&books), Some(all));
        } else {
            assert_eq!(about(&books).as_deref(), Some(of_books), "{form:?}");
            assert_eq!(about(&loans).as_deref(), Some(of_loans), "{form:?}");
        }
        let hidden = books.call("TakeCopy", &json!({ "id": NOVEL })).await;
        assert!(hidden.unwrap_err().contains("There is no such tool."));
        let read_only = |agent: &Agent, tool: &str| {
            let annotations = agent.tools[tool].annotations.clone().unwrap();
            annotations.read_only_hint.unwrap_or_default()
        };
        // An agent learns before the call how it can end.
        let told = books.tools["GetBook"].description.clone().unwrap();
        assert!(told.ends_with("\n\nErrors: BOOK_NOT_FOUND"), "{told}");
        let told = books.tools["FindBooks"].description.clone().unwrap();
        assert!(!told.contains("Errors:"), "{told}");
        assert!(read_only(&books, "GetBook"), "{form:?}");
        assert!(!read_only(&loans, "LendBook"), "{form:?}");
    }
}

#[tokio::test]
async fn a_tool_gives_the_answer_of_its_method() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let books = Agent::connect(&library.books, Some(&anna)).await;
        let loans = Agent::connect(&library.loans, Some(&anna)).await;

        let lent = loans.call("LendBook", &json!({ "bookId": RARE })).await;
        let lent = lent.unwrap();
        assert_eq!(lent["loan"]["title"], "Songs of Innocence", "{form:?}");
        let mine = library.call(LIST_LOANS, Some(&anna), &json!({})).await;
        assert_eq!(mine.good(), json!({ "loans": [lent["loan"]] }), "{form:?}");

        // The second one has no copy left: the zero arrives over MCP too.
        for id in [NOVEL, RARE] {
            let input = json!({ "id": id });
            let over_connect = library.call(GET_BOOK, Some(&anna), &input).await.good();
            let over_mcp = books.call("GetBook", &input).await.unwrap();
            assert_eq!(over_mcp, over_connect, "{form:?}");
        }
        for (wrong, name) in [
            (json!({ "bookId": RARE }), " (BOOK_NOT_THERE)"),
            (json!({ "bookId": NOVEL, "days": 0 }), ""),
        ] {
            let over_mcp = loans.call("LendBook", &wrong).await.unwrap_err();
            let over_connect = library.call(LEND_BOOK, Some(&anna), &wrong).await.body;
            let said = |name: &str| over_connect[name].as_str().unwrap();
            let expected = format!("{}{name}: {}", said("code"), said("message"));
            assert_eq!(over_mcp, expected, "{form:?}");
        }
        // Each call stands in the journal once, over whatever protocol it came.
        assert_eq!(library.times("BOOK_LENT"), 5, "{form:?}");
        assert_eq!(library.times("COPY_TAKEN"), 3, "{form:?}");
    }
}

/// The schema says that there are no other fields. An agent that is not told of its mistake gets an
/// answer to another question. A program over Connect may be newer than this one, so there it is
/// passed over.
#[tokio::test]
async fn an_agent_hears_that_a_field_is_not_there() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let loans = Agent::connect(&library.loans, Some(&anna)).await;
        let input = json!({ "bookId": NOVEL, "day": 3 });
        let refused = loans.call("LendBook", &input).await.unwrap_err();
        assert!(refused.starts_with("invalid_argument: "), "{refused}");
        assert!(refused.contains("\"day\""), "{refused}");
        // Whoever looks at each call has seen this one too, and no book was lent.
        assert_eq!(library.times("BOOK_LENT"), 1, "{form:?}");
        let mine = loans.call("ListLoans", &json!({})).await.unwrap();
        assert_eq!(mine, json!({}), "{form:?}");
        // Proto has two names for a field, and both are good.
        let input = json!({ "book_id": NOVEL, "days": 3 });
        loans.call("LendBook", &input).await.unwrap();
        let input = json!({ "bookId": NOVEL, "day": 3 });
        library.call(LEND_BOOK, Some(&anna), &input).await.good();
    }
}

/// Without a token an agent may use what is open to everybody, and as soon as it wants more it is
/// told where to sign in, in the answer of HTTP: there a client of MCP looks for it.
#[tokio::test]
async fn a_strange_agent_is_told_where_to_sign_in() {
    let library = Library::open(Form::Apart).await;
    let stranger = Agent::connect(&library.books, None).await;
    let pride = json!({ "title": "pride" });
    let found = stranger.call("FindBooks", &pride).await.unwrap();
    assert_eq!(found["books"][0]["id"], NOVEL);

    let ask = async |program: &str, message: &Value| {
        let request = library.http.post(format!("{program}/mcp")).json(message);
        let request = request.header(ACCEPT, "application/json, text/event-stream");
        Reply::read(request.send().await.unwrap()).await
    };
    let call = |tool: &str, input: Value| {
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": input },
        })
    };
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    // The program with the loans has nothing for strangers, so it does not even name its tools.
    for (program, message) in [
        (&library.books, call("GetBook", json!({ "id": NOVEL }))),
        // What is wrong with its input it hears when it has signed in.
        (
            &library.books,
            call("GetBook", json!({ "id": NOVEL, "wrong": 1 })),
        ),
        (&library.loans, call("ListLoans", json!({}))),
        (&library.loans, list),
    ] {
        let refused = ask(program, &message).await;
        assert_eq!(refused.refusal(), (401, "unauthenticated"), "{message}");
        let challenge = refused.header("www-authenticate");
        assert!(
            challenge.contains("resource_metadata"),
            "{message}: {:?}",
            refused.headers
        );
    }
}

/// A page in a browser must not reach a program on the same machine.
#[tokio::test]
async fn a_page_of_another_site_gets_nothing() {
    let library = Library::open(Form::Together).await;
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let request = library.http.post(format!("{}/mcp", library.books));
    let request = request.header(ACCEPT, "application/json, text/event-stream");
    let request = request.header("origin", "https://a.test").json(&list);
    let refused = Reply::read(request.send().await.unwrap()).await;
    assert_eq!(refused.status, 403, "{refused:?}");
}
