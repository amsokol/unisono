//! An agent keeps a connection open, and what has happened comes into it: `events/stream` of MCP. It is
//! polling too, only that the server asks the method in the place of the agent, with what the agent has
//! sent. So nothing is kept here either but the mark, which goes with each message, and the agent goes on
//! with it at any copy of the program.

use std::{pin::Pin, sync::Arc, time::Duration};

use connectrpc::{ConnectError, ErrorCode};
use http::{Extensions, HeaderMap, HeaderName, request::Parts};
use jiff::Timestamp;
use rmcp::{
    ErrorData, RoleServer,
    model::{CustomNotification, CustomResult, RequestMetaObject, ServerNotification},
    service::RequestContext,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    task::JoinSet,
    time::{Instant, sleep, sleep_until, timeout},
};

use crate::{
    TRACE,
    events::{self, ASK_AGAIN, Event, News, Poll, Unanswered},
    panic::whole,
    server::{Methods, answer, extensions, headers},
};

/// What a program gives to the streams of its agents. It is for a framework that runs the server, and no
/// part of what this crate promises.
#[doc(hidden)]
pub trait Streams: Send + Sync {
    /// How many there may be at once.
    fn at_most(&self) -> u32;

    /// Lets one more begin, for as long as what it gives is there, and none when there are as many as
    /// may be. What the message of the agent has brought along, such as its place, goes out of the
    /// extensions: a stream is no call.
    fn begins(&self, known: &mut Extensions) -> Option<Box<dyn Send + Sync>>;

    /// Puts into the extensions what a question of a stream needs, or says that it has to wait.
    fn asks(&self, known: &mut Extensions) -> bool;

    /// How long an agent may take to read a message.
    fn to_take(&self) -> Duration;

    /// Comes to its end when the streams have to.
    fn stops(&self) -> Pin<Box<dyn Future<Output = ()> + Send>>;
}

/// The shortest and the longest time without a message that an agent can ask for, and the one that it has
/// when it does not ask. What stands in between closes a silent connection after a minute or so.
const QUIET: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(30)];

/// After how long a question is tried again for which there was no place.
const NO_PLACE: Duration = Duration::from_secs(1);

/// What an agent says with `events/stream` beside all that it says with `events/poll`.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Wish {
    heartbeat_ms: Option<u64>,
}

/// How long the stream is silent at most.
pub fn quiet(params: &Value) -> Result<Duration, ErrorData> {
    let wish = Wish::deserialize(params);
    let wish = wish.map_err(|error| ErrorData::invalid_params(error.to_string(), None))?;
    let [shortest, longest] = QUIET;
    let wish = wish.heartbeat_ms.map(Duration::from_millis);
    Ok(wish.map_or(longest, |wish| wish.clamp(shortest, longest)))
}

/// The agent takes nothing any more.
struct Gone;

/// What has to be asked, and in whose name. Each question begins a chain of calls of its own, and has the
/// time of a call for which nobody says another one.
#[derive(Clone)]
struct Question {
    service: Methods,
    event: Event,
    poll: Poll,
    /// What is older the agent does not want to hear of.
    oldest: Option<Timestamp>,
    headers: HeaderMap,
    known: Extensions,
    streams: Arc<dyn Streams>,
}

impl Question {
    async fn ask(mut self, pause: Duration) -> Result<News, Unanswered> {
        sleep(pause).await;
        while !self.streams.asks(&mut self.known) {
            sleep(NO_PLACE).await;
        }
        let Self {
            service,
            event,
            poll,
            oldest,
            headers,
            known,
            ..
        } = self;
        let ask = |input| {
            let input = Value::Object(input).to_string();
            let (headers, known) = (headers.clone(), known.clone());
            whole(answer(&service, &event.method, input, headers, known))
        };
        poll.ask(&event, oldest, ask).await
    }
}

/// A stream that has begun.
pub struct Stream {
    question: Question,
    quiet: Duration,
    /// When the agent has heard something for the last time.
    said: Instant,
    context: RequestContext<RoleServer>,
    /// It is one of those that there may be.
    _one: Box<dyn Send + Sync>,
}

