//! How a program behaves, whatever its components do. The logic here is written for that: it
//! breaks in ways that no contract describes.

#[cfg(test)]
mod program {
    use std::{
        env, io,
        net::SocketAddr,
        process,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering::Relaxed},
        },
        time::Duration,
    };

    use books_api::{
        Book, BooksService, BooksServiceClient, BooksServiceExt as _, FindBooksRequest,
        FindBooksResponse, Genre, GetBookRequest, GetBookResponse,
    };
    use buffa::MessageName as _;
    use connectrpc::{
        ConnectError, ErrorCode, ErrorDetail, Interceptor, Next, Protocol, RequestContext,
        RequestHead, Response, Router, ServiceRequest, ServiceResult, async_trait,
        client::{ClientConfig, HttpClient},
        interceptor::{UnaryRequest, UnaryResponse},
    };
    use connectrpc_types::google::rpc::ErrorInfo;
    use http::{HeaderValue, header::WWW_AUTHENTICATE};
    use serde_json::{Value, json};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::{TcpListener, TcpStream},
        sync::oneshot,
        task::JoinHandle,
        time::{self, sleep},
    };
    use unisono::{
        Component, Extension, Neighbour, Program, StartError, log, problem::problem, serve,
    };

    /// What a caller sent, as an error or a panic would quote it.
    const PRIVATE: &str = "somebody@example.test";

    /// Gives a book, or does what its number says.
    struct Logic;

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answer borrows nothing, and one of them waits for nothing"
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
            let id = request.id.unwrap_or_default();
            let book = Book::default().with_id(id).with_title("A title");
            let book = book.with_author("Somebody").with_copies(0);
            let mut book = book.with_genre(Genre::GENRE_NOVEL);
            match id {
                "panic" => panic!("cannot read {PRIVATE}"),
                "long" => sleep(Duration::from_millis(300)).await,
                "no-title" => book.title = None,
                // As a program answers whose sign-in does not take the token.
                "strange" => {
                    let mut error = ConnectError::unauthenticated(PRIVATE);
                    let challenge = HeaderValue::from_static("Bearer realm=\"inside\"");
                    let headers = error.response_headers_mut();
                    headers.insert(WWW_AUTHENTICATE, challenge);
                    return Err(error);
                }
                "nowhere" => {
                    return Err(problem("BOOK_NOT_FOUND", ConnectError::not_found(PRIVATE)));
                }
                "gone" => return Err(ConnectError::unavailable(PRIVATE)),
                "not-declared" => {
                    let error = ConnectError::not_found(PRIVATE);
                    return Err(problem("SOMETHING_ELSE", error));
                }
                // As if it came from a neighbour whose contract has the same name.
                "neighbour" => {
                    let info = ErrorInfo {
                        reason: "BOOK_NOT_FOUND".to_owned(),
                        domain: "library.other.v1.OtherService".to_owned(),
                        ..ErrorInfo::default()
                    };
                    let detail = ErrorDetail::from_message(ErrorInfo::FULL_NAME, &info);
                    return Err(ConnectError::not_found(PRIVATE).with_detail(detail));
                }
                _ => {}
            }
            Response::ok(GetBookResponse {
                book: book.into(),
                ..GetBookResponse::default()
            })
        }
    }

    /// Asks a neighbour for each book. An error goes on as it came, or gets a name of the own
    /// contract when the number begins with `named-`.
    struct Asks(BooksServiceClient<Neighbour>);

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answer borrows nothing, and one of them waits for nothing"
    )]
    impl BooksService for Asks {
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
            let id = request.id.unwrap_or_default();
            let named = id.strip_prefix("named-");
            let asked = GetBookRequest::default().with_id(named.unwrap_or(id));
            match self.0.get_book(asked).await {
                Ok(answer) => Response::ok(answer.into_owned()),
                Err(error) if named.is_some() => Err(problem("BOOK_NOT_FOUND", error)),
                Err(error) => Err(error),
            }
        }
    }

    /// Carries out every option of the contract by doing nothing, and remembers how calls ended.
    #[derive(Clone, Default)]
    struct Sees(Arc<Mutex<Vec<Option<ErrorCode>>>>);

    impl Extension for Sees {
        fn options(&self) -> &'static [&'static str] {
            &["library.journal.v1.journaled", "unisono.signin.v1.callers"]
        }
    }

    #[async_trait]
    impl Interceptor for Sees {
        async fn intercept_unary(
            &self,
            request: UnaryRequest,
            next: Next<'_>,
        ) -> Result<UnaryResponse, ConnectError> {
            let answer = next.run(request).await;
            let code = answer.as_ref().err().map(|error| error.code);
            self.0.lock().unwrap().push(code);
            answer
        }
    }

    /// Lets nobody in.
    struct Refuses;

    impl Extension for Refuses {}

    #[async_trait]
    impl Interceptor for Refuses {
        async fn intercept_head(&self, _: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            Err(ConnectError::resource_exhausted("Wait."))
        }
    }

    /// A program that runs until it is told to stop.
    struct Running {
        address: SocketAddr,
        sees: Sees,
        stop: oneshot::Sender<()>,
        ends: JoinHandle<io::Result<()>>,
    }

    impl Running {
        async fn start() -> Self {
            Self::start_with(Vec::new()).await
        }

        /// These extensions stand outside.
        async fn start_with(extensions: Vec<Arc<dyn Extension>>) -> Self {
            let logic =
                |program: &Program| program.component(Arc::new(Logic).register(Router::new()));
            Self::start_as(extensions, logic).await
        }

        async fn start_as(
            mut extensions: Vec<Arc<dyn Extension>>,
            logic: impl FnOnce(&Program) -> Result<Component, StartError>,
        ) -> Self {
            let sees = Sees::default();
            extensions.push(Arc::new(sees.clone()));
            let contracts = [books_api::CONTRACT];
            let program = Program::new("test", "0.0.0", &contracts, extensions).unwrap();
            let books = logic(&program).unwrap();
            let routes = program.open(&[books]).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let (stop, stopped) = oneshot::channel::<()>();
            let stopped = async { stopped.await.unwrap_or_default() };
            Self {
                address,
                sees,
                stop,
                ends: tokio::spawn(serve(listener, routes, stopped)),
            }
        }

        fn post(&self, path: &str, body: String) -> reqwest::RequestBuilder {
            let request = reqwest::Client::new().post(format!("http://{}{path}", self.address));
            let request = request.header("content-type", "application/json");
            let request = request.header("accept", "application/json, text/event-stream");
            request.body(body)
        }

        /// The status, and what is said.
        async fn get_book(&self, id: &str) -> (u16, Value) {
            let input = json!({ "id": id }).to_string();
            let answer = self.post("/library.books.v1.BooksService/GetBook", input);
            let answer = answer.send().await.unwrap();
            (answer.status().as_u16(), answer.json().await.unwrap())
        }
    }

    #[tokio::test]
    async fn logic_that_breaks_is_answered_without_its_words_and_stops_no_one_else() {
        let running = Running::start().await;
        for how in ["panic", "no-title", "not-declared", "neighbour"] {
            let (status, said) = running.get_book(how).await;
            assert_eq!((status, &said["code"]), (500, &json!("internal")), "{how}");
            assert!(!said.to_string().contains(PRIVATE), "{how}: {said}");
            let seen = running.sees.0.lock().unwrap().pop();
            // An extension sees what whoever calls is told.
            assert_eq!(seen, Some(Some(ErrorCode::Internal)), "{how}");
        }
        assert_eq!(running.get_book("good").await.0, 200);
    }

    /// What a neighbour says is meant for whoever called it, and that is the logic here.
    #[tokio::test]
    async fn an_error_of_a_neighbour_goes_no_further_with_its_words() {
        let inside = Running::start().await;
        let nobody = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let nobody_there = nobody.local_addr().unwrap();
        drop(nobody);
        let at = |program: &Program, address: SocketAddr| {
            program.at(format!("http://{address}").parse().unwrap())
        };
        let asks = |program: &Program, neighbour: Neighbour| {
            let books = Asks(neighbour.client(BooksServiceClient::new));
            program.component(Arc::new(books).register(Router::new()))
        };
        let address = inside.address;
        let nearby = Running::start_as(Vec::new(), |program| {
            let logic = program.component(Arc::new(Logic).register(Router::new()))?;
            asks(program, program.nearby(&logic))
        });
        let elsewhere =
            Running::start_as(Vec::new(), |program| asks(program, at(program, address)?));
        let over_mcp = Running::start_as(Vec::new(), |program| {
            asks(program, at(program, address)?.over_mcp()?)
        });
        for outside in [nearby.await, elsewhere.await, over_mcp.await] {
            assert_eq!(outside.get_book("good").await.0, 200, "the control");
            for (id, status, code) in [
                ("strange", 500, "internal"),
                ("nowhere", 500, "internal"),
                ("no-title", 500, "internal"),
                ("gone", 503, "unavailable"),
                ("named-nowhere", 404, "not_found"),
                ("named-strange", 401, "unauthenticated"),
            ] {
                let input = json!({ "id": id }).to_string();
                let answer = outside.post("/library.books.v1.BooksService/GetBook", input);
                let answer = answer.send().await.unwrap();
                assert_eq!(answer.status().as_u16(), status, "{id}");
                assert_eq!(answer.headers().get(WWW_AUTHENTICATE), None, "{id}");
                let said: Value = answer.json().await.unwrap();
                assert_eq!(said["code"], code, "{id}");
                if id.starts_with("named-") {
                    let info = &said["details"][0]["debug"];
                    let own = json!({
                        "reason": "BOOK_NOT_FOUND",
                        "domain": "library.books.v1.BooksService",
                    });
                    assert_eq!(info, &own, "{id}: {said}");
                    assert_eq!(said["details"].as_array().unwrap().len(), 1, "{id}");
                } else {
                    assert_eq!(said.get("details"), None, "{id}: {said}");
                    assert!(!said.to_string().contains(PRIVATE), "{id}: {said}");
                }
            }
        }
        let alone = Running::start_as(Vec::new(), |program| {
            asks(program, at(program, nobody_there)?)
        });
        let (status, said) = alone.await.get_book("good").await;
        assert_eq!((status, &said["code"]), (503, &json!("unavailable")));
        assert!(!said.to_string().contains("127.0.0.1"), "{said}");
    }

    #[tokio::test]
    async fn a_panic_is_an_error_over_grpc_too() {
        let running = Running::start().await;
        let config = ClientConfig::new(format!("http://{}", running.address).parse().unwrap());
        let config = config.with_protocol(Protocol::Grpc);
        let books = BooksServiceClient::new(HttpClient::plaintext_http2_only(), config);
        let broken = books.get_book(GetBookRequest::default().with_id("panic"));
        assert_eq!(broken.await.unwrap_err().code, ErrorCode::Internal);
    }

    /// The log is one for the whole program, so a test of it runs itself again as a program of
    /// its own: there it gets nothing, and here what that program has said.
    fn said_by(test: &str) -> Option<String> {
        const INSIDE: &str = "TEST_OF_THE_LOG";
        if env::var_os(INSIDE).is_some() {
            log::start(log::Format::Json, log::Level::INFO);
            return None;
        }
        let program = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", &format!("program::{test}"), "--nocapture"])
            .env(INSIDE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8([program.stdout, program.stderr].concat()).unwrap();
        assert!(program.status.success(), "{said}");
        Some(said)
    }

    #[tokio::test]
    async fn the_log_says_where_the_code_broke_and_not_what_a_caller_sent() {
        let this = "the_log_says_where_the_code_broke_and_not_what_a_caller_sent";
        let Some(said) = said_by(this) else {
            let running = Running::start_with(vec![Arc::new(log::Calls)]).await;
            for how in ["panic", "not-declared"] {
                assert_eq!(running.get_book(how).await.0, 500);
            }
            return;
        };
        // Windows writes a path with `\\`, and JSON writes that twice.
        let place = file!().replace('\\', r"\\");
        assert!(said.contains(&place), "the place is missing: {said}");
        assert!(said.contains("SOMETHING_ELSE"), "{said}");
        assert!(!said.contains(PRIVATE), "{said}");
    }

    #[tokio::test]
    async fn the_log_has_a_line_for_a_call_that_is_refused_before_it_is_read() {
        const NUMBER: &str = "0af7651916cd43dd8448eb211c80319c";
        let this = "the_log_has_a_line_for_a_call_that_is_refused_before_it_is_read";
        let Some(said) = said_by(this) else {
            let extensions: Vec<Arc<dyn Extension>> = vec![Arc::new(log::Calls), Arc::new(Refuses)];
            let running = Running::start_with(extensions).await;
            for path in ["/library.books.v1.BooksService/GetBook", "/mcp"] {
                let call = running.post(path, "{}".to_owned());
                let parent = format!("00-{NUMBER}-b7ad6b7169203331-01");
                let answer = call.header("traceparent", parent).send().await;
                assert_eq!(answer.unwrap().status(), 429);
            }
            return;
        };
        let lines = said.lines().filter(|line| line.contains(NUMBER));
        let lines: Vec<Value> = lines
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let code = json!("resource_exhausted");
        let told: Vec<_> = lines
            .iter()
            .map(|line| (&line["span"]["method"], &line["code"]))
            .collect();
        let method = json!("/library.books.v1.BooksService/GetBook");
        assert_eq!(told, [(&method, &code), (&json!("/mcp"), &code)], "{said}");
    }

    /// An input of MCP is read into many small pieces, which take far more memory than its text.
    #[tokio::test]
    async fn a_huge_call_is_refused() {
        let running = Running::start().await;
        let books = "/library.books.v1.BooksService/FindBooks";
        let list = r#"{ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }"#;
        for (path, input, most) in [(books, "{}", 4 << 20), ("/mcp", list, 1 << 20)] {
            let huge = " ".repeat(most) + input;
            let answer = running.post(path, huge).send().await.unwrap();
            assert!(answer.status().is_client_error(), "{path}: {answer:?}");
            let large = " ".repeat(most / 2) + input;
            let answer = running.post(path, large).send().await.unwrap();
            assert_eq!(answer.status(), 200, "{path}: a large one is taken");
        }
    }

    /// Nobody holds a connection for longer than an answer may take by sending slowly.
    #[tokio::test]
    async fn a_call_that_never_ends_is_given_up() {
        let running = Running::start().await;
        let mut calls = Vec::new();
        for path in ["/library.books.v1.BooksService/FindBooks", "/mcp"] {
            let mut call = TcpStream::connect(running.address).await.unwrap();
            let head = format!(
                "POST {path} HTTP/1.1\r\nhost: library.test\r\ncontent-type: application/json\r\n\
                 accept: application/json, text/event-stream\r\ncontent-length: 100\r\n\r\n{{"
            );
            call.write_all(head.as_bytes()).await.unwrap();
            calls.push((path, call));
        }
        sleep(Duration::from_millis(100)).await;
        // From here on the time goes by as soon as everybody waits.
        time::pause();
        for (path, mut call) in calls {
            let begun = time::Instant::now();
            let mut answer = [0; 1024];
            let read = time::timeout(Duration::from_mins(5), call.read(&mut answer));
            let length = read.await.expect(path).unwrap();
            let said = String::from_utf8_lossy(&answer[..length]).into_owned();
            assert!(said.starts_with("HTTP/1.1 504 "), "{path}: {said}");
            assert!(said.contains("deadline_exceeded"), "{path}: {said}");
            assert!(begun.elapsed() <= Duration::from_mins(1), "{path}");
        }
    }

    #[tokio::test]
    async fn whoever_calls_says_how_long_they_wait() {
        let running = Running::start().await;
        let input = json!({ "id": "long" }).to_string();
        let answer = running.post("/library.books.v1.BooksService/GetBook", input);
        let answer = answer.header("connect-timeout-ms", "50").send().await;
        let said: Value = answer.unwrap().json().await.unwrap();
        assert_eq!(said["code"], "deadline_exceeded");
    }

    #[tokio::test]
    async fn a_call_that_has_begun_is_finished_before_the_program_ends() {
        let running = Running::start().await;
        let input = json!({ "id": "long" }).to_string();
        let call = running.post("/library.books.v1.BooksService/GetBook", input);
        let call = tokio::spawn(call.send());
        sleep(Duration::from_millis(100)).await;
        running.stop.send(()).unwrap();
        running.ends.await.unwrap().expect("a good end");
        assert_eq!(call.await.unwrap().unwrap().status(), 200);
    }

    /// The first extension stands outside, and one that refuses ends the call there.
    #[tokio::test]
    async fn extensions_stand_one_inside_of_the_other() {
        /// Counts the calls that it sees, and those of them that were refused behind it.
        #[derive(Clone, Default)]
        struct Counts(Arc<AtomicUsize>, Arc<AtomicUsize>);
        #[async_trait]
        impl Extension for Counts {
            async fn refused(&self, _: &RequestHead<'_>, error: &ConnectError) {
                assert_eq!(error.code, ErrorCode::ResourceExhausted);
                self.1.fetch_add(1, Relaxed);
            }
        }
        #[async_trait]
        impl Interceptor for Counts {
            async fn intercept_head(&self, _: &mut RequestHead<'_>) -> Result<(), ConnectError> {
                self.0.fetch_add(1, Relaxed);
                Ok(())
            }
        }
        let (outside, inside) = (Counts::default(), Counts::default());
        let running = Running::start_with(vec![
            Arc::new(outside.clone()),
            Arc::new(Refuses),
            Arc::new(inside.clone()),
        ]);
        let running = running.await;
        let (status, said) = running.get_book("good").await;
        assert_eq!((status, &said["code"]), (429, &json!("resource_exhausted")));
        // The address of MCP is no way around them.
        let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let answer = running.post("/mcp", list.to_string()).send().await.unwrap();
        assert_eq!(answer.status(), 429);
        let seen = |one: &Counts| (one.0.load(Relaxed), one.1.load(Relaxed));
        assert_eq!((seen(&outside), seen(&inside)), ((2, 2), (0, 0)));
    }
}
