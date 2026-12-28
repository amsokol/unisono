//! One process answers over HTTP and over MCP, and the same way to the same calls.

use std::{collections::HashMap, error::Error, sync::Arc};

use example_library::{
    Caller, Card, Desk, Entry, Library,
    api::{
        OPERATIONS, Service,
        service::{Book, BorrowBookRequestContent, Channel, Genre},
    },
    app,
};
use jiff::Timestamp;
use reqwest::{Method, StatusCode, header::AUTHORIZATION};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, RoleClient, ServiceError,
    model::{CacheScope, CallToolRequestParams, CallToolResult, ProtocolVersion},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinSet};

type Failed = Box<dyn Error + Send + Sync>;
type Checked = Result<(), Failed>;

const CARD: &str = "12345678";
const PIN: i32 = 4321;

/// How many books the library has, and how many readers, whose tokens are `reader-0`,
/// `reader-1` and so on.
const COUNT: usize = 200;

fn isbn(number: usize) -> String {
    format!("978{number:010}")
}

fn library() -> Library {
    let books = (0..COUNT).map(|number| Book {
        added: Timestamp::UNIX_EPOCH,
        authors: vec![format!("Author {}", number % 7)],
        details: Some(json!({ "pages": number })),
        genres: vec![if number == 0 {
            Genre::Children
        } else {
            Genre::Crime
        }],
        isbn: isbn(number),
        lent: 0,
        title: format!("Book {number:03}"),
    });
    let card = Card {
        number: CARD.to_owned(),
        pin: PIN,
    };
    Library::new(books.collect(), vec![card], || Timestamp::UNIX_EPOCH)
}

/// A library that is open, with both ways to it.
struct Open {
    address: String,
    library: Library,
    desk: Desk,
}

impl Open {
    async fn new() -> Result<Self, Failed> {
        let (library, desk) = (library(), Desk::default());
        let readers = (0..COUNT).map(|number| {
            let caller = Caller {
                name: format!("Reader {number}"),
                is_staff: false,
            };
            (format!("reader-{number}"), caller)
        });
        let staff = Caller {
            name: "Staff".to_owned(),
            is_staff: true,
        };
        let callers: HashMap<_, _> = readers.chain([("staff".to_owned(), staff)]).collect();
        let app = app(
            &Service::new(library.clone(), desk.clone()),
            Arc::new(callers),
        );
        // The routes work under another address too.
        let app = axum::Router::new().nest("/v1", app.clone()).merge(app);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = format!("http://{}", listener.local_addr()?);
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(Self {
            address,
            library,
            desk,
        })
    }