impl Stream {
    /// Begins it, or says that there are as many as may be.
    pub fn begin(
        streams: &Arc<dyn Streams>,
        (service, event): (&Methods, &Event),
        (poll, oldest): (Poll, Option<Timestamp>),
        quiet: Duration,
        mut context: RequestContext<RoleServer>,
    ) -> Result<Self, ErrorData> {
        let asked = context.extensions.remove::<Parts>();
        context.extensions.clear();
        // It may be large, and nobody asks for it any more.
        context.meta = RequestMetaObject::default();
        let mut headers = headers(asked.as_ref().map(|asked| &asked.headers));
        for of_the_message in TRACE.into_iter().chain(["connect-timeout-ms"]) {
            headers.remove(HeaderName::from_static(of_the_message));
        }
        let mut known = extensions(asked.as_ref());
        let one = streams.begins(&mut known);
        let one = one.ok_or_else(|| events::exhausted(streams.at_most()))?;
        let question = Question {
            service: service.clone(),
            event: event.clone(),
            poll,
            oldest,
            headers,
            known,
            streams: Arc::clone(streams),
        };
        Ok(Self {
            question,
            quiet,
            said: Instant::now(),
            context,
            _one: one,
        })
    }

    /// Goes on until the agent hangs up, hears no more of the event, or has to come again.
    pub async fn go_on(mut self, first: News) -> CustomResult {
        let (hung_up, stops) = (self.context.ct.clone(), self.question.streams.stops());
        let id = self.context.id.clone();
        // Also one that begins when the program stops says first that it is there.
        let opened = tokio::select! {
            () = hung_up.cancelled() => Err(Gone),
            opened = self.opens(&first) => opened,
        };
        if opened.is_ok() {
            tokio::select! {
                () = hung_up.cancelled() => {}
                () = stops => {}
                // With an agent that takes nothing any more there is nothing left to do.
                Ok(()) | Err(Gone) = self.tell(first) => {}
            }
        }
        CustomResult::new(json!({ "resultType": "complete", "_meta": { SUBSCRIPTION: id } }))
    }

    async fn tell(&mut self, first: News) -> Result<(), Gone> {
        let mut is_told = false;
        let mut pause = self.hears(first).await?;
        loop {
            // In a task of its own, and so outside of the message that has opened the stream.
            let mut asks = JoinSet::new();
            asks.spawn(self.question.clone().ask(pause));
            let answer = self.waits(&mut asks).await?;
            pause = Duration::from_millis(ASK_AGAIN.into());
            match answer {
                Ok(told) => {
                    is_told = false;
                    if told.truncated {
                        self.opens(&told).await?;
                    }
                    pause = self.hears(told).await?;
                }
                Err(Unanswered::ByTheMethod(error)) if error.code == ErrorCode::Unauthenticated => {
                    // They come again with a new token, or hear then where to get one.
                    return Ok(());
                }
                Err(why) => {
                    let is_over = why.is_for_good();
                    let error = json!({ "error": ErrorData::from(why) });
                    if is_over {
                        return self.say("terminated", error).await;
                    }
                    // Until it is over nothing new is to be said of it.
                    if !is_told {
                        self.say("error", error).await?;
                    }
                    is_told = true;
                }
            }
        }
    }

    /// Waits for the answer, and says in the meantime that the stream is alive.
    async fn waits(
        &mut self,
        asks: &mut JoinSet<Result<News, Unanswered>>,
    ) -> Result<Result<News, Unanswered>, Gone> {
        loop {
            let until = self.said + self.quiet;
            tokio::select! {
                answer = asks.join_next() => {
                    let broken = || Unanswered::ByTheMethod(ConnectError::internal(""));
                    return Ok(answer.and_then(Result::ok).unwrap_or_else(|| Err(broken())));
                }
                () = sleep_until(until) => {
                    let cursor = json!({ "cursor": self.question.poll.cursor });
                    self.say("heartbeat", cursor).await?;
                }
            }
        }
    }

