//! How a program behaves, whatever its components do. The logic here is written for that: it
//! breaks in ways that no contract describes.

#[cfg(test)]
mod program {
    use std::{
        env,
        future::{IntoFuture as _, pending},
        io, iter,
        net::SocketAddr,
        num::NonZeroU32,
        process,
        sync::{
            Arc, Mutex, OnceLock,
            atomic::{AtomicU16, AtomicUsize, Ordering::Relaxed},
        },
        thread,
        time::{Duration, Instant},
    };

    use books_api::{
        Book, BooksService, BooksServiceClient, BooksServiceExt, CopiesService,
        CopiesServiceClient, CopiesServiceExt, FindBooksRequest, FindBooksResponse, Genre,
        GetBookRequest, GetBookResponse, ListReturnedBooksRequest, ListReturnedBooksResponse,
        ReturnCopyRequest, ReturnCopyResponse, TakeCopyRequest, TakeCopyResponse,
        WatchReturnsRequest, WatchReturnsResponse,
        books_service::{FindBooks, GetBook, ListReturnedBooks},
        copies_service::{ReturnCopy, TakeCopy},
        orders_service::{DecideOrder, GetOrder, ListOrderDecisions, OrderBook},
    };
    use buffa::{Message as _, MessageName as _};
    use connectrpc::{
        CompressionRegistry, ConnectError, ErrorCode, ErrorDetail, Interceptor, Next, Protocol,
        RequestContext, RequestHead, Response, Router, ServiceRequest, ServiceResult,
        ServiceStream, Spec, async_trait,
        client::{CallOptions, ClientConfig, HttpClient},
        interceptor::{UnaryRequest, UnaryResponse},
    };
    use connectrpc_types::google::rpc::ErrorInfo;
    use http::{
        Extensions, HeaderMap, HeaderValue, StatusCode, Uri,
        header::{CONTENT_ENCODING, WWW_AUTHENTICATE},
    };
    use serde_json::{Value, json};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::{TcpListener, TcpSocket, TcpStream},
        sync::{Notify, oneshot},
        task::{JoinHandle, JoinSet},
        time::{self, sleep},
    };
    use unisono::{
        CancellationToken, Component, Contract, End, Extension, Follow, InputCheck, Limits, Method,
        Neighbour, Open, Outgoing, Program, Rpc, StartError, log, problem::Problem,
        test_support::stand_in,
    };
    use unisono_auth::{
        Auth, Caller, OwnToken, Settings,
        test_support::{Issuer, Key, PERSON},
    };

    /// More than the system takes at once from the one side for the other.
    const MUCH: usize = 24 << 20;

    /// But Windows takes an answer whole, however large it is and however slowly the caller reads. The
    /// program has nothing to wait for then, and nothing that it could break off.
    const TAKES_ALL: bool = cfg!(windows);

    /// So many books are few bytes on their way, and take more in the memory than a message may usually.
    const MANY: usize = 600_000;

    /// More than a client of HTTP/2 usually takes in headers, and there an error stands over gRPC.
    const WORDS: usize = 20_000;

    /// What a caller sent, as an error or a panic would quote it.
    const PRIVATE: &str = "somebody@example.test";

    /// Gives a book, or does what its number says.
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
            request: ServiceRequest<'_, FindBooksRequest>,
        ) -> ServiceResult<FindBooksResponse> {
            let mut answer = FindBooksResponse::default();
            if request.title == Some("many") {
                let book = Book::default().with_id("a").with_title("a");
                let book = book.with_author("a").with_copies(0);
                answer.books = vec![book.with_genre(Genre::GENRE_NOVEL); MANY];
            }
            Response::ok(answer)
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
                "huge" => book.title = Some("x".repeat(9 << 20)),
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
                "told-at-length" => {
                    let error = ConnectError::not_found("x".repeat(WORDS));
                    return Err(GetBook::BOOK_NOT_FOUND.with(error));
                }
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

        async fn list_returned_books(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ListReturnedBooksRequest>,
        ) -> ServiceResult<ListReturnedBooksResponse> {
            Response::ok(ListReturnedBooksResponse::default())
        }
    }

    /// Asks a neighbour for each book, also in the method that is open to strangers. An error goes on
    /// as it came, or gets a name of the own contract when the number begins with `named-`. When it
    /// begins with `slowly-`, the neighbour is asked a while later.
    struct Asks(BooksServiceClient<Neighbour>);

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing, and some of them wait for nothing"
    )]
    impl BooksService for Asks {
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
            let slowly = id.strip_prefix("slowly-");
            if slowly.is_some() {
                sleep(Duration::from_millis(200)).await;
            }
            let asked = GetBookRequest::default().with_id(named.or(slowly).unwrap_or(id));
            // One thing more that is known of the call takes nothing away from the others.
            match unisono::knowing(Asked, self.0.get_book(asked)).await {
                Ok(answer) => Response::ok(answer.into_owned()),
                Err(error) if named.is_some() => Err(GetBook::BOOK_NOT_FOUND.with(error)),
                Err(error) => Err(error),
            }
        }

        async fn list_returned_books(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ListReturnedBooksRequest>,
        ) -> ServiceResult<ListReturnedBooksResponse> {
            Response::ok(ListReturnedBooksResponse::default())
        }
    }

    #[derive(Clone)]
    struct Asked;

    impl Asks {
        fn component(program: &Program, neighbour: &Neighbour) -> Result<Component, StartError> {
            let books = Self(neighbour.client(BooksServiceClient::new));
            program.component(Arc::new(books).register(Router::new()))
        }
    }

    /// Looks at a book in the middle of a change.
    struct Looks(BooksServiceClient<Neighbour>);

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing, and some of them wait for nothing"
    )]
    impl CopiesService for Looks {
        async fn take_copy(
            &self,
            _: RequestContext,
            request: ServiceRequest<'_, TakeCopyRequest>,
        ) -> ServiceResult<TakeCopyResponse> {
            let asked = GetBookRequest::default().with_id(request.id.unwrap_or_default());
            self.0.get_book(asked).await?;
            Response::ok(TakeCopyResponse {
                book: some_book().into(),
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

    /// Asks a neighbour in the name of the program, and then again. The title of its book says whom the
    /// neighbour has seen, one after the other.
    struct InTwoNames(BooksServiceClient<Neighbour>, OwnToken);

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing, and some of them wait for nothing"
    )]
    impl CopiesService for InTwoNames {
        async fn take_copy(
            &self,
            call: RequestContext,
            _: ServiceRequest<'_, TakeCopyRequest>,
        ) -> ServiceResult<TakeCopyResponse> {
            // Nor does it help to know who they are: only their own call goes on in their name.
            let caller = Caller::of(&call)?.clone();
            let books = self.0.clone();
            let task = unisono::knowing(caller, async move { who_calls(&books).await });
            let refused = tokio::spawn(task).await.unwrap().unwrap_err();
            assert_eq!(refused.code, ErrorCode::Internal);
            let own = self.1.during(who_calls(&self.0)).await?;
            let mut book = some_book();
            book.title = Some(format!("{own}, {}", who_calls(&self.0).await?));
            Response::ok(TakeCopyResponse {
                book: book.into(),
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

    /// Whom the neighbour of a neighbour sees.
    async fn who_calls(books: &BooksServiceClient<Neighbour>) -> Result<String, ConnectError> {
        let found = books.find_books(FindBooksRequest::default()).await?;
        let book = found.into_owned().books.pop().unwrap();
        Ok(book.title.unwrap())
    }

    /// What became of the work of a call.
    #[derive(Default)]
    struct Work {
        begun: Notify,
        ended: Notify,
        /// Lets go the work that waits for it.
        goes: Notify,
        done: AtomicUsize,
        broken_off: AtomicUsize,
        /// That of the last call: whether somebody waits for its answer.
        hung_up: Mutex<Option<CancellationToken>>,
        /// Until when the last call has time.
        until: Mutex<Option<Instant>>,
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
            *self.until.lock().unwrap() = call.deadline();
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
                Some("until-let-go") => self.goes.notified().await,
                Some("two-seconds") => sleep(Duration::from_secs(2)).await,
                Some("five-seconds") => sleep(Duration::from_secs(5)).await,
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
            self.start_behind(Vec::new(), set).await
        }

        /// Behind these extensions.
        async fn start_behind(
            &self,
            extensions: Vec<Arc<dyn Extension>>,
            set: impl FnOnce(Program) -> Program,
        ) -> Running {
            let slow = Arc::new(self.clone());
            let logic = |program: &Program| {
                let services = BooksServiceExt::register(Arc::clone(&slow), Router::new());
                program.component(CopiesServiceExt::register(slow, services))
            };
            Running::start_steps(extensions, as_it_is, logic, set).await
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
        reason = "the answers borrow nothing, and some of them wait for nothing"
    )]
    impl BooksService for Slow {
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
            call: RequestContext,
            request: ServiceRequest<'_, GetBookRequest>,
        ) -> ServiceResult<GetBookResponse> {
            self.0.take_time(&call, request.id).await;
            Response::ok(GetBookResponse {
                book: some_book().into(),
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

        async fn return_copy(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ReturnCopyRequest>,
        ) -> ServiceResult<ReturnCopyResponse> {
            Response::ok(ReturnCopyResponse::default())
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

    /// What a program says of the way to a neighbour.
    type Says = fn(Neighbour) -> Result<Neighbour, StartError>;

    /// The ways to a neighbour in another program.
    const ELSEWHERE: [(&str, Says); 6] = [
        ("over Connect", Ok),
        ("over HTTP/1.1", Neighbour::over_http1),
        ("over HTTP/2", Neighbour::over_http2),
        ("over gRPC", Neighbour::over_grpc),
        ("over MCP", |neighbour| neighbour.over_mcp("/mcp")),
        ("over MCP and HTTP/2", |neighbour| {
            neighbour.over_mcp("/mcp")?.over_http2()
        }),
    ];

    const FIND_BOOKS: &str = "/library.books.v1.BooksService/FindBooks";
    const GET_BOOK: &str = "/library.books.v1.BooksService/GetBook";
    const TAKE_COPY: &str = "/library.books.v1.CopiesService/TakeCopy";

    /// Carries out every option of the contract by doing nothing, and remembers how calls ended.
    #[derive(Clone, Default)]
    struct Sees(Arc<Mutex<Vec<Option<ErrorCode>>>>);

    #[async_trait]
    impl Extension for Sees {
        fn options(&self) -> &'static [&'static str] {
            &[
                "library.journal.v1.journaled",
                "unisono.auth.v1.callers",
                "unisono.authz.v1.to_call",
                "unisono.authz.v1.to_see",
            ]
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

    /// The least that the contract of the books needs.
    fn ignores() -> Vec<Arc<dyn Extension>> {
        vec![Arc::new(Sees::default()), Arc::new(InputCheck)]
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
            Self::answer(listener, program, routes, sees)
        }

        /// Beside the methods there are addresses of the application itself.
        async fn start_beside(more: axum::Router) -> Self {
            Self::start_set_beside(as_it_is, more).await
        }

        async fn start_set_beside(
            set: impl FnOnce(Program) -> Program,
            more: axum::Router,
        ) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], ignores());
            let program = set(program.unwrap());
            let books = program.component(Arc::new(Logic).register(Router::new()));
            let routes = program.open(&[books.unwrap()]).unwrap().merge(more);
            Self::answer(listener, program, routes, Sees::default())
        }

        fn answer(
            listener: TcpListener,
            program: Program,
            routes: axum::Router,
            sees: Sees,
        ) -> Self {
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
            self.ask_with(over, path, &json!({ "id": id }))
        }

        fn ask_with(&self, over: Over, path: &str, input: &Value) -> reqwest::RequestBuilder {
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

        /// Calls the method for work without an end, by a caller who waits for so long.
        fn call_for(
            &self,
            over: Over,
            path: &'static str,
            waits: Option<Duration>,
        ) -> JoinHandle<()> {
            const ID: &str = "for-ever";
            let protocol = match over {
                Over::Connect | Over::Mcp(_) => {
                    let mut call = self.ask(over, path, ID);
                    if let Some(waits) = waits {
                        call = call.header("connect-timeout-ms", waits.as_millis().to_string());
                    }
                    return tokio::spawn(async move { drop(call.send().await) });
                }
                Over::Grpc => Protocol::Grpc,
                Over::GrpcWeb => Protocol::GrpcWeb,
            };
            let config = ClientConfig::new(format!("http://{}", self.address).parse().unwrap());
            let mut config = config.with_protocol(protocol);
            if let Some(waits) = waits {
                config = config.with_default_timeout(waits);
            }
            let client = HttpClient::plaintext_http2_only();
            tokio::spawn(async move {
                if path == GET_BOOK {
                    let books = BooksServiceClient::new(client, config);
                    let asked = GetBookRequest::default().with_id(ID);
                    drop(books.get_book(asked).await);
                } else {
                    let copies = CopiesServiceClient::new(client, config);
                    let asked = TakeCopyRequest::default().with_id(ID);
                    drop(copies.take_copy(asked).await);
                }
            })
        }

        fn grpc(&self) -> BooksServiceClient<HttpClient> {
            self.books(|config| config.with_protocol(Protocol::Grpc))
        }

        fn books(
            &self,
            set: impl FnOnce(ClientConfig) -> ClientConfig,
        ) -> BooksServiceClient<HttpClient> {
            let config = ClientConfig::new(format!("http://{}", self.address).parse().unwrap());
            BooksServiceClient::new(HttpClient::plaintext_http2_only(), set(config))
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
        // It listens to nobody, and no other test is given its port meanwhile.
        let nobody = TcpSocket::new_v4().unwrap();
        nobody.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let nobody_there = nobody.local_addr().unwrap();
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
        let mut programs = vec![("in memory", nearby.await)];
        for (way, over) in ELSEWHERE {
            let program = Running::start_as(Vec::new(), |program| {
                asks(program, over(at(program, address)?)?)
            });
            programs.push((way, program.await));
        }
        for (way, outside) in programs {
            assert_eq!(outside.get_book("good").await.0, 200, "the control, {way}");
            for (id, status, code) in [
                ("strange", 500, "internal"),
                ("nowhere", 500, "internal"),
                ("no-title", 500, "internal"),
                ("gone", 503, "unavailable"),
                // It is larger than this program takes, and nothing that whoever calls could mend.
                ("huge", 500, "internal"),
                ("named-nowhere", 404, "not_found"),
                ("named-strange", 401, "unauthenticated"),
            ] {
                let input = json!({ "id": id }).to_string();
                let answer = outside.post(GET_BOOK, input);
                let answer = answer.send().await.unwrap();
                assert_eq!(answer.status().as_u16(), status, "{id}, {way}");
                assert_eq!(answer.headers().get(WWW_AUTHENTICATE), None, "{id}, {way}");
                let said: Value = answer.json().await.unwrap();
                assert_eq!(said["code"], code, "{id}, {way}");
                if id.starts_with("named-") {
                    let info = &said["details"][0]["debug"];
                    let own = json!({
                        "reason": "BOOK_NOT_FOUND",
                        "domain": "library.books.v1.BooksService",
                    });
                    assert_eq!(info, &own, "{id}, {way}: {said}");
                    assert_eq!(said["details"].as_array().unwrap().len(), 1, "{id}, {way}");
                } else {
                    assert_eq!(said.get("details"), None, "{id}, {way}: {said}");
                    assert!(!said.to_string().contains(PRIVATE), "{id}, {way}: {said}");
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
                Arc::new(Auth::new(&settings).unwrap()),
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
        let mut programs = vec![("in memory", nearby.await)];
        for (way, over) in ELSEWHERE {
            let program =
                Running::start_as(extensions(), |program| asks(program, over(at(program)?)?));
            programs.push((way, program.await));
        }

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
            for (how, program) in &programs {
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

    /// It does so where it says it, and nowhere else: neither in the name of a person nor by mistake.
    #[tokio::test]
    async fn a_program_calls_in_its_own_name_where_it_says_so() {
        const CLIENT: &str = "library-nightly";
        let (issuer, key) = (Issuer::start("test", "a-program").await, Key::new("one"));
        issuer.publish(Some(vec![key.published()]));
        issuer.know(CLIENT, "secret", &key, Duration::from_hours(1));
        let person = key.sign(&issuer.claims());
        let mcp = Uri::from_static("http://library.test/mcp");
        let settings = Settings::new(&issuer.url, "test", mcp);
        let follows = Follows::default();
        let extensions = || -> Vec<Arc<dyn Extension>> {
            vec![
                Arc::new(follows.clone()),
                Arc::new(Auth::new(&settings).unwrap()),
            ]
        };
        let last = Running::start_with(extensions()).await;
        let at =
            |program: &Program| program.at(format!("http://{}", last.address).parse().unwrap());
        let ways = ELSEWHERE.map(|(how, over)| (how, Some(over)));
        for (how, over) in iter::once(("in memory", None)).chain(ways) {
            let own = OwnToken::new(&issuer.url, CLIENT, "secret").unwrap();
            let mut books = None;
            let program = Running::start_as(extensions(), |program| {
                let last = if let Some(over) = over {
                    over(at(program)?)?
                } else {
                    let logic = Arc::new(Logic).register(Router::new());
                    program.nearby(&program.component(logic)?)
                };
                let asks = program.nearby(&Asks::component(program, &last)?);
                let asks = asks.client(BooksServiceClient::new);
                books = Some(asks.clone());
                let copies = Arc::new(InTwoNames(asks, own.clone()));
                program.component(CopiesServiceExt::register(copies, Router::new()))
            });
            let program = program.await;
            let books = books.unwrap();

            // A job of the night belongs to no call.
            let (job, jobs) = (own.clone(), books.clone());
            let job = tokio::spawn(async move { job.during(who_calls(&jobs)).await });
            assert_eq!(job.await.unwrap().unwrap(), CLIENT, "{how}");
            let error = who_calls(&books).await.unwrap_err();
            assert_eq!(error.code, ErrorCode::Internal, "in nobody's name, {how}");

            let call = program.post(TAKE_COPY, json!({ "id": "a-book" }).to_string());
            let answer = call.bearer_auth(&person).send().await.unwrap();
            let said: Value = answer.json().await.unwrap();
            let title = &said["book"]["title"];
            assert_eq!(*title, format!("{CLIENT}, {PERSON}"), "{how}: {said}");

            // Without a token the call does not go out.
            let own = OwnToken::new(&issuer.url, CLIENT, "not-the-secret").unwrap();
            follows.seen().await;
            let error = own.during(who_calls(&books)).await.unwrap_err();
            assert_eq!(error.code, ErrorCode::Unavailable, "{how}: {error}");
            let seen = follows.seen().await;
            assert_eq!(seen, [format!("0 {FIND_BOOKS} unavailable")], "{how}");
        }
    }

    /// The issuer has new keys, and the neighbour has read them.
    #[tokio::test]
    async fn a_token_that_a_neighbour_has_refused_is_not_used_again() {
        const CLIENT: &str = "library-nightly";
        let issuer = Issuer::start("test", "a-program").await;
        let [before, now] = ["before", "now"].map(Key::new);
        issuer.know(CLIENT, "secret", &before, Duration::from_hours(1));
        let own = ["in memory", "over Connect", "over MCP"].map(|how| {
            let own = OwnToken::new(&issuer.url, CLIENT, "secret").unwrap();
            (how, own)
        });
        for (_, own) in &own {
            own.get().await.unwrap();
        }
        issuer.know(CLIENT, "secret", &now, Duration::from_hours(1));
        issuer.publish(Some(vec![now.published()]));
        // One that is new is not thrown away.
        sleep(Duration::from_secs(1)).await;

        let mcp = Uri::from_static("http://library.test/mcp");
        let settings = Settings::new(&issuer.url, "test", mcp);
        let extensions =
            || -> Vec<Arc<dyn Extension>> { vec![Arc::new(Auth::new(&settings).unwrap())] };
        let there = Running::start_with(extensions()).await;
        for (how, own) in own {
            let mut contracts = extensions();
            contracts.push(Arc::new(Sees::default()));
            contracts.push(Arc::new(InputCheck));
            let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], contracts).unwrap();
            let books = if how == "in memory" {
                let logic = Arc::new(Logic).register(Router::new());
                program.nearby(&program.component(logic).unwrap())
            } else {
                let address = format!("http://{}", there.address).parse().unwrap();
                let books = program.at(address).unwrap();
                if how == "over MCP" {
                    books.over_mcp("/mcp").unwrap()
                } else {
                    books
                }
            };
            let books = books.client(BooksServiceClient::new);
            let ask = async || {
                let asked = GetBookRequest::default().with_id("of-the-caller");
                let book = own.during(books.get_book(asked)).await?.into_owned().book;
                Ok::<_, ConnectError>(book.into_option().unwrap().title.unwrap())
            };
            let refused = ask().await.unwrap_err();
            assert_eq!(refused.code, ErrorCode::Unauthenticated, "{how}: {refused}");
            assert_eq!(ask().await.unwrap(), CLIENT, "{how}");
        }
        assert_eq!(issuer.asked_for_tokens(), 6);
    }

    /// Whoever writes down what goes out has to know in whose name it does.
    #[tokio::test]
    async fn an_extension_sees_that_a_call_goes_out_in_the_name_of_the_program() {
        #[derive(Clone, Default)]
        struct InWhoseName(Arc<Mutex<Vec<String>>>);
        impl Interceptor for InWhoseName {}
        impl Extension for InWhoseName {
            fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
                let own = call.answered.get::<OwnToken>().map(OwnToken::client);
                let caller = call.answered.get::<Caller>().map(|caller| &*caller.id);
                let said = format!("{own:?} for {caller:?}");
                self.0.lock().unwrap().push(said);
                None
            }
        }

        let issuer = Issuer::start("test", "a-program").await;
        let key = Key::new("one");
        issuer.publish(Some(vec![key.published()]));
        issuer.know("the-program", "secret", &key, Duration::from_hours(1));
        let own = OwnToken::new(&issuer.url, "the-program", "secret").unwrap();
        let settings = Settings::new(
            &issuer.url,
            "test",
            Uri::from_static("http://library.test/mcp"),
        );
        let sees = InWhoseName::default();
        let extensions: Vec<Arc<dyn Extension>> = vec![
            Arc::new(Auth::new(&settings).unwrap()),
            Arc::new(sees.clone()),
        ];
        let running = Running::start_as(extensions, |program| {
            let last = program.component(Arc::new(Logic).register(Router::new()))?;
            let asks = Asks::component(program, &program.nearby(&last))?;
            let asks = program.nearby(&asks).client(BooksServiceClient::new);
            let copies = Arc::new(InTwoNames(asks, own));
            program.component(CopiesServiceExt::register(copies, Router::new()))
        });
        let running = running.await;
        let call = running.post(TAKE_COPY, json!({ "id": "a-book" }).to_string());
        let call = call.bearer_auth(key.sign(&issuer.claims())).send().await;
        assert_eq!(call.unwrap().status(), 200);
        let person = format!("None for Some({PERSON:?})");
        let expected = [
            // The task with a name that it only knows, whose neighbour is refused.
            person.clone(),
            "None for None".to_owned(),
            // In the name of the program, and what that needs is a call of the program.
            format!("Some(\"the-program\") for Some({PERSON:?})"),
            "None for Some(\"the-program\")".to_owned(),
            person.clone(),
            person,
        ];
        assert_eq!(*sees.0.lock().unwrap(), expected);
    }

    /// Such as a token that has to be asked for.
    #[tokio::test]
    async fn what_an_extension_adds_to_a_call_takes_of_its_time() {
        struct Fetches;
        impl Interceptor for Fetches {}
        #[async_trait]
        impl Extension for Fetches {
            async fn send(&self, _: &Extensions, _: &mut HeaderMap) -> Result<(), ConnectError> {
                sleep(Duration::from_millis(600)).await;
                Ok(())
            }
        }

        patiently("the time of the neighbour", async |_| {
            let slow = Slow::default();
            let last = slow.start().await;
            let running = Running::start_as(vec![Arc::new(Fetches)], |program| {
                let last = program.at(format!("http://{}", last.address).parse().unwrap())?;
                Asks::component(program, &last)
            });
            let running = running.await;
            let begun = Instant::now();
            let call = running.post(GET_BOOK, json!({ "id": "a-book" }).to_string());
            let call = call.header("connect-timeout-ms", 5000).send().await;
            assert_eq!(call.unwrap().status(), 200);
            let until = slow.0.until.lock().unwrap().unwrap() - begun;
            has_no_more_than(until, 5)
        })
        .await;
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

    /// The lines of the log. The harness of the tests may have begun the first of them with the name of
    /// the test.
    fn lines_of(said: &str) -> impl Iterator<Item = Value> {
        said.lines().filter_map(|line| {
            let begins = line.find('{')?;
            Some(serde_json::from_str(&line[begins..]).unwrap())
        })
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

    /// A line that the log does not take is not even made.
    #[test]
    fn the_log_asks_for_no_line_that_it_does_not_take() {
        let this = "the_log_asks_for_no_line_that_it_does_not_take";
        if said_in(&log::Log::new(log::Format::Json, log::Level::WARN), this).is_none() {
            assert_eq!(log::LevelFilter::current(), log::LevelFilter::WARN);
        }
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
        let lines: Vec<_> = lines_of(&said).collect();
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

    /// Whoever asks for the tools does not hear why there is no list, and here is where to look.
    #[tokio::test]
    async fn the_log_says_why_an_agent_got_no_list() {
        /// Asks a neighbour who sees what, and that one is broken.
        #[derive(Clone, Default)]
        struct Shows(Arc<OnceLock<BooksServiceClient<Neighbour>>>);
        impl Interceptor for Shows {}
        #[async_trait]
        impl Extension for Shows {
            async fn visible_in_mcp(
                &self,
                _: &Extensions,
                methods: Vec<Arc<Method>>,
            ) -> Result<Vec<Arc<Method>>, ConnectError> {
                let asked = GetBookRequest::default().with_id("gone");
                self.0.get().unwrap().get_book(asked).await?;
                Ok(methods)
            }
        }

        let Some(said) = said_by("the_log_says_why_an_agent_got_no_list") else {
            let shows = Shows::default();
            let extensions: Vec<Arc<dyn Extension>> =
                vec![Arc::new(log::Calls::new()), Arc::new(shows.clone())];
            let running = Running::start_as(extensions, |program| {
                let books = program.component(Arc::new(Logic).register(Router::new()))?;
                let client = program.nearby(&books).client(BooksServiceClient::new);
                assert!(shows.0.set(client).is_ok());
                Ok(books)
            });
            let running = running.await;
            let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
            let call = running.post("/mcp", list.to_string());
            let answer = call.header("traceparent", PARENT).send().await.unwrap();
            assert_eq!(answer.status(), 503);
            return;
        };
        let lines: Vec<_> = lines_of(&said).collect();
        let why = "an extension gave on an error of a neighbour";
        let line = lines.iter().find(|line| line["message"] == why).unwrap();
        let call = &line["spans"][0];
        assert_eq!(line["code"], "unavailable", "{said}");
        assert_eq!(line["target"], "unisono::problem", "{said}");
        assert_eq!(
            (&call["method"], &call["trace"]),
            (&json!("/mcp"), &json!(NUMBER)),
            "{said}"
        );
        // The message is a call too, and its line says how it ended.
        let ended = lines.iter().any(|line| {
            line["spans"][0]["method"] == "/mcp"
                && line["message"] != why
                && line["code"] == "unavailable"
        });
        assert!(ended, "{said}");
        assert!(!said.contains(PRIVATE), "{said}");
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

    /// Asks a neighbour in one step of a call, or at the address of MCP, and gives on what that one says.
    #[derive(Clone)]
    struct GivesOn {
        step: &'static str,
        books: Arc<OnceLock<BooksServiceClient<Neighbour>>>,
    }

    impl GivesOn {
        async fn at(&self, step: &str) -> Result<(), ConnectError> {
            if step == self.step {
                let asked = GetBookRequest::default().with_id("strange");
                self.books.get().unwrap().get_book(asked).await?;
            }
            Ok(())
        }
    }

    impl Extension for GivesOn {}

    #[async_trait]
    impl Interceptor for GivesOn {
        async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            let is_mcp = head.path() == "/mcp";
            self.at(if is_mcp { "/mcp" } else { "head" }).await
        }

        async fn intercept_unary(
            &self,
            request: UnaryRequest,
            next: Next<'_>,
        ) -> Result<UnaryResponse, ConnectError> {
            self.at("unary").await?;
            next.run(request).await
        }
    }

    /// What it says is for this program: whoever calls would sign in where the neighbour wants it.
    #[tokio::test]
    async fn an_error_of_a_neighbour_that_an_extension_gives_on_goes_out_in_other_words() {
        const TOLD: &str = "Something that the method needs failed.";
        let there = Running::start().await;
        for step in ["head", "unary", "/mcp"] {
            let (outside, books) = (Sees::default(), Arc::default());
            let gives_on = GivesOn { step, books };
            let books = Arc::clone(&gives_on.books);
            let extensions: Vec<Arc<dyn Extension>> =
                vec![Arc::new(outside.clone()), Arc::new(gives_on)];
            let address = format!("http://{}", there.address);
            let running = Running::start_as(extensions, |program| {
                let there = program.at(address.parse().unwrap())?;
                assert!(books.set(there.client(BooksServiceClient::new)).is_ok());
                program.component(Arc::new(Logic).register(Router::new()))
            });
            let running = running.await;
            for over in PROTOCOLS {
                if step == "/mcp" && !matches!(over, Over::Mcp(_)) {
                    continue;
                }
                let said = match over {
                    Over::Connect | Over::Mcp(_) => {
                        let answer = running.ask(over, GET_BOOK, "good").send().await.unwrap();
                        let headers = answer.headers();
                        assert!(!headers.contains_key(WWW_AUTHENTICATE), "{step} {over:?}");
                        answer.text().await.unwrap()
                    }
                    Over::Grpc | Over::GrpcWeb => {
                        let is_grpc = matches!(over, Over::Grpc);
                        let protocol = if is_grpc {
                            Protocol::Grpc
                        } else {
                            Protocol::GrpcWeb
                        };
                        let books = running.books(|config| config.with_protocol(protocol));
                        let asked = GetBookRequest::default().with_id("good");
                        let error = books.get_book(asked).await.unwrap_err();
                        let headers = error.response_headers();
                        assert!(!headers.contains_key(WWW_AUTHENTICATE), "{step} {over:?}");
                        error.to_string()
                    }
                };
                assert!(said.contains("internal"), "{step} {over:?}: {said}");
                assert!(said.contains(TOLD), "{step} {over:?}: {said}");
                assert!(!said.contains(PRIVATE), "{step} {over:?}: {said}");
                // One that stands outside hears what whoever calls does.
                let seen = std::mem::take(&mut *outside.0.lock().unwrap());
                assert_eq!(seen[0], Some(ErrorCode::Internal), "{step} {over:?}");
            }
        }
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
        let lines = lines_of(&said).filter(|line| line.to_string().contains(NUMBER));
        let lines: Vec<_> = lines.collect();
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
        let lines = lines_of(&said).filter(|line| line["target"] != "unisono::serve");
        let lines: Vec<_> = lines.collect();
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
        let list = r#"{ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }"#;
        let usual = (4 << 20, 1 << 20);
        for (is_said, (most, over_mcp)) in [
            (false, usual),
            (true, (8 << 20, 2 << 20)),
            (true, (1000, 2000)),
        ] {
            let sizes = |program: Program| {
                let program = program.with_largest_message(most);
                program.with_largest_message_over_mcp(over_mcp)
            };
            let slow = Slow::default();
            let running = if is_said {
                slow.start_set(sizes).await
            } else {
                slow.start().await
            };
            for (path, input, most) in [(FIND_BOOKS, "{}", most), ("/mcp", list, over_mcp)] {
                let huge = " ".repeat(most) + input;
                let answer = running.post(path, huge).send().await.unwrap();
                assert!(
                    answer.status().is_client_error(),
                    "{path}, {most}: {answer:?}"
                );
                let large = " ".repeat(most - input.len()) + input;
                let answer = running.post(path, large).send().await.unwrap();
                assert_eq!(answer.status(), 200, "{path}, {most}: the largest is taken");
            }
            is_held_to(&running, most, |config| config).await;
        }
    }

    /// A few bytes can be packed that need the whole memory when they are unpacked.
    #[tokio::test]
    async fn a_call_is_as_large_as_what_is_packed_in_it() {
        let sizes = |program: Program| program.with_largest_message(1 << 20);
        let running = Slow::default().start_set(sizes).await;
        is_held_to(&running, 1 << 20, |config| config.compress_requests("gzip")).await;
    }

    /// The largest message is read, and then the contract refuses it. One more byte is not.
    async fn is_held_to(
        running: &Running,
        most: usize,
        set: impl Fn(ClientConfig) -> ClientConfig,
    ) {
        for protocol in [Protocol::Connect, Protocol::Grpc, Protocol::GrpcWeb] {
            for (bytes, code) in [
                (most, ErrorCode::InvalidArgument),
                (most + 1, ErrorCode::ResourceExhausted),
            ] {
                let books = running.books(|config| set(config.with_protocol(protocol)));
                let refused = books.find_books(asks_with(bytes)).await.unwrap_err();
                let which = format!("{protocol:?}, {bytes} of {most}: {refused}");
                assert_eq!(refused.code, code, "{which}");
            }
        }
    }

    /// So many bytes long, as proto.
    fn asks_with(bytes: usize) -> FindBooksRequest {
        let with = |length| FindBooksRequest::default().with_title("x".repeat(length));
        let more = with(bytes).encoded_len() as usize - bytes;
        let asked = with(bytes - more);
        assert_eq!(asked.encoded_len() as usize, bytes);
        asked
    }

    /// Through memory a call is held to the same as from outside. That of a task of its own has the
    /// longest time that there is.
    #[tokio::test]
    async fn the_times_and_sizes_hold_for_a_neighbour_in_memory() {
        let mut ends = Vec::new();
        for (most, seconds) in [(1000, 5), (10 << 20, 90)] {
            let slow = Slow::default();
            let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], ignores());
            let program = call_takes(1, seconds)(program.unwrap()).with_largest_message(most);
            let services = BooksServiceExt::register(Arc::new(slow.clone()), Router::new());
            let logic = program.component(services).unwrap();
            let books = program.nearby(&logic).client(BooksServiceClient::new);
            for (bytes, code) in [
                (most, ErrorCode::InvalidArgument),
                (most + 1, ErrorCode::ResourceExhausted),
            ] {
                let refused = books.find_books(asks_with(bytes)).await.unwrap_err();
                assert_eq!(refused.code, code, "{bytes} of {most}: {refused}");
            }
            let asked = GetBookRequest::default().with_id("for-ever");
            let call = tokio::spawn(async move { books.get_book(asked).await.map(|_| ()) });
            slow.0.begun.notified().await;
            ends.push((call, seconds));
        }
        time::pause();
        let begun = time::Instant::now();
        for (call, seconds) in ends {
            let error = call.await.unwrap().unwrap_err();
            assert_eq!(error.code, ErrorCode::DeadlineExceeded);
            is_about(begun.elapsed(), seconds, "in memory");
        }
    }

    /// What the neighbour hears, and what those who follow the call hear when somebody else answers
    /// there, such as a proxy.
    #[tokio::test]
    async fn a_neighbour_is_asked_as_the_program_chooses() {
        let (came, status) = (
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(AtomicU16::new(0)),
        );
        let (notes, answers) = (Arc::clone(&came), Arc::clone(&status));
        let proxy = axum::Router::new().fallback(move |request: axum::extract::Request| {
            let forms = request.headers().get_all("content-type").iter();
            let forms: Vec<_> = forms.map(|form| form.to_str().unwrap()).collect();
            let came = format!("{:?} {}", request.version(), forms.join(", "));
            notes.lock().unwrap().push(came);
            let status = StatusCode::from_u16(answers.load(Relaxed)).unwrap();
            async move { status }
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(connectrpc::axum::serve(listener, proxy).into_future());

        let follows = Follows::default();
        let mut extensions = ignores();
        extensions.push(Arc::new(follows.clone()));
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions).unwrap();
        let there = program.at(format!("http://{address}").parse().unwrap());
        let there = there.unwrap();
        let expected = [
            "HTTP/1.1 application/proto",
            "HTTP/1.1 application/proto",
            "HTTP/2.0 application/proto",
            "HTTP/2.0 application/grpc+proto",
            "HTTP/1.1 application/json",
            "HTTP/2.0 application/json",
        ];
        for ((how, over), expected) in ELSEWHERE.into_iter().zip(expected) {
            let books = over(there.clone()).unwrap().client(BooksServiceClient::new);
            for (answers, code) in [
                (401, ErrorCode::Unauthenticated),
                (404, ErrorCode::Unimplemented),
                (503, ErrorCode::Unavailable),
            ] {
                status.store(answers, Relaxed);
                let refused = books.get_book(GetBookRequest::default().with_id("a-book"));
                let refused = refused.await.unwrap_err();
                assert_eq!(refused.code, code, "{how}: {refused}");
                assert_eq!(came.lock().unwrap().pop().unwrap(), expected, "{how}");
                let seen = follows.seen().await;
                let port = address.port();
                let expected = format!("{port} {GET_BOOK} {}", code.as_str());
                assert_eq!(seen, [expected], "{how}");
            }
        }
    }

    /// It is the same call, whatever it goes over.
    #[tokio::test]
    async fn no_way_to_a_neighbour_carries_less_than_another() {
        let other = Running::start().await;
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], ignores()).unwrap();
        let there = format!("http://{}", other.address).parse().unwrap();
        let there = program.at(there).unwrap();
        for (how, over) in ELSEWHERE {
            let books = over(there.clone()).unwrap().client(BooksServiceClient::new);
            let asked = GetBookRequest::default().with_id("told-at-length");
            let error = books.get_book(asked).await.unwrap_err();
            assert_eq!(error.code, ErrorCode::NotFound, "{how}");
            assert_eq!(GetBook::of(&error), Some(GetBook::BOOK_NOT_FOUND), "{how}");
            assert_eq!(error.message.unwrap().len(), WORDS, "{how}");

            // As much as Envoy lets through.
            let long = CallOptions::default().with_header("x-long", "x".repeat(50_000));
            let asked = GetBookRequest::default().with_id("good");
            let answer = books.get_book_with_options(asked, long).await;
            assert_eq!(
                answer.map(|_| ()).map_err(|error| error.code),
                Ok(()),
                "{how}"
            );
        }
    }

    /// Or a program could take a large message from everybody but its neighbours.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_of_a_neighbour_may_be_as_large_as_the_program_says() {
        let other = Running::start().await;
        let mut ways = JoinSet::new();
        for (most, code) in [
            (4 << 20, Some(ErrorCode::ResourceExhausted)),
            (48 << 20, None),
        ] {
            let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], ignores());
            let program = program.unwrap().with_largest_message(most);
            let logic = program.component(Arc::new(Logic).register(Router::new()));
            let there = format!("http://{}", other.address).parse().unwrap();
            let there = program.at(there).unwrap();
            let nearby = ("in memory", program.nearby(&logic.unwrap()));
            let compressed = ("over Connect, compressed", asks(&there));
            let elsewhere = ELSEWHERE.map(|(how, over)| (how, over(there.clone()).unwrap()));
            for (how, neighbour) in [nearby, compressed].into_iter().chain(elsewhere) {
                ways.spawn(async move {
                    let books = neighbour.client(BooksServiceClient::new);
                    for (id, code) in [("good", None), ("huge", code)] {
                        let answer = books.get_book(GetBookRequest::default().with_id(id));
                        let said = answer.await.err().map(|error| error.code);
                        assert_eq!(said, code, "{id} {how}, {most}");
                    }
                    // In the memory it takes far more than on its way.
                    let many = FindBooksRequest::default().with_title("many");
                    let answer = books.find_books(many).await;
                    let answer = answer.map(|many| many.into_owned().books.len());
                    let answer = answer.map_err(|error| error.code);
                    let expected = code.map_or(Ok(MANY), Err);
                    assert_eq!(answer, expected, "many parts {how}, {most}");
                });
            }
        }
        while let Some(way) = ways.join_next().await {
            way.unwrap();
        }
    }

    /// Only the program knows the network to its neighbours. In memory there is none, and a component
    /// does not know where its neighbour is, so what it says of itself changes nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_neighbour_compresses_an_answer_only_when_the_program_asks_for_it() {
        let large = |program: Program| program.with_largest_message(48 << 20);
        let other = Running::start_set_beside(large, axum::Router::new()).await;
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], ignores());
        let program = large(program.unwrap());
        let logic = program.component(Arc::new(Logic).register(Router::new()));
        let nearby = program.nearby(&logic.unwrap());
        let there = format!("http://{}", other.address).parse().unwrap();
        let there = program.at(there).unwrap();
        let grpc = there.clone().over_grpc().unwrap();
        for (how, neighbour, packed) in [
            ("in memory", &nearby, None),
            ("in memory, asked for", &asks(&nearby), None),
            ("over Connect", &there, None),
            ("over Connect, asked for", &asks(&there), Some("gzip")),
            ("over gRPC", &grpc, None),
            ("over gRPC, asked for", &asks(&grpc), Some("gzip")),
        ] {
            let usual = neighbour.client(BooksServiceClient::new);
            let its_own = neighbour.client(|to, config| {
                let all = CompressionRegistry::default();
                BooksServiceClient::new(to, config.with_compression(all))
            });
            for books in [usual, its_own] {
                let asked = GetBookRequest::default().with_id("huge");
                let answer = books.get_book(asked).await.unwrap();
                let said = answer.headers().get(CONTENT_ENCODING);
                let said = said.or_else(|| answer.headers().get("grpc-encoding"));
                assert_eq!(said.map(|said| said.to_str().unwrap()), packed, "{how}");
            }
        }
    }

    fn asks(neighbour: &Neighbour) -> Neighbour {
        neighbour.clone().with_compressed_answers().unwrap()
    }

    /// Whoever sends much over a slow way compresses that too, in the settings of the client.
    #[tokio::test]
    async fn a_call_to_a_neighbour_may_be_compressed() {
        let other = Running::start().await;
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], ignores()).unwrap();
        let logic = program.component(Arc::new(Logic).register(Router::new()));
        let there = format!("http://{}", other.address).parse().unwrap();
        let there = program.at(there).unwrap();
        for (how, neighbour) in [
            ("in memory", program.nearby(&logic.unwrap())),
            ("over Connect", there.clone()),
            ("over gRPC", there.over_grpc().unwrap()),
        ] {
            for protocol in [Protocol::Connect, Protocol::GrpcWeb] {
                let books = neighbour.client(|to, config| {
                    let config = config.with_protocol(protocol);
                    BooksServiceClient::new(to, config.compress_requests("gzip"))
                });
                let good = books.get_book(GetBookRequest::default().with_id("good"));
                good.await
                    .unwrap_or_else(|error| panic!("{how}, {protocol:?}: {error}"));
                // It is unpacked, and then the contract refuses it.
                let refused = books.find_books(asks_with(2000)).await.unwrap_err();
                let which = format!("{how}, {protocol:?}: {refused}");
                assert_eq!(refused.code, ErrorCode::InvalidArgument, "{which}");
            }
        }
    }

    /// A program says it once, also when the neighbour lives in the same one today.
    #[tokio::test]
    async fn two_ways_that_are_not_there_at_once() {
        const MCP: Says = |neighbour| neighbour.over_mcp("/mcp");
        const PACKED: Says = Neighbour::with_compressed_answers;
        const HTTP1: Says = Neighbour::over_http1;
        const HTTP2: Says = Neighbour::over_http2;
        const GRPC: Says = Neighbour::over_grpc;
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], ignores()).unwrap();
        let logic = program.component(Arc::new(Logic).register(Router::new()));
        let nearby = program.nearby(&logic.unwrap());
        let there = program.at(Uri::from_static("http://books.test")).unwrap();
        for neighbour in [nearby, there] {
            let both = |one: Says, other: Says| other(one(neighbour.clone()).unwrap());
            for (one, other, names) in [
                (HTTP1, HTTP2, ["over_http1", "over_http2"]),
                (HTTP1, GRPC, ["over_http1", "over_grpc"]),
                (HTTP2, GRPC, ["over_http2", "over_grpc"]),
                (MCP, GRPC, ["over_mcp", "over_grpc"]),
                (MCP, PACKED, ["over_mcp", "with_compressed_answers"]),
            ] {
                for refused in [both(one, other), both(other, one)] {
                    let why = refused.err().unwrap().to_string();
                    assert!(names.iter().all(|name| why.contains(name)), "{why}");
                    let what_to_do = " do not go together: take one of them away";
                    assert!(why.ends_with(what_to_do), "{why}");
                }
            }
            for (one, other) in [
                (HTTP1, MCP),
                (HTTP2, MCP),
                (HTTP1, PACKED),
                (GRPC, PACKED),
                (GRPC, GRPC),
            ] {
                assert!(both(one, other).is_ok() && both(other, one).is_ok());
            }
        }
    }

    /// No method of the contract takes a list, so here the one that finds books is given books.
    #[derive(Clone, Copy)]
    enum TakesBooks {}

    impl Problem for TakesBooks {
        const ALL: &'static [Self] = &[];

        fn name(self) -> &'static str {
            match self {}
        }
    }

    impl Rpc for TakesBooks {
        type Input = FindBooksResponse;
        type Answer = FindBooksResponse;
        const SPEC: Spec = FindBooks::SPEC;
    }

    const TAKES_BOOKS: Contract = Contract {
        limits: &[
            Limits::of::<TakesBooks>(),
            Limits::of::<GetBook>(),
            Limits::of::<ListReturnedBooks>(),
            Limits::of::<TakeCopy>(),
            Limits::of::<ReturnCopy>(),
            Limits::of::<OrderBook>(),
            Limits::of::<GetOrder>(),
            Limits::of::<ListOrderDecisions>(),
            Limits::of::<DecideOrder>(),
        ],
        ..books_api::CONTRACT
    };

    /// So many empty books take less in the memory than a message may usually, and so many take more.
    const EMPTY: [(usize, bool); 2] = [(100_000, true), (600_000, false)];

    fn empty_books(many: usize) -> String {
        format!(r#"{{"books":[{}]}}"#, vec!["{}"; many].join(","))
    }

    /// Stands where the input would be checked, and lets everything pass.
    struct LetsPass;

    impl Interceptor for LetsPass {}

    impl Extension for LetsPass {
        fn options(&self) -> &'static [&'static str] {
            InputCheck.options()
        }
    }

    /// An empty book has two or three bytes on its way, and as many as any other in the memory.
    #[tokio::test]
    async fn a_call_of_many_small_parts_is_refused_however_it_is_written() {
        let outside = Sees::default();
        // Nothing here looks at the input but the logic.
        let extensions: Vec<Arc<dyn Extension>> =
            vec![Arc::new(outside.clone()), Arc::new(LetsPass)];
        let program = Program::new("test", "0.0.0", &[TAKES_BOOKS], extensions).unwrap();
        let program = program.with_largest_message_over_mcp(4 << 20);
        let books = program.component(stand_in::<TakesBooks>(|_| Ok(FindBooksResponse::default())));
        let routes = program.open(&[books.unwrap()]).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let running = Running::answer(listener, program, routes, outside);
        let address = running.address;
        for (many, fits) in EMPTY {
            let json = empty_books(many);
            let over_mcp = {
                let input: Value = serde_json::from_str(&json).unwrap();
                running.ask_with(MCP, FIND_BOOKS, &input)
            };
            let proto = reqwest::Client::new().post(format!("http://{address}{FIND_BOOKS}"));
            let proto = proto.header("content-type", "application/proto");
            for (how, call) in [
                ("proto", proto.body([10, 0].repeat(many))),
                ("JSON", running.post(FIND_BOOKS, json)),
                ("JSON over MCP", over_mcp),
            ] {
                let answer = call.send().await.unwrap();
                let status = answer.status().as_u16();
                let said = answer.text().await.unwrap();
                let which = format!("{many} in {how}: {status} {said}");
                assert_eq!(!said.contains("resource_exhausted"), fits, "{which}");
                let seen = std::mem::take(&mut *running.sees.0.lock().unwrap());
                let code = (!fits).then_some(ErrorCode::ResourceExhausted);
                assert_eq!(seen, [code], "{which}");
            }
        }
    }

    /// Over MCP it comes as JSON, whoever has written it.
    #[tokio::test]
    async fn an_answer_of_many_small_parts_is_refused_over_mcp_too() {
        for (many, fits) in EMPTY {
            let answer = format!(
                r#"{{"jsonrpc":"2.0","id":1,"result":{{"content":[],"structuredContent":{}}}}}"#,
                empty_books(many)
            );
            let form = [("content-type", "application/json")];
            let agent = axum::routing::post(async move || (form, answer.clone()));
            let there = Running::start_beside(axum::Router::new().route("/another", agent)).await;
            let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], ignores()).unwrap();
            let there = program.at(format!("http://{}", there.address).parse().unwrap());
            let there = there.unwrap().over_mcp("/another").unwrap();
            let books = there.client(BooksServiceClient::new);
            let found = books.find_books(FindBooksRequest::default()).await;
            match found {
                Ok(found) => assert_eq!((found.into_owned().books.len(), fits), (many, true)),
                Err(error) => {
                    assert_eq!((error.code, fits), (ErrorCode::ResourceExhausted, false));
                    // The client counts too, but only when all of it is in the memory.
                    let said = error.message.unwrap();
                    assert_eq!(said, "The message has too many small parts.");
                }
            }
        }
    }

    /// Nobody holds a connection for longer than an answer may take by sending slowly.
    #[tokio::test]
    async fn a_call_that_never_ends_is_given_up() {
        let usual = Slow::default().start().await;
        let other = Slow::default().start_set(call_takes(90, 200)).await;
        let mut calls = Vec::new();
        for (running, seconds) in [(&usual, 30), (&other, 90)] {
            for path in [FIND_BOOKS, "/mcp"] {
                let call = running.begin_to_send(path).await;
                calls.push((format!("{path}, {seconds} seconds"), call, seconds));
            }
        }
        sleep(Duration::from_millis(100)).await;
        // From here on the time goes by as soon as everybody waits.
        time::pause();
        let begun = time::Instant::now();
        for (which, mut call, seconds) in calls {
            let mut answer = [0; 1024];
            let read = time::timeout(Duration::from_mins(5), call.read(&mut answer));
            let length = read.await.expect(&which).unwrap();
            let said = String::from_utf8_lossy(&answer[..length]).into_owned();
            assert!(said.starts_with("HTTP/1.1 504 "), "{which}: {said}");
            assert!(said.contains("deadline_exceeded"), "{which}: {said}");
            is_about(begun.elapsed(), seconds, &which);
        }
    }

    fn call_takes(usually: u64, at_most: u64) -> impl FnOnce(Program) -> Program {
        move |program| {
            let [usually, at_most] = [usually, at_most].map(Duration::from_secs);
            program.with_time_for_a_call(usually, at_most).unwrap()
        }
    }

    /// What was before the time stood still counts too.
    fn is_about(took: Duration, seconds: u64, which: &str) {
        let expected = Duration::from_secs(seconds);
        let after = Duration::from_secs(1);
        let before = Duration::from_secs(seconds.min(4));
        let is_so = took <= expected + after && took + before >= expected;
        assert!(is_so, "{which}: {took:?}");
    }

    /// Over every protocol, for a read and for a change.
    #[tokio::test]
    async fn the_program_says_how_long_a_call_may_take() {
        let mut ends = JoinSet::new();
        for (usually, at_most) in [(10, 25), (90, 200)] {
            for over in PROTOCOLS {
                // Clients of HTTP/2 are asked every 30 seconds whether they are there.
                if at_most > 30 && matches!(over, Over::Grpc | Over::GrpcWeb) {
                    continue;
                }
                for (path, waits, seconds) in [
                    (GET_BOOK, None, usually),
                    (GET_BOOK, Some(Duration::from_hours(1)), at_most),
                    (TAKE_COPY, None, usually),
                    // Long enough for the work to begin: for whoever has gone before, it never does.
                    (TAKE_COPY, Some(Duration::from_secs(5)), usually),
                    (TAKE_COPY, Some(Duration::from_hours(1)), at_most),
                ] {
                    let slow = Slow::default();
                    let running = slow.start_set(call_takes(usually, at_most)).await;
                    let call = running.call_for(over, path, waits);
                    slow.0.begun.notified().await;
                    let begun = time::Instant::now();
                    let which = format!("{over:?}, {path}, {waits:?}, {usually}, {at_most}");
                    // Each has its own beginning: it takes a while until all of them are at work.
                    ends.spawn(async move {
                        slow.0.ended.notified().await;
                        assert_eq!(slow.0.counts(), (0, 1), "{which}");
                        is_about(begun.elapsed(), seconds, &which);
                        drop((running, call));
                    });
                }
            }
        }
        time::pause();
        while let Some(end) = ends.join_next().await {
            end.unwrap();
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

    /// How much later than it should something may be. See [`patiently`].
    const LATE: Duration = Duration::from_millis(300);

    /// The time that the last call of a chain has, reckoned from the beginning of the first. Two parts of
    /// 200 milliseconds may be gone when it begins, and it would have as much too much if they did not
    /// count. Each call is on its way for a moment, which is added, and only on a busy machine it is long.
    fn has_no_more_than(until: Duration, seconds: u64) -> Result<(), String> {
        let expected = Duration::from_secs(seconds);
        let is_so = until <= expected + LATE && until + Duration::from_secs(1) >= expected;
        let wrong = || format!("the neighbour has {until:?} of {expected:?}");
        is_so.then_some(()).ok_or_else(wrong)
    }

    /// Holds a time against how long a caller waits.
    fn is_in_time(took: Duration, milliseconds: u32) -> Result<(), String> {
        let expected = Duration::from_millis(milliseconds.into());
        let wrong = || format!("{took:?} in place of {expected:?}");
        (took <= expected + LATE).then_some(()).ok_or_else(wrong)
    }

    /// Tries it again with two times as much time, up to 16 times, until it is as it should be. So a
    /// busy machine has the time that it needs. How late something may be does not grow with it: what is
    /// too late each time stays wrong.
    async fn patiently(which: &str, tries: impl AsyncFn(u32) -> Result<(), String>) {
        let mut said = String::new();
        for times in [1, 2, 4, 8, 16] {
            match tries(times).await {
                Ok(()) => return,
                Err(why) => said = why,
            }
        }
        panic!("{which}: {said}");
    }

    /// Three calls, one of which needs the next. The first two are at work for a while before they ask.
    async fn ends_in_the_time_of_the_first(over: Option<Says>, times: u32) -> Result<(), String> {
        let slow = Slow::default();
        let last = slow.start().await;
        let at = |program: &Program, there: &Running| {
            program.at(format!("http://{}", there.address).parse().unwrap())
        };
        let asks = async |there: &Running, over: Says| {
            Running::start_as(Vec::new(), |program| {
                Asks::component(program, &over(at(program, there)?)?)
            })
            .await
        };
        let (first, _second) = if let Some(over) = over {
            let second = asks(&last, over).await;
            (asks(&second, over).await, Some(second))
        } else {
            let nearby = Running::start_as(Vec::new(), |program| {
                let last = BooksServiceExt::register(Arc::new(slow.clone()), Router::new());
                let last = program.component(last)?;
                let second = Asks::component(program, &program.nearby(&last))?;
                Asks::component(program, &program.nearby(&second))
            });
            (nearby.await, None)
        };
        let call = async |id: &str, waits: u32| {
            let call = first.post(GET_BOOK, json!({ "id": id }).to_string());
            let call = call.header("connect-timeout-ms", waits).send().await;
            call.unwrap().json::<Value>().await.unwrap()
        };
        let begun = Instant::now();
        let said = call("slowly-slowly-a-book", 5000).await;
        assert_eq!(said["book"]["id"], "a-book", "{said}");
        slow.0.begun.notified().await;
        slow.0.ended.notified().await;
        let until = slow.0.until.lock().unwrap().take().unwrap() - begun;
        has_no_more_than(until, 5)?;

        let said = call("slowly-slowly-for-ever", 1000 * times).await;
        assert_eq!(said["code"], "deadline_exceeded", "{said}");
        let a_moment = Duration::from_millis(200);
        let ended = time::timeout(a_moment, slow.0.ended.notified()).await;
        ended.map_err(|_| "the last one goes on, or has never begun".to_owned())
    }

    #[tokio::test]
    async fn a_chain_of_calls_ends_in_the_time_of_the_first() {
        let mut ways = JoinSet::new();
        let elsewhere = ELSEWHERE.map(|(how, over)| (how, Some(over)));
        for (how, over) in iter::once(("in memory", None)).chain(elsewhere) {
            ways.spawn(patiently(how, move |times| {
                ends_in_the_time_of_the_first(over, times)
            }));
        }
        while let Some(way) = ways.join_next().await {
            way.unwrap();
        }
    }

    /// Nobody makes it shorter by waiting for less, and no neighbour is left with that little time.
    #[tokio::test]
    async fn a_change_gives_its_neighbour_the_time_of_its_own_work() {
        let slow = Slow::default();
        let running = Running::start_as(Vec::new(), |program| {
            let last = BooksServiceExt::register(Arc::new(slow.clone()), Router::new());
            let neighbour = program.nearby(&program.component(last)?);
            let copies = Looks(neighbour.client(BooksServiceClient::new));
            program.component(CopiesServiceExt::register(Arc::new(copies), Router::new()))
        });
        let running = running.await;
        // Long enough for the work to begin, which ends only after the caller has gone.
        let call = running.post(TAKE_COPY, json!({ "id": "until-let-go" }).to_string());
        let call = tokio::spawn(call.header("connect-timeout-ms", 2000).send());
        slow.0.begun.notified().await;
        let begun = Instant::now();
        let said: Value = call.await.unwrap().unwrap().json().await.unwrap();
        assert_eq!(said["code"], "deadline_exceeded");
        slow.0.goes.notify_one();
        slow.0.ended.notified().await;
        assert_eq!(slow.0.counts(), (1, 0));
        let until = slow.0.until.lock().unwrap().unwrap() - begun;
        is_about(until, 30, "the time of the change");
    }

    /// What asks the neighbour may give it less than is left, and never more.
    #[tokio::test]
    async fn whoever_asks_a_neighbour_may_wait_for_less() {
        for (waits, seconds) in [(2, 2), (3600, 5)] {
            patiently("the time of the neighbour", async |_| {
                let slow = Slow::default();
                let running = Running::start_as(Vec::new(), |program| {
                    let last = BooksServiceExt::register(Arc::new(slow.clone()), Router::new());
                    let neighbour = program.nearby(&program.component(last)?);
                    let waits = Duration::from_secs(waits);
                    let books = Asks(neighbour.client(|way, config| {
                        BooksServiceClient::new(way, config.with_default_timeout(waits))
                    }));
                    program.component(Arc::new(books).register(Router::new()))
                });
                let running = running.await;
                let begun = Instant::now();
                let call = running.post(GET_BOOK, json!({ "id": "a-book" }).to_string());
                let call = call.header("connect-timeout-ms", 5000).send().await;
                assert_eq!(call.unwrap().status(), 200);
                let until = slow.0.until.lock().unwrap().unwrap() - begun;
                has_no_more_than(until, seconds)
            })
            .await;
        }
    }

    /// It takes every connection and gives each this much of an answer, and then nothing.
    async fn falls_silent_after(part: &'static str) -> Uri {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let (mut call, _) = listener.accept().await.unwrap();
                // Whoever has gone already takes nothing from the others.
                let _ = call.read(&mut [0; 4096]).await;
                let _ = call.write_all(part.as_bytes()).await;
                held.push(call);
            }
        });
        address.parse().unwrap()
    }

    /// A program whose calls take 100 milliseconds when nobody says more, and so long at most.
    fn hurries(mut extensions: Vec<Arc<dyn Extension>>, at_most: Duration) -> Program {
        extensions.extend(ignores());
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions);
        let program = program.unwrap();
        let usually = Duration::from_millis(100);
        program.with_time_for_a_call(usually, at_most).unwrap()
    }

    /// Does this in a task of its own, and gives the code of the error with which it ends, and how long
    /// it took.
    async fn beside<Answer: Send + 'static>(
        job: impl Future<Output = Result<Answer, ConnectError>> + Send + 'static,
    ) -> (Option<ErrorCode>, Duration) {
        let begun = Instant::now();
        let job = tokio::spawn(async move { job.await.err() });
        let end = time::timeout(Duration::from_secs(5), job).await;
        let error = end.expect("it ends").unwrap();
        (error.map(|error| error.code), begun.elapsed())
    }

    /// A neighbour hears of the time in whole milliseconds, and so it may end the call a little earlier.
    fn is_late(end: (Option<ErrorCode>, Duration), after: Duration, which: &str) {
        let (code, took) = end;
        assert_eq!(code, Some(ErrorCode::DeadlineExceeded), "{which}");
        let before = Duration::from_millis(20);
        let is_so = took + before >= after && took < after + Duration::from_millis(800);
        assert!(is_so, "{which}: {took:?}");
    }

    /// The token of a program, and what its neighbours need to know it.
    async fn token_of_a_program() -> (Issuer, OwnToken, Settings) {
        const CLIENT: &str = "library-nightly";
        let (issuer, key) = (Issuer::start("test", "a-program").await, Key::new("one"));
        issuer.publish(Some(vec![key.published()]));
        issuer.know(CLIENT, "secret", &key, Duration::from_hours(1));
        let own = OwnToken::new(&issuer.url, CLIENT, "secret").unwrap();
        // Only the call itself is measured.
        own.get().await.unwrap();
        let mcp = Uri::from_static("http://library.test/mcp");
        let settings = Settings::new(&issuer.url, "test", mcp);
        (issuer, own, settings)
    }

    /// No other call ends together with it, and nobody else would end it.
    #[tokio::test]
    async fn a_call_from_a_task_of_its_own_ends_when_its_neighbour_falls_silent() {
        const PROTO: &str =
            "HTTP/1.1 200 OK\r\ncontent-type: application/proto\r\ncontent-length: 9\r\n\r\n<";
        const EVENTS: &str = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: {";
        // They are seconds apart, because a client begins to count a moment before the program knows for
        // how long, and on a busy machine the moment is long.
        const LONGEST: Duration = Duration::from_secs(2);
        let (_issuer, own, settings) = token_of_a_program().await;
        let less = Duration::from_secs(1);
        let more = Duration::from_secs(3);
        let mut ways = JoinSet::new();
        for (over_mcp, part, said, takes) in [
            (false, "", None, LONGEST),
            (false, PROTO, None, LONGEST),
            (true, "", None, LONGEST),
            (true, EVENTS, None, LONGEST),
            // The client says another time.
            (false, PROTO, Some(less), less),
            (false, PROTO, Some(more), more),
        ] {
            let address = falls_silent_after(part).await;
            let port = address.port_u16().unwrap();
            let follows = Follows::default();
            let auth = Auth::new(&settings).unwrap();
            let extensions: Vec<Arc<dyn Extension>> =
                vec![Arc::new(follows.clone()), Arc::new(auth)];
            let program = hurries(extensions, LONGEST);
            let mut neighbour = program.at(address).unwrap();
            if over_mcp {
                neighbour = neighbour.over_mcp("/mcp").unwrap();
            }
            let books = neighbour.client(|way, config| {
                let config = match said {
                    Some(said) => config.with_default_timeout(said),
                    None => config,
                };
                BooksServiceClient::new(way, config)
            });
            let own = own.clone();
            ways.spawn(async move {
                for own in [None, Some(own)] {
                    let which = format!("{over_mcp}, {part:?}, {said:?}, {}", own.is_some());
                    let books = books.clone();
                    let end = beside(async move {
                        let asked = books.get_book(GetBookRequest::default().with_id("a-book"));
                        match own {
                            Some(own) => own.during(asked).await,
                            None => asked.await,
                        }
                    });
                    is_late(end.await, takes, &which);
                    let seen = follows.seen().await;
                    let late = format!("{port} {GET_BOOK} stopped deadline_exceeded");
                    assert_eq!(seen, [late], "{which}");
                }
            });
        }
        while let Some(way) = ways.join_next().await {
            way.unwrap();
        }
    }

    /// In one program as between two. The time is that of a call, and not that of the task.
    #[tokio::test]
    async fn each_call_from_a_task_of_its_own_has_the_longest_time() {
        const LONGEST: Duration = Duration::from_secs(1);
        /// Never gets what it adds to a call.
        struct Waits;
        impl Interceptor for Waits {}
        #[async_trait]
        impl Extension for Waits {
            async fn send(&self, _: &Extensions, _: &mut HeaderMap) -> Result<(), ConnectError> {
                pending().await
            }
        }

        let slow = Arc::new(Slow::default());
        let nearby = |program: &Program| {
            let services = BooksServiceExt::register(Arc::clone(&slow), Router::new());
            let services = CopiesServiceExt::register(Arc::clone(&slow), services);
            program.nearby(&program.component(services).unwrap())
        };
        let neighbour = nearby(&hurries(Vec::new(), LONGEST));
        let books = neighbour.client(BooksServiceClient::new);
        let copies = neighbour.client(CopiesServiceClient::new);
        let for_ever = || GetBookRequest::default().with_id("for-ever");

        let asks = books.clone();
        let end = beside(async move { asks.get_book(for_ever()).await });
        is_late(end.await, LONGEST, "a read");
        let end = beside(async move {
            let asked = TakeCopyRequest::default().with_id("for-ever");
            copies.take_copy(asked).await
        });
        is_late(end.await, LONGEST, "a change");
        let (_issuer, own, settings) = token_of_a_program().await;
        let signs_in = hurries(vec![Arc::new(Auth::new(&settings).unwrap())], LONGEST);
        let asks = nearby(&signs_in).client(BooksServiceClient::new);
        let end = beside(async move { own.during(asks.get_book(for_ever())).await });
        is_late(end.await, LONGEST, "with a token of its own");
        let waits =
            nearby(&hurries(vec![Arc::new(Waits)], LONGEST)).client(BooksServiceClient::new);
        let end = beside(async move { waits.get_book(for_ever()).await });
        is_late(end.await, LONGEST, "an extension");

        // Each takes 300 milliseconds. A neighbour that is not told how long somebody waits would give
        // it 100, and one time for all four would end the last.
        let end = beside(async move {
            for _ in 0..4 {
                let asked = GetBookRequest::default().with_id("a-book");
                books.get_book(asked).await?;
            }
            Ok(())
        });
        let (code, took) = end.await;
        assert_eq!(code, None);
        assert!(took > LONGEST, "{took:?}");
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
        let hurried = |milliseconds: u32| {
            let call = running.post(TAKE_COPY, json!({ "id": "until-let-go" }).to_string());
            let call = call.header("connect-timeout-ms", milliseconds).send();
            async { call.await.unwrap().json::<Value>().await.unwrap() }
        };
        // Connect has it that such a call does not begin.
        assert_eq!(hurried(0).await["code"], "deadline_exceeded");
        let begins = time::timeout(Duration::from_millis(400), slow.0.begun.notified()).await;
        assert!(begins.is_err(), "it begins");
        patiently("the change", async |times| {
            let (done, _) = slow.0.counts();
            // The work still goes on, so its caller has not waited for it.
            let asked = Instant::now();
            assert_eq!(hurried(50 * times).await["code"], "deadline_exceeded");
            let after = asked.elapsed();
            let begun = time::timeout(Duration::from_secs(1), slow.0.begun.notified()).await;
            begun.map_err(|_| "it never begins in time".to_owned())?;
            assert_eq!(slow.0.counts(), (done, 0));
            slow.0.goes.notify_one();
            slow.0.ended.notified().await;
            assert_eq!(slow.0.counts(), (done + 1, 0));
            is_in_time(after, 50 * times)
        })
        .await;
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

    /// Takes so long before it lets a call in, at the address of MCP or at that of a method, as one
    /// does that has to ask somebody. The one that stands outside of it hears of each that goes no further.
    struct Waits {
        at_mcp: bool,
        time: Duration,
    }

    impl Extension for Waits {}

    #[async_trait]
    impl Interceptor for Waits {
        async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            if (head.path() == "/mcp") == self.at_mcp {
                sleep(self.time).await;
            }
            Ok(())
        }
    }

    /// Calls the method for work without an end, and says after which time what is answered. Only the
    /// program knows here that the caller waits no longer than so many times 900 milliseconds: the
    /// client goes on.
    async fn ends_after(running: &Running, over: Over, times: u32) -> (Duration, String) {
        const ID: &str = "for-ever";
        let waits = (900 * times).to_string();
        let begun = Instant::now();
        let protocol = match over {
            Over::Connect | Over::Mcp(_) => {
                let call = running.ask(over, GET_BOOK, ID);
                let call = call.header("connect-timeout-ms", waits).send();
                let said = call.await.unwrap().text().await.unwrap();
                return (begun.elapsed(), said);
            }
            Over::Grpc => Protocol::Grpc,
            Over::GrpcWeb => Protocol::GrpcWeb,
        };
        let books = running.books(|config| config.with_protocol(protocol));
        let waits = CallOptions::default().with_header("grpc-timeout", format!("{waits}m"));
        let asked = GetBookRequest::default().with_id(ID);
        let said = books.get_book_with_options(asked, waits).await;
        (begun.elapsed(), said.unwrap_err().to_string())
    }

    #[tokio::test]
    async fn an_extension_does_not_wait_longer_than_whoever_calls() {
        for (over, at_mcp) in PROTOCOLS
            .map(|over| (over, false))
            .into_iter()
            .chain([(MCP, true)])
        {
            patiently(&format!("{over:?} {at_mcp}"), async |times| {
                let (slow, outside) = (Slow::default(), Sees::default());
                let time = Duration::from_secs(4) * times;
                let extensions: Vec<Arc<dyn Extension>> =
                    vec![Arc::new(outside.clone()), Arc::new(Waits { at_mcp, time })];
                let running = slow.start_behind(extensions, as_it_is).await;
                let (after, said) = ends_after(&running, over, times).await;
                assert!(
                    said.contains("deadline_exceeded"),
                    "{over:?} {at_mcp}: {said}"
                );
                is_in_time(after, 900 * times)?;
                let heard = outside.0.lock().unwrap().clone();
                assert_eq!(
                    heard[0],
                    Some(ErrorCode::DeadlineExceeded),
                    "{over:?} {at_mcp}"
                );
                assert_eq!(
                    slow.0.counts(),
                    (0, 0),
                    "{over:?} {at_mcp}: nothing has begun"
                );
                Ok(())
            })
            .await;
        }
    }

    /// Asks a neighbour before it lets a call in, or when the call goes no further.
    struct AsksAbout(BooksServiceClient<Neighbour>, When);

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum When {
        Comes,
        IsRefused,
    }

    impl AsksAbout {
        async fn asks(&self, now: When) -> Result<(), ConnectError> {
            if self.1 == now {
                let asked = GetBookRequest::default().with_id("good");
                self.0.get_book(asked).await?;
            }
            Ok(())
        }
    }

    #[async_trait]
    impl Interceptor for AsksAbout {
        async fn intercept_head(&self, _: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            self.asks(When::Comes).await
        }
    }

    #[async_trait]
    impl Extension for AsksAbout {
        async fn refused(&self, _: &RequestHead<'_>, _: &ConnectError) {
            self.asks(When::IsRefused).await.unwrap();
        }
    }

    /// Lets nobody in.
    struct Closed;

    impl Extension for Closed {}

    #[async_trait]
    impl Interceptor for Closed {
        async fn intercept_head(&self, _: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            Err(ConnectError::permission_denied("It is closed."))
        }
    }

    /// Or the neighbour would work on for somebody who has gone, and whoever is refused would wait for it.
    #[tokio::test]
    async fn a_neighbour_that_an_extension_asks_has_no_longer_than_whoever_calls() {
        let asked = async |way: &'static str, over_it: Says, when| {
            let slow = Slow::default();
            let inside = slow.start().await;
            let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], ignores()).unwrap();
            let there = format!("http://{}", inside.address).parse().unwrap();
            let neighbour = over_it(program.at(there).unwrap()).unwrap();
            let asks = AsksAbout(neighbour.client(BooksServiceClient::new), when);
            let mut extensions: Vec<Arc<dyn Extension>> = vec![Arc::new(asks)];
            let status = match when {
                When::Comes => 200,
                When::IsRefused => {
                    extensions.push(Arc::new(Closed));
                    403
                }
            };
            let running = Running::start_with(extensions).await;
            for over in [Over::Connect, MCP] {
                let call = running.ask(over, GET_BOOK, "good");
                let answer = call.header("connect-timeout-ms", "20000").send().await;
                assert_eq!(
                    answer.unwrap().status(),
                    status,
                    "{way}, {over:?}, {when:?}"
                );
                // The time began when the call came. Reckoned from here, no busy machine makes it longer.
                let until = slow.0.until.lock().unwrap().take().unwrap();
                let has = until.saturating_duration_since(Instant::now());
                let is_so = has <= Duration::from_secs(20);
                assert!(is_so, "{way}, {over:?}, {when:?}: {has:?}");
            }
        };
        let mut ways = JoinSet::new();
        for (way, over_it) in ELSEWHERE {
            for when in [When::Comes, When::IsRefused] {
                ways.spawn(asked(way, over_it, when));
            }
        }
        ways.join_all().await;
    }

    /// What an extension asks a neighbour before the work has begun, or when the call goes no further, is asked
    /// for this call. It is not asked for the one that has made it from inside of the program, nor for none.
    #[tokio::test]
    async fn an_extension_asks_a_neighbour_for_the_call_that_it_sees() {
        /// Whose call it is, as the call says it.
        #[derive(Clone)]
        struct Whose(String);

        /// Writes down what goes out, and for whom.
        #[derive(Clone, Default)]
        struct Knows(Arc<Mutex<Vec<String>>>);

        #[async_trait]
        impl Interceptor for Knows {
            async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
                let whose = head.headers().get("whose").cloned();
                if let Some(whose) = whose {
                    let whose = Whose(whose.to_str().unwrap().to_owned());
                    head.extensions_mut().insert(whose);
                }
                Ok(())
            }
        }

        impl Extension for Knows {
            fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
                let whose = call.answered.get::<Whose>().map(|whose| &*whose.0);
                let (_, method) = call.method.rsplit_once('/').unwrap();
                let said = format!("{method} for {}", whose.unwrap_or("nobody"));
                self.0.lock().unwrap().push(said);
                None
            }
        }

        /// Asks the books before somebody takes a copy, and again when nobody may.
        struct Asks(Arc<OnceLock<BooksServiceClient<Neighbour>>>);

        impl Asks {
            async fn asks(&self, head: &RequestHead<'_>) -> Result<(), ConnectError> {
                if head.path() == TAKE_COPY {
                    let asked = FindBooksRequest::default();
                    self.0.get().unwrap().find_books(asked).await?;
                }
                Ok(())
            }
        }

        #[async_trait]
        impl Interceptor for Asks {
            async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
                self.asks(head).await
            }
        }

        #[async_trait]
        impl Extension for Asks {
            async fn refused(&self, head: &RequestHead<'_>, _: &ConnectError) {
                self.asks(head).await.unwrap();
            }
        }

        /// Refuses a copy to some.
        struct Closes;
        impl Extension for Closes {}
        #[async_trait]
        impl Interceptor for Closes {
            async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
                let whose = head.extensions().get::<Whose>();
                let is_open =
                    head.path() != TAKE_COPY || whose.is_none_or(|whose| whose.0 != "ben");
                is_open
                    .then_some(())
                    .ok_or_else(|| ConnectError::permission_denied("It is closed."))
            }
        }

        let (knows, books, copies) = (Knows::default(), Arc::default(), OnceLock::new());
        let asks = Asks(Arc::clone(&books));
        let extensions: Vec<Arc<dyn Extension>> =
            vec![Arc::new(knows.clone()), Arc::new(asks), Arc::new(Closes)];
        let running = Running::start_as(extensions, |program| {
            let shelf = program.component(Arc::new(Logic).register(Router::new()))?;
            let shelf = program.nearby(&shelf).client(BooksServiceClient::new);
            assert!(books.set(shelf.clone()).is_ok());
            let desk = CopiesServiceExt::register(Arc::new(Looks(shelf)), Router::new());
            let desk = program.component(desk)?;
            let way = program.nearby(&desk).client(CopiesServiceClient::new);
            assert!(copies.set(way).is_ok());
            Ok(desk)
        });
        let running = running.await;
        for (whose, expected) in [
            ("anna", &["FindBooks for anna", "GetBook for anna"][..]),
            ("ben", &["FindBooks for ben", "FindBooks for ben"]),
        ] {
            for over in [Over::Connect, MCP] {
                let call = running
                    .ask(over, TAKE_COPY, "a-book")
                    .header("whose", whose);
                call.send().await.unwrap();
                let seen = std::mem::take(&mut *knows.0.lock().unwrap());
                assert_eq!(seen, expected, "{over:?}");
            }
            let asked = TakeCopyRequest::default().with_id("a-book");
            let by = CallOptions::default().with_header("whose", whose);
            let call = copies.get().unwrap().take_copy_with_options(asked, by);
            let called = unisono::knowing(Whose("clara".to_owned()), call).await;
            assert_eq!(called.is_ok(), whose == "anna");
            let seen = std::mem::take(&mut *knows.0.lock().unwrap());
            assert_eq!(seen[0], "TakeCopy for clara");
            assert_eq!(seen[1..], *expected, "from inside");
        }
    }

    /// What an extension has taken of the time is gone: for the work, and for what is still to come of
    /// a call.
    #[tokio::test]
    async fn behind_the_head_a_call_has_the_rest_of_its_time() {
        for (over, at_mcp) in PROTOCOLS
            .map(|over| (over, false))
            .into_iter()
            .chain([(MCP, true)])
        {
            patiently(&format!("{over:?} {at_mcp}"), async |times| {
                let slow = Slow::default();
                let time = Duration::from_millis(600) * times;
                let waits: Arc<dyn Extension> = Arc::new(Waits { at_mcp, time });
                let running = slow.start_behind(vec![waits], as_it_is).await;
                let begun = Instant::now();
                let (after, said) = ends_after(&running, over, times).await;
                assert!(
                    said.contains("deadline_exceeded"),
                    "{over:?} {at_mcp}: {said}"
                );
                is_in_time(after, 900 * times)?;
                let until = *slow.0.until.lock().unwrap();
                let until = until.ok_or("the work never begins in time")?;
                let has = until.saturating_duration_since(begun);
                is_in_time(has, 900 * times)
            })
            .await;
        }
        patiently("a call that does not arrive", async |times| {
            let waits = Waits {
                at_mcp: false,
                time: Duration::from_millis(600) * times,
            };
            let running = Running::start_with(vec![Arc::new(waits)]).await;
            let begun = Instant::now();
            let form = format!("application/json\r\nconnect-timeout-ms: {}", 900 * times);
            let mut call = running.begin_to_send_as("POST", GET_BOOK, &form).await;
            let mut said = [0; 1000];
            let length = call.read(&mut said).await.unwrap();
            let after = begun.elapsed();
            let said = String::from_utf8_lossy(&said[..length]);
            assert!(said.contains("deadline_exceeded"), "{said}");
            is_in_time(after, 900 * times)
        })
        .await;
    }

    #[tokio::test]
    async fn the_program_ends_though_work_does_not() {
        let finishes = |seconds| {
            // The work itself has an end too.
            let program = call_takes(300, 300);
            move |one: Program| program(one).with_time_to_finish(Duration::from_secs(seconds))
        };
        let mut programs = Vec::new();
        for (seconds, is_said) in [(0, true), (5, true), (20, false), (200, true)] {
            let slow = Slow::default();
            let running = if is_said {
                slow.start_set(finishes(seconds)).await
            } else {
                slow.start().await
            };
            let call = running.call(MCP, TAKE_COPY, "for-ever");
            slow.0.begun.notified().await;
            call.abort();
            programs.push((slow, running, seconds));
        }
        sleep(Duration::from_millis(50)).await;
        let mut ends = Vec::new();
        for (slow, running, seconds) in programs {
            running.stop.send(()).unwrap();
            ends.push((slow, running.ends, seconds));
        }
        sleep(Duration::from_millis(50)).await;
        for (_, ends, seconds) in &ends {
            assert_eq!(ends.is_finished(), *seconds == 0, "{seconds}");
        }
        time::pause();
        let begun = time::Instant::now();
        for (_, ends, seconds) in ends {
            ends.await.unwrap().expect("a good end");
            is_about(begun.elapsed(), seconds, "the end");
        }
    }

    /// Whoever only stays connected is no call, however short the time is, and neither is whoever does
    /// not take their answer.
    #[tokio::test]
    async fn the_log_says_that_calls_did_not_finish_only_when_there_were_some() {
        let this = "the_log_says_that_calls_did_not_finish_only_when_there_were_some";
        let Some(said) = said_by(this) else {
            let finishes =
                |program: Program| program.with_time_to_finish(Duration::from_millis(50));
            for path in ["/here", "/much"] {
                let much = axum::routing::post(async || "x".repeat(MUCH));
                let here = axum::routing::post(async || ());
                let routes = axum::Router::new().route("/much", much);
                let routes = routes.route("/here", here);
                let running = Running::start_set_beside(finishes, routes).await;
                let mut one = Keeps::come(&running).await;
                one.ask(path, "a").await;
                one.hears().await;
                running.stop.send(()).unwrap();
                running.ends.await.unwrap().expect("a good end");
            }
            for has_gone in [false, true] {
                let slow = Slow::default();
                let running = slow.start_set(finishes).await;
                let input = json!({ "id": "for-ever" }).to_string();
                let call = tokio::spawn(running.post(TAKE_COPY, input).send());
                slow.0.begun.notified().await;
                if has_gone {
                    call.abort();
                }
                running.stop.send(()).unwrap();
                running.ends.await.unwrap().expect("a good end");
            }
            return;
        };
        let lines = lines_of(&said).map(|line| line["message"].as_str().unwrap().to_owned());
        let [begins, stops, not_all] = [
            "the program answers",
            "the program stops",
            "calls did not finish in time",
        ];
        let mut expected = [begins, stops].repeat(2);
        expected.extend([begins, stops, not_all].repeat(2));
        assert_eq!(lines.collect::<Vec<_>>(), expected, "{said}");
    }

    #[tokio::test]
    async fn the_program_waits_for_an_answer_that_takes_a_while() {
        for over in PROTOCOLS {
            let slow = Slow::default();
            let running = slow.start().await;
            let call = running.call(over, GET_BOOK, "five-seconds");
            slow.0.begun.notified().await;
            running.stop.send(()).unwrap();
            time::pause();
            running.ends.await.unwrap().expect("a good end");
            call.await.expect("an answer");
            assert_eq!(slow.0.counts(), (1, 0), "{over:?}");
            time::resume();
        }
    }

    /// How a caller begins over HTTP/2, before the first call.
    const GREETING: &str = "PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0";

    /// One each who says nothing, half of the head of a call, and no more than the greeting of HTTP/2.
    async fn come_without_a_call(running: &Running) -> JoinSet<&'static str> {
        let mut there = JoinSet::new();
        for says in ["", "GET /health/live HTTP/1.1\r\nhost: x\r\n", GREETING] {
            let mut one = TcpStream::connect(running.address).await.unwrap();
            one.write_all(says.as_bytes()).await.unwrap();
            there.spawn(async move {
                // It may be ended with an error too.
                let _ = one.read_to_end(&mut Vec::new()).await;
                says
            });
        }
        sleep(Duration::from_millis(200)).await;
        there
    }

    /// Greets as HTTP/2 does and answers the program that it is still there, until it is told to go.
    async fn stay_until_told_to_go(mut connection: TcpStream) -> &'static str {
        const PING: u8 = 6;
        const GO_AWAY: u8 = 7;
        connection.write_all(GREETING.as_bytes()).await.unwrap();
        loop {
            let mut head = [0; 9];
            connection.read_exact(&mut head).await.unwrap();
            let [_, _, length, kind, flags, ..] = head;
            let mut said = vec![0; length.into()];
            connection.read_exact(&mut said).await.unwrap();
            match kind {
                GO_AWAY => return "stays until it is told to go",
                PING if flags == 0 => {
                    head[4] = 1;
                    let answer = [&head[..], &said].concat();
                    connection.write_all(&answer).await.unwrap();
                }
                _ => {}
            }
        }
    }

    /// What those said whose connections have ended since the last time.
    fn who_has_gone(there: &mut JoinSet<&'static str>) -> Vec<&'static str> {
        iter::from_fn(|| there.try_join_next().map(Result::unwrap)).collect()
    }

    /// Those who come without a call, and one between two calls.
    #[tokio::test]
    async fn a_connection_without_a_call_is_let_go() {
        let here = || axum::Router::new().route("/here", axum::routing::post(async || ()));
        let short = |program: Program| program.with_time_to_rest(Duration::from_secs(10));
        for (running, seconds) in [
            (Running::start_beside(here()).await, 100),
            (Running::start_set_beside(short, here()).await, 10),
        ] {
            let mut there = come_without_a_call(&running).await;
            let polite = TcpStream::connect(running.address).await.unwrap();
            there.spawn(stay_until_told_to_go(polite));
            let mut keeps = Keeps::come(&running).await;
            keeps.ask("/here", "a").await;
            keeps.hears().await;
            time::pause();
            sleep(Duration::from_secs(seconds - 5)).await;
            // The network does not go faster than usual.
            time::resume();
            assert!(!keeps.is_let_go().await, "{seconds}: too early");
            let early = who_has_gone(&mut there);
            assert!(
                early.iter().all(|&says| says == GREETING),
                "{seconds}: too early: {early:?}"
            );
            time::pause();
            sleep(Duration::from_secs(seconds + 10)).await;
            time::resume();
            assert!(keeps.is_let_go().await, "{seconds}: too late");
            // Whoever does not answer over HTTP/2 does not hear either that they should go.
            let gone = who_has_gone(&mut there);
            let gone = gone.iter().filter(|&&says| says != GREETING);
            assert_eq!(gone.count(), 3, "{seconds}: too late");
            time::pause();
            sleep(Duration::from_mins(1)).await;
            time::resume();
            sleep(Duration::from_millis(100)).await;
            who_has_gone(&mut there);
            assert_eq!(there.len(), 0, "{seconds}: too late");
        }
    }

    #[tokio::test]
    async fn the_program_says_how_long_a_connection_may_rest() {
        let here = axum::Router::new().route("/here", axum::routing::post(async || ()));
        let long = |program: Program| program.with_time_to_rest(Duration::from_hours(1));
        let running = Running::start_set_beside(long, here).await;
        let mut there = come_without_a_call(&running).await;
        let mut stays = Keeps::come(&running).await;
        // Only over HTTP/2 the program can ask whether anybody is there. The others go after their hour.
        for gone in [1, 2] {
            stays.ask("/here", "a").await;
            stays.hears().await;
            time::pause();
            sleep(Duration::from_mins(40)).await;
            time::resume();
            assert!(!stays.is_let_go().await);
            assert_eq!(who_has_gone(&mut there).len(), gone);
        }
    }

    /// Whoever wants none of them says the largest that there is.
    #[tokio::test]
    async fn no_time_and_no_size_is_too_large() {
        let slow = Slow::default();
        let running = slow.start_set(|program| {
            let program = program.with_time_for_a_call(Duration::MAX, Duration::MAX);
            let program = program.unwrap().with_time_to_wait(Duration::MAX);
            let program = program.with_time_to_finish(Duration::MAX);
            let program = program.with_time_to_rest(Duration::MAX);
            let program = program.with_largest_message(usize::MAX);
            at_once(1)(program.with_largest_message_over_mcp(usize::MAX))
        });
        let running = running.await;
        for over in PROTOCOLS {
            for path in [GET_BOOK, TAKE_COPY] {
                running.call(over, path, "a-book").await.unwrap();
            }
        }
        let last = running.call(Over::Connect, TAKE_COPY, "a-book");
        slow.0.begun.notified().await;
        for over in [Over::Connect, MCP] {
            let waits = running.ask(over, GET_BOOK, "a-book");
            let waits = waits.header("connect-timeout-ms", "50").send().await;
            let said = waits.unwrap().text().await.unwrap();
            assert!(said.contains("deadline_exceeded"), "{over:?}: {said}");
        }
        running.stop.send(()).unwrap();
        running.ends.await.unwrap().expect("a good end");
        last.await.unwrap();
    }

    #[tokio::test]
    async fn a_connection_stays_while_the_program_is_at_work() {
        let works = || async { sleep(Duration::from_mins(5)).await };
        let works = axum::Router::new().route("/works", axum::routing::post(works));
        let running = Running::start_beside(works).await;
        let call = tokio::spawn(running.post("/works", "{}".to_owned()).send());
        sleep(Duration::from_millis(100)).await;
        time::pause();
        assert_eq!(call.await.unwrap().unwrap().status(), 200);
    }

    /// Whoever takes it slowly would not know what has become of their call.
    #[tokio::test]
    async fn an_answer_that_is_on_its_way_arrives_whole_though_the_program_stops() {
        let much = || async { "x".repeat(MUCH) };
        let much = axum::Router::new().route("/much", axum::routing::get(much));
        let running = Running::start_beside(much).await;
        let mut call = TcpStream::connect(running.address).await.unwrap();
        let head = b"GET /much HTTP/1.1\r\nhost: x\r\n\r\n";
        call.write_all(head).await.unwrap();
        sleep(Duration::from_millis(100)).await;
        running.stop.send(()).unwrap();
        let (mut part, mut arrived) = (vec![0; 1 << 20], 0);
        for _ in 0..12 {
            sleep(Duration::from_millis(200)).await;
            arrived += call.read_exact(&mut part).await.expect("the next part");
        }
        assert!(TAKES_ALL || !running.ends.is_finished(), "it waits");
        arrived += call.read_to_end(&mut Vec::new()).await.expect("the rest");
        assert!(arrived > MUCH, "{arrived}");
        running.ends.await.unwrap().expect("a good end");
    }

    /// It has left the program, so nothing is at work on its connection any more.
    #[tokio::test]
    async fn an_answer_that_is_taken_slowly_has_the_time_for_a_call() {
        for (seconds, arrives) in [(50, true), (70, TAKES_ALL)] {
            let much = || async { "x".repeat(MUCH) };
            let much = axum::Router::new().route("/much", axum::routing::get(much));
            let short = |program: Program| program.with_time_to_rest(Duration::from_secs(1));
            let running = Running::start_set_beside(short, much).await;
            let mut call = TcpStream::connect(running.address).await.unwrap();
            let head = b"GET /much HTTP/1.1\r\nhost: x\r\n\r\n";
            call.write_all(head).await.unwrap();
            call.read_exact(&mut [0; 4096]).await.unwrap();
            time::pause();
            sleep(Duration::from_secs(seconds)).await;
            time::resume();
            let mut rest = Vec::new();
            let _ = call.read_to_end(&mut rest).await;
            assert_eq!(
                rest.len() > MUCH - 4096,
                arrives,
                "{seconds}: {}",
                rest.len()
            );
        }
    }

    /// A caller who keeps the connection for the next call.
    struct Keeps(TcpStream);

    impl Keeps {
        async fn come(running: &Running) -> Self {
            Self(TcpStream::connect(running.address).await.unwrap())
        }

        async fn ask(&mut self, path: &str, id: &str) {
            let input = json!({ "id": id }).to_string();
            let length = input.len();
            let call = format!(
                "POST {path} HTTP/1.1\r\nhost: library.test\r\ncontent-type: application/json\r\n\
                 content-length: {length}\r\n\r\n{input}"
            );
            self.0.write_all(call.as_bytes()).await.unwrap();
        }

        /// The answer has to come, and it is a good one.
        async fn hears(&mut self) {
            let mut answer = [0; 4096];
            let read = time::timeout(Duration::from_mins(1), self.0.read(&mut answer));
            let length = read.await.expect("an answer").unwrap();
            let said = String::from_utf8_lossy(&answer[..length]).into_owned();
            assert!(said.starts_with("HTTP/1.1 200 "), "{said}");
            sleep(Duration::from_millis(20)).await;
        }

        async fn is_let_go(&mut self) -> bool {
            let read = async { self.0.read(&mut [0; 4096]).await };
            let read = time::timeout(Duration::from_millis(100), read).await;
            read.is_ok_and(|read| matches!(read, Ok(0) | Err(_)))
        }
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
        let (slow, follows) = (Slow::default(), Follows::default());
        let running = slow.start_behind(vec![Arc::new(follows.clone())], at_once(1));
        let running = running.await;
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
        let mut seen = follows.seen().await;
        seen.sort();
        assert_eq!(
            seen,
            [
                format!("{GET_BOOK} unavailable"),
                "/mcp unavailable".to_owned()
            ]
        );
    }

    #[tokio::test]
    async fn the_program_says_how_long_a_call_waits_for_its_place() {
        let (mut calls, mut all) = (Vec::new(), Vec::new());
        for (is_said, seconds) in [(true, 0), (false, 10), (true, 60)] {
            let slow = Slow::default();
            let waits = |program: Program| {
                let program = at_once(1)(call_takes(300, 300)(program));
                if is_said {
                    program.with_time_to_wait(Duration::from_secs(seconds))
                } else {
                    program
                }
            };
            let running = slow.start_set(waits).await;
            // Whoever finds a free one has nothing to wait for.
            running.call(MCP, GET_BOOK, "a-book").await.unwrap();
            slow.0.begun.notified().await;
            let holds = running.call(Over::Connect, TAKE_COPY, "for-ever");
            slow.0.begun.notified().await;
            for over in [Over::Connect, MCP] {
                let call = tokio::spawn(running.ask(over, GET_BOOK, "a-book").send());
                calls.push((format!("{over:?}, {seconds}"), seconds, call));
            }
            all.push((holds, running));
        }
        sleep(Duration::from_millis(200)).await;
        time::pause();
        let begun = time::Instant::now();
        for (which, seconds, call) in calls {
            assert!(seconds > 0 || call.is_finished(), "{which}");
            let answer = call.await.unwrap().unwrap();
            assert_eq!(answer.status(), 503, "{which}");
            is_about(begun.elapsed(), seconds, &which);
        }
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
            let (slow, follows) = (Slow::default(), Follows::default());
            let running = slow.start_behind(vec![Arc::new(follows.clone())], at_once(1));
            let running = running.await;
            let first = running.call(Over::Connect, TAKE_COPY, "until-let-go");
            slow.0.begun.notified().await;
            follows.begun.notified().await;
            let second = running.call(over, TAKE_COPY, "a-book");
            follows.begun.notified().await;
            sleep(Duration::from_millis(100)).await;
            second.abort();
            // There is a place only when the program has heard that nobody waits for it any more.
            let path = if matches!(over, Over::Mcp(_)) {
                "/mcp"
            } else {
                TAKE_COPY
            };
            let gone = format!("{path} stopped canceled");
            assert_eq!(follows.seen().await, [gone], "{over:?}");
            slow.0.goes.notify_one();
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
            let first = running.call(Over::Connect, TAKE_COPY, "until-let-go");
            slow.0.begun.notified().await;
            let hurried = running.ask(over, path, "a-book");
            let hurried = hurried.header("connect-timeout-ms", "100").send();
            let said: Value = hurried.await.unwrap().json().await.unwrap();
            // The first still has its place, so this one did not wait longer than its caller.
            assert_eq!(said["code"], "deadline_exceeded", "{over:?} {path}");
            // The extensions that had let it in have heard of it.
            let seen = running.sees.0.lock().unwrap().clone();
            assert_eq!(seen, [Some(ErrorCode::DeadlineExceeded)], "{over:?} {path}");
            slow.0.goes.notify_one();
            first.await.unwrap();
            sleep(Duration::from_millis(400)).await;
            assert_eq!(slow.0.counts(), (1, 0), "{over:?} {path}");
        }
    }

    /// The extensions had let it in, so they hear of it although there was a place.
    #[tokio::test]
    async fn a_call_whose_time_is_over_before_its_work_is_told_to_the_extensions() {
        /// Lets the time of an agent go by, and nobody can break it off: it does not wait but works.
        struct Dawdles;

        impl Extension for Dawdles {}

        #[async_trait]
        impl Interceptor for Dawdles {
            async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
                if head.extensions().get::<Open>().is_some() {
                    thread::sleep(Duration::from_millis(100));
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
        let mut ways = JoinSet::new();
        for over in [Over::Connect, MCP] {
            ways.spawn(async move {
                let slow = Slow::default();
                let running = slow.start_set(at_once(1)).await;
                let first = running.call(Over::Connect, TAKE_COPY, "two-seconds");
                slow.0.begun.notified().await;
                let begun = time::Instant::now();
                let read = running.ask(over, GET_BOOK, "for-ever");
                let read = read.header("connect-timeout-ms", "3000").send();
                let said = read.await.unwrap().text().await.unwrap();
                let took = begun.elapsed();
                assert!(said.contains("deadline_exceeded"), "{over:?}: {said}");
                // Anew it would be five seconds. A busy machine is late too, but not by so much.
                assert!(took < Duration::from_secs(4), "{over:?}: {took:?}");
                first.await.unwrap();
                // It had its place, and was not only waiting for it.
                assert_eq!(slow.0.counts(), (1, 1), "{over:?}");
            });
        }
        while let Some(way) = ways.join_next().await {
            way.unwrap();
        }
    }

    /// Asks the neighbour in tasks of its own: for a book, and for a copy when somebody looks for
    /// `later`. Otherwise it waits for the copy itself.
    struct AsksBeside {
        books: BooksServiceClient<Neighbour>,
        copies: CopiesServiceClient<Neighbour>,
    }

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing, and some of them wait for nothing"
    )]
    impl BooksService for AsksBeside {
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

        async fn list_returned_books(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ListReturnedBooksRequest>,
        ) -> ServiceResult<ListReturnedBooksResponse> {
            Response::ok(ListReturnedBooksResponse::default())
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
        let lines = lines_of(&said).filter(|line| line["message"] == "stopped");
        let lines: Vec<_> = lines.collect();
        let codes: Vec<_> = lines.iter().map(|line| &line["code"]).collect();
        assert_eq!(codes, ["canceled", "deadline_exceeded"], "{said}");
        for line in lines {
            assert_eq!(line["spans"][0]["method"], GET_BOOK, "{said}");
        }
    }

    /// Follows every call, and writes down each that has ended: which, and how. Of an error it keeps
    /// the text too.
    #[derive(Clone, Default)]
    struct Follows {
        ended: Arc<Mutex<Vec<String>>>,
        texts: Arc<Mutex<Vec<String>>>,
        /// Each call that came, or went out.
        begun: Arc<Notify>,
    }

    impl Follows {
        fn begin(&self, which: String) -> Box<dyn Follow> {
            struct One(String, Follows);
            impl Follow for One {
                fn ended(self: Box<Self>, how: End<'_>) {
                    if let End::Failed(error) = how {
                        let text = error.message.clone().unwrap_or_default();
                        self.1.texts.lock().unwrap().push(text);
                    }
                    let how = match how {
                        End::Stopped(code) => format!("stopped {}", code.as_str()),
                        how => how.code().map_or("ok", |code| code.as_str()).to_owned(),
                    };
                    let which = format!("{} {how}", self.0);
                    self.1.ended.lock().unwrap().push(which);
                }
            }
            self.begun.notify_one();
            Box::new(One(which, self.clone()))
        }

        /// What has ended by now. An answer may be there a moment before it.
        async fn seen(&self) -> Vec<String> {
            for _ in 0..500 {
                if !self.ended.lock().unwrap().is_empty() {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
            sleep(Duration::from_millis(20)).await;
            std::mem::take(&mut *self.ended.lock().unwrap())
        }
    }

    impl Extension for Follows {
        fn follow(&self, head: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
            let is_known = head.extensions().get::<Arc<Method>>().is_some();
            let is_mcp = head.extensions().get::<Open>().is_some();
            assert!(is_known != is_mcp, "{}", head.path());
            Some(self.begin(head.path().to_owned()))
        }

        fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
            let port = call
                .address
                .map_or(0, |address| address.port_u16().unwrap());
            Some(self.begin(format!("{port} {}", call.method)))
        }
    }

    impl Interceptor for Follows {}

    /// The same steps, of a tool also that of the address of MCP.
    fn steps(over: Over, method: &str, how: &str) -> Vec<String> {
        let mut steps = vec![format!("{method} {how}")];
        if matches!(over, Over::Mcp(_)) {
            // An error of a tool is a good answer of MCP.
            steps.push("/mcp ok".to_owned());
        }
        steps
    }

    /// Whoever looks for a call has to find it, also one that never came to its method.
    #[tokio::test]
    async fn a_call_is_followed_to_its_end_whatever_ends_it() {
        let (follows, slow) = (Follows::default(), Slow::default());
        let logic = slow.clone();
        let extensions: Vec<Arc<dyn Extension>> = vec![Arc::new(follows.clone())];
        let running = Running::start_as(extensions, move |program| {
            let logic = Arc::new(logic);
            let services = BooksServiceExt::register(Arc::clone(&logic), Router::new());
            program.component(CopiesServiceExt::register(logic, services))
        });
        let running = running.await;
        for over in PROTOCOLS {
            running.call(over, GET_BOOK, "a-book").await.unwrap();
            assert_eq!(
                follows.seen().await,
                steps(over, GET_BOOK, "ok"),
                "{over:?}"
            );
            slow.0.begun.notified().await;

            // The input breaks the contract.
            drop(running.call(over, GET_BOOK, "").await);
            let seen = follows.seen().await;
            assert_eq!(seen, steps(over, GET_BOOK, "invalid_argument"), "{over:?}");

            // Of a read nothing is left when its caller leaves.
            let call = running.call(over, GET_BOOK, "a-book");
            slow.0.begun.notified().await;
            call.abort();
            let mut stopped = steps(over, GET_BOOK, "stopped canceled");
            if let Some(mcp) = stopped.get_mut(1) {
                *mcp = "/mcp stopped canceled".to_owned();
            }
            let mut seen = follows.seen().await;
            seen.sort_by_key(|one| one.starts_with("/mcp"));
            assert_eq!(seen, stopped, "{over:?}");

            // A change is carried to its end, and is told as it ends.
            let call = running.call(over, TAKE_COPY, "a-book");
            slow.0.begun.notified().await;
            call.abort();
            sleep(Duration::from_millis(400)).await;
            let mut seen = follows.seen().await;
            seen.retain(|one| !one.starts_with("/mcp"));
            assert_eq!(seen, [format!("{TAKE_COPY} ok")], "{over:?}");
        }
        // Whoever gives up is told so, while the change goes on.
        let hurried = running.ask(Over::Connect, TAKE_COPY, "a-book");
        let hurried = hurried.header("connect-timeout-ms", "50").send();
        assert_eq!(hurried.await.unwrap().status(), 504);
        assert_eq!(follows.seen().await, [format!("{TAKE_COPY} ok")]);
        let hurried = running.ask(Over::Connect, GET_BOOK, "a-book");
        let hurried = hurried.header("connect-timeout-ms", "50").send();
        assert_eq!(hurried.await.unwrap().status(), 504);
        let late = format!("{GET_BOOK} stopped deadline_exceeded");
        assert_eq!(follows.seen().await, [late]);
    }

    /// connect-rust refuses these by itself, or nobody does.
    #[tokio::test]
    async fn a_call_is_followed_that_never_came_to_its_method() {
        let follows = Follows::default();
        let extensions: Vec<Arc<dyn Extension>> = vec![Arc::new(follows.clone())];
        let running = Running::start_with(extensions).await;
        let unreadable = |form: &str, body: &'static [u8]| {
            let call = running.post(GET_BOOK, String::new()).body(body);
            let mut call = call.build().unwrap();
            let headers = call.headers_mut();
            headers.insert("content-type", form.parse().unwrap());
            reqwest::Client::new().execute(call)
        };
        // Five bytes say how long a message of gRPC is, and this one is nothing of proto.
        for (form, body, how) in [
            ("application/json", &b"["[..], "invalid_argument"),
            ("application/proto", b"\xff", "invalid_argument"),
            (
                "application/grpc+proto",
                b"\0\0\0\0\x01\xff",
                "invalid_argument",
            ),
            (
                "application/grpc-web+proto",
                b"\0\0\0\0\x01\xff",
                "invalid_argument",
            ),
            ("text/plain", b"", "invalid_argument"),
        ] {
            unreadable(form, body).await.unwrap();
            assert_eq!(
                follows.seen().await,
                [format!("{GET_BOOK} {how}")],
                "{form}"
            );
        }
        for path in [GET_BOOK, "/mcp"] {
            let call = running.begin_to_send(path).await;
            sleep(Duration::from_millis(50)).await;
            drop(call);
            let seen = follows.seen().await;
            assert_eq!(seen, [format!("{path} stopped canceled")]);
        }
        // An agent asks whether the server has something to say by itself.
        let verb = |verb: reqwest::Method| {
            let url = format!("http://{}/mcp", running.address);
            let call = reqwest::Client::new().request(verb, url);
            call.header("accept", "text/event-stream").send()
        };
        assert_eq!(verb(reqwest::Method::GET).await.unwrap().status(), 405);
        assert_eq!(follows.seen().await, ["/mcp ok"]);
        let list = running.post("/mcp", "[".to_owned()).send().await.unwrap();
        assert!(list.status().is_client_error());
        assert_eq!(follows.seen().await, ["/mcp invalid_argument"]);
        // MCP has a status of its own for whoever has to sign in, and for a page of another site.
        let strange = running.ask(MCP, GET_BOOK, "strange").send();
        assert_eq!(strange.await.unwrap().status(), 401);
        let expected = [
            &format!("{GET_BOOK} unauthenticated"),
            "/mcp unauthenticated",
        ];
        assert_eq!(follows.seen().await, expected);
        let of_a_page = running.ask(MCP, GET_BOOK, "good");
        let of_a_page = of_a_page.header("origin", "http://elsewhere.test").send();
        assert_eq!(of_a_page.await.unwrap().status(), 403);
        assert_eq!(follows.seen().await, ["/mcp permission_denied"]);
    }

    /// Whoever calls has waited no longer than they said, and that is not the same as hanging up.
    #[tokio::test]
    async fn a_call_is_followed_whose_caller_waits_no_longer() {
        /// Takes longer than anybody waits, before it lets an agent in.
        struct Dawdles;
        impl Extension for Dawdles {}
        #[async_trait]
        impl Interceptor for Dawdles {
            async fn intercept_head(&self, _: &mut RequestHead<'_>) -> Result<(), ConnectError> {
                sleep(Duration::from_secs(5)).await;
                Ok(())
            }
        }

        let follows = Follows::default();
        let extensions: Vec<Arc<dyn Extension>> =
            vec![Arc::new(follows.clone()), Arc::new(Dawdles)];
        let running = Running::start_with(extensions).await;
        let hurried = running.ask(MCP, GET_BOOK, "good");
        let hurried = hurried.header("connect-timeout-ms", "50").send();
        assert_eq!(hurried.await.unwrap().status(), 504);
        assert_eq!(follows.seen().await, ["/mcp deadline_exceeded"]);

        // It never answers. A program would end the call by itself, now and then before the caller does. The
        // time is long enough for a machine that has much to do: what ends up to a twentieth of it too early
        // still ends in time.
        let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = silent.local_addr().unwrap();
        let follows = Follows::default();
        let asks = Running::start_as(vec![Arc::new(follows.clone())], |program| {
            let at = program.at(format!("http://{address}").parse().unwrap())?;
            let books = Asks(at.client(|transport, config| {
                let config = config.with_default_timeout(Duration::from_secs(1));
                BooksServiceClient::new(transport, config)
            }));
            program.component(Arc::new(books).register(Router::new()))
        });
        assert_eq!(asks.await.get_book("a-book").await.0, 504);
        let seen = follows.seen().await;
        let port = address.port();
        assert_eq!(
            seen[0],
            format!("{port} {GET_BOOK} stopped deadline_exceeded")
        );
    }

    /// An extension that breaks is a fault of the program and not of whoever calls.
    #[tokio::test]
    async fn a_call_is_followed_in_which_an_extension_breaks() {
        struct Breaks;
        impl Extension for Breaks {}
        #[async_trait]
        impl Interceptor for Breaks {
            async fn intercept_unary(
                &self,
                _: UnaryRequest,
                _: Next<'_>,
            ) -> Result<UnaryResponse, ConnectError> {
                panic!("it breaks");
            }
        }

        let (follows, slow) = (Follows::default(), Slow::default());
        let extensions: Vec<Arc<dyn Extension>> = vec![Arc::new(follows.clone()), Arc::new(Breaks)];
        let running = slow.start_behind(extensions, as_it_is).await;
        for (method, how) in [(GET_BOOK, "stopped internal"), (TAKE_COPY, "internal")] {
            drop(running.ask(Over::Connect, method, "a-book").send().await);
            assert_eq!(follows.seen().await, [format!("{method} {how}")]);
        }
    }

    /// What stands between two programs answers in its own way, or breaks off.
    #[tokio::test]
    async fn a_call_is_followed_whose_neighbour_does_not_answer_as_one() {
        for (answer, how) in [
            (
                "200 OK\r\ncontent-type: application/proto\r\ncontent-length: 9",
                "unavailable",
            ),
            ("400 Bad Request\r\ncontent-length: 1", "internal"),
            ("401 Unauthorized\r\ncontent-length: 1", "unauthenticated"),
            ("403 Forbidden\r\ncontent-length: 1", "permission_denied"),
            ("404 Not Found\r\ncontent-length: 1", "unimplemented"),
            ("502 Bad Gateway\r\ncontent-length: 1", "unavailable"),
            ("500 Internal Server Error\r\ncontent-length: 1", "unknown"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (mut call, _) = listener.accept().await.unwrap();
                let mut asked = [0; 4096];
                assert_ne!(call.read(&mut asked).await.unwrap(), 0);
                let answer = format!("HTTP/1.1 {answer}\r\n\r\n<");
                call.write_all(answer.as_bytes()).await.unwrap();
            });
            let follows = Follows::default();
            let asks = Running::start_as(vec![Arc::new(follows.clone())], |program| {
                let at = program.at(format!("http://{address}").parse().unwrap())?;
                let books = Asks(at.client(BooksServiceClient::new));
                program.component(Arc::new(books).register(Router::new()))
            });
            let running = asks.await;
            running.get_book("a-book").await;
            let seen = follows.seen().await;
            assert_eq!(
                seen[0],
                format!("{} {GET_BOOK} {how}", address.port()),
                "{answer}"
            );
        }
    }

    #[tokio::test]
    async fn a_call_is_followed_that_an_extension_refuses() {
        let follows = Follows::default();
        let extensions: Vec<Arc<dyn Extension>> =
            vec![Arc::new(follows.clone()), Arc::new(Refuses)];
        let running = Running::start_with(extensions).await;
        for (over, at) in [
            (Over::Connect, GET_BOOK),
            (Over::Grpc, GET_BOOK),
            (Over::GrpcWeb, GET_BOOK),
            (MCP, "/mcp"),
        ] {
            running.call(over, GET_BOOK, "a-book").await.unwrap_err();
            let seen = follows.seen().await;
            assert_eq!(seen, [format!("{at} resource_exhausted")], "{over:?}");
            // It is the error of the extension itself, and not what the protocol has made of it.
            assert_eq!(*follows.texts.lock().unwrap(), ["Wait."], "{over:?}");
            follows.texts.lock().unwrap().clear();
        }
    }

    /// The one who asks follows its call out, and the neighbour the call that comes.
    #[tokio::test]
    async fn a_call_to_a_neighbour_is_followed_on_both_sides() {
        let (here, there) = (Follows::default(), Follows::default());
        let extensions =
            |follows: &Follows| -> Vec<Arc<dyn Extension>> { vec![Arc::new(follows.clone())] };
        let asks = |program: &Program, neighbour: Neighbour| {
            let books = Asks(neighbour.client(BooksServiceClient::new));
            program.component(Arc::new(books).register(Router::new()))
        };
        let books = Running::start_with(extensions(&there)).await;
        let port = books.address.port();
        let at =
            |program: &Program| program.at(format!("http://{}", books.address).parse().unwrap());
        let nearby = Running::start_as(extensions(&here), |program| {
            let logic = program.component(Arc::new(Logic).register(Router::new()))?;
            asks(program, program.nearby(&logic))
        });
        let mut programs = vec![("in memory", 0, nearby.await)];
        for (way, over) in ELSEWHERE {
            let program = Running::start_as(extensions(&here), |program| {
                asks(program, over(at(program)?)?)
            });
            programs.push((way, port, program.await));
        }
        for (way, port, program) in programs {
            let over = if way.contains("MCP") {
                MCP
            } else {
                Over::Connect
            };
            for (id, status, how) in [
                ("good", 200, "ok"),
                ("named-nowhere", 404, "not_found"),
                ("named-panic", 500, "internal"),
            ] {
                assert_eq!(program.get_book(id).await.0, status, "{way} {id}");
                let mut seen = here.seen().await;
                let last = seen.split_off(seen.len() - 2);
                let sent = format!("{port} {GET_BOOK} {how}");
                assert_eq!(last, [sent, format!("{GET_BOOK} {how}")], "{way} {id}");
                if port != 0 {
                    assert_eq!(seen, [""; 0]);
                    seen = there.seen().await;
                }
                assert_eq!(seen, steps(over, GET_BOOK, how), "{way} {id}");
            }
        }
    }

    /// What an extension gives to itself, and where it has come.
    #[derive(Clone, Default)]
    struct HandsOver(Arc<Mutex<Vec<(String, String)>>>);

    #[derive(Clone)]
    struct Word(String);

    impl HandsOver {
        fn note(&self, step: &str, known: &http::Extensions) {
            let word = known.get::<Word>().map(|word| word.0.clone());
            let noted = (step.to_owned(), word.unwrap_or_default());
            self.0.lock().unwrap().push(noted);
        }
    }

    #[async_trait]
    impl Extension for HandsOver {
        fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
            assert_eq!(call.nearby.is_some(), call.address.is_none());
            call.nearby.as_mut()?.insert(Word("a word".to_owned()));
            None
        }

        fn follow(&self, head: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
            // A message of MCP is no call of a method yet.
            let known = head.extensions();
            if known.get::<Arc<Method>>().is_some() {
                self.note("follow", known);
            }
            None
        }
    }

    #[async_trait]
    impl Interceptor for HandsOver {
        async fn intercept_unary(
            &self,
            request: UnaryRequest,
            next: Next<'_>,
        ) -> Result<UnaryResponse, ConnectError> {
            self.note("unary", request.ctx.extensions());
            next.run(request).await
        }
    }

    /// To a neighbour in another program the same call takes nothing along, and none that comes from outside
    /// has it.
    #[tokio::test]
    async fn an_extension_hands_over_to_itself_in_this_program_only() {
        let hands = HandsOver::default();
        let extensions = || -> Vec<Arc<dyn Extension>> { vec![Arc::new(hands.clone())] };
        let asks = |program: &Program, neighbour: Neighbour| {
            let books = Asks(neighbour.client(BooksServiceClient::new));
            program.component(Arc::new(books).register(Router::new()))
        };
        let books = Running::start_with(extensions()).await;
        let nearby = Running::start_as(extensions(), |program| {
            let logic = program.component(Arc::new(Logic).register(Router::new()))?;
            asks(program, program.nearby(&logic))
        });
        let mut programs = vec![("in memory", "a word", nearby.await)];
        for (way, over) in ELSEWHERE {
            let program = Running::start_as(extensions(), |program| {
                let at = program.at(format!("http://{}", books.address).parse().unwrap())?;
                asks(program, over(at)?)
            });
            programs.push((way, "", program.await));
        }
        for (way, word, program) in programs {
            assert_eq!(program.get_book("good").await.0, 200, "{way}");
            let seen = std::mem::take(&mut *hands.0.lock().unwrap());
            let seen: Vec<_> = seen.iter().map(|(step, word)| (&**step, &**word)).collect();
            let expected = [
                ("follow", ""),
                ("unary", ""),
                ("follow", word),
                ("unary", word),
            ];
            assert_eq!(seen, expected, "{way}");
        }
    }

    /// The program knows the contracts of its neighbours elsewhere too.
    #[test]
    fn an_extension_knows_which_methods_are_here() {
        #[derive(Clone, Default)]
        struct Knows(Arc<Mutex<Vec<Method>>>);
        impl Interceptor for Knows {}
        impl Extension for Knows {
            fn check(&self, method: &Method) -> Result<(), String> {
                self.0.lock().unwrap().push(method.clone());
                Ok(())
            }
        }

        let knows = Knows::default();
        let mut extensions = ignores();
        extensions.push(Arc::new(knows.clone()));
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions).unwrap();
        let here = || {
            let all = knows.0.lock().unwrap();
            let here = all.iter().filter(|method| method.is_here());
            here.map(|method| method.path.clone()).collect::<Vec<_>>()
        };
        assert_eq!(here(), [""; 0]);
        let taken = stand_in::<TakeCopy>(|_| Ok(TakeCopyResponse::default()));
        program.component(taken).unwrap();
        assert_eq!(here(), [TAKE_COPY]);
    }

    /// An agent names the chain in its message, and a gateway before the program may name another.
    #[tokio::test]
    async fn a_tool_belongs_to_the_chain_that_its_message_names() {
        /// Writes down where a call belongs, and what else has brought it.
        #[derive(Clone, Default)]
        struct Belongs(Arc<Mutex<Vec<[Option<String>; 2]>>>);
        impl Extension for Belongs {
            fn follow(&self, head: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
                if head.extensions().get::<Open>().is_none() {
                    let (trace, second) = log::Trace::of(head);
                    let belongs = [trace, second].map(|trace| Some(trace?.id));
                    self.0.lock().unwrap().push(belongs);
                }
                None
            }
        }
        impl Interceptor for Belongs {}

        let belongs = Belongs::default();
        let extensions: Vec<Arc<dyn Extension>> =
            vec![Arc::new(belongs.clone()), Arc::new(log::Calls::new())];
        let running = Running::start_with(extensions).await;
        let other = "b".repeat(32);
        let parent = |id: &str| format!("00-{id}-b7ad6b7169203331-01");
        let some = |id: &str| Some(id.to_owned());
        for (by_http, in_message, expected) in [
            (None, Some(&other), [some(&other), None]),
            (Some(NUMBER), None, [some(NUMBER), None]),
            (Some(NUMBER), Some(&NUMBER.to_owned()), [some(NUMBER), None]),
            (Some(NUMBER), Some(&other), [some(&other), some(NUMBER)]),
            (
                Some(NUMBER),
                Some(&"nothing".to_owned()),
                [some(NUMBER), None],
            ),
        ] {
            let mut call = running.ask(MCP, GET_BOOK, "good");
            if let Some(id) = by_http {
                call = call.header("traceparent", parent(id));
            }
            let mut call = call.build().unwrap();
            if let Some(id) = in_message {
                let body = call.body().unwrap().as_bytes().unwrap();
                let mut message: Value = serde_json::from_slice(body).unwrap();
                message["params"]["_meta"]["traceparent"] = json!(parent(id));
                *call.body_mut() = Some(message.to_string().into());
                call.headers_mut().remove("content-length");
            }
            let answer = reqwest::Client::new().execute(call).await.unwrap();
            assert_eq!(answer.status(), 200);
            let mut seen = std::mem::take(&mut *belongs.0.lock().unwrap());
            if by_http.is_none() {
                // The address of MCP has begun a chain of its own.
                let own = seen[0][1].take();
                assert_ne!(own, None);
            }
            assert_eq!(seen, [expected], "{by_http:?} {in_message:?}");
        }
    }
}