    /// The status and the text of the answer over HTTP.
    async fn http(
        &self,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<(String, String), Failed> {
        let method = Method::from_bytes(method.as_bytes())?;
        let client = reqwest::Client::new();
        let mut request = client.request(method, format!("{}{path}", self.address));
        if let Some(token) = token {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await?;
        Ok((response.status().to_string(), response.text().await?))
    }

    async fn mcp(&self, token: Option<&str>) -> Result<RunningService<RoleClient, ()>, Failed> {
        self.client(token, ClientLifecycleMode::Initialize).await
    }

    /// A client of the newest MCP, which sends each request by itself.
    async fn newest(&self) -> Result<RunningService<RoleClient, ()>, Failed> {
        let preferred_versions = vec![ProtocolVersion::V_2026_07_28];
        let newest = ClientLifecycleMode::Discover { preferred_versions };
        self.client(None, newest).await
    }

    async fn client(
        &self,
        token: Option<&str>,
        mode: ClientLifecycleMode,
    ) -> Result<RunningService<RoleClient, ()>, Failed> {
        let mut config =
            StreamableHttpClientTransportConfig::with_uri(format!("{}/mcp", self.address));
        if let Some(token) = token {
            config = config.auth_header(token);
        }
        let transport = StreamableHttpClientTransport::from_config(config);
        Ok(().serve_with_lifecycle(transport, mode).await?)
    }
}

async fn call(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    arguments: &Value,
) -> Result<CallToolResult, ServiceError> {
    let arguments = arguments.as_object().cloned().unwrap_or_default();
    let call = CallToolRequestParams::new(tool).with_arguments(arguments);
    client.call_tool(call).await
}

/// The text of a result.
fn text(result: &CallToolResult) -> &str {
    let content = result.content.first().and_then(|content| content.as_text());
    content.map_or("", |content| &content.text)
}

/// The same call, first as a tool with its arguments, then as a request.
type Same = (&'static str, Value, &'static str, String, Option<Value>);

/// Makes each call over HTTP to one library and over MCP to another, and compares.
async fn compare(token: Option<&str>, calls: Vec<Same>) -> Result<Vec<String>, Failed> {
    let (one, other) = (Open::new().await?, Open::new().await?);
    let client = other.mcp(token).await?;
    let mut statuses = Vec::new();
    for (tool, arguments, method, path, body) in calls {
        let (status, answer) = one.http(token, method, &path, body).await?;
        let result = call(&client, tool, &arguments).await?;
        if status.starts_with('2') {
            assert_eq!(result.is_error, Some(false), "{tool} {arguments}");
            let answer: Value = serde_json::from_str(&answer)?;
            assert_eq!(
                result.structured_content,
                Some(answer),
                "{tool} {arguments}"
            );
        } else {
            assert_eq!(result.is_error, Some(true), "{tool} {arguments}");
            let expected = format!("{status}\n{answer}");
            assert_eq!(text(&result), expected, "{tool} {arguments}");
        }
        statuses.push(status);
    }
    Ok(statuses)
}

#[tokio::test]
async fn the_same_call_gets_the_same_answer() -> Checked {
    let loan = |card: &str, pin: i32| json!({ "card": card, "pin": pin });
    let borrow = |number: usize, card: &str, pin: i32| -> Same {
        (
            "borrow_book",
            json!({ "isbn": isbn(number), "card": card, "pin": pin }),
            "POST",
            format!("/books/{}/loans", isbn(number)),
            Some(loan(card, pin)),
        )
    };
    let give_back = |loan: &str| -> Same {
        (
            "return_book",
            json!({ "loan": loan }),
            "PUT",
            format!("/loans/{loan}/return"),
            None,
        )
    };
    let calls = vec![
        (
            "get_book",
            json!({ "isbn": isbn(3) }),
            "GET",
            format!("/books/{}", isbn(3)),
            None,
        ),
        (
            "get_book",
            json!({ "isbn": isbn(999) }),
            "GET",
            format!("/books/{}", isbn(999)),
            None,
        ),
        ("list_books", json!({}), "GET", "/books".to_owned(), None),
        (
            "list_books",
            json!({ "author": "Author 3", "genre": "crime", "limit": 4, "order": "added" }),
            "GET",
            "/books?author=Author+3&genre=crime&limit=4&order=added".to_owned(),
            None,
        ),
        borrow(5, CARD, PIN),
        borrow(5, CARD, PIN),
        borrow(6, CARD, PIN + 1),
        borrow(999, CARD, PIN),
        (
            "list_books",
            json!({ "available": true, "limit": 7 }),
            "GET",
            "/books?available=true&limit=7".to_owned(),
            None,
        ),
        give_back("loan00000001"),
        give_back("loan00000001"),
        give_back("loan00000009"),
    ];
    let statuses = compare(Some("reader-1"), calls).await?;
    let codes: Vec<_> = statuses
        .iter()
        .filter_map(|status| status.get(..3))
        .collect();
    let expected = [
        "200", "404", "200", "200", "201", "409", "404", "404", "200", "200", "200", "404",
    ];
    assert_eq!(codes, expected);
    Ok(())
}

/// Both are 404 with the same members, so only the code tells them apart.
#[tokio::test]
async fn errors_with_one_status_have_codes_of_their_own() -> Checked {
    let open = Open::new().await?;
    let client = open.mcp(Some("reader-1")).await?;
    for (number, pin, code) in [(999, PIN, "BOOK_NOT_FOUND"), (6, PIN + 1, "CARD_NOT_FOUND")] {
        let path = format!("/books/{}/loans", isbn(number));
        let body = json!({ "card": CARD, "pin": pin });
        let (status, answer) = open
            .http(Some("reader-1"), "POST", &path, Some(body))
            .await?;
        assert_eq!(status, "404 Not Found");
        let answer: Value = serde_json::from_str(&answer)?;
        assert_eq!(answer.get("code"), Some(&json!(code)));
        let arguments = json!({ "isbn": isbn(number), "card": CARD, "pin": pin });
        let result = call(&client, "borrow_book", &arguments).await?;
        assert!(text(&result).contains(code), "{}", text(&result));
    }
    Ok(())
}

#[tokio::test]
async fn both_ways_lead_to_one_library() -> Checked {
    let open = Open::new().await?;
    let client = open.mcp(Some("reader-1")).await?;
    let arguments = json!({ "isbn": isbn(5), "card": CARD, "pin": PIN });
    let result = call(&client, "borrow_book", &arguments).await?;
    assert_eq!(result.is_error, Some(false));

    let path = "/loans/loan00000001/return";
    let (status, _) = open.http(Some("reader-2"), "PUT", path, None).await?;
    assert_eq!(status, "404 Not Found", "the loan is of another reader");
    let (status, _) = open.http(Some("reader-1"), "PUT", path, None).await?;
    assert_eq!(status, "200 OK");
    assert!(open.library.loans().iter().all(|loan| loan.is_back));
    Ok(())
}

#[tokio::test]
async fn what_breaks_a_limit_does_not_reach_the_logic() -> Checked {
    let open = Open::new().await?;
    let client = open.mcp(Some("reader-1")).await?;
    let good = isbn(5);
    let borrow = |isbn: &str, card: &str, pin: i32, days: i32| {
        let reminder = json!({ "days": days });
        json!({ "isbn": isbn, "card": card, "pin": pin, "reminder": reminder })
    };
    for (tool, arguments, method, path, body, location, message) in [
        (
            "list_books",
            json!({ "limit": 1000 }),
            "GET",
            "/books?limit=1000".to_owned(),
            None,
            "/limit",
            "value is greater than the maximum of 100",
        ),
        (
            "get_book",
            json!({ "isbn": "abc" }),
            "GET",
            "/books/abc".to_owned(),
            None,
            "/isbn",
            r#"value does not match "^97[89][0-9]{10}$""#,
        ),
        (
            "borrow_book",
            borrow(&good, "1", PIN, 3),
            "POST",
            format!("/books/{good}/loans"),
            Some(json!({ "card": "1", "pin": PIN })),
            "/card",
            r#"value does not match "^[0-9]{8}$""#,
        ),
        (
            "borrow_book",
            borrow(&good, CARD, PIN, 15),
            "POST",
            format!("/books/{good}/loans"),
            Some(json!({ "card": CARD, "pin": PIN, "reminder": { "days": 15 } })),
            "/reminder/days",
            "value is greater than the maximum of 14",
        ),
    ] {
        let (status, answer) = open.http(Some("reader-1"), method, &path, body).await?;
        assert_eq!(status, "400 Bad Request", "{path}");
        let answer: Value = serde_json::from_str(&answer)?;

        let result = call(&client, tool, &arguments).await?;
        assert_eq!(result.is_error, Some(true), "{tool}");
        let (told, problem) = text(&result).split_once('\n').unwrap_or_default();
        assert_eq!(told, status, "{tool}");
        let problem: Value = serde_json::from_str(problem)?;
        // Both tell the same, but for the place, since a tool has no body and no path, and
        // for the words, which say more to a model.
        for key in ["code", "message"] {
            assert_eq!(problem.get(key), answer.get(key), "{tool} {key}");
        }
        assert_eq!(problem.get("code"), Some(&json!("INVALID_REQUEST")));
        let rule = "/problems/0/rule";
        assert_eq!(problem.pointer(rule), answer.pointer(rule), "{tool}");
        assert!(answer.pointer(rule).is_some(), "{answer}");
        assert_eq!(problem.pointer("/problems/0/place"), Some(&json!(location)));
        let words = problem
            .pointer("/problems/0/message")
            .and_then(Value::as_str);
        assert_eq!(words, Some(message), "{tool}");
    }
    let odd = call(
        &client,
        "get_book",
        &json!({ "isbn": good, "colour": "red" }),
    )
    .await?;
    assert!(
        text(&odd).starts_with("400 "),
        "an argument that the tool does not have"
    );
    let missing = call(&client, "get_book", &json!({})).await?;
    assert!(
        text(&missing).starts_with("400 "),
        "without an argument that it needs"
    );
    assert!(
        text(&missing).contains(r#""place":"/isbn""#),
        "{}",
        text(&missing)
    );
    assert!(open.library.loans().is_empty());
    Ok(())
}

#[tokio::test]
async fn the_logic_gets_the_defaults_of_the_contract() -> Checked {
    let open = Open::new().await?;
    let client = open.mcp(Some("reader-1")).await?;
    let (_, answer) = open.http(None, "GET", "/books", None).await?;
    let answer: Value = serde_json::from_str(&answer)?;
    let books = answer.get("books").and_then(Value::as_array);
    assert_eq!(books.map(Vec::len), Some(20));
    let result = call(
        &client,
        "suggest_books",
        &json!({ "liked": [{ "genre": "crime" }] }),
    )
    .await?;
    let books = result
        .structured_content
        .as_ref()
        .and_then(|answer| answer.get("books"));
    assert_eq!(books.and_then(Value::as_array).map(Vec::len), Some(5));

    // Those in a structure inside of the body.
    let body = json!({ "card": CARD, "pin": PIN, "reminder": {} });
    let path = format!("/books/{}/loans", isbn(1));
    open.http(Some("reader-1"), "POST", &path, Some(body))
        .await?;
    let arguments = json!({ "isbn": isbn(2), "card": CARD, "pin": PIN, "reminder": {} });
    call(&client, "borrow_book", &arguments).await?;
    let loans = open.library.loans();
    assert_eq!(loans.len(), 2);
    for loan in loans {
        let reminder = loan.reminder.ok_or("no reminder")?;
        assert_eq!(
            (reminder.days, reminder.channel),
            (Some(3), Some(Channel::Letter))
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_operation_is_only_where_the_contract_has_it() -> Checked {
    let open = Open::new().await?;
    let staff = Some("staff");
    let suggest = json!({ "liked": [{ "genre": "crime" }] });
    let remind = json!({ "dueBy": "2026-12-27T00:00:00Z" });
    for before in ["", "/v1"] {
        for (path, body) in [("/suggestions", &suggest), ("/reminders", &remind)] {
            for method in ["POST", "GET", "HEAD", "OPTIONS"] {
                let path = format!("{before}{path}");
                let (status, _) = open.http(staff, method, &path, Some(body.clone())).await?;
                assert_eq!(status, "404 Not Found", "{method} {path}");
            }
        }
        let (status, _) = open
            .http(staff, "GET", &format!("{before}/books"), None)
            .await?;
        assert_eq!(status, "200 OK");
    }

    let client = open.mcp(staff).await?;
    let tools = client.list_all_tools().await?;
    let names: Vec<&str> = tools.iter().map(|tool| &*tool.name).collect();
    let expected = [
        "list_books",
        "get_book",
        "borrow_book",
        "return_book",
        "suggest_books",
    ];
    assert_eq!(names, expected);
    assert!(call(&client, "remind_readers", &remind).await.is_err());
    assert!(
        OPERATIONS
            .iter()
            .any(|operation| operation.id == "RemindReaders")
    );
    Ok(())
}

#[tokio::test]
async fn the_desk_is_asked_before_the_arguments_are_looked_at() -> Checked {
    let open = Open::new().await?;
    let client = open.mcp(None).await?;
    let tools = client.list_all_tools().await?;
    let names: Vec<&str> = tools.iter().map(|tool| &*tool.name).collect();
    assert_eq!(names, ["list_books", "get_book", "suggest_books"]);
    // Nobody may keep the list for another caller, who may see other tools.
    let list = open.newest().await?.list_tools(None).await?;
    assert_eq!(list.cache_scope, Some(CacheScope::Private));
    assert_eq!(list.tools, tools);

    let path = "/books/abc/loans";
    let (status, answer) = open
        .http(None, "POST", path, Some(json!({ "card": 1 })))
        .await?;
    assert_eq!(status, "401 Unauthorized");
    let result = call(&client, "borrow_book", &json!({ "isbn": "abc" })).await?;
    let expected = format!("{status}\nwww-authenticate: Bearer\n{answer}");
    assert_eq!(text(&result), expected);
    let expected = json!({ "code": "UNAUTHORIZED", "message": "Show who you are." });
    assert_eq!(serde_json::from_str::<Value>(&answer)?, expected);
    // The journal has both, and not that the tools were listed.
    let refused = Entry {
        operation: "BorrowBook",
        caller: None,
        status: StatusCode::UNAUTHORIZED,
    };
    assert_eq!(open.desk.journal(), [refused.clone(), refused]);

    let (status, _) = open.http(Some("nobody"), "GET", "/books", None).await?;
    assert_eq!(status, "401 Unauthorized", "a token that nobody has");
    assert!(open.mcp(Some("nobody")).await.is_err());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_logic_knows_who_calls() -> Checked {
    let open = Arc::new(Open::new().await?);
    let mut calls = JoinSet::new();
    for number in 0..COUNT {
        let open = Arc::clone(&open);
        calls.spawn(async move {
            let token = format!("reader-{number}");
            let mut body = json!({ "card": CARD, "pin": PIN });
            if number % 2 == 0 {
                let path = format!("/books/{}/loans", isbn(number));
                let (status, _) = open.http(Some(&token), "POST", &path, Some(body)).await?;
                return Ok::<bool, Failed>(status == "201 Created");
            }
            if let Some(body) = body.as_object_mut() {
                body.insert("isbn".to_owned(), json!(isbn(number)));
            }
            let client = open.mcp(Some(&token)).await?;
            let result = call(&client, "borrow_book", &body).await?;
            Ok(result.is_error == Some(false))
        });
    }
    for is_done in calls.join_all().await {
        assert!(is_done?);
    }
    let loans = open.library.loans();
    assert_eq!(loans.len(), COUNT);
    for loan in loans {
        let number = loan.reader.strip_prefix("Reader ").ok_or("no reader")?;
        assert_eq!(loan.isbn, isbn(number.parse()?));
    }
    Ok(())
}

#[tokio::test]
async fn a_secret_does_not_show() -> Checked {
    let body = BorrowBookRequestContent {
        card: CARD.to_owned(),
        pin: PIN,
        reminder: None,
    };
    let shown = format!("{body:?}");
    let expected = "BorrowBookRequestContent { card: ***, pin: ***, reminder: None }";
    assert_eq!(shown, expected);

    // A wrong one does not come back in the refusal either.
    let open = Open::new().await?;
    let (card, pin) = ("wrong-card-77", 77_123);
    let body = json!({ "card": card, "pin": pin });
    let path = format!("/books/{}/loans", isbn(1));
    let (_, answer) = open
        .http(Some("reader-1"), "POST", &path, Some(body))
        .await?;
    let client = open.mcp(Some("reader-1")).await?;
    let arguments = json!({ "isbn": isbn(1), "card": card, "pin": pin });
    let result = call(&client, "borrow_book", &arguments).await?;
    for told in [answer.as_str(), text(&result)] {
        assert!(told.contains("INVALID_REQUEST"), "{told}");
        assert!(!told.contains(card) && !told.contains("77123"), "{told}");
    }
    Ok(())
}
