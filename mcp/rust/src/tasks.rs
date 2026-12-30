//! Work that goes on after the answer of a tool, as a task of MCP:
//! <https://modelcontextprotocol.io/extensions/tasks/overview>. The component keeps the work, and here
//! nothing is kept: the id of a task says all that is needed to ask the component how it stands. So
//! every program that offers the tool answers for the task, also one that was started after it.

use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rmcp::model::{
    CallToolResult, DetailedTask, GetTaskResult, JsonObject, Task, TaskPayload, TaskStatus,
};
use serde::Deserialize;
use serde_json::Value;

/// How the work of a tool goes on, as its description tells it.
#[derive(Clone, Deserialize)]
pub struct GoesOn {
    /// The path of the method that tells how the work stands.
    #[serde(rename = "in")]
    pub method: String,
    /// The name of the number of the work in the input of this method.
    asks: String,
    /// Where the answers of both methods have the number, by the names of JSON.
    number: Vec<String>,
    /// Where they have the state.
    state: Vec<String>,
    /// The states in which it goes on, each with what those who wait are told.
    #[serde(rename = "while")]
    waits: HashMap<String, String>,
}

impl GoesOn {
    /// The task for the work that this answer of the tool has begun. There is none when the work has
    /// ended already, or when nobody could ask for it because its number is not told.
    pub fn begun(&self, tool: &str, answer: &Value) -> Option<Task> {
        let told = self.waits.get(at(answer, &self.state)?)?;
        let number = at(answer, &self.number).filter(|number| !number.is_empty())?;
        let id = Id {
            tool: tool.to_owned(),
            begun: now(),
            number: number.to_owned(),
        };
        Some(id.task().with_status_message(told))
    }

    /// The input of the method that tells how the work stands.
    pub fn question(&self, id: &Id) -> JsonObject {
        JsonObject::from_iter([(self.asks.clone(), Value::String(id.number.clone()))])
    }

    /// How the task stands by this answer of the method, or why nobody can say it. Only a state that is
    /// there ends the work, or an agent would take for the outcome what is none.
    pub fn stands(&self, id: &Id, answer: Value) -> Result<GetTaskResult, String> {
        let Some(state) = at(&answer, &self.state) else {
            let state = self.state.join(".");
            return Err(format!("{} has answered without {state}.", self.method));
        };
        let mut task = id.task();
        let payload = if let Some(told) = self.waits.get(state) {
            task = task.with_status_message(told);
            TaskPayload::Working
        } else {
            let result = serde_json::to_value(CallToolResult::structured(answer));
            let result = result.and_then(serde_json::from_value);
            let result = result.map_err(|error| error.to_string())?;
            TaskPayload::Completed { result }
        };
        Ok(GetTaskResult::new(DetailedTask::new(task, payload)))
    }
}

fn at<'a>(answer: &'a Value, names: &[String]) -> Option<&'a str> {
    let mut names = names.iter();
    names
        .try_fold(answer, |value, name| value.get(name))?
        .as_str()
}

/// The id of a task: `OrderBook.1798646400.b3JkZXItMQ`. Whoever knows it can only ask, and the method
/// that is asked looks at who does.
pub struct Id {
    /// The tool that has begun the work.
    pub tool: String,
    /// When, in seconds since 1970.
    begun: u64,
    /// The number of the work.
    number: String,
}

impl Id {
    /// Reads what [`Id::task`] has written.
    pub fn read(text: &str) -> Option<Self> {
        // From behind, since the name of a tool may have a dot.
        let mut parts = text.rsplitn(3, '.');
        let number = URL_SAFE_NO_PAD.decode(parts.next()?).ok()?;
        Some(Self {
            number: String::from_utf8(number).ok()?,
            begun: parts.next()?.parse().ok()?,
            tool: parts.next()?.to_owned(),
        })
    }

