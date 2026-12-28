//! The same over MCP, as an agent calls it.

use reqwest::Method;
use rmcp::{
    RoleClient, ServiceExt as _,
    model::{CallToolRequestParams, ContentBlock},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};

use crate::{
    NOVEL, RARE,
    programs::{FORMS, Form, Library},
};

pub struct Agent(RunningService<RoleClient, ()>);

impl Agent {
    pub async fn connect(program: &str, token: &str) -> Self {
        let config = StreamableHttpClientTransportConfig::with_uri(format!("{program}/mcp"));
        let config = config.auth_header(token);
        let transport = StreamableHttpClientTransport::from_config(config);
        Self(().serve(transport).await.unwrap())
    }

    async fn tools(&self) -> Vec<String> {
        let tools = self.0.list_all_tools().await.unwrap();
        tools
            .into_iter()
            .map(|tool| tool.name.into_owned())
            .collect()
    }

    /// The result of the tool, or its error.
    pub async fn call(&self, tool: &'static str, arguments: Value) -> Result<Value, String> {
        let Value::Object(arguments) = arguments else {
            panic!("no arguments");
        };
        let call = CallToolRequestParams::new(tool).with_arguments(arguments);
        let result = self.0.call_tool(call).await;
        let result = result.map_err(|error| error.to_string())?;
        let texts = result.content.iter().filter_map(ContentBlock::as_text);
        let text: String = texts.map(|text| text.text.as_str()).collect();
        if result.is_error == Some(true) {
            return Err(text);
        }
        Ok(result.structured_content.unwrap())
    }
}

#[tokio::test]
async fn an_agent_finds_every_tool_but_those_for_neighbours() {
    for form in FORMS {
        let library = Library::open(form).await;
        let token = library.token("anna");
        let mut tools = Agent::connect(&library.books, &token).await.tools().await;
        if form == Form::Apart {
            tools.extend(Agent::connect(&library.loans, &token).await.tools().await);
        }
        tools.sort();
        let expected = ["find_books", "get_book", "lend_book", "list_loans"];
        assert_eq!(tools, expected, "{form:?}");
        let agent = Agent::connect(&library.books, &token).await;
        let hidden = agent.call("take_copy", json!({ "id": NOVEL })).await;
        assert!(hidden.unwrap_err().contains("no such tool"), "{form:?}");
    }
}

#[tokio::test]
async fn a_tool_gives_the_answer_of_the_address() {
    for form in FORMS {
        let library = Library::open(form).await;
        let token = library.token("anna");
        let (books, loans) = (
            Agent::connect(&library.books, &token).await,
            Agent::connect(&library.loans, &token).await,
        );
        let address = format!("{}/books/{NOVEL}", library.books);
        let over_http = library.call(Method::GET, address, Some(&token), None).await;
        let over_mcp = books.call("get_book", json!({ "id": NOVEL })).await;
        assert_eq!(over_mcp.unwrap(), over_http.body, "{form:?}");

        let lent = loans.call("lend_book", json!({ "bookId": RARE })).await;
        let lent = lent.unwrap();
        assert_eq!(lent["title"], "Songs of Innocence", "{form:?}");
        let address = format!("{}/loans", library.loans);
        let mine = library.call(Method::GET, address.clone(), Some(&token), None);
        assert_eq!(mine.await.body["loans"], json!([lent]), "{form:?}");

        for (wrong, code) in [
            (json!({ "bookId": RARE }), "BOOK_NOT_THERE"),
            (json!({ "bookId": NOVEL, "days": 0 }), "INVALID_INPUT"),
        ] {
            let over_mcp = loans.call("lend_book", wrong.clone()).await;
            let over_mcp = over_mcp.unwrap_err();
            assert!(over_mcp.contains(code), "{form:?}: {over_mcp}");
            let over_http = library.call(Method::POST, address.clone(), Some(&token), Some(&wrong));
            assert_eq!(over_http.await.refusal().1, code, "{form:?}");
        }
        let journal = library.journal();
        let events = |event| journal.iter().filter(|line| line["event"] == event).count();
        assert_eq!(
            (events("BOOK_LENT"), events("COPY_TAKEN")),
            (5, 3),
            "{form:?}"
        );
    }
}

/// A client looks for it in the answer to the request, whatever it has asked for.
#[tokio::test]
async fn a_strange_agent_is_told_where_to_sign_in() {
    let library = Library::open(Form::Together).await;
    let address = format!("{}/mcp", library.books);
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let mut call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call" });
    call["params"] = json!({ "name": "list_loans", "arguments": {} });
    for message in [list, call] {
        let refused = library.call(Method::POST, address.clone(), None, Some(&message));
        let refused = refused.await;
        assert_eq!(refused.refusal(), (401, "SIGN_IN_NEEDED"), "{message}");
        let challenge = refused.header("www-authenticate");
        assert!(challenge.contains("resource_metadata"), "{challenge}");
    }
}
