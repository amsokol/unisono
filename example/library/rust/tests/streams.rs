//! How a program bears the agents that hear events over a stream. What they hear is tested from outside; the
//! logic here waits and counts as no component of the example does.

#[cfg(test)]
mod streams {
    use std::{
        convert::Infallible,
        io,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        },
        time::Duration,
    };

    use axum::body::{Body, BodyDataStream, to_bytes};
    use books_api::{
        Book, Genre, GetBookRequest, GetBookResponse, ListReturnedBooksRequest,
        ListReturnedBooksResponse, ReturnedBook,
        books_service::{GetBook, ListReturnedBooks},
    };
    use buffa_types::google::protobuf::Timestamp;
    use connectrpc::{
        ConnectError, Interceptor, RequestContext, RequestHead, Response, Router, async_trait,
        client::{ClientTransport as _, HttpClient, full_body},
        handler_fn,
    };
    use futures_util::{StreamExt as _, future::join_all};
    use http::Request;
    use serde_json::{Value, json};
    use tokio::{
        net::TcpListener,
        sync::{Semaphore, oneshot},
        task::JoinHandle,
        time::{Instant, sleep, timeout},
    };
    use tower::ServiceExt as _;
    use unisono::{
        Extension, InputCheck, Program, Rpc as _,
        log::{Calls, Trace},
    };

    const EVENT: &str = "book.returned";

    const TRACEPARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

    /// Carries out the options of the example by doing nothing, and refuses everybody when it is told to.
    #[derive(Clone, Default)]
    struct Rights {
        are_taken: Arc<AtomicBool>,
    }

    #[async_trait]
    impl Interceptor for Rights {
        async fn intercept_head(&self, _: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            if self.are_taken.load(SeqCst) {
                return Err(ConnectError::permission_denied("Not any more."));
            }
            Ok(())
        }
    }

    impl Extension for Rights {
        fn options(&self) -> &'static [&'static str] {
            &[
                "library.journal.v1.journaled",
                "unisono.auth.v1.callers",
                "unisono.authz.v1.to_call",
                "unisono.authz.v1.to_see",
            ]
        }
    }

    fn program(rights: &Rights) -> Program {
        let extensions: Vec<Arc<dyn Extension>> = vec![
            Arc::new(Calls::new()),
            Arc::new(InputCheck),
            Arc::new(rights.clone()),
        ];
        Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions).unwrap()
    }

    /// The books that have come back, as the copies of a program have them in one database.
    struct Shelf {
        returned: Mutex<Vec<ReturnedBook>>,
        /// The chain of calls to which each question belongs.
        chains: Mutex<Vec<String>>,
        /// How many questions wait now, and how many at most.
        asked: AtomicUsize,
        asked_at_once: AtomicUsize,
        /// Whoever asks what is new waits for it, and so does whoever wants a book.
        lets_ask: Semaphore,
        lets_get: Semaphore,
    }

    impl Shelf {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                returned: Mutex::default(),
                chains: Mutex::default(),
                asked: AtomicUsize::new(0),
                asked_at_once: AtomicUsize::new(0),
                lets_ask: Semaphore::new(1000),
                lets_get: Semaphore::new(1000),
            })
        }

        fn bring_back(&self) -> String {
            let mut returned = self.returned.lock().unwrap();
            let number = format!("return-{}", returned.len() + 1);
            returned.push(ReturnedBook {
                event_id: Some(number.clone()),
                happened_at: Timestamp::now().into(),
                book: book().into(),
                ..ReturnedBook::default()
            });
            number
        }

        fn since(&self, after: Option<&str>) -> ListReturnedBooksResponse {
            let returned = self.returned.lock().unwrap();
            let after = after.map(|after| after.parse::<usize>().unwrap());
            let events = after.map(|after| returned[after..].to_vec());
            ListReturnedBooksResponse {
                events: events.unwrap_or_default(),
                mark: Some(returned.len().to_string()),
                ..ListReturnedBooksResponse::default()
            }
        }

        async fn lists(
            &self,
            call: RequestContext,
            input: ListReturnedBooksRequest,
        ) -> ListReturnedBooksResponse {
            let chain = call.extensions().get::<Trace>().unwrap().id.clone();
            self.chains.lock().unwrap().push(chain);
            // Whoever begins gets in at once.
            if input.after.is_some() {
                let now = self.asked.fetch_add(1, SeqCst) + 1;
                self.asked_at_once.fetch_max(now, SeqCst);
                let _ends = Ends(&self.asked);
                drop(self.lets_ask.acquire().await.unwrap());
            }
            self.since(input.after.as_deref())
        }

        fn open(self: &Arc<Self>, program: &Program) -> axum::Router {
            let (asks, gets) = (Arc::clone(self), Arc::clone(self));
            let list = handler_fn(move |call: RequestContext, input| {
                let its = Arc::clone(&asks);
                async move { Response::ok(its.lists(call, input).await) }
            });
            let get = handler_fn(move |_: RequestContext, _: GetBookRequest| {
                let its = Arc::clone(&gets);
                async move {
                    drop(its.lets_get.acquire().await.unwrap());
                    Response::ok(GetBookResponse {
                        book: book().into(),
                        ..GetBookResponse::default()
                    })
                }
            });
            let name = |path: &'static str| path[1..].split_once('/').unwrap();
            let (service, method) = name(ListReturnedBooks::SPEC.procedure);
            let services = Router::new().route_idempotent(service, method, list);
            let services = services.with_spec(ListReturnedBooks::SPEC);
            let (service, method) = name(GetBook::SPEC.procedure);
            let services = services.route_idempotent(service, method, get);
            let component = program.component(services.with_spec(GetBook::SPEC));
            program.open(&[component.unwrap()]).unwrap()
        }
    }

    /// One who asks waits no more.
    struct Ends<'asked>(&'asked AtomicUsize);

    impl Drop for Ends<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, SeqCst);
        }
    }

    fn book() -> Book {
        let book = Book::default().with_id("a-book").with_title("A title");
        let book = book.with_author("Somebody").with_copies(0);
        book.with_genre(Genre::GENRE_NOVEL)
    }

    async fn sends(routes: &axum::Router, request: Request<Body>) -> axum::response::Response {
        let answer: Result<_, Infallible> = routes.clone().oneshot(request).await;
        answer.unwrap()
    }

    fn message(method: &str, mut params: Value) -> Request<Body> {
        const VERSION: &str = "2026-07-28";
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": VERSION,
            "io.modelcontextprotocol/clientCapabilities": {},
            "traceparent": TRACEPARENT,
        });
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let request = Request::post("/mcp")
            .header("host", "library.test")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", VERSION)
            .header("mcp-method", method)
            .header("mcp-name", params["name"].as_str().unwrap_or_default());
        request.body(Body::from(message.to_string())).unwrap()
    }

    /// An agent that hears over a stream.
    struct Agent {
        body: BodyDataStream,
        begun: String,
    }

    impl Agent {
        async fn new(routes: &axum::Router, cursor: &Value) -> Self {
            let asks = json!({ "name": EVENT, "cursor": cursor });
            Self::of(sends(routes, message("events/stream", asks)).await).await
        }

        async fn of(answer: axum::response::Response) -> Self {
            let mut agent = Self {
                body: answer.into_body().into_data_stream(),
                begun: String::new(),
            };
            agent.hears("active").await;
            agent
        }

        /// The next message, and none at the end. In a test that waits for what never comes the time runs as
        /// fast as the machine.
        async fn next(&mut self) -> Option<Value> {
            let next = timeout(Duration::from_mins(10), self.reads()).await;
            next.expect("nothing comes")
        }

        async fn reads(&mut self) -> Option<Value> {
            loop {
                if let Some((one, rest)) = self.begun.split_once("\n\n") {
                    let one = serde_json::from_str(one.strip_prefix("data: ").unwrap());
                    self.begun = rest.to_owned();
                    return Some(one.unwrap());
                }
                let some = self.body.next().await?.unwrap();
                self.begun += std::str::from_utf8(&some).unwrap();
            }
        }

        async fn hears(&mut self, what: &str) -> Value {
            let mut next = self.next().await.expect("it has ended");
            assert_eq!(next["method"], format!("notifications/events/{what}"));
            next["params"].take()
        }

        /// The next event, which is this one. Until then it may hear that the stream is alive.
        async fn hears_of(&mut self, number: &str) {
            loop {
                let next = self.next().await.expect("it has ended");
                if next["method"] != "notifications/events/heartbeat" {
                    assert_eq!(next["params"]["eventId"], number, "{next}");
                    return;
                }
            }
        }

        async fn hears_the_end(&mut self) {
            let end = self.next().await.expect("it has no last word");
            assert_eq!(end["result"]["resultType"], "complete", "{end}");
            assert_eq!(self.next().await, None);
        }
    }

    async fn gets_a_book(routes: &axum::Router) -> u16 {
        let request = Request::post(GetBook::SPEC.procedure);
        let request = request.header("content-type", "application/json");
        let request = request.body(Body::from(r#"{"id":"a-book"}"#)).unwrap();
        sends(routes, request).await.status().as_u16()
    }

    /// Nor does it ask when the last place is taken: whoever calls waits for the answer, and the agent hears
    /// that the stream is alive.
    #[tokio::test(start_paused = true)]
    async fn a_stream_takes_no_place_of_a_call() {
        let program = program(&Rights::default());
        let program = program.with_calls_at_once(1.try_into().unwrap());
        let program = program.with_event_streams(3);
        let shelf = Shelf::new();
        let routes = shelf.open(&program);
        let open = (0..3).map(|_| Agent::new(&routes, &Value::Null));
        let mut agents = join_all(open).await;
        let asked = Instant::now();
        assert_eq!(gets_a_book(&routes).await, 200);
        assert!(asked.elapsed() < Duration::from_millis(100));

        shelf.lets_get.forget_permits(1000);
        let calls = routes.clone();
        let call = tokio::spawn(async move { gets_a_book(&calls).await });
        sleep(Duration::from_millis(1)).await;
        let number = shelf.bring_back();
        let before = shelf.chains.lock().unwrap().len();
        sleep(Duration::from_secs(20)).await;
        assert_eq!(shelf.chains.lock().unwrap().len(), before);
        shelf.lets_get.add_permits(1000);
        assert_eq!(call.await.unwrap(), 200);
        for agent in &mut agents {
            agent.hears_of(&number).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_questions_of_all_streams_take_a_quarter_of_the_places() {
        let program = program(&Rights::default());
        let program = program.with_calls_at_once(8.try_into().unwrap());
        let program = program.with_event_streams(10);
        let shelf = Shelf::new();
        let routes = shelf.open(&program);
        let open = (0..10).map(|_| Agent::new(&routes, &Value::Null));
        let mut agents = join_all(open).await;
        shelf.lets_ask.forget_permits(1000);
        sleep(Duration::from_secs(20)).await;
        assert_eq!(shelf.asked_at_once.load(SeqCst), 2);
        let asked = Instant::now();
        let calls = join_all((0..6).map(|_| gets_a_book(&routes))).await;
        assert_eq!(calls, [200; 6]);
        assert!(asked.elapsed() < Duration::from_millis(100));
        let number = shelf.bring_back();
        shelf.lets_ask.add_permits(1000);
        for agent in &mut agents {
            agent.hears_of(&number).await;
        }
        assert_eq!(shelf.asked_at_once.load(SeqCst), 2);
    }

    /// Nothing goes between the copies of a program but what the component keeps.
    #[tokio::test(start_paused = true)]
    async fn an_agent_hears_at_any_copy_of_the_program() {
        let shelf = Shelf::new();
        let copies = [(), ()].map(|()| program(&Rights::default()).with_event_streams(1));
        let [one, other] = copies.map(|program| shelf.open(&program));
        let mut agent = Agent::new(&one, &Value::Null).await;
        let first = shelf.bring_back();
        agent.hears_of(&first).await;
        drop(agent);
        let second = shelf.bring_back();
        let mut agent = Agent::new(&other, &json!("1")).await;
        agent.hears_of(&second).await;
    }

    /// A program that serves, until it is told to stop. It needs the time of the clock.
    struct Served {
        address: String,
        stops: oneshot::Sender<()>,
        serves: JoinHandle<io::Result<()>>,
    }

    impl Served {
        async fn by(program: Program, routes: axum::Router) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            let (stops, told) = oneshot::channel::<()>();
            let stop = async { drop(told.await) };
            let serves = tokio::spawn(async move { program.serve(listener, routes, stop).await });
            Self {
                address,
                stops,
                serves,
            }
        }

        async fn agent(&self, over: &HttpClient) -> Agent {
            let asks = message("events/stream", json!({ "name": EVENT }));
            let (mut head, body) = asks.into_parts();
            head.uri = format!("{}/mcp", self.address).parse().unwrap();
            head.headers.remove("host");
            let body = full_body(to_bytes(body, 1 << 20).await.unwrap());
            let answer = over.send(Request::from_parts(head, body)).await;
            Agent::of(answer.unwrap().map(Body::new)).await
        }
    }

    /// Nor does the server hold it for a connection on which nothing happens.
    #[tokio::test]
    async fn a_stream_lasts_longer_than_a_call() {
        let a_second = Duration::from_secs(1);
        let program = program(&Rights::default()).with_event_streams(2);
        let program = program.with_time_for_a_call(a_second, a_second).unwrap();
        let program = program.with_time_to_rest(a_second);
        let shelf = Shelf::new();
        let routes = shelf.open(&program);
        let served = Served::by(program, routes).await;
        let (one, other) = (HttpClient::plaintext(), HttpClient::plaintext_http2_only());
        let (mut one, mut other) = (served.agent(&one).await, served.agent(&other).await);
        sleep(Duration::from_secs(8)).await;
        let number = shelf.bring_back();
        one.hears_of(&number).await;
        other.hears_of(&number).await;
    }

    /// The program does not wait for a question that nobody has asked from outside.
    #[tokio::test]
    async fn a_program_that_stops_waits_for_no_question() {
        let program = program(&Rights::default()).with_event_streams(1);
        let shelf = Shelf::new();
        let routes = shelf.open(&program);
        let served = Served::by(program, routes).await;
        let mut agent = served.agent(&HttpClient::plaintext()).await;
        shelf.lets_ask.forget_permits(1000);
        for _ in 0..100 {
            sleep(Duration::from_millis(100)).await;
            if shelf.asked.load(SeqCst) == 1 {
                break;
            }
        }
        assert_eq!(shelf.asked.load(SeqCst), 1);
        let begun = Instant::now();
        served.stops.send(()).unwrap();
        agent.hears_the_end().await;
        served.serves.await.unwrap().unwrap();
        assert!(begun.elapsed() < Duration::from_secs(3), "{begun:?}");
        assert_eq!(shelf.asked.load(SeqCst), 0);
    }

    /// The agent hears that it has failed, and the next one may have the place. connect-rust looks at the
    /// clock for it.
    #[tokio::test]
    async fn a_question_has_the_time_of_a_call() {
        let (usually, at_most) = (Duration::from_secs(1), Duration::from_mins(1));
        let program = program(&Rights::default()).with_event_streams(1);
        let program = program.with_time_for_a_call(usually, at_most).unwrap();
        let shelf = Shelf::new();
        let mut agent = Agent::new(&shelf.open(&program), &Value::Null).await;
        let begun = Instant::now();
        shelf.lets_ask.forget_permits(1000);
        let why = agent.hears("error").await;
        let message = why["error"]["message"].as_str().unwrap();
        assert!(message.starts_with("deadline_exceeded: "), "{why}");
        // It is asked after 5 seconds, and nobody has said how long that may take.
        let after = begun.elapsed().as_secs();
        assert!((5..20).contains(&after), "{after}");
        shelf.lets_ask.add_permits(1000);
        let number = shelf.bring_back();
        agent.hears_of(&number).await;
    }

    /// The first one belongs to the message of the agent.
    #[tokio::test(start_paused = true)]
    async fn each_question_begins_a_chain_of_calls() {
        let program = program(&Rights::default()).with_event_streams(1);
        let shelf = Shelf::new();
        let mut agent = Agent::new(&shelf.open(&program), &Value::Null).await;
        agent.hears("heartbeat").await;
        let mut chains = shelf.chains.lock().unwrap().clone();
        let of_the_agent = &TRACEPARENT[3..35];
        assert_eq!(chains.iter().filter(|one| *one == of_the_agent).count(), 1);
        let all = chains.len();
        assert!(all > 4, "{chains:?}");
        chains.sort_unstable();
        chains.dedup();
        assert_eq!(chains.len(), all, "{chains:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn whoever_loses_the_right_hears_no_more() {
        let rights = Rights::default();
        let program = program(&rights).with_event_streams(1);
        let shelf = Shelf::new();
        let mut agent = Agent::new(&shelf.open(&program), &Value::Null).await;
        rights.are_taken.store(true, SeqCst);
        shelf.bring_back();
        let why = agent.hears("terminated").await;
        let error = json!({ "code": -32024, "message": "permission_denied: Not any more." });
        assert_eq!(why["error"], error);
        agent.hears_the_end().await;
    }

    /// A program that says nothing of it changes nothing for its agents and its proxy.
    #[tokio::test]
    async fn a_program_switches_the_streams_on() {
        let plain = || program(&Rights::default());
        for (program, ways) in [
            (plain(), json!(["poll"])),
            (plain().with_event_streams(0), json!(["poll"])),
            (plain().with_event_streams(1), json!(["poll", "push"])),
        ] {
            let routes = Shelf::new().open(&program);
            let all = sends(&routes, message("events/list", json!({}))).await;
            let all = to_bytes(all.into_body(), 1 << 20).await.unwrap();
            let all: Value = serde_json::from_slice(&all).unwrap();
            assert_eq!(all["result"]["events"][0]["delivery"], ways, "{all}");
        }
    }
}
