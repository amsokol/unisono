//! What has happened, as events of MCP: <https://modelcontextprotocol.io/extensions/events/overview>.
//! The component keeps what it tells, and here nothing is kept: the cursor of a client is the mark that
//! the method has given. So every program that offers the event can go on, also one that was started
//! after the last question.

use std::num::{NonZeroU32, NonZeroU64};

use connectrpc::ConnectError;
use jiff::{SignedDuration, Timestamp};
use rmcp::{
    ErrorData,
    model::{ErrorCode, JsonObject},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{LIMIT, METHOD, server::text as text_of};

/// The name under which a server says that it has events.
pub const EXTENSION: &str = "io.modelcontextprotocol/events";

/// After how many milliseconds a client asks again. A person who waits for the news still finds it
/// quick, and a component has a question of each subscription only so often.
pub const ASK_AGAIN: u32 = 5000;

/// The ways in which an agent hears of an event, as MCP calls them: it asks, or the server asks in its
/// place and keeps a connection open.
pub const BY_POLL: &str = "poll";
pub const BY_STREAM: &str = "push";

/// An event, as its description tells it.
#[derive(Clone)]
pub struct Event {
    /// All of it but the ways in which an agent can hear of it, which are the same for each.
    described: Value,
    pub name: String,
    /// What an agent can choose by.
    pub input_schema: JsonObject,
    /// The path of the method that tells the event.
    pub method: String,
    /// How many events the method gives at once, at most.
    limit: NonZeroU32,
}

impl Event {
    /// Reads what `protoc-gen-unisono` has written, or says why it is not that.
    pub fn read(described: Value) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Description {
            name: String,
            input_schema: JsonObject,
            #[serde(rename = "_meta", default)]
            meta: JsonObject,
        }
        let read = Description::deserialize(&described);
        let read = read.map_err(|error| format!("an event cannot be read: {error}"))?;
        let method = read.meta.get(METHOD).and_then(Value::as_str);
        let method = method.ok_or_else(|| format!("{} does not name its method", read.name))?;
        let limit = read.meta.get(LIMIT).map(NonZeroU32::deserialize);
        let limit = limit.and_then(Result::ok);
        let limit = limit.ok_or_else(|| format!("{} does not say how many come", read.name))?;
        Ok(Self {
            method: method.to_owned(),
            name: read.name,
            input_schema: read.input_schema,
            limit,
            described,
        })
    }

    /// For `events/list`.
    pub fn told(mut self, ways: &[&str]) -> Value {
        if let Some(described) = self.described.as_object_mut() {
            described.insert("delivery".to_owned(), json!(ways));
        }
        self.described
    }
}

/// What a client says with `events/poll`, and with `events/stream`.
#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Poll {
    pub arguments: Option<JsonObject>,
    /// Where it has got to. Without one it begins now.
    pub cursor: Option<String>,
    max_age_ms: Option<u64>,
    max_events: Option<NonZeroU64>,
}

impl Poll {
    /// How many events it gets at once.
    fn most(&self, event: &Event) -> NonZeroU32 {
        let most = self.max_events.map(NonZeroU32::try_from);
        // What is no such number is more than any limit.
        let most = most.and_then(Result::ok);
        most.map_or(event.limit, |most| most.min(event.limit))
    }

    /// The input of the method: what the agent has chosen, and where the server goes on.
    fn question(&self, event: &Event, after: Option<&str>) -> JsonObject {
        let mut input = self.arguments.clone().unwrap_or_default();
        input.insert("limit".to_owned(), self.most(event).get().into());
        if let Some(after) = after {
            input.insert("after".to_owned(), after.into());
        }
        input
    }