    /// The task at this moment.
    fn task(&self) -> Task {
        let number = URL_SAFE_NO_PAD.encode(&self.number);
        let id = format!("{}.{}.{number}", self.tool, self.begun);
        let now = now();
        let wait = ask_again(now.saturating_sub(self.begun));
        Task::new(id, TaskStatus::Working, written(self.begun), written(now))
            .with_poll_interval_ms(wait * 1000)
    }
}

/// After how many seconds a client asks again about work of this age. Whoever stands beside it wants
/// to see at once that it has ended, and what takes hours is not asked for every moment.
const fn ask_again(age: u64) -> u64 {
    match age {
        0..60 => 2,
        60..600 => 10,
        _ => 30,
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

/// The time as MCP wants it, by RFC 3339: `2026-12-30T16:00:00Z`.
fn written(seconds: u64) -> String {
    const OF_A_DAY: u64 = 86_400;
    /// Days of 400 years, after which the calendar is the same again.
    const OF_AN_ERA: u64 = 146_097;
    /// Counted from the first of March of the year 0, a leap day is the last day of its year.
    const BEFORE_1970: u64 = 719_468;
    let days = seconds / OF_A_DAY + BEFORE_1970;
    let (era, day) = (days / OF_AN_ERA, days % OF_AN_ERA);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    // Five months from March on have 153 days, and so have the next five.
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = 400 * era + year + next;
    let of_the_day = seconds % OF_A_DAY;
    let (hour, minute, second) = (of_the_day / 3600, of_the_day / 60 % 60, of_the_day % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use std::{
        convert::Infallible,
        sync::{Arc, Mutex},
    };

    use axum::{Router, body::Body};
    use http::{HeaderMap, Request, Response};
    use http_body_util::BodyExt as _;
    use serde_json::{Value, json};
    use tower::{ServiceExt as _, service_fn};

    use super::{Id, ask_again, written};
    use crate::{Server, ToolError};

    const BEGIN: &str = "/library.v1.Books/Bind";
    const LOOK: &str = "/library.v1.Books/GetBinding";

    /// What the generator writes of a book that is bound anew, which takes a while.
    fn tools() -> Value {
        json!({ "tools": [
            {
                "name": "Bind",
                "inputSchema": { "type": "object" },
                "_meta": {
                    "io.github.amsokol.unisono/method": BEGIN,
                    "io.github.amsokol.unisono/goes_on": {
                        "in": LOOK,
                        "asks": "bindingId",
                        "number": ["binding", "id"],
                        "state": ["binding", "state"],
                        "while": { "WAITS": "It lies there.", "DRIES": "The glue dries." },
                    },
                },
            },
            {
                "name": "GetBinding",
                "inputSchema": { "type": "object" },
                "_meta": { "io.github.amsokol.unisono/method": LOOK },
            },
        ]})
    }

    fn binding(state: &str) -> Value {
        json!({ "binding": { "id": "7/b", "state": state } })
    }

    /// The calls that came, each with the path, the input and the headers.
    type Calls = Arc<Mutex<Vec<(String, Value, HeaderMap)>>>;

    /// A server whose method begins with one answer and tells how the work stands with another.
    fn server(begins: &Value, looks: (u16, Value)) -> (Router, Calls) {
        let calls = Calls::default();
        let (seen, begins) = (Arc::clone(&calls), begins.clone());
        let service = service_fn(move |call: Request<Body>| {
            let (seen, begins, looks) = (Arc::clone(&seen), begins.clone(), looks.clone());
            async move {
                let (parts, body) = call.into_parts();
                let body = body.collect().await.unwrap().to_bytes();
                let input = serde_json::from_slice(&body).unwrap();
                let path = parts.uri.path().to_owned();
                let (status, answer) = if path == BEGIN { (200, begins) } else { looks };
                seen.lock().unwrap().push((path, input, parts.headers));
                let answer = Response::builder()
                    .status(status)
                    .body(Body::from(answer.to_string()));
                Ok::<_, Infallible>(answer.unwrap())
            }
        });
        let methods = [&BEGIN[1..], &LOOK[1..]];
        let server = Server::new("test", "0.0.0");
        let server = server.with_service(&tools().to_string(), methods, service);
        (server.unwrap().into_router(), calls)
    }

    /// Sends a message of an agent that knows tasks, or of one that does not.
    async fn send(
        routes: &Router,
        method: &str,
        name: &str,
        mut params: Value,
        knows: bool,
    ) -> Value {
        let can = if knows {
            json!({ "extensions": { "io.modelcontextprotocol/tasks": {} } })
        } else {
            json!({})
        };
        let meta = params["_meta"].as_object().cloned().unwrap_or_default();
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": can,
            "traceparent": "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        });
        params["_meta"].as_object_mut().unwrap().extend(meta);
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let call = Request::post("/")
            .header("host", "library.test")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2026-07-28")
            .header("mcp-method", method)
            .header("authorization", "Bearer of-anna");
        let call = if name.is_empty() {
            call
        } else {
            call.header("mcp-name", name)
        };
        let call = call.body(Body::from(message.to_string())).unwrap();
        let answer = routes.clone().oneshot(call).await.unwrap();
        let answer = answer.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&answer).unwrap()
    }

    async fn begin(routes: &Router, knows: bool) -> Value {
        let call = json!({ "name": "Bind", "arguments": {} });
        send(routes, "tools/call", "Bind", call, knows).await["result"].take()
    }

    async fn look(routes: &Router, task: &str) -> Value {
        let which = json!({ "taskId": task });
        send(routes, "tasks/get", task, which, true).await
    }

    #[tokio::test]
    async fn the_method_that_tells_is_asked_as_the_other_was() {
        let (routes, calls) = server(&binding("WAITS"), (200, binding("DRIES")));
        let begun = begin(&routes, true).await;
        assert_eq!(begun["resultType"], "task", "{begun}");
        assert_eq!(begun["status"], "working");
        assert_eq!(begun["statusMessage"], "It lies there.");
        assert_eq!(begun["ttlMs"], Value::Null);
        let task = begun["taskId"].as_str().unwrap();
        let waits = look(&routes, task).await["result"].take();
        assert_eq!(waits["resultType"], "complete", "{waits}");
        assert_eq!(waits["taskId"], task);
        assert_eq!(waits["status"], "working");
        assert_eq!(waits["statusMessage"], "The glue dries.");
        assert_eq!(waits["createdAt"], begun["createdAt"]);
        assert!(waits.get("result").is_none(), "{waits}");

        let calls = calls.lock().unwrap();
        let [_, (path, input, headers)] = calls.as_slice() else {
            panic!("a question is one call: {calls:?}");
        };
        assert_eq!(path, LOOK);
        assert_eq!(*input, json!({ "bindingId": "7/b" }));
        assert_eq!(headers["authorization"], "Bearer of-anna");
        let chain = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        assert_eq!(headers["traceparent"], chain);
        assert_eq!(headers["connect-protocol-version"], "1");
    }

    #[tokio::test]
    async fn a_state_that_is_not_said_to_go_on_is_the_end() {
        let (routes, _) = server(&binding("WAITS"), (200, binding("TORN")));
        let task = begin(&routes, true).await["taskId"].take();
        let ended = look(&routes, task.as_str().unwrap()).await["result"].take();
        assert_eq!(ended["status"], "completed", "{ended}");
        let result = &ended["result"];
        assert_eq!(result["structuredContent"], binding("TORN"));
        assert_eq!(result["resultType"], "complete");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(text).unwrap(),
            binding("TORN")
        );
        // It is told with the result, and there is nothing to wait for any more.
        assert!(ended.get("statusMessage").is_none(), "{ended}");
    }

    /// Whoever cannot follow a task gets what the method says, and so does everybody when the work
    /// has ended already or its number is not told.
    #[tokio::test]
    async fn an_answer_is_a_task_only_when_somebody_can_follow_it() {
        for (answer, knows) in [
            (binding("WAITS"), false),
            (binding("BOUND"), true),
            (json!({ "binding": { "state": "WAITS" } }), true),
            (json!({ "binding": { "id": "", "state": "WAITS" } }), true),
            (json!({}), true),
        ] {
            let (routes, _) = server(&answer, (200, json!({})));
            let begun = begin(&routes, knows).await;
            assert_eq!(begun["structuredContent"], answer, "{begun}");
            assert_eq!(begun["resultType"], "complete", "{begun}");
        }
        // A program calls the method itself.
        let (routes, _) = server(&binding("WAITS"), (200, json!({})));
        let call = json!({
            "name": "Bind", "arguments": {},
            "_meta": { "io.github.amsokol.unisono/method": BEGIN },
        });
        let begun = send(&routes, "tools/call", "Bind", call, true).await["result"].take();
        assert_eq!(begun["structuredContent"], binding("WAITS"), "{begun}");
    }

    /// An error says nothing of the work: it ends in a state. So either there is no such work for
    /// whoever asks, or the client asks again.
    #[tokio::test]
    async fn an_error_is_not_the_end_of_the_work() {
        const UNKNOWN: i32 = -32602;
        const ASK_AGAIN: i32 = -32603;
        for (status, code, said) in [
            (404, "not_found", UNKNOWN),
            (403, "permission_denied", UNKNOWN),
            (400, "invalid_argument", UNKNOWN),
            (503, "unavailable", ASK_AGAIN),
            (504, "deadline_exceeded", ASK_AGAIN),
            (500, "internal", ASK_AGAIN),
            (500, "unknown", ASK_AGAIN),
            (400, "failed_precondition", ASK_AGAIN),
        ] {
            let error = json!({ "code": code, "message": "The shop is closed." });
            let (routes, _) = server(&binding("WAITS"), (status, error));
            let task = begin(&routes, true).await["taskId"].take();
            let error = look(&routes, task.as_str().unwrap()).await["error"].take();
            assert_eq!(error["code"], said, "{code}: {error}");
            let text = error["message"].as_str().unwrap();
            assert_eq!(text, format!("{code}: The shop is closed."));
        }
    }

    /// The contract says that the state is always there. When it is not, nobody knows whether the work
    /// has ended, and least of all that it has.
    #[tokio::test]
    async fn an_answer_without_a_state_is_not_the_end_of_the_work() {
        for answer in [
            json!({}),
            json!({ "binding": null }),
            json!({ "binding": { "id": "7/b" } }),
            json!({ "binding": { "id": "7/b", "state": null } }),
            json!({ "binding": { "id": "7/b", "state": 7 } }),
        ] {
            let (routes, _) = server(&binding("WAITS"), (200, answer.clone()));
            let task = begin(&routes, true).await["taskId"].take();
            let said = look(&routes, task.as_str().unwrap()).await;
            assert_eq!(said["error"]["code"], -32603, "{answer}: {said}");
            let text = said["error"]["message"].as_str().unwrap();
            assert!(text.contains(LOOK), "{text}");
            assert!(text.contains("binding.state"), "{text}");
        }
    }

    /// It has never got a task, so it cannot ask for one.
    #[tokio::test]
    async fn an_agent_that_knows_no_tasks_is_told_so() {
        let (routes, calls) = server(&binding("WAITS"), (200, binding("BOUND")));
        let task = begin(&routes, true).await["taskId"].take();
        let task = task.as_str().unwrap();
        let which = json!({ "taskId": task });
        let said = send(&routes, "tasks/get", task, which, false).await;
        assert_eq!(said["error"]["code"], -32021, "{said}");
        assert_eq!(calls.lock().unwrap().len(), 1);
    }

    /// Only a server with such tools says that it knows tasks.
    #[tokio::test]
    async fn an_agent_learns_whether_there_are_tasks() {
        let (with, _) = server(&json!({}), (200, json!({})));
        let without = Server::new("test", "0.0.0").into_router();
        for (routes, are_there) in [(with, true), (without, false)] {
            let found = send(&routes, "server/discover", "", json!({}), true).await;
            let extensions = &found["result"]["capabilities"]["extensions"];
            let tasks = extensions.get("io.modelcontextprotocol/tasks");
            assert_eq!(tasks.is_some(), are_there, "{found}");
        }
    }

    #[test]
    fn a_description_that_cannot_be_carried_out_is_refused() {
        let none =
            service_fn(async |_: Request<Body>| Ok::<_, Infallible>(Response::new(Body::empty())));
        let server = |tools: &Value, methods: &[&str]| {
            let server = Server::new("test", "0.0.0");
            server.with_service(
                &tools.to_string(),
                methods.iter().map(|path| &path[1..]),
                none,
            )
        };
        let goes_on = "io.github.amsokol.unisono/goes_on";
        let mut broken = tools();
        broken["tools"][0]["_meta"][goes_on] = json!({ "in": LOOK });
        for (tools, methods, why) in [
            (broken, &[BEGIN, LOOK][..], "Bind: what it says of its work"),
            (
                tools(),
                &[BEGIN][..],
                "Bind goes on in /library.v1.Books/GetBinding",
            ),
        ] {
            let Err(ToolError::Description(said)) = server(&tools, methods) else {
                panic!("nothing refuses it");
            };
            assert!(said.starts_with(why), "{said}");
        }
        server(&tools(), &[BEGIN, LOOK]).unwrap();
    }

    #[test]
    fn an_id_is_read_as_it_was_written() {
        for (tool, number) in [
            ("Bind", "7"),
            ("Bind", "7/b"),
            ("library.Bind", "a number. With words"),
            ("Bind", "\u{43d}\u{43e}\u{43c}\u{435}\u{440}"),
        ] {
            let id = Id {
                tool: tool.to_owned(),
                begun: 1_798_646_400,
                number: number.to_owned(),
            };
            let id = id.task().task_id;
            // It stands in a header too, and some clients take no spaces and no other letters.
            assert!(id.bytes().all(|byte| byte.is_ascii_graphic()), "{id}");
            let read = Id::read(&id).unwrap();
            let expected = (tool, 1_798_646_400, number);
            assert_eq!((&*read.tool, read.begun, &*read.number), expected);
        }
        for wrong in [
            "",
            "Bind",
            "Bind.1",
            "Bind.1.7/b",
            "Bind.1.-w",
            "Bind.-1.Nw",
            "Bind.soon.Nw",
        ] {
            assert!(Id::read(wrong).is_none(), "{wrong}");
        }
    }

    /// Its beginning stays the same however often somebody asks.
    #[test]
    fn a_task_knows_when_it_was_begun() {
        let id = Id::read("Bind.1600000000.Nw").unwrap();
        let task = id.task();
        assert_eq!(task.created_at, "2020-09-13T12:26:40Z");
        assert!(task.last_updated_at > task.created_at, "{task:?}");
        assert_eq!(task.poll_interval_ms, Some(30_000));
        // By the clock of another program it may begin only in a moment.
        let id = Id::read("Bind.4000000000.Nw").unwrap();
        assert_eq!(id.task().poll_interval_ms, Some(2000));
    }

    #[test]
    fn a_time_is_written_by_the_calendar() {
        for (seconds, expected) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (951_868_800, "2000-03-01T00:00:00Z"),
            (1_704_067_199, "2023-12-31T23:59:59Z"),
            (1_709_251_199, "2024-02-29T23:59:59Z"),
            (1_798_646_400, "2026-12-30T16:00:00Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(written(seconds), expected);
        }
    }

    #[test]
    fn what_takes_long_is_asked_for_less_often() {
        let ages = [0, 59, 60, 599, 600, 1_000_000];
        assert_eq!(ages.map(ask_again), [2, 2, 10, 10, 30, 30]);
    }
}