    /// Says where the stream goes on, at its beginning and when something is missing.
    async fn opens(&mut self, at: &News) -> Result<(), Gone> {
        let quiet = u64::try_from(self.quiet.as_millis()).unwrap_or(u64::MAX);
        let active = json!({
            "cursor": at.before,
            "truncated": at.truncated,
            "heartbeatMs": quiet,
        });
        self.say("active", active).await
    }

    /// Gives the agent what is new, and says how long to wait then. An agent that goes on from a mark has
    /// all that was before it, so only the last event has the new one.
    async fn hears(&mut self, told: News) -> Result<Duration, Gone> {
        let last = told.events.len().saturating_sub(1);
        for (place, mut event) in told.events.into_iter().enumerate() {
            let is_last = place == last;
            let cursor = if is_last { &told.cursor } else { &told.before };
            event["cursor"] = (&**cursor).into();
            self.say("event", event).await?;
        }
        self.question.poll.cursor = Some(told.cursor);
        if told.has_more {
            return Ok(Duration::ZERO);
        }
        // It has caught up, and what comes now is new, whatever time it bears.
        self.question.oldest = None;
        Ok(Duration::from_millis(ASK_AGAIN.into()))
    }

    async fn say(&mut self, what: &str, mut params: Value) -> Result<(), Gone> {
        params["_meta"] = json!({ SUBSCRIPTION: self.context.id });
        let what = format!("notifications/events/{what}");
        let said = CustomNotification::new(what, Some(params));
        let said = ServerNotification::CustomNotification(said);
        let said = self.context.peer.send_notification(said);
        let Ok(Ok(())) = timeout(self.question.streams.to_take(), said).await else {
            return Err(Gone);
        };
        self.said = Instant::now();
        Ok(())
    }
}

/// Under it each message of a stream names the question that has opened it.
const SUBSCRIPTION: &str = "io.modelcontextprotocol/subscriptionId";

#[cfg(test)]
mod tests {
    use std::{
        convert::Infallible,
        sync::{
            Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        },
    };

    use axum::{Router, body::Body};
    use http::{Request, Response, StatusCode};
    use http_body_util::BodyExt as _;
    use jiff::SignedDuration;
    use tokio::sync::Semaphore;
    use tower::{Layer as _, ServiceExt as _};

    use super::*;
    use crate::{
        agent::{self, Calls, is_of_the_agent, message},
        events::tests::{DECIDED, LIST, decision, description},
    };

    /// What a program would give, as a test wants it.
    struct Program {
        most: u32,
        open: Arc<AtomicUsize>,
        is_full: AtomicBool,
        /// Nobody gets in, so whoever waits learns when it is closed.
        stops: Arc<Semaphore>,
    }

    impl Program {
        fn with(most: u32) -> Arc<Self> {
            Arc::new(Self {
                most,
                open: Arc::default(),
                is_full: AtomicBool::new(false),
                stops: Arc::new(Semaphore::new(0)),
            })
        }
    }

    struct One(Arc<AtomicUsize>);