    /// Asks the method what has happened since the cursor, and is not older than that.
    pub async fn ask<Answer>(
        &self,
        event: &Event,
        oldest: Option<Timestamp>,
        ask: impl Fn(JsonObject) -> Answer,
    ) -> Result<News, Unanswered>
    where
        Answer: Future<Output = Result<Value, ConnectError>>,
    {
        let mut after = self.cursor.as_deref();
        let mut answer = ask(self.question(event, after)).await;
        if after.is_some()
            && let Err(error) = &answer
            && error.code == connectrpc::ErrorCode::OutOfRange
        {
            // Nobody knows any more what came after it. So the client goes on from now.
            after = None;
            answer = ask(self.question(event, after)).await;
        }
        let answer = answer.map_err(Unanswered::ByTheMethod)?;
        let told = self.told(event, after, oldest, answer);
        told.map_err(Unanswered::ByItsAnswer)
    }

    /// What the method has answered, for the client. `after` is where it was asked to go on: when that
    /// is not where the client was, the client has missed something. Says why, when the answer is not
    /// what the contract promises: an event that was passed over nobody would ever hear of.
    fn told(
        &self,
        event: &Event,
        after: Option<&str>,
        oldest: Option<Timestamp>,
        mut answer: Value,
    ) -> Result<News, String> {
        let without = |what: &str| format!("{} has answered without {what}.", event.method);
        let cursor = text(&answer, "mark").ok_or_else(|| without("mark"))?;
        let mut truncated = after != self.cursor.as_deref();
        // Whoever begins now does not hear of what was before.
        let all = answer.get_mut("events").filter(|_| after.is_some());
        let all = match all.map(Value::take) {
            None => Vec::new(),
            Some(Value::Array(all)) => all,
            Some(_) => return Err(without("a list of events")),
        };
        // It would ask on from there, and hear of the same for ever.
        if !all.is_empty() && after == Some(&cursor) {
            return Err(without("a new mark, although there are events"));
        }
        let most = self.most(event).get() as usize;
        if all.len() > most {
            return Err(without("heeding limit"));
        }
        let has_more = all.len() == most;
        let mut events = Vec::with_capacity(all.len());
        for one in all {
            let id = text(&one, "eventId").ok_or_else(|| without("eventId"))?;
            let time = text(&one, "happenedAt").ok_or_else(|| without("happenedAt"))?;
            if let Some(oldest) = oldest {
                let happened: Timestamp = time.parse().map_err(|_| without("a time"))?;
                if happened < oldest {
                    truncated = true;
                    continue;
                }
            }
            events
                .push(json!({ "eventId": id, "name": event.name, "timestamp": time, "data": one }));
        }
        Ok(News {
            events,
            before: after.unwrap_or(&cursor).to_owned(),
            cursor,
            truncated,
            has_more,
        })
    }

    /// Of what is older the client does not want to hear. There is no such moment when it would lie
    /// before all time.
    pub fn oldest(&self) -> Option<Timestamp> {
        let age = i64::try_from(self.max_age_ms?).ok()?;
        let age = SignedDuration::from_millis(age);
        Timestamp::now().checked_sub(age).ok()
    }
}

/// What a client hears of one answer of the method.
pub struct News {
    pub events: Vec<Value>,
    /// Where it stands before these events, and where behind all of them.
    pub before: String,
    pub cursor: String,
    /// Something that it has not heard of is not among them.
    pub truncated: bool,
    /// The method has given as many as it was asked for.
    pub has_more: bool,
}

impl News {
    /// The answer to `events/poll`.
    pub fn answer(self) -> Value {
        json!({
            "resultType": "complete",
            "events": self.events,
            "cursor": self.cursor,
            "truncated": self.truncated,
            "hasMore": self.has_more,
            "nextPollMs": ASK_AGAIN,
        })
    }
}

/// Why a question is not answered.
pub enum Unanswered {
    ByTheMethod(ConnectError),
    /// The answer is not what the contract promises.
    ByItsAnswer(String),
}

impl Unanswered {
    /// Whether whoever asks again hears the same.
    pub const fn is_for_good(&self) -> bool {
        use connectrpc::ErrorCode::{InvalidArgument, NotFound, PermissionDenied};
        let code = match self {
            Self::ByTheMethod(error) => error.code,
            Self::ByItsAnswer(_) => return false,
        };
        matches!(code, InvalidArgument | NotFound | PermissionDenied)
    }
}

