//! What a collector of OpenTelemetry gets of a program with logic that is written for it. The log
//! takes only errors here, and the steps do not depend on that.

#[cfg(test)]
mod telemetry {
    use std::{
        future::pending,
        sync::{Arc, LazyLock, mpsc},
        thread,
        time::Duration,
    };

    use books_api::{
        Book, BooksService, BooksServiceExt, CopiesService, CopiesServiceExt, FindBooksRequest,
        FindBooksResponse, Genre, GetBookRequest, GetBookResponse, TakeCopyRequest,
        TakeCopyResponse,
    };
    use connectrpc::{
        Interceptor, RequestContext, RequestHead, Response, Router, ServiceRequest, ServiceResult,
    };
    use http::HeaderMap;
    use serde_json::json;
    use tokio::{
        net::TcpListener,
        runtime,
        time::{sleep, timeout},
    };
    use tracing::{Instrument as _, Span, debug, error, error_span, info, info_span};
    use unisono::{
        End, Extension, Follow, InputCheck, Program,
        log::{self, LevelFilter, Log},
    };
    use unisono_otel::{
        Settings, Telemetry, current,
        test_support::{Collector, Line, Step},
    };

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
        let log = Log::new(log::Format::Json, log::Level::ERROR);
        log.start_with(telemetry.layer(&log));
        (collector, telemetry)
    });

    /// Writes lines, makes a step, and says in the title of the book where it is in the chain.
    struct Logic;

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing, and one of them waits for nothing"
    )]
    impl BooksService for Logic {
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
    }

    #[expect(refining_impl_trait, reason = "the answer borrows nothing")]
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
    }

    /// Carries out the other options of the contract by doing nothing.
    struct Anything;

    impl Interceptor for Anything {}

    impl Extension for Anything {
        fn options(&self) -> &'static [&'static str] {
            &["library.journal.v1.journaled", "unisono.signin.v1.callers"]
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
}
