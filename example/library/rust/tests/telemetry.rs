//! What a collector of OpenTelemetry gets of a program with logic that is written for it. The log
//! takes only warnings here, and the steps do not depend on that.

#[cfg(test)]
mod telemetry {
    use std::{
        future::{pending, ready},
        slice,
        sync::{Arc, LazyLock, mpsc},
        thread,
        time::Duration,
    };

    use books_api::{
        Book, BooksService, BooksServiceExt, CopiesService, CopiesServiceClient, CopiesServiceExt,
        FindBooksRequest, FindBooksResponse, Genre, GetBookRequest, GetBookResponse,
        ListReturnedBooksRequest, ListReturnedBooksResponse, ReturnCopyRequest, ReturnCopyResponse,
        ReturnedBook, TakeCopyRequest, TakeCopyResponse, WatchReturnsRequest, WatchReturnsResponse,
        books_service::WatchReturns,
    };
    use connectrpc::{
        ConnectError, Interceptor, RequestContext, RequestHead, Response, Router, ServiceRequest,
        ServiceResult, ServiceStream, streaming_handler_fn,
    };
    use futures_util::StreamExt as _;
    use http::HeaderMap;
    use serde_json::json;
    use tokio::{
        net::TcpListener,
        runtime,
        time::{sleep, timeout},
    };
    use tracing::{Instrument as _, Span, debug, error, error_span, info, info_span};
    use unisono::{
        End, Extension, Follow, InputCheck, Neighbour, Program, Publisher, Rpc as _, Subscriber,
        log::{self, LevelFilter, Log},
    };
    use unisono_auth::{
        Auth, OwnToken,
        test_support::{Issuer, Key},
    };
    use unisono_telemetry::{
        Settings, Telemetry, current,
        test_support::{Collector, Line, Step},
    };

    const FIND_BOOKS: &str = "library.books.v1.BooksService/FindBooks";
    const GET_BOOK: &str = "library.books.v1.BooksService/GetBook";
    const TAKE_COPY: &str = "library.books.v1.CopiesService/TakeCopy";

    /// What stands in the arguments of a function, and is nothing for anybody else.
    const PRIVATE: &str = "somebody@example.test";

    /// How long the logic has something to do when it has answered.
    const LATER: Duration = Duration::from_millis(500);

    /// A program has one log, so all tests share it, and it outlives each of them.
    static SENT: LazyLock<(Collector, Telemetry)> = LazyLock::new(|| {
        let (gives, takes) = mpsc::channel();
        thread::spawn(move || {
            let runtime = runtime::Builder::new_current_thread().enable_all().build();
            runtime.unwrap().block_on(async {
                gives.send(Collector::start().await).unwrap();
                pending::<()>().await;
            });
        });
        let collector = takes.recv().unwrap();
        let settings = Settings::new(collector.address.clone(), "test", "0.0.0");
        let telemetry = Telemetry::start(&settings).unwrap();
        let log = Log::new(log::Format::Json, log::Level::WARN);
        log.start_with(telemetry.layer(&log));
        (collector, telemetry)
    });