impl From<Unanswered> for ErrorData {
    fn from(refused: Unanswered) -> Self {
        use connectrpc::ErrorCode::{InvalidArgument, NotFound, PermissionDenied};
        match refused {
            Unanswered::ByTheMethod(error) => match error.code {
                PermissionDenied => forbidden(text_of(&error)),
                // What the agent has chosen by is not there, or is not good.
                NotFound | InvalidArgument => Self::invalid_params(text_of(&error), None),
                // The client asks again, and perhaps it is told then.
                _ => Self::internal_error(text_of(&error), None),
            },
            Unanswered::ByItsAnswer(why) => Self::internal_error(why, None),
        }
    }
}

fn text(of: &Value, name: &str) -> Option<String> {
    let text = of.get(name)?.as_str().filter(|text| !text.is_empty())?;
    Some(text.to_owned())
}

/// The server has no event of this name.
pub fn unknown() -> ErrorData {
    let kind = json!({ "kind": "event" });
    ErrorData::new(ErrorCode(-32023), "There is no such event.", Some(kind))
}

/// Whoever asks may not hear of this.
fn forbidden(why: String) -> ErrorData {
    ErrorData::new(ErrorCode(-32024), why, None)
}

/// As many agents hear over a stream as may do so.
pub fn exhausted(most: u32) -> ErrorData {
    let what = json!({ "limit": "subscriptions", "max": most });
    let why = "As many agents hear over a stream as the program lets do so. Ask with events/poll, or \
               try again later.";
    ErrorData::new(ErrorCode(-32025), why, Some(what))
}

/// The event cannot be heard of in this way.
pub fn unsupported(delivery: &str) -> ErrorData {
    let what = json!({ "feature": "deliveryMode", "value": delivery });
    let why = "The event is not delivered in this way. events/list says in which it is.";
    ErrorData::new(ErrorCode(-32026), why, Some(what))
}

#[cfg(test)]
pub mod tests {
    use axum::Router;
    use jiff::{SignedDuration, Timestamp};
    use serde_json::{Value, json};

    use super::EXTENSION;
    use crate::{
        LIMIT, METHOD,
        agent::{self, Calls, is_of_the_agent},
    };

    pub const LIST: &str = "/library.v1.Orders/ListDecisions";
    pub const DECIDED: &str = "order.decided";

