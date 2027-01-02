//! An agent hears the same over a stream of MCP as when it asks by itself: `events/stream`. The program
//! asks in its place, every 5 seconds.

use std::{
    iter::zip,
    time::{Duration, Instant},
};

use futures_util::future::join_all;
use reqwest::Response;
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};
use unisono_auth::test_support::now;

use crate::{
    GET_BOOK, NOVEL, RARE,
    events::{DECIDED, decided, poll, refused, sends},
    letters::RETURNED,
    programs::{FORMS, Form, Library},
};

const SUBSCRIPTION: &str = "io.modelcontextprotocol/subscriptionId";

/// As many as the programs of the example hold.
const MOST: usize = 100;

/// Until when something new has to be there: once it has just been asked for, and once more.
const SOON: Duration = Duration::from_secs(15);

/// What comes over one stream.
struct Stream {
    response: Response,
    /// Of a message that is not whole yet.
    begun: String,
}

impl Stream {
    /// An agent that goes on from this mark, or begins now.
    async fn open(library: &Library, token: &str, event: &str, cursor: &Value) -> Self {
        let params = json!({ "name": event, "cursor": cursor });
        let asks = sends(library, Some(token), "events/stream", event, params);
        let response = asks.send().await.unwrap();
        let form = response.headers()["content-type"].to_str().unwrap();
        assert!(form.starts_with("text/event-stream"), "{form}");
        assert_eq!(response.status(), 200);
        let begun = String::new();
        Self { response, begun }
    }

    /// The next message, and none at the end.
    async fn next(&mut self) -> Option<Value> {
        loop {
            if let Some((one, rest)) = self.begun.split_once("\n\n") {
                let one = one.strip_prefix("data: ").map(serde_json::from_str);
                let one = one.unwrap_or_else(|| panic!("no message: {}", self.begun));
                self.begun = rest.to_owned();
                return Some(one.unwrap());
            }
            let some = self.response.chunk().await.unwrap()?;
            self.begun.push_str(std::str::from_utf8(&some).unwrap());
        }
    }

    /// What the next message says, when it is one of these.
    async fn hears(&mut self, what: &str) -> Value {
        let next = timeout(SOON, self.next()).await.expect("nothing comes");
        let mut next = next.expect("it has ended");
        assert_eq!(next["method"], format!("notifications/events/{what}"));
        let mut said = next["params"].take();
        let meta = said.as_object_mut().unwrap().remove("_meta");
        assert_eq!(meta, Some(json!({ SUBSCRIPTION: 1 })));
        said
    }

    async fn hears_the_end(&mut self) {
        let end = timeout(SOON, self.next()).await.expect("nothing comes");
        let meta = json!({ SUBSCRIPTION: 1 });
        let end_of_mcp = json!({
            "jsonrpc": "2.0", "id": 1, "result": { "resultType": "complete", "_meta": meta },
        });
        assert_eq!(end, Some(end_of_mcp));
        assert_eq!(self.next().await, None);
    }
}

#[tokio::test]
async fn an_agent_hears_over_a_stream() {
    let hears = FORMS.map(async |form| {
        let library = Library::open(form).await;
        let (anna, ben) = (library.token("anna"), library.token("ben"));
        decided(&library, "anna", "What was before").await;
        let mut stream = Stream::open(&library, &anna, DECIDED, &Value::Null).await;
        let active = stream.hears("active").await;
        let begun = &active["cursor"];
        let expected = json!({ "cursor": begun, "truncated": false, "heartbeatMs": 30000 });
        assert_eq!(active, expected, "{form:?}");
        let mut theirs = Stream::open(&library, &ben, DECIDED, begun).await;
        theirs.hears("active").await;

        decided(&library, "anna", "Emma").await;
        decided(&library, "anna", "Persuasion").await;
        // They come together, or one after the other.
        let first = stream.hears("event").await;
        let second = stream.hears("event").await;
        let mut polled = poll(&library, &anna, json!({ "cursor": begun })).await;
        assert_eq!(second["cursor"], polled["cursor"], "{form:?}");
        for (mut one, same) in zip(
            [first, second],
            polled["events"].as_array_mut().unwrap().drain(..),
        ) {
            one.as_object_mut().unwrap().remove("cursor");
            assert_eq!(one, same, "{form:?}");
        }

        // The connection breaks, and there is more when the agent is back.
        drop(stream);
        let number = decided(&library, "anna", "Evelina").await;
        let asked = Instant::now();
        let mut stream = Stream::open(&library, &anna, DECIDED, &polled["cursor"]).await;
        let active = stream.hears("active").await;
        assert_eq!(active["cursor"], polled["cursor"], "{form:?}");
        let missed = stream.hears("event").await;
        assert_eq!(missed["data"]["order"]["orderId"], *number, "{form:?}");
        assert!(asked.elapsed() < Duration::from_secs(3), "{form:?}");

        // Whose orders they are the method knows, and nobody else hears of them.
        let hers = timeout(Duration::from_secs(1), theirs.next()).await;
        assert!(hers.is_err(), "{form:?}: {hers:?}");
    });
    join_all(hears).await;
}

