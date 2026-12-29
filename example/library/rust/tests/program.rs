//! How a program behaves, whatever its components do. The logic here is written for that: it
//! breaks in ways that no contract describes.

#[cfg(test)]
mod program {
    use std::{
        env,
        future::pending,
        io,
        net::SocketAddr,
        num::NonZeroU32,
        process,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering::Relaxed},
        },
        time::Duration,
    };

    use books_api::{
        Book, BooksService, BooksServiceClient, BooksServiceExt, CopiesService,
        CopiesServiceClient, CopiesServiceExt, FindBooksRequest, FindBooksResponse, Genre,
        GetBookRequest, GetBookResponse, TakeCopyRequest, TakeCopyResponse, books_service::GetBook,
        copies_service::TakeCopy,
    };
    use buffa::MessageName as _;
    use connectrpc::{
        ConnectError, ErrorCode, ErrorDetail, Interceptor, Next, Protocol, RequestContext,
        RequestHead, Response, Router, ServiceRequest, ServiceResult, async_trait,
        client::{ClientConfig, HttpClient},
        interceptor::{UnaryRequest, UnaryResponse},
    };
    use connectrpc_types::google::rpc::ErrorInfo;
    use http::{HeaderValue, Uri, header::WWW_AUTHENTICATE};
    use serde_json::{Value, json};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::{TcpListener, TcpStream},
        sync::{Notify, oneshot},
        task::JoinHandle,
        time::{self, sleep},
    };
    use unisono::{
        CancellationToken, Component, Extension, InputCheck, Method, Neighbour, Open, Program,
        StartError, log, problem::Problem, test_support::stand_in,
    };
    use unisono_sign_in::{
        Caller, Settings, SignIn,
        test_support::{Issuer, Key, PERSON},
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
            call: RequestContext,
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
                "of-the-caller" => book.title = Some(Caller::of(&call)?.id.clone()),
                // As a program answers whose sign-in does not take the token.
                "strange" => {
                    let mut error = ConnectError::unauthenticated(PRIVATE);
                    let challenge = HeaderValue::from_static("Bearer realm=\"inside\"");
                    let headers = error.response_headers_mut();
                    headers.insert(WWW_AUTHENTICATE, challenge);
                    return Err(error);
                }
                "nowhere" => {
                    let error = ConnectError::not_found(PRIVATE);
                    return Err(GetBook::BOOK_NOT_FOUND.with(error));
                }
                "gone" => return Err(ConnectError::unavailable(PRIVATE)),
                // Another method declares it, and this one does not.
                "not-declared" => {
                    let error = ConnectError::not_found(PRIVATE);
                    return Err(TakeCopy::NO_COPY_LEFT.with(error));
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

    /// Asks a neighbour for each book, also in the method that is open to strangers. An error goes on
    /// as it came, or gets a name of the own contract when the number begins with `named-`.
    struct Asks(BooksServiceClient<Neighbour>);

    #[expect(refining_impl_trait, reason = "the answer borrows nothing")]
    impl BooksService for Asks {
        async fn find_books(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, FindBooksRequest>,
        ) -> ServiceResult<FindBooksResponse> {
            let asked = GetBookRequest::default().with_id("of-the-caller");
            let book = self.0.get_book(asked).await?.into_owned().book;
            Response::ok(FindBooksResponse {
                books: book.into_option().into_iter().collect(),
                ..FindBooksResponse::default()
            })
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
                Err(error) if named.is_some() => Err(GetBook::BOOK_NOT_FOUND.with(error)),
                Err(error) => Err(error),
            }
        }
    }

    /// What became of the work of a call.
    #[derive(Default)]
    struct Work {
        begun: Notify,
        ended: Notify,
        done: AtomicUsize,
        broken_off: AtomicUsize,
        /// That of the last call: whether somebody waits for its answer.
        hung_up: Mutex<Option<CancellationToken>>,
    }

    /// Lives as long as the work of one call.
    struct Busy<'a> {
        work: &'a Work,
        done: bool,
    }

    impl Work {
        /// 300 milliseconds of it, or what the number of the book says.
        async fn take_time(self: &Arc<Self>, call: &RequestContext, id: Option<&str>) {
            let hung_up = call.extensions().get::<CancellationToken>().unwrap();
            *self.hung_up.lock().unwrap() = Some(hung_up.clone());
            let mut busy = self.begin();
            match id {
                Some("until-nobody-waits") => hung_up.cancelled().await,
                // What runs beside the method does not end with it.
                Some("beside") => {
                    let (work, hung_up) = (Arc::clone(self), hung_up.clone());
                    tokio::spawn(async move {
                        let mut beside = work.begin();
                        hung_up.cancelled().await;
                        beside.done = true;
                    });
                    pending::<()>().await;
                }
                Some("for-ever") => pending::<()>().await,
                _ => sleep(Duration::from_millis(300)).await,
            }
            busy.done = true;
        }

        fn begin(&self) -> Busy<'_> {
            self.begun.notify_one();
            Busy {
                work: self,
                done: false,
            }
        }

        /// How many calls were carried to their end, and how many were not.
        fn counts(&self) -> (usize, usize) {
            (self.done.load(Relaxed), self.broken_off.load(Relaxed))
        }
    }

    impl Drop for Busy<'_> {
        fn drop(&mut self) {
            let Work {
                done, broken_off, ..
            } = self.work;
            let which = if self.done { done } else { broken_off };
            which.fetch_add(1, Relaxed);
            self.work.ended.notify_one();
        }
    }

    /// Takes its time, for a method that reads and for one that changes something.
    #[derive(Clone, Default)]
    struct Slow(Arc<Work>);

    impl Slow {
        async fn start(&self) -> Running {
            self.start_set(as_it_is).await
        }

        /// With settings that come after the component, and hold for it all the same.
        async fn start_set(&self, set: impl FnOnce(Program) -> Program) -> Running {
            let slow = Arc::new(self.clone());
            let logic = |program: &Program| {
                let services = BooksServiceExt::register(Arc::clone(&slow), Router::new());
                program.component(CopiesServiceExt::register(slow, services))
            };
            Running::start_steps(Vec::new(), as_it_is, logic, set).await
        }
    }

    /// Sets nothing.
    fn as_it_is(program: Program) -> Program {
        program
    }

    fn some_book() -> Book {
        let book = Book::default().with_id("a-book").with_title("A title");
        let book = book.with_author("Somebody").with_copies(0);
        book.with_genre(Genre::GENRE_NOVEL)
    }

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answer borrows nothing, and one of them waits for nothing"
    )]
    impl BooksService for Slow {
        async fn find_books(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, FindBooksRequest>,
        ) -> ServiceResult<FindBooksResponse> {
            Response::ok(FindBooksResponse::default())
        }

        async fn get_book(
            &self,
            call: RequestContext,
            request: ServiceRequest<'_, GetBookRequest>,
        ) -> ServiceResult<GetBookResponse> {
            self.0.take_time(&call, request.id).await;
            Response::ok(GetBookResponse {
                book: some_book().into(),
                ..GetBookResponse::default()
            })
        }
    }

    #[expect(refining_impl_trait, reason = "the answer borrows nothing")]
    impl CopiesService for Slow {
        async fn take_copy(
            &self,
            call: RequestContext,
            request: ServiceRequest<'_, TakeCopyRequest>,
        ) -> ServiceResult<TakeCopyResponse> {
            self.0.take_time(&call, request.id).await;
            Response::ok(TakeCopyResponse {
                book: some_book().into(),
                ..TakeCopyResponse::default()
            })
        }
    }

    /// The ways to a method.
    #[derive(Clone, Copy, Debug)]
    enum Over {
        Connect,
        Grpc,
        GrpcWeb,
        /// With this version of it.
        Mcp(&'static str),
    }

    const MCP: Over = Over::Mcp("2026-07-28");
    const PROTOCOLS: [Over; 4] = [Over::Connect, Over::Grpc, Over::GrpcWeb, MCP];

    const FIND_BOOKS: &str = "/library.books.v1.BooksService/FindBooks";
    const GET_BOOK: &str = "/library.books.v1.BooksService/GetBook";
    const TAKE_COPY: &str = "/library.books.v1.CopiesService/TakeCopy";

    /// Carries out every option of the contract by doing nothing, and remembers how calls ended.
    #[derive(Clone, Default)]
    struct Sees(Arc<Mutex<Vec<Option<ErrorCode>>>>);

    #[async_trait]
    impl Extension for Sees {
        fn options(&self) -> &'static [&'static str] {
            &["library.journal.v1.journaled", "unisono.signin.v1.callers"]
        }

        async fn refused(&self, _: &RequestHead<'_>, error: &ConnectError) {
            self.0.lock().unwrap().push(Some(error.code));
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

    /// Its error, of which no contract knows.
    #[derive(Clone, Copy)]
    struct TooManyCalls;

    impl Problem for TooManyCalls {
        const ALL: &'static [Self] = &[Self];

        fn name(self) -> &'static str {
            "TOO_MANY_CALLS"
        }
    }

    impl Extension for Refuses {}

    #[async_trait]
    impl Interceptor for Refuses {
        async fn intercept_head(&self, _: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            Err(TooManyCalls.with(ConnectError::resource_exhausted("Wait.")))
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
            extensions: Vec<Arc<dyn Extension>>,
            logic: impl FnOnce(&Program) -> Result<Component, StartError>,
        ) -> Self {
            Self::start_set(extensions, as_it_is, logic).await
        }

        /// With settings of the program.
        async fn start_set(
            extensions: Vec<Arc<dyn Extension>>,
            set: impl FnOnce(Program) -> Program,
            logic: impl FnOnce(&Program) -> Result<Component, StartError>,
        ) -> Self {
            Self::start_steps(extensions, set, logic, as_it_is).await
        }

        /// With settings that are said before the components are made, and others after it.
        async fn start_steps(
            mut extensions: Vec<Arc<dyn Extension>>,
            before: impl FnOnce(Program) -> Program,
            logic: impl FnOnce(&Program) -> Result<Component, StartError>,
            after: impl FnOnce(Program) -> Program,
        ) -> Self {
            let sees = Sees::default();
            extensions.push(Arc::new(sees.clone()));
            extensions.push(Arc::new(InputCheck));
            let contracts = [books_api::CONTRACT];
            let program = Program::new("test", "0.0.0", &contracts, extensions).unwrap();
            let program = before(program);
            let books = logic(&program).unwrap();
            let program = after(program);
            let routes = program.open(&[books]).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let (stop, stopped) = oneshot::channel::<()>();
            let stopped = async { stopped.await.unwrap_or_default() };
            Self {
                address,
                sees,
                stop,
                ends: tokio::spawn(async move { program.serve(listener, routes, stopped).await }),
            }
        }

        fn post(&self, path: &str, body: String) -> reqwest::RequestBuilder {
            let request = reqwest::Client::new().post(format!("http://{}{path}", self.address));
            let request = request.header("content-type", "application/json");
            let request = request.header("accept", "application/json, text/event-stream");
            request.body(body)
        }

        /// A call that has its input as JSON.
        fn ask(&self, over: Over, path: &str, id: &str) -> reqwest::RequestBuilder {
            let input = json!({ "id": id });
            let Over::Mcp(version) = over else {
                return self.post(path, input.to_string());
            };
            let params = json!({
                "name": "of-a-program",
                "arguments": input,
                "_meta": {
                    "io.github.amsokol.unisono/method": path,
                    "io.modelcontextprotocol/protocolVersion": version,
                    "io.modelcontextprotocol/clientInfo": { "name": "a", "version": "0" },
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
            });
            let call = json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params,
            });
            let http = self.post("/mcp", call.to_string());
            let http = http.header("mcp-protocol-version", version);
            let http = http.header("mcp-method", "tools/call");
            http.header("mcp-name", "of-a-program")
        }

        /// Calls the method, as a client that hangs up when it is dropped.
        fn call(&self, over: Over, path: &'static str, id: &'static str) -> JoinHandle<()> {
            let address = self.address;
            let (http, protocol) = match over {
                Over::Connect | Over::Mcp(_) => (Some(self.ask(over, path, id)), None),
                Over::Grpc => (None, Some(Protocol::Grpc)),
                Over::GrpcWeb => (None, Some(Protocol::GrpcWeb)),
            };
            tokio::spawn(async move {
                if let Some(http) = http {
                    let answer = http.send().await.unwrap();
                    assert_eq!(
                        answer.status(),
                        200,
                        "{over:?}: {}",
                        answer.text().await.unwrap()
                    );
                    return;
                }
                let config = ClientConfig::new(format!("http://{address}").parse().unwrap());
                let config = config.with_protocol(protocol.unwrap());
                let client = HttpClient::plaintext_http2_only();
                if path == GET_BOOK {
                    let books = BooksServiceClient::new(client, config);
                    let asked = GetBookRequest::default().with_id(id);
                    books.get_book(asked).await.unwrap();
                } else {
                    let copies = CopiesServiceClient::new(client, config);
                    let asked = TakeCopyRequest::default().with_id(id);
                    copies.take_copy(asked).await.unwrap();
                }
            })
        }

        fn grpc(&self) -> BooksServiceClient<HttpClient> {
            let config = ClientConfig::new(format!("http://{}", self.address).parse().unwrap());
            let config = config.with_protocol(Protocol::Grpc);
            BooksServiceClient::new(HttpClient::plaintext_http2_only(), config)
        }

        /// Sends the beginning of a call, and never the rest.
        async fn begin_to_send(&self, path: &str) -> TcpStream {
            self.begin_to_send_as("POST", path, "application/json")
                .await
        }

        async fn begin_to_send_as(&self, verb: &str, path: &str, form: &str) -> TcpStream {
            let mut call = TcpStream::connect(self.address).await.unwrap();
            let head = format!(
                "{verb} {path} HTTP/1.1\r\nhost: library.test\r\ncontent-type: {form}\r\n\
                 accept: application/json, text/event-stream\r\ncontent-length: 100\r\n\r\n{{"
            );
            call.write_all(head.as_bytes()).await.unwrap();
            call
        }

        /// The status, and what is said.
        async fn get_book(&self, id: &str) -> (u16, Value) {
            let input = json!({ "id": id }).to_string();
            let answer = self.post(GET_BOOK, input);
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
            asks(program, at(program, address)?.over_mcp("/mcp")?)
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
                let answer = outside.post(GET_BOOK, input);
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

    /// Writes down what it sees of the calls of one method.
    struct Steps(&'static str, Arc<Mutex<Vec<String>>>);

    impl Steps {
        fn note(&self, of: &http::Extensions, what: &str) {
            if of.get::<Arc<Method>>().unwrap().path == GET_BOOK {
                self.1.lock().unwrap().push(format!("{} {what}", self.0));
            }
        }
    }

    #[async_trait]
    impl Extension for Steps {
        async fn refused(&self, head: &RequestHead<'_>, error: &ConnectError) {
            if head.path() != "/mcp" {
                self.note(head.extensions(), error.code.as_str());
            }
        }
    }

    #[async_trait]
    impl Interceptor for Steps {
        async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            if head.path() != "/mcp" {
                self.note(head.extensions(), "head");
            }
            Ok(())
        }

        async fn intercept_unary(
            &self,
            request: UnaryRequest,
            next: Next<'_>,
        ) -> Result<UnaryResponse, ConnectError> {
            let of = request.ctx.extensions().clone();
            self.note(&of, "in");
            let answer = next.run(request).await;
            self.note(&of, "out");
            answer
        }
    }

    /// A call in memory is no short cut: the neighbour does not take the word of the program that
    /// somebody is signed in, or need not be.
    #[tokio::test]
    async fn extensions_do_the_same_wherever_a_neighbour_is() {
        let (issuer, key) = (Issuer::start("test", "a-program").await, Key::new("one"));
        issuer.publish(Some(vec![key.published()]));
        let token = key.sign(&issuer.claims());
        let settings = Settings::new(
            &issuer.url,
            "test",
            Uri::from_static("http://library.test/mcp"),
        );
        let steps = Arc::new(Mutex::new(Vec::new()));
        let extensions = || -> Vec<Arc<dyn Extension>> {
            vec![
                Arc::new(Steps("outside", Arc::clone(&steps))),
                Arc::new(SignIn::new(&settings).unwrap()),
                Arc::new(Steps("inside", Arc::clone(&steps))),
            ]
        };
        let asks = |program: &Program, neighbour: Neighbour| {
            let books = Asks(neighbour.client(BooksServiceClient::new));
            program.component(Arc::new(books).register(Router::new()))
        };
        let books = Running::start_with(extensions()).await;
        let at =
            |program: &Program| program.at(format!("http://{}", books.address).parse().unwrap());
        let nearby = Running::start_as(extensions(), |program| {
            let logic = program.component(Arc::new(Logic).register(Router::new()))?;
            asks(program, program.nearby(&logic))
        });
        let elsewhere = Running::start_as(extensions(), |program| asks(program, at(program)?));
        let over_mcp = Running::start_as(extensions(), |program| {
            asks(program, at(program)?.over_mcp("/mcp")?)
        });
        let (nearby, elsewhere, over_mcp) = (nearby.await, elsewhere.await, over_mcp.await);

        for (token, status, seen) in [
            // The method that they call is open to strangers, and that of the neighbour is not.
            (None, 401, &["outside head", "outside unauthenticated"][..]),
            (
                Some(&token),
                200,
                &[
                    "outside head",
                    "inside head",
                    "outside in",
                    "inside in",
                    "inside out",
                    "outside out",
                ],
            ),
        ] {
            let call = async |program: &Running, path: &str, input: Value| {
                let mut request = program.post(path, input.to_string());
                if let Some(token) = token {
                    request = request.bearer_auth(token);
                }
                let answer = request.send().await.unwrap();
                let status = answer.status().as_u16();
                let said: Value = answer.json().await.unwrap();
                (status, said, std::mem::take(&mut *steps.lock().unwrap()))
            };
            let control = call(&books, GET_BOOK, json!({ "id": "of-the-caller" })).await;
            assert_eq!(control.0, status, "from outside: {}", control.1);
            assert_eq!(control.2, seen, "from outside");
            for (how, program) in [
                ("in memory", &nearby),
                ("over Connect", &elsewhere),
                ("over MCP", &over_mcp),
            ] {
                let (answered, said, steps) = call(program, FIND_BOOKS, json!({})).await;
                assert_eq!(steps, seen, "{how}");
                if token.is_some() {
                    assert_eq!(said["books"][0]["title"], PERSON, "{how}: {said}");
                } else {
                    // The contract of the method did not tell them to sign in.
                    assert_eq!(
                        (answered, &said["code"]),
                        (500, &json!("internal")),
                        "{how}"
                    );
                }
            }
        }
    }

    /// So a test does not pass with what the contract forbids to the neighbour.
    #[tokio::test]
    async fn a_stand_in_is_held_to_the_contract() {
        let extensions: Vec<Arc<dyn Extension>> =
            vec![Arc::new(Sees::default()), Arc::new(InputCheck)];
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions).unwrap();
        let books = stand_in::<TakeCopy>(|wanted| {
            let error = ConnectError::not_found("It is gone.");
            let mut book = some_book();
            match &*wanted.id.unwrap() {
                "declared" => return Err(TakeCopy::BOOK_NOT_FOUND.with(error)),
                "of-another-service" => return Err(GetBook::BOOK_NOT_FOUND.with(error)),
                "no-title" => book.title = None,
                _ => {}
            }
            Ok(TakeCopyResponse {
                book: book.into(),
                ..TakeCopyResponse::default()
            })
        });
        let books = program.nearby(&program.component(books).unwrap());
        let copies = books.client(CopiesServiceClient::new);
        let too_long = "a".repeat(1000);
        for (id, code, name) in [
            ("declared", ErrorCode::NotFound, Some("BOOK_NOT_FOUND")),
            ("of-another-service", ErrorCode::Internal, None),
            ("no-title", ErrorCode::Internal, None),
            (&too_long, ErrorCode::InvalidArgument, None),
        ] {
            let refused = copies.take_copy(TakeCopyRequest::default().with_id(id));
            let refused = refused.await.unwrap_err();
            let named = TakeCopy::of(&refused).map(Problem::name);
            assert_eq!((refused.code, named), (code, name), "{id}");
        }
        let taken = copies.take_copy(TakeCopyRequest::default().with_id("good"));
        assert!(taken.await.is_ok());
        // Of what it does not have the test hears nothing else.
        let books = books.client(BooksServiceClient::new);
        let missing = books.find_books(FindBooksRequest::default()).await;
        assert_eq!(missing.unwrap_err().code, ErrorCode::Unimplemented);
    }

    #[tokio::test]
    async fn a_panic_is_an_error_over_grpc_too() {
        let running = Running::start().await;
        let books = running.grpc();
        let broken = books.get_book(GetBookRequest::default().with_id("panic"));
        assert_eq!(broken.await.unwrap_err().code, ErrorCode::Internal);
    }

    /// The log is one for the whole program, so a test of it runs itself again as a program of
    /// its own: there it gets nothing, and here what that program has said.
    fn said_by(test: &str) -> Option<String> {
        said_in(&log::Log::new(log::Format::Json, log::Level::INFO), test)
    }

    fn said_in(log: &log::Log, test: &str) -> Option<String> {
        const INSIDE: &str = "TEST_OF_THE_LOG";
        if env::var_os(INSIDE).is_some() {
            log.start();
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
            let running = Running::start_with(vec![Arc::new(log::Calls::new())]).await;
            for how in ["panic", "not-declared"] {
                assert_eq!(running.get_book(how).await.0, 500);
            }
            return;
        };
        // Windows writes a path with `\\`, and JSON writes that twice.
        let place = file!().replace('\\', r"\\");
        assert!(said.contains(&place), "the place is missing: {said}");
        assert!(said.contains("NO_COPY_LEFT"), "{said}");
        assert!(!said.contains(PRIVATE), "{said}");
    }

    /// The number of a call, and the header by which it comes.
    const NUMBER: &str = "0af7651916cd43dd8448eb211c80319c";
    const PARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

    /// Also in a log that takes neither the lines of calls nor anything that is no warning.
    #[tokio::test]
    async fn an_error_in_the_log_says_of_which_call_it_is_and_nothing_of_the_answer() {
        let this = "an_error_in_the_log_says_of_which_call_it_is_and_nothing_of_the_answer";
        let quiet = log::Log::new(log::Format::Json, log::Level::WARN)
            .with_at_most("unisono::log", log::LevelFilter::OFF);
        let Some(said) = said_in(&quiet, this) else {
            let running = Running::start_with(vec![Arc::new(log::Calls::new())]).await;
            let asked = json!({ "id": "no-title" }).to_string();
            let call = running.post(GET_BOOK, asked).header("traceparent", PARENT);
            assert_eq!(call.send().await.unwrap().status(), 500);
            return;
        };
        let lines = said.lines().filter(|line| line.starts_with('{'));
        let lines: Vec<Value> = lines
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let [line] = &lines[..] else {
            panic!("one line: {said}")
        };
        assert_eq!(line["target"], "unisono::limits", "{said}");
        assert_eq!(line["why"], "book.title: required", "{said}");
        let call = &line["spans"][0];
        assert_eq!(
            (&call["method"], &call["trace"]),
            (&json!(GET_BOOK), &json!(NUMBER)),
            "{said}"
        );
        assert!(!said.contains("Somebody"), "{said}");
    }

    #[tokio::test]
    async fn an_error_of_an_extension_goes_out_by_its_name() {
        let running = Running::start_with(vec![Arc::new(Refuses)]).await;
        let (status, said) = running.get_book("good").await;
        assert_eq!(status, 429);
        assert_eq!(said["details"][0]["debug"]["reason"], "TOO_MANY_CALLS");
        let refused = running.grpc().get_book(GetBookRequest::default()).await;
        assert!(TooManyCalls::of(&refused.unwrap_err()).is_some());
    }

    #[tokio::test]
    async fn the_log_has_a_line_for_a_call_that_is_refused_before_it_is_read() {
        let this = "the_log_has_a_line_for_a_call_that_is_refused_before_it_is_read";
        let Some(said) = said_by(this) else {
            let extensions: Vec<Arc<dyn Extension>> =
                vec![Arc::new(log::Calls::new()), Arc::new(Refuses)];
            let running = Running::start_with(extensions).await;
            for path in [GET_BOOK, "/mcp"] {
                let call = running.post(path, "{}".to_owned());
                let answer = call.header("traceparent", PARENT).send().await;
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
            .map(|line| (&line["spans"][0]["method"], &line["code"]))
            .collect();
        let method = json!(GET_BOOK);
        assert_eq!(told, [(&method, &code), (&json!("/mcp"), &code)], "{said}");
    }

    /// The names of the fields and of the rules, and only when the program wants them.
    #[tokio::test]
    async fn the_log_says_which_fields_of_an_input_are_wrong_when_it_is_asked_to() {
        let this = "the_log_says_which_fields_of_an_input_are_wrong_when_it_is_asked_to";
        let wrong = || json!({ "id": PRIVATE }).to_string();
        let Some(said) = said_by(this) else {
            for calls in [log::Calls::new(), log::Calls::new().with_wrong_fields()] {
                let running = Running::start_with(vec![Arc::new(calls)]).await;
                let refused = running.post(GET_BOOK, wrong()).send().await.unwrap();
                assert_eq!(refused.status(), 400);
                let books = running.grpc();
                let refused = books.get_book(GetBookRequest::default()).await;
                assert_eq!(refused.unwrap_err().code, ErrorCode::InvalidArgument);
            }
            return;
        };
        let lines = said.lines().filter(|line| line.starts_with('{'));
        let lines: Vec<Value> = lines
            .map(|line| serde_json::from_str(line).unwrap())
            .filter(|line: &Value| line["target"] != "unisono::serve")
            .collect();
        let wrong: Vec<_> = lines.iter().map(|line| &line["wrong"]).collect();
        let [pattern, required] = [json!("id: string.pattern"), json!("id: required")];
        assert_eq!(
            wrong,
            [&Value::Null, &Value::Null, &pattern, &required],
            "{said}"
        );
        assert!(!said.contains(PRIVATE), "{said}");
    }

    /// The program says where the input is checked, and what stands inside of that place sees none that
    /// breaks the contract.
    #[tokio::test]
    async fn a_wrong_input_goes_no_further_than_its_check() {
        #[derive(Clone, Default)]
        struct Counts(Arc<AtomicUsize>);
        impl Extension for Counts {}
        #[async_trait]
        impl Interceptor for Counts {
            async fn intercept_unary(
                &self,
                request: UnaryRequest,
                next: Next<'_>,
            ) -> Result<UnaryResponse, ConnectError> {
                self.0.fetch_add(1, Relaxed);
                next.run(request).await
            }
        }
        let (outside, inside) = (Counts::default(), Counts::default());
        let running = Running::start_with(vec![
            Arc::new(outside.clone()),
            Arc::new(InputCheck),
            Arc::new(inside.clone()),
        ]);
        let running = running.await;
        let seen = || (outside.0.load(Relaxed), inside.0.load(Relaxed));
        assert_eq!(running.get_book("NOT A NUMBER").await.0, 400);
        assert_eq!(seen(), (1, 0), "as JSON");
        let asked = GetBookRequest::default().with_id("NOT A NUMBER");
        let refused = running.grpc().get_book(asked).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidArgument);
        assert_eq!(seen(), (2, 0), "as proto");
        assert_eq!(running.get_book("good").await.0, 200);
        assert_eq!(seen(), (3, 1), "a good one");
    }

    /// An input of MCP is read into many small pieces, which take far more memory than its text.
    #[tokio::test]
    async fn a_huge_call_is_refused() {
        let running = Running::start().await;
        let list = r#"{ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }"#;
        for (path, input, most) in [(FIND_BOOKS, "{}", 4 << 20), ("/mcp", list, 1 << 20)] {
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
        for path in [FIND_BOOKS, "/mcp"] {
            calls.push((path, running.begin_to_send(path).await));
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
        let answer = running.post(GET_BOOK, input);
        let answer = answer.header("connect-timeout-ms", "50").send().await;
        let said: Value = answer.unwrap().json().await.unwrap();
        assert_eq!(said["code"], "deadline_exceeded");
    }

    #[tokio::test]
    async fn a_call_that_has_begun_is_finished_before_the_program_ends() {
        let running = Running::start().await;
        let input = json!({ "id": "long" }).to_string();
        let call = running.post(GET_BOOK, input);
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

    /// Hangs up while the method is at work, and says what became of the work.
    async fn hang_up(over: Over, path: &'static str, id: &'static str) -> (usize, usize) {
        let slow = Slow::default();
        let running = slow.start().await;
        let call = running.call(over, path, id);
        slow.0.begun.notified().await;
        call.abort();
        assert!(
            call.await.unwrap_err().is_cancelled(),
            "{over:?}: the call was still going on"
        );
        let ended = time::timeout(Duration::from_secs(5), slow.0.ended.notified());
        ended.await.expect("the work ends");
        slow.0.counts()
    }

    /// Otherwise the data would stay as they were when the connection broke.
    #[tokio::test]
    async fn what_changes_something_is_finished_when_the_caller_hangs_up() {
        for over in PROTOCOLS {
            assert_eq!(hang_up(over, TAKE_COPY, "a-book").await, (1, 0), "{over:?}");
        }
    }

    #[tokio::test]
    async fn what_only_reads_stops_when_the_caller_hangs_up() {
        for over in PROTOCOLS {
            assert_eq!(hang_up(over, GET_BOOK, "a-book").await, (0, 1), "{over:?}");
        }
    }

    /// In the versions of MCP before 2026-07-28 a broken connection does not mean it.
    #[tokio::test]
    async fn an_older_agent_whose_connection_breaks_has_not_hung_up() {
        for version in ["2025-03-26", "2025-06-18", "2025-11-25"] {
            let done = hang_up(Over::Mcp(version), GET_BOOK, "a-book").await;
            assert_eq!(done, (1, 0), "{version}");
        }
    }

    #[tokio::test]
    async fn no_caller_makes_the_time_of_a_change_shorter() {
        let slow = Slow::default();
        let running = slow.start().await;
        let hurried = |milliseconds| {
            let call = running.post(TAKE_COPY, json!({ "id": "a-book" }).to_string());
            let call = call.header("connect-timeout-ms", milliseconds).send();
            async { call.await.unwrap().json::<Value>().await.unwrap() }
        };
        // Connect has it that such a call does not begin.
        assert_eq!(hurried("0").await["code"], "deadline_exceeded");
        sleep(Duration::from_millis(400)).await;
        assert_eq!(slow.0.counts(), (0, 0));
        let begun = time::Instant::now();
        assert_eq!(hurried("50").await["code"], "deadline_exceeded");
        assert!(
            begun.elapsed() < Duration::from_millis(250),
            "the caller does not wait longer"
        );
        slow.0.ended.notified().await;
        assert_eq!(slow.0.counts(), (1, 0));
    }

    #[tokio::test]
    async fn the_program_waits_for_a_change_whose_caller_has_gone() {
        for over in PROTOCOLS {
            let slow = Slow::default();
            let running = slow.start().await;
            let call = running.call(over, TAKE_COPY, "a-book");
            slow.0.begun.notified().await;
            call.abort();
            running.stop.send(()).unwrap();
            running.ends.await.unwrap().expect("a good end");
            assert_eq!(slow.0.counts(), (1, 0), "{over:?}");
        }
    }

    #[tokio::test]
    async fn the_logic_learns_that_nobody_waits_any_more() {
        for over in PROTOCOLS {
            let changed = hang_up(over, TAKE_COPY, "until-nobody-waits").await;
            assert_eq!(changed, (1, 0), "{over:?}");
            // A read is stopped, and what it has begun beside itself has to hear of it too.
            let slow = Slow::default();
            let running = slow.start().await;
            let call = running.call(over, GET_BOOK, "beside");
            slow.0.begun.notified().await;
            sleep(Duration::from_millis(50)).await;
            call.abort();
            sleep(Duration::from_millis(100)).await;
            assert_eq!(slow.0.counts(), (1, 1), "{over:?}");
            // Whoever gets the answer has not hung up.
            for path in [GET_BOOK, TAKE_COPY] {
                running.call(over, path, "a-book").await.unwrap();
                sleep(Duration::from_millis(20)).await;
                let hung_up = slow.0.hung_up.lock().unwrap().take().unwrap();
                assert!(!hung_up.is_cancelled(), "{over:?}: {path}");
            }
        }
    }

    #[tokio::test]
    async fn work_without_an_end_is_broken_off() {
        let slow = Slow::default();
        let running = slow.start().await;
        let input = json!({ "id": "for-ever" }).to_string();
        let call = tokio::spawn(running.post(TAKE_COPY, input).send());
        slow.0.begun.notified().await;
        time::pause();
        let begun = time::Instant::now();
        let said: Value = call.await.unwrap().unwrap().json().await.unwrap();
        assert_eq!(said["code"], "deadline_exceeded");
        slow.0.ended.notified().await;
        assert!(begun.elapsed() <= Duration::from_secs(31));
        assert_eq!(slow.0.counts(), (0, 1));
    }

    #[tokio::test]
    async fn the_program_ends_though_work_does_not() {
        let slow = Slow::default();
        let running = slow.start().await;
        let call = running.call(MCP, TAKE_COPY, "for-ever");
        slow.0.begun.notified().await;
        call.abort();
        sleep(Duration::from_millis(50)).await;
        running.stop.send(()).unwrap();
        sleep(Duration::from_millis(50)).await;
        assert!(!running.ends.is_finished(), "it waits");
        time::pause();
        let begun = time::Instant::now();
        running.ends.await.unwrap().expect("a good end");
        assert!(begun.elapsed() <= Duration::from_secs(21));
    }

    fn at_once(most: u32) -> impl FnOnce(Program) -> Program {
        move |program| program.with_calls_at_once(NonZeroU32::new(most).unwrap())
    }

    /// Also when nobody waits for the work of the others any more.
    #[tokio::test]
    async fn a_call_waits_until_there_is_a_place_for_it() {
        for (first, then) in [
            (Over::Connect, MCP),
            (Over::Grpc, Over::Connect),
            (MCP, Over::Grpc),
        ] {
            let slow = Slow::default();
            let running = slow.start_set(at_once(2)).await;
            let begun = time::Instant::now();
            for _ in 0..2 {
                let call = running.call(first, TAKE_COPY, "a-book");
                slow.0.begun.notified().await;
                call.abort();
            }
            running.call(then, GET_BOOK, "a-book").await.unwrap();
            assert_eq!(slow.0.counts(), (3, 0), "{first:?}, {then:?}");
            let took = begun.elapsed();
            assert!(
                took >= Duration::from_millis(600),
                "{first:?}, {then:?}: {took:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_call_that_finds_no_place_is_told_to_come_again() {
        let slow = Slow::default();
        let running = slow.start_set(at_once(1)).await;
        let _holds = running.call(Over::Connect, TAKE_COPY, "for-ever");
        slow.0.begun.notified().await;
        let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let calls = [(GET_BOOK, json!({ "id": "a-book" })), ("/mcp", list)].map(|(path, input)| {
            (
                path,
                tokio::spawn(running.post(path, input.to_string()).send()),
            )
        });
        sleep(Duration::from_millis(100)).await;
        time::pause();
        for (path, call) in calls {
            let answer = call.await.unwrap().unwrap();
            assert_eq!(answer.status(), 503, "{path}");
            let said: Value = answer.json().await.unwrap();
            assert_eq!(said["code"], "unavailable", "{path}");
        }
        // The extensions that had let them in have heard of it.
        let seen = running.sees.0.lock().unwrap().clone();
        assert_eq!(seen, [Some(ErrorCode::Unavailable); 2]);
    }

    /// Or a hundred strangers would keep everybody out by sending nothing.
    #[tokio::test]
    async fn a_call_that_does_not_arrive_takes_no_place() {
        let slow = Slow::default();
        let running = slow.start_set(at_once(1)).await;
        let _begin = [
            running.begin_to_send(GET_BOOK).await,
            running.begin_to_send("/mcp").await,
        ];
        sleep(Duration::from_millis(100)).await;
        for over in PROTOCOLS {
            let call = running.call(over, GET_BOOK, "a-book");
            let answered = time::timeout(Duration::from_secs(5), call).await;
            answered.expect("a place").unwrap();
        }
    }

    /// They would hold memory for as long as they like, and no extension would have seen them.
    #[tokio::test]
    async fn what_no_method_answers_is_refused_before_it_is_read() {
        let running = Running::start().await;
        for (verb, path, form, status) in [
            ("POST", "/nothing", "application/json", "404"),
            ("PUT", "/nothing", "application/json", "404"),
            ("POST", GET_BOOK, "text/plain", "415"),
            ("PUT", GET_BOOK, "application/json", "405"),
            // It says in the way of gRPC that it does not do this.
            ("POST", GET_BOOK, "application/grpc-web-text", "200"),
            ("POST", GET_BOOK, "application/grpc+thrift", "200"),
            ("PUT", "/mcp", "application/json", "405"),
            ("GET", "/mcp", "application/json", "405"),
            ("POST", "/mcp", "text/plain", "415"),
            ("POST", "/mcp/nothing", "application/json", "404"),
        ] {
            let mut call = running.begin_to_send_as(verb, path, form).await;
            let mut answer = [0; 1024];
            let read = time::timeout(Duration::from_secs(5), call.read(&mut answer));
            let length = read.await.expect(form).unwrap();
            let said = String::from_utf8_lossy(&answer[..length]).into_owned();
            let expected = format!("HTTP/1.1 {status} ");
            assert!(
                said.starts_with(&expected),
                "{verb} {path} as {form}: {said}"
            );
        }
    }

    /// Nobody is told that nothing came of their call while it is still carried out.
    #[tokio::test]
    async fn nothing_is_done_for_a_caller_who_leaves_before_there_is_a_place() {
        for over in PROTOCOLS {
            let slow = Slow::default();
            let running = slow.start_set(at_once(1)).await;
            let first = running.call(Over::Connect, TAKE_COPY, "a-book");
            slow.0.begun.notified().await;
            let second = running.call(over, TAKE_COPY, "a-book");
            sleep(Duration::from_millis(100)).await;
            second.abort();
            first.await.unwrap();
            sleep(Duration::from_millis(400)).await;
            assert_eq!(slow.0.counts(), (1, 0), "{over:?}");
        }
        for (over, path) in [
            (Over::Connect, TAKE_COPY),
            (Over::Connect, GET_BOOK),
            (MCP, TAKE_COPY),
            (MCP, GET_BOOK),
        ] {
            let slow = Slow::default();
            let running = slow.start_set(at_once(1)).await;
            let first = running.call(Over::Connect, TAKE_COPY, "a-book");
            slow.0.begun.notified().await;
            let hurried = running.ask(over, path, "a-book");
            let hurried = hurried.header("connect-timeout-ms", "100").send();
            let said: Value = hurried.await.unwrap().json().await.unwrap();
            assert_eq!(said["code"], "deadline_exceeded", "{over:?} {path}");
            assert!(
                !first.is_finished(),
                "{over:?} {path}: it waited longer than its caller"
            );
            // The extensions that had let it in have heard of it.
            let seen = running.sees.0.lock().unwrap().clone();
            assert_eq!(seen, [Some(ErrorCode::DeadlineExceeded)], "{over:?} {path}");
            first.await.unwrap();
            sleep(Duration::from_millis(400)).await;
            assert_eq!(slow.0.counts(), (1, 0), "{over:?} {path}");
        }
    }

    /// The extensions had let it in, so they hear of it although there was a place.
    #[tokio::test]
    async fn a_call_whose_time_is_over_before_its_work_is_told_to_the_extensions() {
        /// Lets the time of an agent go by.
        struct Dawdles;

        impl Extension for Dawdles {}

        #[async_trait]
        impl Interceptor for Dawdles {
            async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
                if head.extensions().get::<Open>().is_some() {
                    sleep(Duration::from_millis(100)).await;
                }
                Ok(())
            }
        }

        let slow = Slow::default();
        let logic = slow.clone();
        let running = Running::start_as(vec![Arc::new(Dawdles)], move |program| {
            program.component(CopiesServiceExt::register(Arc::new(logic), Router::new()))
        });
        let running = running.await;
        let hurried = running.ask(MCP, TAKE_COPY, "a-book");
        let hurried = hurried.header("connect-timeout-ms", "50").send();
        let said = hurried.await.unwrap().text().await.unwrap();
        assert!(said.contains("Nothing was done."), "{said}");
        assert_eq!(slow.0.counts(), (0, 0));
        let seen = running.sees.0.lock().unwrap().clone();
        assert_eq!(seen, [Some(ErrorCode::DeadlineExceeded)]);
    }

    /// The time that a call has waited for its place is a part of what its caller gives it.
    #[tokio::test]
    async fn the_time_of_a_read_does_not_begin_anew_with_its_place() {
        for over in [Over::Connect, MCP] {
            let slow = Slow::default();
            let running = slow.start_set(at_once(1)).await;
            let first = running.call(Over::Connect, TAKE_COPY, "a-book");
            slow.0.begun.notified().await;
            let begun = time::Instant::now();
            let read = running.ask(over, GET_BOOK, "a-book");
            let read = read.header("connect-timeout-ms", "450").send();
            let said = read.await.unwrap().text().await.unwrap();
            // It waited for up to 300 milliseconds and needs as many.
            assert!(said.contains("deadline_exceeded"), "{over:?}: {said}");
            assert!(begun.elapsed() < Duration::from_millis(550), "{over:?}");
            first.await.unwrap();
        }
    }

    /// Asks the neighbour in tasks of its own: for a book, and for a copy when somebody looks for
    /// `later`. Otherwise it waits for the copy itself.
    struct AsksBeside {
        books: BooksServiceClient<Neighbour>,
        copies: CopiesServiceClient<Neighbour>,
    }

    #[expect(refining_impl_trait, reason = "the answer borrows nothing")]
    impl BooksService for AsksBeside {
        async fn find_books(
            &self,
            _: RequestContext,
            request: ServiceRequest<'_, FindBooksRequest>,
        ) -> ServiceResult<FindBooksResponse> {
            let copies = self.copies.clone();
            let taken = async move {
                let wanted = TakeCopyRequest::default().with_id("a-book");
                copies.take_copy(wanted).await.map(|_| ())
            };
            if request.title == Some("later") {
                tokio::spawn(taken);
            } else {
                taken.await?;
            }
            Response::ok(FindBooksResponse::default())
        }

        async fn get_book(
            &self,
            _: RequestContext,
            request: ServiceRequest<'_, GetBookRequest>,
        ) -> ServiceResult<GetBookResponse> {
            let asked = GetBookRequest::default().with_id(request.id.unwrap_or_default());
            let books = self.books.clone();
            let answer = tokio::spawn(async move { books.get_book(asked).await });
            Response::ok(answer.await.unwrap()?.into_owned())
        }
    }

    async fn asks_beside(
        slow: &Slow,
        before: impl FnOnce(Program) -> Program,
        after: impl FnOnce(Program) -> Program,
    ) -> Running {
        let slow = Arc::new(slow.clone());
        let logic = |program: &Program| {
            let services = BooksServiceExt::register(Arc::clone(&slow), Router::new());
            let logic = program.component(CopiesServiceExt::register(slow, services))?;
            let neighbour = program.nearby(&logic);
            let books = AsksBeside {
                books: neighbour.client(BooksServiceClient::new),
                copies: neighbour.client(CopiesServiceClient::new),
            };
            program.component(Arc::new(books).register(Router::new()))
        };
        Running::start_steps(Vec::new(), before, logic, after).await
    }

    /// Nothing says to which call the task belongs, and here that one has the only place.
    #[tokio::test]
    async fn a_neighbour_that_a_task_asks_needs_no_place() {
        let slow = Slow::default();
        let running = asks_beside(&slow, at_once(1), as_it_is).await;
        let answer = time::timeout(Duration::from_secs(5), running.get_book("a-book"));
        assert_eq!(answer.await.expect("an answer").0, 200);
    }

    /// The method that asks only reads, so it is over long before the change: its caller hangs up,
    /// or has got the answer.
    #[tokio::test]
    async fn the_program_waits_for_a_change_of_a_neighbour() {
        for (input, hangs_up) in [("{}", true), (r#"{ "title": "later" }"#, false)] {
            let slow = Slow::default();
            let running = asks_beside(&slow, as_it_is, at_once(1)).await;
            let call = tokio::spawn(running.post(FIND_BOOKS, input.to_owned()).send());
            slow.0.begun.notified().await;
            if hangs_up {
                call.abort();
            } else {
                assert_eq!(call.await.unwrap().unwrap().status(), 200);
            }
            running.stop.send(()).unwrap();
            running.ends.await.unwrap().expect("a good end");
            assert_eq!(slow.0.counts(), (1, 0), "{input}");
        }
    }

    /// The neighbour in the same program is a part of the call, and needs no place of its own.
    #[tokio::test]
    async fn a_call_and_its_neighbour_take_one_place() {
        let running = Running::start_set(Vec::new(), at_once(1), |program| {
            let logic = program.component(Arc::new(Logic).register(Router::new()))?;
            let books = Asks(program.nearby(&logic).client(BooksServiceClient::new));
            program.component(Arc::new(books).register(Router::new()))
        });
        let running = running.await;
        let answer = time::timeout(Duration::from_secs(5), running.get_book("good"));
        assert_eq!(answer.await.expect("an answer").0, 200);
    }

    #[tokio::test]
    async fn mcp_is_answered_where_the_program_says() {
        let at = |program: Program| program.with_mcp_at("/mcp/books").unwrap();
        let inside = Running::start_set(Vec::new(), at, |program| {
            program.component(Arc::new(Logic).register(Router::new()))
        });
        let inside = inside.await;
        let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string();
        let there = inside.post("/mcp/books", list.clone()).send().await;
        assert_eq!(there.unwrap().status(), 200);
        let usual = inside.post("/mcp", list).send().await.unwrap();
        assert_eq!(usual.status(), 404);
        let outside = Running::start_as(Vec::new(), |program| {
            let address = format!("http://{}", inside.address).parse().unwrap();
            let books = program.at(address)?.over_mcp("/mcp/books")?;
            let books = Asks(books.client(BooksServiceClient::new));
            program.component(Arc::new(books).register(Router::new()))
        });
        assert_eq!(outside.await.get_book("good").await.0, 200);
    }

    /// Whoever stops a program that still prepares itself is heard.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_hears_that_it_is_stopped_before_it_answers() {
        let stop = unisono::told_to_stop();
        let told = process::Command::new("sh")
            .args(["-c", "kill -TERM $PPID"])
            .status();
        assert!(told.unwrap().success());
        // Now it could have been missed.
        sleep(Duration::from_millis(100)).await;
        let stopped = time::timeout(Duration::from_secs(5), stop).await;
        stopped.expect("the program is told to stop");
    }

    #[tokio::test]
    async fn the_log_has_a_line_for_a_call_that_was_stopped() {
        let this = "the_log_has_a_line_for_a_call_that_was_stopped";
        let Some(said) = said_by(this) else {
            let slow = Slow::default();
            let logic = slow.clone();
            let calls: Vec<Arc<dyn Extension>> = vec![Arc::new(log::Calls::new())];
            let running = Running::start_as(calls, move |program| {
                program.component(BooksServiceExt::register(Arc::new(logic), Router::new()))
            });
            let running = running.await;
            let call = running.call(Over::Connect, GET_BOOK, "a-book");
            slow.0.begun.notified().await;
            call.abort();
            slow.0.ended.notified().await;
            let late = running.post(GET_BOOK, json!({ "id": "a-book" }).to_string());
            let late = late.header("connect-timeout-ms", "50").send();
            assert_eq!(late.await.unwrap().status(), 504);
            sleep(Duration::from_millis(50)).await;
            return;
        };
        let lines = said
            .lines()
            .filter(|line| line.contains(r#""message":"stopped""#));
        let lines: Vec<Value> = lines
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let codes: Vec<_> = lines.iter().map(|line| &line["code"]).collect();
        assert_eq!(codes, ["canceled", "deadline_exceeded"], "{said}");
        for line in lines {
            assert_eq!(line["spans"][0]["method"], GET_BOOK, "{said}");
        }
    }
}
