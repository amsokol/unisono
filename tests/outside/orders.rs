//! Work that goes on after the answer: somebody orders a book, and somebody else decides about it.

use jiff::Timestamp;
use reqwest::header::ACCEPT;
use rmcp::{
    ServiceError,
    model::{
        CallToolResponse, CancelTaskParams, ClientCapabilities, ErrorCode, GetTaskParams,
        GetTaskResult, InputResponses, ProtocolVersion, Task, TaskPayload, TaskStatus,
        UpdateTaskParams,
    },
    service::ClientLifecycleMode,
};
use serde_json::{Value, json};

use crate::{
    DECIDE_ORDER, GET_ORDER, ORDER_BOOK,
    agent::{Agent, ask},
    programs::{FORMS, Form, Library, Reply},
};

const WISH: &str = "The Turn of the Screw";

/// An agent that knows the tasks of MCP. They came with the version of 2026-07-28.
async fn agent(library: &Library, token: Option<&str>) -> Agent {
    let tasks = ClientCapabilities::builder().enable_tasks().build();
    let newest = ClientLifecycleMode::Discover {
        preferred_versions: vec![ProtocolVersion::V_2026_07_28],
    };
    Agent::connect_as(&library.books, token, tasks, newest).await
}

/// Orders the book and gives the task for it.
async fn order(agent: &Agent) -> Task {
    let order = ask("OrderBook", &json!({ "title": WISH }));
    let answer = agent.session.call_tool_once(order).await.unwrap();
    let CallToolResponse::Task(begun) = answer else {
        panic!("this is no task: {answer:?}");
    };
    begun.task
}

async fn look(agent: &Agent, task: &str) -> Result<GetTaskResult, ServiceError> {
    agent.session.get_task(GetTaskParams::new(task)).await
}

/// The code and the text of an error of MCP itself.
fn refused<Answer: std::fmt::Debug>(answer: Result<Answer, ServiceError>) -> (ErrorCode, String) {
    let ServiceError::McpError(error) = answer.unwrap_err() else {
        panic!("this is no answer of the server");
    };
    (error.code, error.message.into_owned())
}

async fn decide(library: &Library, person: &str, order: &str, approved: bool) -> Reply {
    let decision = json!({ "orderId": order, "approved": approved });
    let token = library.token(person);
    library.call(DECIDE_ORDER, Some(&token), &decision).await
}

#[tokio::test]
async fn somebody_else_decides_about_an_order() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let wish = json!({ "title": WISH });
        let begun = library.call(ORDER_BOOK, Some(&anna), &wish).await.good();
        let waiting =
            json!({ "orderId": "order-1", "title": WISH, "state": "ORDER_STATE_WAITING" });
        assert_eq!(begun, json!({ "order": waiting }), "{form:?}");
        let own = decide(&library, "anna", "order-1", true).await;
        assert_eq!(own.problem().as_deref(), Some("OWN_ORDER"), "{form:?}");
        let unknown = decide(&library, "ben", "order-2", true).await;
        let problem = unknown.problem();
        assert_eq!(problem.as_deref(), Some("ORDER_NOT_FOUND"), "{form:?}");

        decide(&library, "ben", "order-1", true).await.good();
        let again = decide(&library, "ben", "order-1", false).await;
        let problem = again.problem();
        assert_eq!(problem.as_deref(), Some("ALREADY_DECIDED"), "{form:?}");
        let number = json!({ "orderId": "order-1" });
        let seen = library.call(GET_ORDER, Some(&anna), &number).await.good();
        assert_eq!(seen["order"]["state"], "ORDER_STATE_APPROVED", "{form:?}");
        let ben = library.token("ben");
        let hidden = library.call(GET_ORDER, Some(&ben), &number).await;
        let problem = hidden.problem();
        assert_eq!(problem.as_deref(), Some("ORDER_NOT_FOUND"), "{form:?}");
    }
}

#[tokio::test]
async fn an_agent_hears_by_itself_how_its_order_ends() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let agent = agent(&library, Some(&anna)).await;
        for (number, approved, state) in [
            ("order-1", true, "ORDER_STATE_APPROVED"),
            ("order-2", false, "ORDER_STATE_REFUSED"),
        ] {
            let before = Timestamp::now().as_second();
            let begun = order(&agent).await;
            assert_eq!(begun.status, TaskStatus::Working, "{form:?}");
            let why = "Nobody has decided about the order yet.";
            assert_eq!(begun.status_message.as_deref(), Some(why), "{form:?}");
            // The component keeps the order, and for how long, only it knows.
            assert_eq!(begun.ttl_ms, None, "{form:?}");
            // Whoever waits for an approval that comes at once does not wait long.
            assert_eq!(begun.poll_interval_ms, Some(2000), "{form:?}");
            let at: Timestamp = begun.created_at.parse().unwrap();
            let now = before..=Timestamp::now().as_second();
            assert!(now.contains(&at.as_second()), "{form:?}: {at}");

            let waits = look(&agent, &begun.task_id).await.unwrap();
            assert_eq!(waits.task.payload, TaskPayload::Working, "{form:?}");
            assert_eq!(waits.task.task.task_id, begun.task_id, "{form:?}");
            assert_eq!(waits.task.task.created_at, begun.created_at, "{form:?}");
            assert_eq!(waits.task.task.status_message.as_deref(), Some(why));

            decide(&library, "ben", number, approved).await.good();
            let ended = look(&agent, &begun.task_id).await.unwrap();
            assert_eq!(ended.task.task.created_at, begun.created_at, "{form:?}");
            assert_eq!(ended.task.task.status_message, None, "{form:?}");
            let TaskPayload::Completed { result } = ended.task.payload else {
                panic!("{form:?}: the order has ended: {:?}", ended.task);
            };
            let result = serde_json::from_value(Value::Object(result)).unwrap();
            let told = agent.read("OrderBook", result).unwrap();
            assert_eq!(told["order"]["state"], state, "{form:?}");
            let number = json!({ "orderId": number });
            let seen = library.call(GET_ORDER, Some(&anna), &number).await.good();
            assert_eq!(told, seen, "{form:?}");
        }
        assert_eq!(library.times("BOOK_ORDERED"), 2, "{form:?}");
    }
}