/// The same as the letters do it, only that an agent keeps the connection open.
#[tokio::test]
async fn an_agent_hears_that_the_book_is_back() {
    let library = Library::open(Form::Together).await;
    let anna = library.token("anna");
    library.lend("ben", RARE).await;
    let mut stream = Stream::open(&library, &anna, RETURNED, &Value::Null).await;
    stream.hears("active").await;
    library.bring_back("ben", RARE).await;
    let back = stream.hears("event").await;
    assert_eq!(back["name"], RETURNED);
    assert_eq!(back["data"]["book"]["id"], RARE, "{back}");
}

/// There are as many as may be, each of them hears of it, and whoever wants an answer gets it. One more is
/// told that there are too many, and gets in when another one goes.
#[tokio::test]
async fn many_agents_hear_at_once() {
    let library = Library::open(Form::Together).await;
    let anna = library.token("anna");
    let open = (0..MOST).map(|_| Stream::open(&library, &anna, DECIDED, &Value::Null));
    let mut streams = join_all(open).await;
    join_all(streams.iter_mut().map(|one| one.hears("active"))).await;
    let params = json!({ "cursor": null });
    let error = refused(&library, &anna, "events/stream", DECIDED, params).await;
    assert_eq!(error["code"], -32025, "{error}");
    let limit = json!({ "limit": "subscriptions", "max": MOST });
    assert_eq!(error["data"], limit);

    let number = decided(&library, "anna", "Emma").await;
    let all = join_all(streams.iter_mut().map(|one| one.hears("event")));
    let calls = async {
        for _ in 0..50 {
            let asked = Instant::now();
            let input = json!({ "id": NOVEL });
            library.call(GET_BOOK, Some(&anna), &input).await.good();
            assert!(asked.elapsed() < Duration::from_secs(2));
        }
    };
    let (all, ()) = tokio::join!(all, calls);
    for one in all {
        assert_eq!(one["data"]["order"]["orderId"], *number);
    }

    streams.pop();
    for _ in 0..200 {
        let params = json!({ "name": DECIDED });
        let asks = sends(&library, Some(&anna), "events/stream", DECIDED, params);
        let answer = asks.send().await.unwrap();
        if answer.headers()["content-type"] != "application/json" {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("nobody else gets in");
}

/// It is signed in for as long as its token holds, and comes again with a new one.
#[tokio::test]
async fn a_stream_ends_with_its_token() {
    for form in [Form::Together, Form::Apart] {
        let library = Library::open(form).await;
        // Whoever checks it lets a minute pass more.
        let mut claims = library.issuer.claims();
        (claims["sub"], claims["exp"]) = ("anna".into(), (now() - 54).into());
        let old = library.key.sign(&claims);
        let mut stream = Stream::open(&library, &old, DECIDED, &Value::Null).await;
        let cursor = stream.hears("active").await["cursor"].take();
        stream.hears_the_end().await;
        let again = json!({ "name": DECIDED, "cursor": cursor });
        let again = sends(&library, Some(&old), "events/stream", DECIDED, again);
        let again = again.send().await.unwrap();
        assert_eq!(again.status(), 401, "{form:?}");
        assert!(again.headers().contains_key("www-authenticate"), "{form:?}");
        let new = library.token("anna");
        let mut stream = Stream::open(&library, &new, DECIDED, &cursor).await;
        assert_eq!(stream.hears("active").await["cursor"], cursor, "{form:?}");
    }
}

/// It is no call that the program waits for.
#[cfg(unix)]
#[tokio::test]
async fn a_program_that_stops_ends_its_streams() {
    let mut library = Library::open(Form::Together).await;
    let anna = library.token("anna");
    let mut stream = Stream::open(&library, &anna, DECIDED, &Value::Null).await;
    stream.hears("active").await;
    let told = Instant::now();
    let (how, ()) = tokio::join!(library.tell_to_stop("library"), stream.hears_the_end());
    assert!(how.success(), "{how:?}");
    assert!(told.elapsed() < Duration::from_secs(3), "{told:?}");
}