    impl Drop for One {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Relaxed);
        }
    }

    /// The place of a call, by its number: the message has the first one.
    #[derive(Clone, Debug, PartialEq)]
    struct Place(&'static str);

    impl Streams for Program {
        fn at_most(&self) -> u32 {
            self.most
        }

        fn begins(&self, known: &mut Extensions) -> Option<Box<dyn Send + Sync>> {
            known.remove::<Place>();
            if self.open.fetch_add(1, Relaxed) < self.most as usize {
                return Some(Box::new(One(Arc::clone(&self.open))));
            }
            self.open.fetch_sub(1, Relaxed);
            None
        }

        fn asks(&self, known: &mut Extensions) -> bool {
            let is_free = !self.is_full.load(Relaxed);
            if is_free {
                known.insert(Place("of a question"));
            }
            is_free
        }

        fn to_take(&self) -> Duration {
            Duration::from_secs(60)
        }

        fn stops(&self) -> Pin<Box<dyn Future<Output = ()> + Send>> {
            let stops = Arc::clone(&self.stops);
            Box::pin(async move { drop(stops.acquire().await) })
        }
    }

    /// A server whose method gives these answers, one after the other, and the last one on and on.
    fn server(program: &Arc<Program>, answers: Vec<(u16, Value)>) -> (Router, Calls) {
        let streams = Arc::clone(program) as Arc<dyn Streams>;
        let answers = Mutex::new(answers);
        let next = move |_: &str, _: &Value| {
            let mut answers = answers.lock().unwrap();
            if answers.len() > 1 {
                return answers.remove(0);
            }
            answers[0].clone()
        };
        agent::with_streams(Some(streams), &description(), &[LIST], next).unwrap()
    }

    /// An agent that hears over a stream.
    struct Listens {
        body: Body,
        status: StatusCode,
        /// What has come of a message that is not whole yet.
        begun: String,
    }

    impl Listens {
        async fn to(routes: &Router, mut params: Value) -> Self {
            params["name"] = DECIDED.into();
            let version = "2026-07-28";
            let asks = message(version, "events/stream", &[DECIDED], params, &[]);
            let answer = routes.clone().oneshot(asks).await.unwrap();
            Self {
                status: answer.status(),
                body: answer.into_body(),
                begun: String::new(),
            }
        }

        /// The next message, and none at the end. The time of a test that waits for what never comes runs
        /// as fast as the machine, and the server would ask on and on.
        async fn next(&mut self) -> Option<Value> {
            let next = timeout(Duration::from_mins(10), self.reads()).await;
            next.expect("nothing comes")
        }

        async fn reads(&mut self) -> Option<Value> {
            loop {
                if let Some((one, rest)) = self.begun.split_once("\n\n") {
                    let (one, rest) = (one.to_owned(), rest.to_owned());
                    self.begun = rest;
                    let one = one
                        .strip_prefix("data: ")
                        .unwrap_or_else(|| panic!("{one}"));
                    return Some(serde_json::from_str(one).unwrap());
                }
                let some = self.body.frame().await?.unwrap().into_data().unwrap();
                self.begun += std::str::from_utf8(&some).unwrap();
            }
        }

        /// The next one is this, with these parameters.
        async fn hears(&mut self, what: &str, mut params: Value) {
            params["_meta"] = json!({ SUBSCRIPTION: 1 });
            let method = format!("notifications/events/{what}");
            let expected = json!({ "jsonrpc": "2.0", "method": method, "params": params });
            assert_eq!(self.next().await, Some(expected));
        }

        async fn hears_the_end(&mut self) {
            let end = json!({ "resultType": "complete", "_meta": { SUBSCRIPTION: 1 } });
            let end = json!({ "jsonrpc": "2.0", "id": 1, "result": end });
            assert_eq!(self.next().await, Some(end));
            assert_eq!(self.next().await, None);
        }
    }

    /// The method has nothing new, and has come to this mark.
    fn nothing(mark: &str) -> (u16, Value) {
        (200, json!({ "mark": mark }))
    }

    fn some(numbers: &[u32], mark: &str) -> (u16, Value) {
        let now = Timestamp::now();
        let all: Vec<_> = numbers.iter().map(|one| decision(*one, now)).collect();
        (200, json!({ "events": all, "mark": mark }))
    }

    fn event(number: u32, told: &(u16, Value), cursor: &str) -> Value {
        let all = told.1["events"].as_array().unwrap();
        let id = format!("decision-{number}");
        let one = all.iter().find(|one| one["eventId"] == *id).unwrap();
        json!({
            "eventId": id,
            "name": DECIDED,
            "timestamp": one["happenedAt"],
            "data": one,
            "cursor": cursor,
        })
    }

    fn active(cursor: &str, truncated: bool) -> Value {
        json!({ "cursor": cursor, "truncated": truncated, "heartbeatMs": 30000 })
    }

    fn asked(calls: &Calls) -> Vec<Value> {
        let calls = std::mem::take(&mut *calls.lock().unwrap());
        calls.into_iter().map(|(_, input, _)| input).collect()
    }

    /// Only the last event of an answer has the new mark: whoever goes on from one before it has to get
    /// the others again.
    #[tokio::test(start_paused = true)]
    async fn what_is_new_comes_into_the_stream() {
        let program = Program::with(1);
        let many = some(&[1, 2, 3], "3");
        let more = some(&[4, 5], "5");
        let answers = vec![
            nothing("0"),
            nothing("0"),
            many.clone(),
            more.clone(),
            nothing("6"),
        ];
        let (routes, calls) = server(&program, answers);
        let begun = Instant::now();
        let mut agent = Listens::to(&routes, json!({ "arguments": { "orderId": "a" } })).await;
        assert_eq!(agent.status, 200);
        agent.hears("active", active("0", false)).await;
        assert_eq!(begun.elapsed(), Duration::ZERO);
        agent.hears("event", event(1, &many, "0")).await;
        assert_eq!(begun.elapsed().as_secs(), 10);
        agent.hears("event", event(2, &many, "0")).await;
        agent.hears("event", event(3, &many, "3")).await;
        // There were as many as it has asked for, so it does not wait.
        agent.hears("event", event(4, &more, "3")).await;
        agent.hears("event", event(5, &more, "5")).await;
        assert_eq!(begun.elapsed().as_secs(), 10);
        // What does not concern the agent has moved the mark.
        agent.hears("heartbeat", json!({ "cursor": "6" })).await;
        assert_eq!(begun.elapsed().as_secs(), 40);
        let after = |mark: &str| json!({ "after": mark, "orderId": "a", "limit": 3 });
        let mut expected = vec![json!({ "orderId": "a", "limit": 3 })];
        expected.extend(["0", "0", "3", "5"].map(after));
        let asked = asked(&calls);
        assert_eq!(asked[..5], expected);
        assert!(asked[5..].iter().all(|one| *one == after("6")), "{asked:?}");
    }

    /// Each question comes in the name of the agent, and belongs to no chain of calls: the stream may last
    /// for days. The place of the message that has opened it is free again.
    #[tokio::test(start_paused = true)]
    async fn each_question_is_one_of_its_own() {
        let program = Program::with(1);
        let places = Arc::<Mutex<Vec<_>>>::default();
        let sees = Arc::clone(&places);
        let service = tower::service_fn(move |call: Request<Body>| {
            let place = call.extensions().get::<Place>().cloned();
            sees.lock().unwrap().push((place, call.headers().clone()));
            async { Ok::<_, Infallible>(Response::new(Body::from(r#"{"mark":"7"}"#))) }
        });
        let streams = Arc::clone(&program) as Arc<dyn Streams>;
        let server = crate::Server::new("test", "0.0.0").with_event_streams(streams);
        let server = server.with_service(&description().to_string(), [&LIST[1..]], service);
        let routes = server.unwrap().into_router();
        let routes = axum::Extension(Place("of the message")).layer(routes);
        let asks = message(
            "2026-07-28",
            "events/stream",
            &[DECIDED],
            json!({ "name": DECIDED, "cursor": "7" }),
            &[],
        );
        let (mut head, body) = asks.into_parts();
        let headers = &mut head.headers;
        headers.insert("connect-timeout-ms", "700".parse().unwrap());
        let connection = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        headers.insert("traceparent", connection.parse().unwrap());
        let answer = routes.oneshot(Request::from_parts(head, body)).await;
        let mut agent = Listens {
            status: StatusCode::OK,
            body: Body::new(answer.unwrap().into_body()),
            begun: String::new(),
        };
        agent.hears("active", active("7", false)).await;
        agent.hears("heartbeat", json!({ "cursor": "7" })).await;
        let places = places.lock().unwrap();
        let (place, headers) = &places[0];
        assert_eq!(*place, Some(Place("of the message")));
        is_of_the_agent(headers);
        assert_eq!(headers["connect-timeout-ms"], "700");
        assert!(places.len() > 4, "{places:?}");
        for (place, headers) in &places[1..] {
            assert_eq!(*place, Some(Place("of a question")));
            assert_eq!(headers["authorization"], "Bearer of-anna");
            for gone in ["traceparent", "connect-timeout-ms"] {
                assert!(!headers.contains_key(gone), "{headers:?}");
            }
        }
    }

    /// An agent goes on with its mark, and hears when something is missing, at the beginning and later.
    #[tokio::test(start_paused = true)]
    async fn an_agent_goes_on_where_it_was() {
        let program = Program::with(1);
        let too_old = || {
            (
                400,
                json!({ "code": "out_of_range", "message": "It is too old." }),
            )
        };
        let news = some(&[8], "8");
        let answers = vec![news.clone(), too_old(), nothing("20"), nothing("20")];
        let (routes, calls) = server(&program, answers);
        let mut agent = Listens::to(&routes, json!({ "cursor": "7" })).await;
        agent.hears("active", active("7", false)).await;
        agent.hears("event", event(8, &news, "8")).await;
        agent.hears("active", active("20", true)).await;
        agent.hears("heartbeat", json!({ "cursor": "20" })).await;
        let after = |mark: &str| json!({ "after": mark, "limit": 3 });
        let expected = [after("7"), after("8"), json!({ "limit": 3 }), after("20")];
        assert_eq!(asked(&calls)[..4], expected);

        let (routes, _) = server(&Program::with(1), vec![too_old(), nothing("20")]);
        let mut agent = Listens::to(&routes, json!({ "cursor": "7" })).await;
        agent.hears("active", active("20", true)).await;
    }

    /// It concerns only what the agent catches up with. What comes afterwards is new, also when it is late.
    #[tokio::test(start_paused = true)]
    async fn what_is_too_old_is_left_out_at_the_beginning() {
        let old = |number: u32| decision(number, Timestamp::now() - SignedDuration::from_secs(60));
        let now = decision(3, Timestamp::now());
        let first = (200, json!({ "events": [old(1), old(2), now], "mark": "3" }));
        let second = (200, json!({ "events": [old(4)], "mark": "4" }));
        let third = (200, json!({ "events": [old(5)], "mark": "5" }));
        let answers = vec![first.clone(), second, third.clone()];
        let (routes, _) = server(&Program::with(1), answers);
        let mut agent = Listens::to(&routes, json!({ "cursor": "0", "maxAgeMs": 1000 })).await;
        agent.hears("active", active("0", true)).await;
        agent.hears("event", event(3, &first, "3")).await;
        agent.hears("active", active("3", true)).await;
        agent.hears("event", event(5, &third, "5")).await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_agent_says_how_long_the_stream_may_be_silent() {
        let (routes, _) = server(&Program::with(1), vec![nothing("7")]);
        for (wish, granted) in [
            (json!(null), 30),
            (json!(15000), 15),
            (json!(0), 5),
            (json!(u64::MAX), 30),
        ] {
            let mut agent = Listens::to(&routes, json!({ "heartbeatMs": wish })).await;
            let begun = Instant::now();
            let active = agent.next().await.unwrap();
            assert_eq!(active["params"]["heartbeatMs"], granted * 1000, "{wish}");
            for time in 1..3 {
                agent.hears("heartbeat", json!({ "cursor": "7" })).await;
                assert_eq!(begun.elapsed().as_secs(), time * granted, "{wish}");
            }
            drop(agent);
            sleep(Duration::from_millis(1)).await;
        }
        for wrong in [json!(-1), json!("soon")] {
            let params = json!({ "name": DECIDED, "heartbeatMs": wrong });
            let (_, said) = agent::send(&routes, "events/stream", DECIDED, params, &[]).await;
            assert_eq!(said["error"]["code"], -32602, "{said}");
        }
    }

    /// Ordinary calls go first. The agent hears that the stream is alive all the same.
    #[tokio::test(start_paused = true)]
    async fn a_question_waits_for_a_place() {
        let program = Program::with(1);
        let (routes, calls) = server(&program, vec![nothing("7"), some(&[8], "8")]);
        let mut agent = Listens::to(&routes, json!({})).await;
        agent.hears("active", active("7", false)).await;
        program.is_full.store(true, Relaxed);
        for _ in 0..3 {
            agent.hears("heartbeat", json!({ "cursor": "7" })).await;
        }
        assert_eq!(asked(&calls).len(), 1);
        program.is_full.store(false, Relaxed);
        let begun = Instant::now();
        assert_eq!(agent.next().await.unwrap()["params"]["cursor"], "8");
        assert!(begun.elapsed() <= NO_PLACE, "{:?}", begun.elapsed());
    }

    /// As it does when it asks by itself, and there is no stream that somebody would have to end.
    #[tokio::test(start_paused = true)]
    async fn whoever_may_not_hear_of_it_is_told_so_at_once() {
        let program = Program::with(1);
        for (status, code, number) in [
            (403, "permission_denied", -32024),
            (404, "not_found", -32602),
            (400, "invalid_argument", -32602),
            (503, "unavailable", -32603),
            (401, "unauthenticated", 0),
        ] {
            let error = json!({ "code": code, "message": "Not for you." });
            let (routes, _) = server(&program, vec![(status, error.clone())]);
            let params = json!({ "name": DECIDED });
            let said = agent::send(&routes, "events/stream", DECIDED, params, &[]).await;
            if number == 0 {
                // An agent begins to sign in only by the status.
                assert_eq!(said, (StatusCode::UNAUTHORIZED, error), "{code}");
                continue;
            }
            assert_eq!(said.1["error"]["code"], number, "{code}: {said:?}");
            assert_eq!(program.open.load(Relaxed), 0, "{code}");
        }
    }

    /// What ends it for good the agent hears first. With a token that has run out it comes again.
    #[tokio::test(start_paused = true)]
    async fn a_stream_ends_when_the_agent_may_hear_no_more() {
        for (status, code, number) in [
            (403, "permission_denied", Some(-32024)),
            (404, "not_found", Some(-32602)),
            (400, "invalid_argument", Some(-32602)),
            (401, "unauthenticated", None),
        ] {
            let program = Program::with(1);
            let error = json!({ "code": code, "message": "Not any more." });
            let (routes, _) = server(&program, vec![nothing("7"), (status, error)]);
            let mut agent = Listens::to(&routes, json!({})).await;
            agent.hears("active", active("7", false)).await;
            if let Some(number) = number {
                let message = format!("{code}: Not any more.");
                let error = json!({ "error": { "code": number, "message": message } });
                agent.hears("terminated", error).await;
            }
            agent.hears_the_end().await;
            assert_eq!(program.open.load(Relaxed), 0, "{code}");
        }
    }

    /// It says so once, and not each time that it has asked in vain.
    #[tokio::test(start_paused = true)]
    async fn a_stream_outlasts_a_method_that_cannot_answer() {
        let error = || (503, json!({ "code": "unavailable", "message": "Not now." }));
        let broken = (200, json!({}));
        let answers = vec![
            nothing("7"),
            error(),
            error(),
            broken,
            nothing("7"),
            error(),
            some(&[8], "8"),
        ];
        let news = answers[6].clone();
        let (routes, _) = server(&Program::with(1), answers);
        let mut agent = Listens::to(&routes, json!({})).await;
        agent.hears("active", active("7", false)).await;
        let said = json!({ "code": -32603, "message": "unavailable: Not now." });
        for _ in 0..2 {
            agent.hears("error", json!({ "error": said })).await;
        }
        agent.hears("event", event(8, &news, "8")).await;
    }

    /// There is a limit for all of them, and one that has ended counts no more.
    #[tokio::test(start_paused = true)]
    async fn no_more_streams_than_there_may_be() {
        let program = Program::with(2);
        let (routes, _) = server(&program, vec![nothing("7")]);
        let mut first = Listens::to(&routes, json!({})).await;
        let mut second = Listens::to(&routes, json!({})).await;
        for agent in [&mut first, &mut second] {
            agent.hears("active", active("7", false)).await;
        }
        let params = json!({ "name": DECIDED });
        let (_, third) = agent::send(&routes, "events/stream", DECIDED, params, &[]).await;
        assert_eq!(third["error"]["code"], -32025, "{third}");
        let limit = json!({ "limit": "subscriptions", "max": 2 });
        assert_eq!(third["error"]["data"], limit);
        drop(first);
        sleep(Duration::from_millis(1)).await;
        assert_eq!(program.open.load(Relaxed), 1);
        let mut fourth = Listens::to(&routes, json!({})).await;
        fourth.hears("active", active("7", false)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_program_that_stops_ends_its_streams() {
        let program = Program::with(1);
        let (routes, _) = server(&program, vec![nothing("7")]);
        let mut agent = Listens::to(&routes, json!({})).await;
        agent.hears("active", active("7", false)).await;
        let begun = Instant::now();
        program.stops.close();
        agent.hears_the_end().await;
        assert_eq!(begun.elapsed(), Duration::ZERO);
        drop(agent);
        // One that comes only then hears first that it has been heard.
        for _ in 0..50 {
            sleep(Duration::from_millis(1)).await;
            let mut agent = Listens::to(&routes, json!({})).await;
            agent.hears("active", active("7", false)).await;
            agent.hears_the_end().await;
        }
    }

    /// Nobody else could have its place then.
    #[tokio::test(start_paused = true)]
    async fn an_agent_that_reads_nothing_is_given_up() {
        let program = Program::with(1);
        let (routes, _) = server(&program, vec![nothing("7")]);
        let agent = Listens::to(&routes, json!({ "heartbeatMs": 5000 })).await;
        // Some of it waits for the agent on the way.
        sleep(Duration::from_secs(60)).await;
        assert_eq!(program.open.load(Relaxed), 1);
        sleep(Duration::from_secs(120)).await;
        assert_eq!(program.open.load(Relaxed), 0);
        drop(agent);
    }

    /// How much memory the process has.
    #[cfg(target_os = "linux")]
    fn megabytes() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let has = status.lines().find_map(|line| line.strip_prefix("VmRSS:"));
        let kilobytes = has.unwrap().trim().trim_end_matches(" kB");
        kilobytes.parse::<usize>().unwrap() / 1024
    }

    /// Of a large message nothing stays that nobody needs any more: read as JSON, one of 1 MB takes
    /// about 40, and there may be very many streams.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_stream_does_not_keep_the_message_that_has_opened_it() {
        let (routes, _) = server(&Program::with(10), vec![nothing("7")]);
        let large = vec![json!([0]); 240_000];
        let (mut agents, mut before) = (Vec::new(), 0);
        for number in 0..10 {
            if number == 2 {
                // What one message has taken, the process keeps for the next one.
                before = megabytes();
            }
            let params = if number % 2 == 0 {
                json!({ "nobody": large })
            } else {
                json!({ "_meta": { "nobody": large } })
            };
            let mut agent = Listens::to(&routes, params).await;
            agent.hears("active", active("7", false)).await;
            agents.push(agent);
        }
        let more = megabytes().saturating_sub(before);
        assert!(more < 100, "{more} MB");
    }

    /// Whoever does not run streams says so, and does not hear that there is no event.
    #[tokio::test]
    async fn an_agent_learns_in_which_ways_it_can_hear() {
        let (with, _) = server(&Program::with(1), vec![nothing("7")]);
        let (without, _) = agent::server(&description(), &[LIST], |_, _| nothing("7")).unwrap();
        for (routes, ways) in [(with, json!(["poll", "push"])), (without, json!(["poll"]))] {
            let (_, all) = agent::send(&routes, "events/list", "", json!({}), &[]).await;
            assert_eq!(all["result"]["events"][0]["delivery"], ways, "{all}");
        }
    }
}