/// For it these are two tools like all others, and their descriptions say what belongs together. One
/// with an older version of MCP says what it knows only when it connects, and the program remembers no
/// connection, so it gets the answer too.
#[tokio::test]
async fn whoever_does_not_know_tasks_gets_the_answer() {
    let library = Library::open(Form::Together).await;
    let anna = library.token("anna");
    let tasks = ClientCapabilities::builder().enable_tasks().build();
    for (order, can) in [
        ("order-1", ClientCapabilities::default()),
        ("order-2", tasks),
    ] {
        let old = ClientLifecycleMode::Initialize;
        let agent = Agent::connect_as(&library.books, Some(&anna), can, old).await;
        let begun = agent.call("OrderBook", &json!({ "title": WISH })).await;
        let begun = begun.unwrap();
        assert_eq!(begun["order"]["state"], "ORDER_STATE_WAITING", "{order}");
        let number = json!({ "orderId": order });
        let waits = agent.call("GetOrder", &number).await.unwrap();
        assert_eq!(waits, begun, "{order}");
        decide(&library, "ben", order, true).await.good();
        let ended = agent.call("GetOrder", &number).await.unwrap();
        assert_eq!(ended["order"]["state"], "ORDER_STATE_APPROVED", "{order}");
    }
}

/// The tool that tells how the work stands is one like all others: its answer is no task.
#[tokio::test]
async fn how_an_order_stands_is_told_at_once() {
    let library = Library::open(Form::Together).await;
    let agent = agent(&library, Some(&library.token("anna"))).await;
    order(&agent).await;
    let number = json!({ "orderId": "order-1" });
    let waits = agent.call("GetOrder", &number).await.unwrap();
    assert_eq!(waits["order"]["state"], "ORDER_STATE_WAITING");
    // What cannot begin is no task either.
    let wrong = agent.call("OrderBook", &json!({ "title": "" })).await;
    let wrong = wrong.unwrap_err();
    assert!(wrong.starts_with("invalid_argument: "), "{wrong}");
}

/// The number of a task opens nothing: each question goes to the method, and with it the check of
/// who asks.
#[tokio::test]
async fn nobody_else_can_follow_an_order() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = agent(&library, Some(&library.token("anna"))).await;
        let task = order(&anna).await.task_id;
        let ben = agent(&library, Some(&library.token("ben"))).await;
        let (code, text) = refused(look(&ben, &task).await);
        assert_eq!(code, ErrorCode::INVALID_PARAMS, "{form:?}: {text}");
        assert!(text.contains("ORDER_NOT_FOUND"), "{form:?}: {text}");

        // Whoever has not signed in is told where to, in the answer of HTTP.
        let look = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tasks/get",
            "params": {
                "taskId": task,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {
                        "extensions": { "io.modelcontextprotocol/tasks": {} },
                    },
                },
            },
        });
        let request = library.http.post(format!("{}/mcp", library.books));
        let request = request.header(ACCEPT, "application/json, text/event-stream");
        let request = request.header("mcp-protocol-version", "2026-07-28");
        let request = request.header("mcp-method", "tasks/get");
        let request = request.header("mcp-name", &task).json(&look);
        let stranger = Reply::read(request.send().await.unwrap()).await;
        assert_eq!(stranger.refusal(), (401, "unauthenticated"), "{form:?}");
        let challenge = stranger.header("www-authenticate");
        assert!(challenge.contains("resource_metadata"), "{stranger:?}");
    }
}

#[tokio::test]
async fn a_task_that_is_not_there_is_not_known() {
    let library = Library::open(Form::Together).await;
    let agent = agent(&library, Some(&library.token("anna"))).await;
    let real = order(&agent).await.task_id;
    for wrong in [
        "",
        "order-1",
        "1.2.3",
        // A tool that is there, and its answer is all.
        &real.replace("OrderBook", "FindBooks"),
        &real.replace("OrderBook", "NoSuchTool"),
        &real[..real.len() - 3],
        &format!("{real}more"),
        &format!("{real}.more"),
    ] {
        let (code, text) = refused(look(&agent, wrong).await);
        assert_eq!(code, ErrorCode::INVALID_PARAMS, "{wrong}: {text}");
    }
    look(&agent, &real).await.unwrap();
}

/// The person who has to decide still sees the order, so the agent hears of the end if it asks on.
#[tokio::test]
async fn who_waits_no_longer_changes_nothing() {
    let library = Library::open(Form::Together).await;
    let agent = agent(&library, Some(&library.token("anna"))).await;
    let task = order(&agent).await.task_id;
    let session = &agent.session;
    session
        .cancel_task(CancelTaskParams::new(&task))
        .await
        .unwrap();
    let answers = UpdateTaskParams::new(&task, InputResponses::default());
    session.update_task(answers).await.unwrap();
    let waits = look(&agent, &task).await.unwrap();
    assert_eq!(waits.task.payload, TaskPayload::Working);

    let wrong = session.cancel_task(CancelTaskParams::new("order-1")).await;
    assert_eq!(refused(wrong).0, ErrorCode::INVALID_PARAMS);
    let answers = UpdateTaskParams::new("order-1", InputResponses::default());
    let wrong = session.update_task(answers).await;
    assert_eq!(refused(wrong).0, ErrorCode::INVALID_PARAMS);
}