    /// What the generator writes of a service that has an event and no tools.
    pub fn description() -> Value {
        json!({
            "services": [{ "name": "library.v1.Orders", "instructions": "A person decides." }],
            "tools": [],
            "events": [{
                "name": DECIDED,
                "description": "An order is decided.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "orderId": { "type": "string", "title": "order_id" } },
                    "additionalProperties": false,
                },
                "payloadSchema": { "type": "object" },
                "_meta": {
                    "io.github.amsokol.unisono/method": LIST,
                    "io.github.amsokol.unisono/limit": 3,
                },
            }],
        })
    }

    fn server(
        answers: impl Fn(&str, &Value) -> (u16, Value) + Send + Sync + 'static,
    ) -> (Router, Calls) {
        agent::server(&description(), &[LIST], answers).unwrap()
    }

    /// A server whose method always gives this answer.
    fn with(answer: &Value) -> (Router, Calls) {
        let answer = answer.clone();
        server(move |_, _| (200, answer.clone()))
    }

    async fn poll(routes: &Router, mut params: Value) -> Value {
        params["name"] = DECIDED.into();
        let (_, answer) = agent::send(routes, "events/poll", DECIDED, params, &[]).await;
        answer
    }

    pub fn decision(number: u32, happened: Timestamp) -> Value {
        json!({ "eventId": format!("decision-{number}"), "happenedAt": happened.to_string() })
    }

    /// The numbers of the events in an answer.
    fn ids(answer: &Value) -> Vec<&str> {
        let events = answer["result"]["events"].as_array();
        let events = events.unwrap_or_else(|| panic!("{answer}"));
        events
            .iter()
            .map(|event| event["eventId"].as_str().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn the_method_is_asked_where_the_client_has_got_to() {
        let now = Timestamp::now();
        let (routes, calls) = with(&json!({ "events": [decision(1, now)], "mark": "8" }));
        for (params, input, has_more) in [
            (json!({}), json!({ "limit": 3 }), false),
            (
                json!({ "cursor": null, "arguments": null }),
                json!({ "limit": 3 }),
                false,
            ),
            (
                json!({ "cursor": "7", "arguments": { "orderId": "a" }, "maxEvents": 2 }),
                json!({ "after": "7", "orderId": "a", "limit": 2 }),
                false,
            ),
            (
                json!({ "cursor": "7", "maxEvents": 1 }),
                json!({ "after": "7", "limit": 1 }),
                true,
            ),
            // The contract gives no more.
            (
                json!({ "cursor": "7", "maxEvents": 1000 }),
                json!({ "after": "7", "limit": 3 }),
                false,
            ),
            (
                json!({ "cursor": "7", "maxEvents": u64::MAX }),
                json!({ "after": "7", "limit": 3 }),
                false,
            ),
        ] {
            let answer = poll(&routes, params.clone()).await;
            // Whoever begins now hears of nothing that was before.
            let expected: &[&str] = if params["cursor"].is_null() {
                &[]
            } else {
                &["decision-1"]
            };
            assert_eq!(ids(&answer), expected, "{params}");
            assert_eq!(answer["result"]["cursor"], "8", "{params}");
            assert_eq!(answer["result"]["truncated"], false, "{params}");
            assert_eq!(answer["result"]["hasMore"], has_more, "{params}");
            let (path, asked, headers) = calls.lock().unwrap().pop().unwrap();
            assert_eq!((&*path, asked), (LIST, input), "{params}");
            is_of_the_agent(&headers);
        }
        assert!(calls.lock().unwrap().is_empty(), "each is one call");
    }

    /// It goes on from now, and hears that something is missing.
    #[tokio::test]
    async fn a_mark_that_nobody_knows_any_more() {
        let too_old = json!({ "code": "out_of_range", "message": "It is too old." });
        let error = too_old.clone();
        let (routes, calls) = server(move |_, input| match input.get("after") {
            Some(_) => (400, error.clone()),
            None => (200, json!({ "mark": "20" })),
        });
        let chosen = json!({ "cursor": "7", "arguments": { "orderId": "a" }, "maxEvents": 1 });
        let answer = poll(&routes, chosen).await;
        assert_eq!(answer["result"]["cursor"], "20", "{answer}");
        assert_eq!(answer["result"]["truncated"], true);
        assert_eq!(answer["result"]["hasMore"], false);
        assert_eq!(ids(&answer), [""; 0]);
        let calls: Vec<_> = calls.lock().unwrap().drain(..).map(|call| call.1).collect();
        let first = json!({ "after": "7", "orderId": "a", "limit": 1 });
        assert_eq!(calls, [first, json!({ "orderId": "a", "limit": 1 })]);

        // Whoever begins has no mark that could be too old, so it is asked once.
        let (routes, calls) = server(move |_, _| (400, too_old.clone()));
        let answer = poll(&routes, json!({})).await;
        assert_eq!(answer["error"]["code"], -32603, "{answer}");
        assert_eq!(calls.lock().unwrap().len(), 1);
        let answer = poll(&routes, json!({ "cursor": "7" })).await;
        assert_eq!(answer["error"]["code"], -32603, "{answer}");
        assert_eq!(calls.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn what_is_too_old_for_the_client_is_left_out() {
        let ago = |seconds| Timestamp::now() - SignedDuration::from_secs(seconds);
        let all = [
            decision(1, ago(3600)),
            decision(2, ago(60)),
            decision(3, ago(0)),
        ];
        let (routes, _) = with(&json!({ "events": all, "mark": "8" }));
        for (age, expected) in [
            (json!(600_000), &["decision-2", "decision-3"][..]),
            (
                json!(7_200_000),
                &["decision-1", "decision-2", "decision-3"],
            ),
            (json!(null), &["decision-1", "decision-2", "decision-3"]),
            // Before all time.
            (json!(i64::MAX), &["decision-1", "decision-2", "decision-3"]),
            (json!(u64::MAX), &["decision-1", "decision-2", "decision-3"]),
        ] {
            let answer = poll(&routes, json!({ "cursor": "7", "maxAgeMs": age })).await;
            assert_eq!(ids(&answer), expected, "{age}");
            assert_eq!(answer["result"]["truncated"], expected.len() < 3, "{age}");
            // The method has given as many as it was asked for, whatever became of them.
            assert_eq!(answer["result"]["hasMore"], true, "{age}");
        }
    }

    #[tokio::test]
    async fn an_error_says_whether_to_ask_again() {
        const NOT_GOOD: i32 = -32602;
        const FORBIDDEN: i32 = -32024;
        const ASK_AGAIN: i32 = -32603;
        for (status, code, said) in [
            (403, "permission_denied", FORBIDDEN),
            (404, "not_found", NOT_GOOD),
            (400, "invalid_argument", NOT_GOOD),
            (503, "unavailable", ASK_AGAIN),
            (429, "resource_exhausted", ASK_AGAIN),
            (504, "deadline_exceeded", ASK_AGAIN),
            (500, "internal", ASK_AGAIN),
            (400, "failed_precondition", ASK_AGAIN),
        ] {
            let error = json!({ "code": code, "message": "The shop is closed." });
            let (routes, _) = server(move |_, _| (status, error.clone()));
            let answer = poll(&routes, json!({ "cursor": "7" })).await;
            assert_eq!(answer["error"]["code"], said, "{code}: {answer}");
            let text = answer["error"]["message"].as_str().unwrap();
            assert_eq!(text, format!("{code}: The shop is closed."));
        }
    }

    /// It would otherwise hear of everything. Whoever may not ask at all hears that first.
    #[tokio::test]
    async fn an_agent_that_chooses_by_what_is_not_there_is_told_so() {
        let wrong = json!({ "cursor": "7", "arguments": { "order": "a" } });
        for (status, code, number, said) in [
            (
                400,
                "invalid_argument",
                -32602,
                "There is no field \"order\". There are: \"orderId\".",
            ),
            (403, "permission_denied", -32024, "Not for you."),
        ] {
            let error = json!({ "code": code, "message": "Not for you." });
            let (routes, calls) = server(move |_, _| (status, error.clone()));
            let answer = poll(&routes, wrong.clone()).await;
            assert_eq!(answer["error"]["code"], number, "{answer}");
            assert_eq!(answer["error"]["message"], format!("{code}: {said}"));
            // No method runs with it.
            assert_eq!(calls.lock().unwrap()[0].1, Value::Null);
        }
    }

    /// The contract says that they are always there. An event that was passed over nobody would ever
    /// hear of, since the cursor would be behind it.
    #[tokio::test]
    async fn an_answer_that_breaks_the_contract_is_told() {
        let now = Timestamp::now();
        for (answer, missing) in [
            (json!({}), "mark"),
            (json!({ "mark": "" }), "mark"),
            (json!({ "mark": 7 }), "mark"),
            (json!({ "mark": "8", "events": "none" }), "a list of events"),
            (
                json!({ "mark": "8", "events": [decision(1, now), {}] }),
                "eventId",
            ),
            (
                json!({ "mark": "8", "events": [{ "eventId": "a" }] }),
                "happenedAt",
            ),
            (
                json!({ "mark": "8", "events": [{ "eventId": "a", "happenedAt": "soon" }] }),
                "a time",
            ),
            // The client would hear of the same for ever.
            (
                json!({ "mark": "7", "events": [decision(1, now)] }),
                "a new mark, although there are events",
            ),
            // It has told how many it can take.
            (
                json!({ "mark": "8", "events": vec![decision(1, now); 4] }),
                "heeding limit",
            ),
        ] {
            let (routes, _) = with(&answer);
            let said = poll(&routes, json!({ "cursor": "7", "maxAgeMs": 1 })).await;
            assert_eq!(said["error"]["code"], -32603, "{answer}: {said}");
            let expected = format!("{LIST} has answered without {missing}.");
            assert_eq!(said["error"]["message"], expected, "{answer}");
        }
    }

    #[tokio::test]
    async fn a_question_that_cannot_be_read_goes_to_no_method() {
        let (routes, calls) = with(&json!({ "mark": "8" }));
        for wrong in [
            json!({ "maxEvents": 0 }),
            json!({ "maxEvents": -1 }),
            json!({ "maxEvents": "many" }),
            json!({ "maxAgeMs": -1 }),
            json!({ "cursor": 7 }),
            json!({ "arguments": [] }),
        ] {
            let said = poll(&routes, wrong.clone()).await;
            assert_eq!(said["error"]["code"], -32602, "{wrong}: {said}");
        }
        let nameless = agent::send(&routes, "events/poll", DECIDED, json!({}), &[]).await;
        assert_eq!(nameless.1["error"]["code"], -32602, "{nameless:?}");
        assert!(calls.lock().unwrap().is_empty());
    }

    /// Whoever asks for a way that is not there hears that, and not that there is no event.
    #[tokio::test]
    async fn another_way_to_hear_of_it_is_refused() {
        let (routes, calls) = with(&json!({ "mark": "8" }));
        for (method, way) in [
            ("events/stream", "push"),
            ("events/subscribe", "webhook"),
            ("events/unsubscribe", "webhook"),
        ] {
            let which = json!({ "name": DECIDED });
            let (_, said) = agent::send(&routes, method, DECIDED, which, &[]).await;
            assert_eq!(said["error"]["code"], -32026, "{said}");
            let expected = json!({ "feature": "deliveryMode", "value": way });
            assert_eq!(said["error"]["data"], expected, "{said}");
        }
        assert!(calls.lock().unwrap().is_empty());
    }

    /// Only a server with events says that it has some, and what their service is for. In which ways
    /// they are delivered it says itself, whatever somebody has written into the description.
    #[tokio::test]
    async fn an_agent_learns_whether_there_are_events() {
        // The program does not open the method.
        let (without, _) = agent::server(&description(), &[], |_, _| (200, json!({}))).unwrap();
        let (with, _) = with(&json!({ "mark": "8" }));
        let mut by_dove = description();
        by_dove["events"][0]["delivery"] = json!(["dove"]);
        let (overruled, _) = agent::server(&by_dove, &[LIST], |_, _| (200, json!({}))).unwrap();
        for (routes, are_there) in [(with, true), (overruled, true), (without, false)] {
            let (_, found) = agent::send(&routes, "server/discover", "", json!({}), &[]).await;
            let extensions = &found["result"]["capabilities"]["extensions"];
            assert_eq!(extensions.get(EXTENSION).is_some(), are_there, "{found}");
            let instructions = found["result"]["instructions"].as_str();
            assert_eq!(instructions.is_some(), are_there, "{found}");

            let (status, list) = agent::send(&routes, "events/list", "", json!({}), &[]).await;
            if are_there {
                let mut told = description()["events"].take();
                told[0]["delivery"] = json!(["poll"]);
                assert_eq!(list["result"]["events"], told);
                continue;
            }
            assert_eq!(
                (status.as_u16(), &list["error"]["code"]),
                (404, &json!(-32601))
            );
            let said = poll(&routes, json!({})).await;
            assert_eq!(said["error"]["code"], -32601, "{said}");
        }
    }

    /// Events are there since 2026-07-28, and only whoever speaks that asks with `server/discover`.
    #[tokio::test]
    async fn an_older_agent_is_told_of_no_events() {
        const OLDER: &str = "2025-11-25";
        let (routes, calls) = with(&json!({ "mark": "8" }));
        let itself = json!({
            "protocolVersion": OLDER,
            "capabilities": {},
            "clientInfo": { "name": "older", "version": "1" },
        });
        let greeted = agent::send_as(&routes, OLDER, "initialize", &[], itself, &[]).await;
        let can = &greeted.1["result"]["capabilities"];
        assert!(can["tools"].is_object(), "{greeted:?}");
        assert!(can.get("extensions").is_none(), "{greeted:?}");
        for method in ["events/list", "events/poll"] {
            let which = json!({ "name": DECIDED });
            let (_, said) = agent::send_as(&routes, OLDER, method, &[], which, &[]).await;
            assert_eq!(said["error"]["code"], -32601, "{method}: {said}");
        }
        assert!(calls.lock().unwrap().is_empty());
    }

    /// Those in between go by the header, so it says what the message says, once and in either form.
    #[tokio::test]
    async fn the_header_names_the_event() {
        const MISMATCH: i32 = -32020;
        // `order.decided` and `ordre.décidé`.
        let coded = "=?base64?b3JkZXIuZGVjaWRlZA==?=";
        let accents = "=?base64?b3JkcmUuZMOpY2lkw6k=?=";
        let (routes, calls) = with(&json!({ "mark": "8" }));
        for (names, asked, error) in [
            (&[DECIDED][..], DECIDED, None),
            (&[coded], DECIDED, None),
            (&[accents], "ordre.d\u{e9}cid\u{e9}", Some(-32023)),
            (&[], DECIDED, Some(MISMATCH)),
            (&["order.lost"], DECIDED, Some(MISMATCH)),
            (&[DECIDED, "order.lost"], DECIDED, Some(MISMATCH)),
            (&[DECIDED, DECIDED], DECIDED, Some(MISMATCH)),
            (&["=?base64?!?="], DECIDED, Some(MISMATCH)),
        ] {
            let which = json!({ "name": asked });
            let version = "2026-07-28";
            let said = agent::send_as(&routes, version, "events/poll", names, which, &[]).await;
            let code = said.1["error"]["code"].as_i64();
            assert_eq!(code, error.map(i64::from), "{names:?}: {said:?}");
        }
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_method_of_mcp_that_is_not_there_is_not_known() {
        let (routes, _) = with(&json!({ "mark": "8" }));
        for method in ["events/forget", "orders/list"] {
            let (status, said) = agent::send(&routes, method, "", json!({}), &[]).await;
            assert_eq!(status, 404, "{said}");
            assert_eq!(said["error"]["code"], -32601, "{said}");
        }
    }

    #[test]
    fn a_description_that_cannot_be_carried_out_is_refused() {
        let server = |event: Value| {
            let mut all = description();
            all["events"].as_array_mut().unwrap().push(event);
            let started = agent::server(&all, &[LIST], |_, _| (200, json!({})));
            started.err().map(|error| error.to_string())
        };
        let event = |change: fn(&mut Value)| {
            let mut event = description()["events"][0].take();
            event["name"] = "order.lost".into();
            change(&mut event);
            event
        };
        assert_eq!(server(event(|_| ())), None);
        for (broken, why) in [
            (
                event(|event| drop(event.as_object_mut().unwrap().remove("inputSchema"))),
                "missing field `inputSchema`",
            ),
            (
                event(|event| event["_meta"][METHOD] = Value::Null),
                "order.lost does not name its method",
            ),
            (
                event(|event| event["_meta"][LIMIT] = json!(0)),
                "order.lost does not say how many come",
            ),
            (
                event(|event| event["name"] = DECIDED.into()),
                "Two methods would be one event of MCP: order.decided",
            ),
        ] {
            let said = server(broken).unwrap();
            assert!(said.contains(why), "{said}");
        }
    }
}