    /// Writes lines, makes a step, and says in the title of the book where it is in the chain.
    struct Logic;

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing, and some of them wait for nothing"
    )]
    impl BooksService for Logic {
        async fn watch_returns(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, WatchReturnsRequest>,
        ) -> ServiceResult<ServiceStream<WatchReturnsResponse>> {
            Err(ConnectError::unimplemented("Nobody listens here."))
        }

        async fn find_books(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, FindBooksRequest>,
        ) -> ServiceResult<FindBooksResponse> {
            Response::ok(FindBooksResponse::default())
        }

        async fn get_book(
            &self,
            _: RequestContext,
            request: ServiceRequest<'_, GetBookRequest>,
        ) -> ServiceResult<GetBookResponse> {
            error!("in the call");
            info!("of no interest");
            async {
                error!("in a function");
                sleep(Duration::from_millis(1)).await;
                error!("in a function that has waited");
            }
            .instrument(error_span!("a function", argument = PRIVATE))
            .await;
            async {
                error!("in a step of the logic");
                async { error!("in a function of that step") }
                    .instrument(error_span!("another", method = PRIVATE))
                    .await;
                debug!("of no interest");
            }
            .instrument(info_span!(
                "look at the shelf",
                otel.kind = "internal",
                shelf = 7
            ))
            .await;
            let later = async {
                sleep(LATER).await;
                error!("after the answer");
            };
            tokio::spawn(later.instrument(Span::current()));
            if request.id == Some("slow") {
                sleep(Duration::from_secs(5)).await;
            }
            let mut headers = HeaderMap::new();
            current().unwrap().write(&mut headers);
            let book = book().with_title(headers["traceparent"].to_str().unwrap());
            Response::ok(GetBookResponse {
                book: book.into(),
                ..GetBookResponse::default()
            })
        }

        async fn list_returned_books(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ListReturnedBooksRequest>,
        ) -> ServiceResult<ListReturnedBooksResponse> {
            Response::ok(ListReturnedBooksResponse::default())
        }
    }

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing, and some of them wait for nothing"
    )]
    impl CopiesService for Logic {
        async fn take_copy(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, TakeCopyRequest>,
        ) -> ServiceResult<TakeCopyResponse> {
            error!("begun");
            sleep(Duration::from_millis(300)).await;
            error!("done");
            Response::ok(TakeCopyResponse {
                book: book().with_title("A title").into(),
                ..TakeCopyResponse::default()
            })
        }

        async fn return_copy(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ReturnCopyRequest>,
        ) -> ServiceResult<ReturnCopyResponse> {
            Response::ok(ReturnCopyResponse::default())
        }
    }

    /// Carries out the other options of the contract by doing nothing.
    struct Anything;

    impl Interceptor for Anything {}

    impl Extension for Anything {
        fn options(&self) -> &'static [&'static str] {
            &[
                "library.journal.v1.journaled",
                "unisono.auth.v1.callers",
                "unisono.authz.v1.to_call",
                "unisono.authz.v1.to_see",
            ]
        }
    }

    /// Wants to hear how each call ends, and has nothing to say while it goes on.
    struct Hears;

    impl Interceptor for Hears {}

    impl Extension for Hears {
        fn follow(&self, _: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
            struct One;
            impl Follow for One {
                fn ended(self: Box<Self>, _: End<'_>) {}
            }
            Some(Box::new(One))
        }
    }

    fn book() -> Book {
        let book = Book::default().with_id("a-book").with_author("Somebody");
        book.with_copies(0).with_genre(Genre::GENRE_NOVEL)
    }

    /// The address of a program with this logic.
    async fn program() -> String {
        let extensions: Vec<Arc<dyn Extension>> = vec![
            Arc::new(SENT.1.calls()),
            Arc::new(log::Calls::new()),
            Arc::new(Hears),
            Arc::new(Anything),
            Arc::new(InputCheck),
        ];
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions).unwrap();
        let logic = Arc::new(Logic);
        let services = BooksServiceExt::register(Arc::clone(&logic), Router::new());
        let books = program.component(CopiesServiceExt::register(logic, services));
        let routes = program.open(&[books.unwrap()]).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { program.serve(listener, routes, pending()).await });
        address
    }

    /// The number of a chain, and the header by which it comes.
    fn chain(number: u32, flags: &str) -> (String, String) {
        let chain = format!("{number:032x}");
        let header = format!("00-{chain}-b7ad6b7169203331-{flags}");
        (chain, header)
    }

    fn call(program: &str, method: &str, id: &str, parent: &str) -> reqwest::RequestBuilder {
        let call = reqwest::Client::new().post(format!("{program}/{method}"));
        let call = call.header("traceparent", parent);
        call.json(&json!({ "id": id }))
    }

    /// The steps and the lines of a chain, as soon as there are so many.
    async fn sent(chain: &str, steps: usize, lines: usize) -> (Vec<Step>, Vec<Line>) {
        let enough = |collector: &Collector| {
            let mut of_chain = (collector.steps(), collector.lines());
            of_chain.0.retain(|step| step.chain == chain);
            of_chain.1.retain(|line| line.chain == chain);
            let is_enough = of_chain.0.len() >= steps && of_chain.1.len() >= lines;
            is_enough.then_some(of_chain)
        };
        SENT.0.until(enough).await
    }

    #[tokio::test]
    async fn a_line_belongs_to_the_step_in_which_it_was_written() {
        let program = program().await;
        let (chain, parent) = chain(1, "01");
        let answer = call(&program, GET_BOOK, "a-book", &parent).send().await;
        let answer: serde_json::Value = answer.unwrap().json().await.unwrap();
        let (steps, lines) = sent(&chain, 2, 6).await;
        assert_eq!(
            SENT.0.chain(&chain),
            [
                format!("test server {GET_BOOK}"),
                "  test internal look at the shelf".to_owned(),
            ]
        );
        let number = |name: &str| {
            let step = steps.iter().find(|step| step.name == name);
            step.unwrap().id.clone()
        };
        let (method, shelf) = (number(GET_BOOK), number("look at the shelf"));
        let found: Vec<_> = lines
            .iter()
            .map(|line| (line.text.as_str(), line.step.as_str()))
            .collect();
        let expected = [
            ("in the call", &method),
            ("in a function", &method),
            ("in a function that has waited", &method),
            ("in a step of the logic", &shelf),
            ("in a function of that step", &shelf),
            ("after the answer", &method),
        ];
        assert_eq!(found, expected.map(|(text, step)| (text, step.as_str())));
        assert!(
            lines
                .iter()
                .all(|line| line.fields["rpc.method"] == GET_BOOK)
        );
        // The logic can name its step to somebody whom it calls by itself.
        let title = answer["book"]["title"].as_str().unwrap();
        assert_eq!(title, format!("00-{chain}-{method}-01"));
        assert!(current().is_none());
        let shelf = steps.iter().find(|step| step.id == shelf).unwrap();
        assert_eq!(shelf.attributes["shelf"], "7");
        // What it still does does not make the call longer.
        let method = steps.iter().find(|step| step.id == method).unwrap();
        assert!(method.took < LATER, "{:?}", method.took);
        let raw = SENT.0.raw();
        assert!(!raw.contains(PRIVATE), "{raw}");
        assert!(!raw.contains("of no interest"), "{raw}");
        // Nothing is made that nobody takes: the steps go down to this level.
        assert_eq!(LevelFilter::current(), LevelFilter::INFO);
    }

    /// Nobody waits for it any more, and it is still a part of what was asked for.
    #[tokio::test]
    async fn a_change_stays_in_its_chain_when_its_caller_has_left() {
        let program = program().await;
        let (chain, parent) = chain(2, "01");
        let call = call(&program, TAKE_COPY, "a-book", &parent).send();
        assert!(timeout(Duration::from_millis(100), call).await.is_err());
        let (steps, lines) = sent(&chain, 1, 2).await;
        assert_eq!(SENT.0.chain(&chain), [format!("test server {TAKE_COPY}")]);
        let lines: Vec<_> = lines
            .iter()
            .map(|line| (&line.text[..], &line.step))
            .collect();
        let step = &steps[0];
        assert_eq!(lines, [("begun", &step.id), ("done", &step.id)]);
        assert!(step.took >= Duration::from_millis(300), "{:?}", step.took);
    }

    #[tokio::test]
    async fn a_read_whose_caller_has_left_ends_there() {
        let program = program().await;
        let (chain, parent) = chain(3, "01");
        let call = call(&program, GET_BOOK, "slow", &parent).send();
        assert!(timeout(Duration::from_millis(200), call).await.is_err());
        let (steps, _) = sent(&chain, 2, 0).await;
        let method = steps.iter().find(|step| step.name == GET_BOOK).unwrap();
        assert_eq!(method.attributes["rpc.status_code"], "canceled");
        assert!(!method.has_failed);
        assert!(method.took < Duration::from_secs(2), "{:?}", method.took);
    }

    /// Whoever has begun the chain has decided it. The lines are there all the same.
    #[tokio::test]
    async fn a_chain_that_nobody_records_is_not_recorded_here() {
        let program = program().await;
        let (silent, parent) = chain(4, "00");
        let answer = call(&program, GET_BOOK, "a-book", &parent).send().await;
        assert_eq!(answer.unwrap().status(), 200);
        let (other, parent) = chain(5, "01");
        let answer = call(&program, GET_BOOK, "a-book", &parent).send().await;
        assert_eq!(answer.unwrap().status(), 200);
        sent(&other, 2, 6).await;
        let (steps, lines) = sent(&silent, 0, 6).await;
        assert!(steps.is_empty(), "{steps:?}");
        assert_eq!(lines.len(), 6);
    }

    /// An agent names its chain in the message, and a gateway another one in the header.
    #[tokio::test]
    async fn a_tool_is_in_the_chain_of_its_message_and_says_what_brought_it() {
        let program = program().await;
        let (of_the_agent, in_message) = chain(6, "01");
        let (of_the_gateway, by_http) = chain(7, "01");
        let message = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {
                "name": "GetBook",
                "arguments": { "id": "a-book" },
                "_meta": { "traceparent": in_message },
            },
        });
        let call = reqwest::Client::new().post(format!("{program}/mcp"));
        let call = call.header("accept", "application/json, text/event-stream");
        let call = call.header("traceparent", by_http).json(&message);
        assert_eq!(call.send().await.unwrap().status(), 200);
        let (steps, _) = sent(&of_the_agent, 2, 6).await;
        let method = steps.iter().find(|step| step.name == GET_BOOK).unwrap();
        assert_eq!(method.parent, "b7ad6b7169203331");
        assert_eq!(method.links, [&of_the_gateway[..]]);
        sent(&of_the_gateway, 1, 0).await;
        assert_eq!(SENT.0.chain(&of_the_gateway), ["test server POST /mcp"]);
    }

    /// Publishes each copy that is returned.
    struct Publishes(Publisher<ReturnedBook>);

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing, and some of them wait for nothing"
    )]
    impl CopiesService for Publishes {
        async fn take_copy(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, TakeCopyRequest>,
        ) -> ServiceResult<TakeCopyResponse> {
            Response::ok(TakeCopyResponse {
                book: book().with_title("A title").into(),
                ..TakeCopyResponse::default()
            })
        }

        async fn return_copy(
            &self,
            _: RequestContext,
            request: ServiceRequest<'_, ReturnCopyRequest>,
        ) -> ServiceResult<ReturnCopyResponse> {
            let number = request.id.unwrap_or_default();
            self.0
                .publish(ReturnedBook::default().with_event_id(number));
            Response::ok(ReturnCopyResponse {
                book: book().with_title("A title").into(),
                ..ReturnCopyResponse::default()
            })
        }
    }

    /// Calls a neighbour, or breaks.
    struct Calls(CopiesServiceClient<Neighbour>);

    impl Subscriber<WatchReturnsResponse> for Calls {
        type Error = ConnectError;

        async fn receive(&self, one: &WatchReturnsResponse) -> Result<(), ConnectError> {
            let number = one.returned.event_id.as_deref().unwrap_or_default();
            error!("at {number}");
            if number == "error" {
                return Err(ConnectError::data_loss(PRIVATE));
            }
            let wanted = TakeCopyRequest::default().with_id(number);
            self.0.take_copy(wanted).await?;
            Ok(())
        }
    }

    /// A message comes over a stream that lasts for days, so what a subscriber does with it belongs to none
    /// of its steps.
    #[tokio::test]
    async fn what_a_subscriber_does_begins_a_chain() {
        const DATA: &str = "library.books.v1.WatchReturnsResponse";
        LazyLock::force(&SENT);
        let extensions: Vec<Arc<dyn Extension>> = vec![
            Arc::new(SENT.1.calls()),
            Arc::new(log::Calls::new()),
            Arc::new(Anything),
            Arc::new(InputCheck),
        ];
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions).unwrap();
        let publisher = program.publisher();
        let returns = Arc::new(Publishes(publisher.clone()));
        let watches = streaming_handler_fn(move |_: RequestContext, _: WatchReturnsRequest| {
            let all = publisher.all().map(|returned| {
                Ok(WatchReturnsResponse {
                    returned: returned.into(),
                    ..WatchReturnsResponse::default()
                })
            });
            ready(Response::stream_ok(all))
        });
        let shelf = CopiesServiceExt::register(returns, Router::new())
            .route_server_stream("library.books.v1.BooksService", "WatchReturns", watches)
            .with_spec(WatchReturns::SPEC);
        let shelf = program.nearby(&program.component(shelf).unwrap());
        let copies = shelf.client(CopiesServiceClient::new);
        let asked = WatchReturnsRequest::default();
        let subscriber = Calls(copies.clone());
        let begun = program.subscribe::<WatchReturns>(&shelf, asked, subscriber);
        begun.await.unwrap();
        let does = format!("test consumer process {DATA}");
        let inside = [
            format!("  test client {TAKE_COPY}"),
            format!("    test server {TAKE_COPY}"),
        ];
        for (number, expected) in [
            ("well", [slice::from_ref(&does), &inside].concat()),
            ("error", vec![does + "!"]),
        ] {
            let request = ReturnCopyRequest::default().with_id(number);
            copies.return_copy(request).await.unwrap();
            let text = format!("at {number}");
            let find = |collector: &Collector| {
                let mut lines = collector.lines().into_iter();
                lines.find(|line| line.text == text)
            };
            let line = SENT.0.until(find).await;
            assert_eq!(line.fields["messaging.destination.name"], DATA);
            assert!(!line.fields.contains_key("rpc.method"), "{line:?}");
            let (steps, _) = sent(&line.chain, expected.len(), 0).await;
            assert_eq!(SENT.0.chain(&line.chain), expected);
            let does = steps.iter().find(|step| step.kind == "consumer").unwrap();
            assert_eq!(does.id, line.step);
            for (name, value) in [
                ("messaging.system.name", "unisono"),
                ("messaging.operation.name", "process"),
                ("messaging.operation.type", "process"),
                ("messaging.destination.name", DATA),
                ("code.function.name", "telemetry::telemetry::Calls"),
            ] {
                assert_eq!(does.attributes[name], value);
            }
            let why = does.attributes.get("error.type").map(String::as_str);
            assert_eq!(why, (number == "error").then_some("data_loss"));
        }
        assert!(!SENT.0.raw().contains(PRIVATE));
    }

    /// Takes a copy in the name of the program.
    struct InItsOwnName {
        copies: CopiesServiceClient<Neighbour>,
        own: OwnToken,
    }

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing, and some of them wait for nothing"
    )]
    impl BooksService for InItsOwnName {
        async fn watch_returns(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, WatchReturnsRequest>,
        ) -> ServiceResult<ServiceStream<WatchReturnsResponse>> {
            Err(ConnectError::unimplemented("Nobody listens here."))
        }

        async fn find_books(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, FindBooksRequest>,
        ) -> ServiceResult<FindBooksResponse> {
            Response::ok(FindBooksResponse::default())
        }

        async fn get_book(
            &self,
            _: RequestContext,
            request: ServiceRequest<'_, GetBookRequest>,
        ) -> ServiceResult<GetBookResponse> {
            let wanted = TakeCopyRequest::default().with_id(request.id.unwrap_or_default());
            self.own.during(self.copies.take_copy(wanted)).await?;
            Response::ok(GetBookResponse {
                book: book().with_title("A title").into(),
                ..GetBookResponse::default()
            })
        }

        async fn list_returned_books(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ListReturnedBooksRequest>,
        ) -> ServiceResult<ListReturnedBooksResponse> {
            Response::ok(ListReturnedBooksResponse::default())
        }
    }

    /// As whom the program signs in, and by what. Nobody else may read the second.
    const CLIENT: &str = "library-nightly";
    const SECRET: &str = "a-secret-of-the-program";

    /// How long the issuer takes, which is long enough for another call to come meanwhile.
    const SLOW: Duration = Duration::from_millis(400);

    /// Its key takes a while to make, so there is one for all tests.
    static KEY: LazyLock<Key> = LazyLock::new(|| Key::new("one"));

    /// An issuer whose tokens hold for so long, and the way in which a program asks it for one.
    async fn issuer(lasts: Duration) -> (Issuer, OwnToken) {
        let issuer = Issuer::start("library", "an-agent").await;
        issuer.publish(Some(vec![KEY.published()]));
        issuer.know(CLIENT, SECRET, &KEY, lasts);
        let own = OwnToken::new(&issuer.url, CLIENT, SECRET).unwrap();
        (issuer, own)
    }

    /// The address of a program that asks the issuer: for its keys, and for tokens in this way.
    async fn program_with(issuer: &Issuer, own: OwnToken) -> String {
        program_that_reads(None, issuer, own).await
    }

    /// The same with keys that are read at this address, and not where the issuer says.
    async fn program_that_reads(keys: Option<String>, issuer: &Issuer, own: OwnToken) -> String {
        let at = "http://library.test/mcp".parse().unwrap();
        let mut settings = unisono_auth::Settings::new(&issuer.url, "library", at);
        settings.keys = keys;
        let extensions: Vec<Arc<dyn Extension>> = vec![
            Arc::new(SENT.1.calls()),
            Arc::new(log::Calls::new()),
            Arc::new(Auth::new(&settings).unwrap()),
            Arc::new(Journals),
            Arc::new(InputCheck),
        ];
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions).unwrap();
        let copies = CopiesServiceExt::register(Arc::new(Logic), Router::new());
        let copies = program.component(copies).unwrap();
        let copies = program.nearby(&copies).client(CopiesServiceClient::new);
        let books = Arc::new(InItsOwnName { copies, own });
        let books = program.component(BooksServiceExt::register(books, Router::new()));
        let routes = program.open(&[books.unwrap()]).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { program.serve(listener, routes, pending()).await });
        address
    }

    /// Carries out the options of the journal and of the rights by doing nothing.
    struct Journals;

    impl Interceptor for Journals {}

    impl Extension for Journals {
        fn options(&self) -> &'static [&'static str] {
            &[
                "library.journal.v1.journaled",
                "unisono.authz.v1.to_call",
                "unisono.authz.v1.to_see",
            ]
        }
    }

    /// Anna calls the method in this chain, and gets an answer with this status.
    async fn anna_calls(program: &str, issuer: &Issuer, method: &str, number: u32) -> u16 {
        let token = KEY.sign(&issuer.claims());
        let call = call(program, method, "a-book", &chain(number, "01").1);
        let call = match method {
            FIND_BOOKS => call.json(&json!({})),
            _ => call,
        };
        call.bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }

    /// Two of them, and the second comes while the issuer still answers the first.
    async fn anna_calls_twice(
        program: &str,
        issuer: &Issuer,
        method: &str,
        numbers: [u32; 2],
    ) -> [u16; 2] {
        let second = async {
            sleep(SLOW / 4).await;
            anna_calls(program, issuer, method, numbers[1]).await
        };
        let both = tokio::join!(anna_calls(program, issuer, method, numbers[0]), second);
        both.into()
    }

    /// Waits until a chain is there as it should be, and gives its steps.
    async fn seen(number: u32, expected: &[String]) -> Vec<Step> {
        let chain = chain(number, "01").0;
        let (mut steps, _) = sent(&chain, expected.len(), 0).await;
        assert_eq!(SENT.0.chain(&chain), expected);
        steps.retain(|step| step.name != FIND_BOOKS);
        steps
    }

    /// The steps with these names, each two places further in than the line above says.
    fn asks(depth: usize, questions: &[&str]) -> Vec<String> {
        let into = "  ".repeat(depth);
        let steps = questions.iter().map(|step| format!("{into}test {step}"));
        steps.collect()
    }

    const DOCUMENT: &str = "client GET /issuer/.well-known/openid-configuration";
    const WAITS: &str = "internal wait for the issuer";

    /// Else whoever looks for what a call waited for finds nothing, also when it was another call that
    /// asked.
    #[tokio::test]
    async fn a_call_that_waits_for_the_keys_of_the_issuer_has_a_step_for_it() {
        let (issuer, own) = issuer(Duration::from_mins(1)).await;
        let program = program_with(&issuer, own).await;
        issuer.answer_after(SLOW);
        let answers = anna_calls_twice(&program, &issuer, FIND_BOOKS, [20, 21]).await;
        assert_eq!(answers, [200, 200]);
        assert_eq!(issuer.asked(), 1);
        let method = format!("test server {FIND_BOOKS}");
        let mut expected = vec![method.clone()];
        expected.extend(asks(1, &[DOCUMENT, "client GET /issuer/keys"]));
        let steps = seen(20, &expected).await;
        assert!(steps[1].took >= SLOW, "{steps:?}");
        let steps = seen(21, &[vec![method.clone()], asks(1, &[WAITS])].concat()).await;
        assert!(steps[0].took >= SLOW / 2, "{steps:?}");

        assert_eq!(anna_calls(&program, &issuer, FIND_BOOKS, 22).await, 200);
        seen(22, &[method]).await;
    }

    /// How a call goes that needs a token of the program, with these questions to the issuer.
    fn in_its_own_name(questions: &[&str]) -> Vec<String> {
        [
            vec![
                format!("test server {GET_BOOK}"),
                format!("  test client {TAKE_COPY}"),
            ],
            asks(2, questions),
            vec![format!("    test server {TAKE_COPY}")],
        ]
        .concat()
    }

    #[tokio::test]
    async fn a_call_that_waits_for_a_token_of_the_program_has_a_step_for_it() {
        let (issuer, own) = issuer(Duration::from_mins(1)).await;
        let port = issuer.url.split([':', '/']).nth(4).unwrap().to_owned();
        let program = program_with(&issuer, own).await;
        // It reads the keys.
        assert_eq!(anna_calls(&program, &issuer, FIND_BOOKS, 30).await, 200);
        issuer.answer_after(SLOW);
        let answers = anna_calls_twice(&program, &issuer, GET_BOOK, [31, 32]).await;
        assert_eq!(answers, [200, 200]);
        assert_eq!(issuer.asked_for_tokens(), 1);
        let token = "client POST /issuer/token";
        let steps = seen(31, &in_its_own_name(&[DOCUMENT, token])).await;
        let steps: Vec<_> = steps.iter().filter(|step| step.took >= SLOW).collect();
        let token = steps.iter().find(|step| step.name == "POST /issuer/token");
        let said = token.unwrap().attributes.iter();
        let said: Vec<_> = said
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let expected = [
            "http.request.method=POST".to_owned(),
            "http.response.status_code=200".to_owned(),
            "server.address=127.0.0.1".to_owned(),
            format!("server.port={port}"),
        ];
        assert_eq!(said, expected);
        seen(32, &in_its_own_name(&[WAITS])).await;

        assert_eq!(anna_calls(&program, &issuer, GET_BOOK, 33).await, 200);
        seen(33, &in_its_own_name(&[])).await;
    }

    /// The address of something that is no issuer: to every question it says the same.
    async fn no_issuer() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let says = axum::Router::new().fallback(async || "Welcome!");
        tokio::spawn(async { axum::serve(listener, says).await });
        address
    }

    /// The line of the log says why, and belongs to the call that could not go on.
    #[tokio::test]
    async fn an_issuer_that_gives_no_token_is_a_step_that_has_failed() {
        const NO_DOCUMENT: &str = "client GET /.well-known/openid-configuration!";
        const NO_TOKEN: &str = "client POST /issuer/token!";
        let minute = Duration::from_mins(1);
        let (signs_in, _) = issuer(minute).await;
        let (refuses, from_who_refuses) = issuer(minute).await;
        refuses.know_nobody();
        let (is_late, from_who_is_late) = issuer(minute).await;
        is_late.answer_after(minute);
        let from = |address: &str| OwnToken::new(address, CLIENT, SECRET).unwrap();
        for (number, own, questions, error) in [
            (40, from_who_refuses, &[DOCUMENT, NO_TOKEN][..], "502"),
            (42, from("http://127.0.0.1:1"), &[NO_DOCUMENT], "connect"),
            (44, from(&no_issuer().await), &[NO_DOCUMENT], "_OTHER"),
            (46, from_who_is_late, &[DOCUMENT, NO_TOKEN], "timeout"),
        ] {
            let program = program_with(&signs_in, own).await;
            let reads_keys = anna_calls(&program, &signs_in, FIND_BOOKS, number).await;
            assert_eq!(reads_keys, 200);
            let number = number + 1;
            assert_eq!(anna_calls(&program, &signs_in, GET_BOOK, number).await, 503);
            let mut expected = vec![
                format!("test server {GET_BOOK} unavailable!"),
                format!("  test client {TAKE_COPY} unavailable!"),
            ];
            expected.extend(asks(2, questions));
            let steps = seen(number, &expected).await;
            let last = steps
                .iter()
                .find(|step| step.has_failed && step.name.contains(" /"));
            assert_eq!(last.unwrap().attributes["error.type"], error);
            let line = line_in(number, NO_TOKEN_OF_ITS_OWN).await;
            assert_eq!(line.fields["rpc.method"], GET_BOOK);
        }
    }

    const NO_TOKEN_OF_ITS_OWN: &str = "the program gets no token of its own";

    /// The line of the log with this text in a chain.
    async fn line_in(number: u32, text: &str) -> Line {
        let (_, lines) = sent(&chain(number, "01").0, 0, 1).await;
        lines.into_iter().find(|line| line.text == text).unwrap()
    }

    /// Nobody waits for it, so it makes no step of any call longer.
    #[tokio::test]
    async fn a_token_that_is_renewed_beside_the_calls_is_a_chain_of_its_own() {
        const RENEWS: &str = "renew the token of the program";
        const LONG: Duration = Duration::from_secs(1);
        let (issuer, own) = issuer(Duration::from_secs(4)).await;
        let program = program_with(&issuer, own).await;
        assert_eq!(anna_calls(&program, &issuer, GET_BOOK, 50).await, 200);
        sleep(Duration::from_millis(2100)).await;
        issuer.answer_after(LONG);
        assert_eq!(anna_calls(&program, &issuer, GET_BOOK, 51).await, 200);
        let renews = |collector: &Collector| {
            let mut steps = collector.steps().into_iter();
            steps.find(|step| step.name == RENEWS)
        };
        let renewal = SENT.0.until(renews).await;
        assert!(renewal.parent.is_empty(), "{renewal:?}");
        let expected = [
            vec![format!("test internal {RENEWS}")],
            asks(1, &[DOCUMENT, "client POST /issuer/token"]),
        ];
        assert_eq!(SENT.0.chain(&renewal.chain), expected.concat());
        let steps = seen(51, &in_its_own_name(&[])).await;
        assert!(steps.iter().all(|step| step.took < LONG), "{steps:?}");
    }

    #[tokio::test]
    async fn nothing_says_a_token_a_secret_or_what_else_stands_in_an_address() {
        let (issuer, own) = issuer(Duration::from_mins(1)).await;
        let address = issuer.tokens_url().replace("http://", "http://me:my-word@");
        let own = own.given_out_at(format!("{address}?key=in-the-address#of-the-end"));
        let program = program_with(&issuer, own).await;
        assert_eq!(anna_calls(&program, &issuer, GET_BOOK, 60).await, 200);
        seen(
            60,
            &[
                vec![format!("test server {GET_BOOK}")],
                asks(1, &[DOCUMENT, "client GET /issuer/keys"]),
                vec![format!("  test client {TAKE_COPY}")],
                asks(2, &["client POST /issuer/token"]),
                vec![format!("    test server {TAKE_COPY}")],
            ]
            .concat(),
        )
        .await;

        // An error names the address too.
        let nowhere =
            |what| format!("http://me:my-word@127.0.0.1:1/{what}?key=in-the-address#of-the-end");
        let (_, own) = self::issuer(Duration::from_mins(1)).await;
        let program = program_with(&issuer, own.given_out_at(nowhere("token"))).await;
        assert_eq!(anna_calls(&program, &issuer, GET_BOOK, 61).await, 503);
        let line = line_in(61, NO_TOKEN_OF_ITS_OWN).await;
        let why = line.fields["why"].as_str();
        assert!(why.contains("(http://127.0.0.1:1/token)"), "{why}");
        let (_, own) = self::issuer(Duration::from_mins(1)).await;
        let program = program_that_reads(Some(nowhere("keys")), &issuer, own).await;
        assert_eq!(anna_calls(&program, &issuer, FIND_BOOKS, 62).await, 503);
        let line = line_in(62, "the keys of the issuer cannot be read").await;
        let why = line.fields["why"].as_str();
        assert!(why.contains("(http://127.0.0.1:1/keys)"), "{why}");

        // It hears the other tests too, and they hide the same.
        let raw = SENT.0.raw();
        for hidden in [
            SECRET,
            "eyJ",
            "earer",
            "my-word",
            "in-the-address",
            "of-the-end",
        ] {
            assert!(!raw.contains(hidden), "{hidden}: {raw}");
        }
    }
}
