//! What an agent gets to see: an extension leaves out what is not for whoever asks. No contract of the
//! example says who sees what, so the extensions here are written for it.

#[cfg(test)]
mod visible {
    use std::{
        future::pending,
        net::SocketAddr,
        sync::{Arc, Mutex, OnceLock},
        time::{Duration, Instant},
    };

    use books_api::{
        Book, BooksServiceClient, FindBooksRequest, FindBooksResponse, GetBookResponse,
        GetOrderResponse, ListOrderDecisionsRequest, ListOrderDecisionsResponse, Order,
        OrderBookResponse, OrderDecision, OrderState, OrdersServiceClient,
        books_service::{FindBooks, GetBook},
        orders_service::{GetOrder, ListOrderDecisions, OrderBook},
    };
    use buffa::{Message as _, MessageField};
    use buffa_descriptor::generated::descriptor::{FileDescriptorSet, MethodDescriptorProto};
    use buffa_types::google::protobuf::Timestamp;
    use connectrpc::{ConnectError, ErrorCode, Interceptor, RequestHead, Router, async_trait};
    use http::{Extensions, Uri, header::WWW_AUTHENTICATE};
    use serde_json::{Value, json};
    use tokio::{net::TcpListener, sync::Notify, time::timeout};
    use unisono::{
        Contract, End, Extension, Follow, InputCheck, Method, Neighbour, Open, Program,
        test_support::stand_in,
    };
    use unisono_auth::{
        Auth, Caller, Settings,
        test_support::{Issuer, Key, PERSON},
    };

    /// What an error says that no caller may read.
    const PRIVATE: &str = "somebody@example.test";

    const BOOKS: &str = "The books of the library";
    const ORDERS: &str = "The wishes for books";

    type Methods = Vec<Arc<Method>>;

    /// Carries out the options of the example by doing nothing.
    struct Ignores(&'static [&'static str]);

    impl Interceptor for Ignores {}

    #[async_trait]
    impl Extension for Ignores {
        fn options(&self) -> &'static [&'static str] {
            self.0
        }
    }

    /// The least that the contract needs behind these extensions.
    fn with_the_rest(mut extensions: Vec<Arc<dyn Extension>>) -> Vec<Arc<dyn Extension>> {
        let left: &[&str] = &[
            "library.journal.v1.journaled",
            "unisono.auth.v1.callers",
            "unisono.authz.v1.to_call",
            "unisono.authz.v1.to_see",
        ];
        extensions.push(Arc::new(Ignores(left)));
        extensions.push(Arc::new(InputCheck));
        extensions
    }

    fn name(method: &Method) -> &str {
        method.path.rsplit('/').next().unwrap_or_default()
    }

    /// Every method that an agent can hear of, and what it answers does not matter.
    fn all() -> Router {
        stand_in::<FindBooks>(|_| Ok(FindBooksResponse::default()))
            .merge(stand_in::<GetBook>(|_| Ok(GetBookResponse::default())))
            .merge(stand_in::<OrderBook>(|_| Ok(OrderBookResponse::default())))
            .merge(stand_in::<GetOrder>(|_| Ok(GetOrderResponse::default())))
            .merge(stand_in::<ListOrderDecisions>(|_| {
                Ok(ListOrderDecisionsResponse::default())
            }))
    }

    /// A program that runs as long as the test.
    struct Running(SocketAddr);

    impl Running {
        async fn start(extensions: Vec<Arc<dyn Extension>>, services: Router) -> Self {
            let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions);
            Self::open(&program.unwrap(), services).await
        }

        async fn open(program: &Program, services: Router) -> Self {
            let routes = program.open(&[program.component(services).unwrap()]);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let (program, routes) = (program.clone(), routes.unwrap());
            tokio::spawn(async move { program.serve(listener, routes, pending()).await });
            Self(address)
        }

        /// Sends a message of the newest MCP.
        fn asks(&self, method: &str, mut params: Value) -> reqwest::RequestBuilder {
            const VERSION: &str = "2026-07-28";
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": VERSION,
                "io.modelcontextprotocol/clientInfo": { "name": "a", "version": "0" },
                "io.modelcontextprotocol/clientCapabilities": {},
            });
            let call = self.sends(method, &params);
            let call = call.header("mcp-protocol-version", VERSION);
            let call = call.header("mcp-method", method);
            match params["name"].as_str() {
                Some(name) => call.header("mcp-name", name),
                None => call,
            }
        }

        /// Sends one as older agents do.
        fn sends(&self, method: &str, params: &Value) -> reqwest::RequestBuilder {
            let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
            let call = reqwest::Client::new().post(format!("http://{}/mcp", self.0));
            let call = call.header("content-type", "application/json");
            let call = call.header("accept", "application/json, text/event-stream");
            call.body(message.to_string())
        }

        fn greets(&self) -> reqwest::RequestBuilder {
            let params = json!({
                "protocolVersion": "2025-06-18",
                "clientInfo": { "name": "a", "version": "0" },
                "capabilities": {},
            });
            self.sends("initialize", &params)
        }

        /// The tools and the events that are shown with this token, and which services the program tells
        /// of: to a new agent, and the same to an older one.
        async fn shows(&self, token: &str) -> Shown {
            let answer = async |call: reqwest::RequestBuilder| {
                let call = if token.is_empty() {
                    call
                } else {
                    call.bearer_auth(token)
                };
                let answer = call.send().await.unwrap();
                let said: Value = answer.json().await.unwrap();
                assert!(said["result"].is_object(), "{said}");
                said["result"].clone()
            };
            let names = |all: &Value| -> Vec<String> {
                let all = all.as_array().unwrap().iter();
                all.map(|one| one["name"].as_str().unwrap().to_owned())
                    .collect()
            };
            let about = |said: &Value| {
                let words = said["instructions"].as_str().unwrap_or_default();
                let told = [BOOKS, ORDERS].into_iter();
                let told: Vec<_> = told.filter(|service| words.contains(service)).collect();
                assert_eq!(
                    told.is_empty(),
                    said.get("instructions").is_none(),
                    "{said}"
                );
                told
            };
            let list = answer(self.asks("tools/list", json!({}))).await;
            assert_eq!(list["cacheScope"], "private", "nobody else gets to see it");
            let discovered = about(&answer(self.asks("server/discover", json!({}))).await);
            assert_eq!(
                discovered,
                about(&answer(self.greets()).await),
                "an older agent"
            );
            let older = answer(self.sends("tools/list", &json!({}))).await;
            assert_eq!(
                names(&older["tools"]),
                names(&list["tools"]),
                "an older agent"
            );
            let events = answer(self.asks("events/list", json!({}))).await;
            Shown {
                tools: names(&list["tools"]).join(" "),
                events: names(&events["events"]).join(" "),
                about: discovered,
            }
        }
    }

    /// What an agent gets to see.
    #[derive(Debug, PartialEq)]
    struct Shown {
        tools: String,
        events: String,
        about: Vec<&'static str>,
    }

    fn shown(tools: &str, events: &str, about: &[&'static str]) -> Shown {
        Shown {
            tools: tools.to_owned(),
            events: events.to_owned(),
            about: about.to_vec(),
        }
    }

    /// Who may call a method, and who sees that it is there, stands in the token.
    struct Rights;

    impl Rights {
        fn has(of: &Extensions, right: &str, method: &Method) -> bool {
            let caller = of.get::<Caller>();
            let said = caller.and_then(|caller| caller.claims.get(right)?.as_array());
            said.is_some_and(|names| names.contains(&json!(name(method))))
        }
    }

    #[async_trait]
    impl Interceptor for Rights {
        async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            let known = head.extensions();
            match known.get::<Arc<Method>>() {
                Some(method) if !Self::has(known, "calls", method) => {
                    Err(ConnectError::permission_denied("It is not for you."))
                }
                _ => Ok(()),
            }
        }
    }

    #[async_trait]
    impl Extension for Rights {
        async fn visible_in_mcp(
            &self,
            asking: &Extensions,
            mut methods: Methods,
        ) -> Result<Methods, ConnectError> {
            methods.retain(|method| {
                Self::has(asking, "calls", method) || Self::has(asking, "sees", method)
            });
            Ok(methods)
        }
    }

    /// The sign-in of a program for the people of this issuer.
    async fn signs_in() -> (Issuer, Key, Auth) {
        let (issuer, key) = (Issuer::start("test", "a-program").await, Key::new("one"));
        issuer.publish(Some(vec![key.published()]));
        let mcp = Uri::from_static("http://library.test/mcp");
        let auth = Auth::new(&Settings::new(&issuer.url, "test", mcp)).unwrap();
        (issuer, key, auth)
    }

    /// To see a method and to call it are two rights: whoever collects the tools of all programs sees them,
    /// and calls none.
    #[tokio::test]
    async fn two_people_see_different_tools() {
        const EVENT: &str = "order.decided";
        const ORDERED: &str = "ListOrderDecisions";
        let (issuer, key, auth) = signs_in().await;
        let extensions = with_the_rest(vec![Arc::new(auth), Arc::new(Rights)]);
        let running = Running::start(extensions, all()).await;
        for (who, calls, sees, expected) in [
            (
                "a reader",
                &["FindBooks"][..],
                &[][..],
                shown("FindBooks", "", &[BOOKS]),
            ),
            (
                "an orderer",
                &["FindBooks", "OrderBook"],
                &[],
                shown("FindBooks OrderBook", "", &[BOOKS, ORDERS]),
            ),
            (
                "who only waits",
                &[ORDERED],
                &[],
                shown("", EVENT, &[ORDERS]),
            ),
            (
                "the register",
                &[],
                &["FindBooks", "GetBook", "OrderBook", "GetOrder", ORDERED],
                shown(
                    "FindBooks GetBook OrderBook GetOrder",
                    EVENT,
                    &[BOOKS, ORDERS],
                ),
            ),
            ("whoever comes", &[], &[], shown("", "", &[])),
        ] {
            let mut claims = issuer.claims();
            (claims["calls"], claims["sees"]) = (json!(calls), json!(sees));
            let token = key.sign(&claims);
            assert_eq!(running.shows(&token).await, expected, "{who}");
            // Whoever has heard of a tool elsewhere is refused by the same extension.
            for tool in ["FindBooks", "GetBook", "OrderBook", "GetOrder"] {
                let asked = json!({ "name": tool, "arguments": {} });
                let answer = running.asks("tools/call", asked).bearer_auth(&token);
                let said = answer.send().await.unwrap().text().await.unwrap();
                let refused = said.contains("permission_denied: It is not for you.");
                assert_eq!(refused, !calls.contains(&tool), "{who}, {tool}: {said}");
            }
        }
    }

    /// Leaves out all but these, and writes down what it is asked.
    struct Leaves(
        &'static str,
        &'static [&'static str],
        Arc<Mutex<Vec<String>>>,
    );

    impl Interceptor for Leaves {}

    #[async_trait]
    impl Extension for Leaves {
        async fn visible_in_mcp(
            &self,
            asking: &Extensions,
            methods: Methods,
        ) -> Result<Methods, ConnectError> {
            // Whatever it is given, it says the same.
            let open = asking.get::<Open>().unwrap();
            let found = open
                .0
                .iter()
                .filter(|method| self.1.contains(&name(method)));
            let found: Methods = found.cloned().collect();
            let given: Vec<_> = methods.iter().map(|method| name(method)).collect();
            let asked = format!("{}: {}", self.0, given.join(" "));
            self.2.lock().unwrap().push(asked);
            Ok(found)
        }
    }

    #[tokio::test]
    async fn what_one_extension_leaves_out_no_other_brings_back() {
        const EVERY: &[&str] = &["FindBooks", "GetBook", "OrderBook", "GetOrder"];
        for (first, second, given, sees) in [
            (
                EVERY,
                EVERY,
                "FindBooks GetBook OrderBook GetOrder",
                "FindBooks GetBook OrderBook GetOrder",
            ),
            (
                &["GetBook", "GetOrder"],
                &["FindBooks", "GetBook"],
                "GetBook GetOrder",
                "GetBook",
            ),
            (&["GetOrder"], &["GetBook"], "GetOrder", ""),
            (&[], EVERY, "", ""),
        ] {
            let asked = Arc::default();
            let extensions = with_the_rest(vec![
                Arc::new(Leaves("first", first, Arc::clone(&asked))),
                Arc::new(Leaves("second", second, Arc::clone(&asked))),
            ]);
            let running = Running::start(extensions, all()).await;
            let list = running.asks("tools/list", json!({})).send().await.unwrap();
            let list: Value = list.json().await.unwrap();
            let tools = list["result"]["tools"].as_array().unwrap().iter();
            let tools: Vec<_> = tools.map(|tool| tool["name"].as_str().unwrap()).collect();
            assert_eq!(tools.join(" "), sees, "{first:?} and then {second:?}");
            // Once for the whole list, and in the order in which the contract has them.
            let expected = [
                "first: FindBooks GetBook OrderBook GetOrder".to_owned(),
                format!("second: {given}"),
            ];
            assert_eq!(*asked.lock().unwrap(), expected);
        }
    }

    /// The control: nobody leaves anything out, and an agent sees what the contract tells of.
    #[tokio::test]
    async fn an_agent_sees_everything_when_no_extension_leaves_anything_out() {
        let running = Running::start(with_the_rest(Vec::new()), all()).await;
        let everything = shown(
            "FindBooks GetBook OrderBook GetOrder",
            "order.decided",
            &[BOOKS, ORDERS],
        );
        assert_eq!(running.shows("").await, everything);
    }

    /// An event is for whoever calls the method, and for agents only when the contract says so.
    #[tokio::test]
    async fn an_event_that_is_not_for_agents() {
        const FOR_AGENTS: u32 = 50134;
        let is_it =
            |method: &MethodDescriptorProto| method.name.as_deref() == Some("ListOrderDecisions");
        let mut files =
            FileDescriptorSet::decode_from_slice(books_api::CONTRACT.descriptors).unwrap();
        let services = files.file.iter_mut().flat_map(|file| &mut file.service);
        for method in services
            .flat_map(|service| &mut service.method)
            .filter(|one| is_it(one))
        {
            if let Some(options) = method.options.as_option_mut() {
                let said = &mut options.__buffa_unknown_fields;
                said.retain(|option| option.number != FOR_AGENTS);
            }
        }
        let untold = Contract {
            descriptors: files.encode_to_vec().leak(),
            ..books_api::CONTRACT
        };
        let started =
            |contract| Program::new("test", "0.0.0", &[contract], with_the_rest(Vec::new()));
        assert_eq!(
            started(untold).err().unwrap().to_string(),
            "A contract cannot be read: its events are not the methods that it marks: \
             /library.books.v1.OrdersService/ListOrderDecisions"
        );

        let mut description: Value = serde_json::from_str(untold.tools).unwrap();
        let events = description["events"].as_array_mut().unwrap();
        events.retain(|event| event["name"] != "order.decided");
        let program = started(Contract {
            tools: description.to_string().leak(),
            ..untold
        });
        let program = program.unwrap();
        let decides = || {
            stand_in::<ListOrderDecisions>(|_| {
                let order = Order {
                    order_id: Some("an-order".to_owned()),
                    title: Some("A title".to_owned()),
                    state: Some(OrderState::Approved.into()),
                    ..Order::default()
                };
                Ok(ListOrderDecisionsResponse {
                    events: vec![OrderDecision {
                        event_id: Some("a-decision".to_owned()),
                        happened_at: MessageField::some(Timestamp::default()),
                        order: MessageField::some(order),
                        ..OrderDecision::default()
                    }],
                    mark: Some("1".to_owned()),
                    ..ListOrderDecisionsResponse::default()
                })
            })
        };
        let services =
            || stand_in::<GetOrder>(|_| Ok(GetOrderResponse::default())).merge(decides());
        let running = Running::open(&program, services()).await;
        let address = format!("http://{}", running.0).parse().unwrap();
        for neighbour in [
            program.nearby(&program.component(services()).unwrap()),
            program.at(address).unwrap(),
        ] {
            let orders = neighbour.client(OrdersServiceClient::new);
            let heard = orders.list_order_decisions(ListOrderDecisionsRequest::default());
            let heard = heard.await.unwrap().into_owned();
            assert_eq!(heard.events[0].event_id.as_deref(), Some("a-decision"));
        }

        let tools = running.asks("tools/list", json!({})).send().await.unwrap();
        let tools = tools.text().await.unwrap();
        assert!(tools.contains("GetOrder"), "{tools}");
        assert!(!tools.contains("ListOrderDecisions"), "{tools}");
        // It is the only event here, and a program that has none for agents does not know the word.
        let events = running.asks("events/list", json!({})).send().await.unwrap();
        assert_eq!(events.status(), 404);
        let events = events.text().await.unwrap();
        assert!(!events.contains("order.decided"), "{events}");
    }

    /// What an extension does that cannot say who sees what.
    #[derive(Clone, Copy)]
    enum Broken {
        SaysSo,
        Challenges,
        Panics,
        TakesForEver,
    }

    /// Follows the messages, too.
    struct Breaks(Broken, Arc<Mutex<Vec<String>>>);

    impl Interceptor for Breaks {}

    #[async_trait]
    impl Extension for Breaks {
        fn follow(&self, _: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
            struct Hears(Arc<Mutex<Vec<String>>>);
            impl Follow for Hears {
                fn ended(self: Box<Self>, how: End<'_>) {
                    let how = how.code().map_or("ok", |code| code.as_str()).to_owned();
                    self.0.lock().unwrap().push(how);
                }
            }
            Some(Box::new(Hears(Arc::clone(&self.1))))
        }

        async fn visible_in_mcp(
            &self,
            _: &Extensions,
            _: Methods,
        ) -> Result<Methods, ConnectError> {
            match self.0 {
                Broken::SaysSo => Err(ConnectError::unavailable("Nobody knows it now.")),
                Broken::Challenges => {
                    let mut error = ConnectError::unauthenticated("Sign in again.");
                    let headers = error.response_headers_mut();
                    headers.insert(WWW_AUTHENTICATE, "Bearer".parse().unwrap());
                    Err(error)
                }
                Broken::Panics => panic!("cannot read {PRIVATE}"),
                Broken::TakesForEver => pending().await,
            }
        }
    }

    /// Else an agent would get the whole list, or one that is empty, for the time in which nobody can say
    /// it.
    #[tokio::test]
    async fn an_agent_gets_no_list_when_nobody_can_say_what_it_sees() {
        for (how, status, code, message) in [
            (Broken::SaysSo, 503, "unavailable", "Nobody knows it now."),
            (Broken::Challenges, 401, "unauthenticated", "Sign in again."),
            (Broken::Panics, 500, "internal", "The call broke."),
            (
                Broken::TakesForEver,
                504,
                "deadline_exceeded",
                "The call took too long.",
            ),
        ] {
            let ended = Arc::default();
            let breaks = Breaks(how, Arc::clone(&ended));
            let running = Running::start(with_the_rest(vec![Arc::new(breaks)]), all()).await;
            for call in [
                running.asks("tools/list", json!({})),
                running.asks("server/discover", json!({})),
                running.asks("events/list", json!({})),
                running.greets(),
            ] {
                let begun = Instant::now();
                let answer = call
                    .header("connect-timeout-ms", "500")
                    .send()
                    .await
                    .unwrap();
                assert_eq!(answer.status(), status, "{code}");
                assert!(begun.elapsed() < Duration::from_secs(5), "{code}");
                let challenge = answer.headers().contains_key(WWW_AUTHENTICATE);
                assert_eq!(challenge, status == 401, "{code}");
                let said: Value = answer.json().await.unwrap();
                assert_eq!(said, json!({ "code": code, "message": message }));
            }
            assert_eq!(
                *ended.lock().unwrap(),
                [code; 4],
                "whoever follows hears it"
            );
        }
    }

    /// Asks a neighbour what whoever asks gets to see: only the one book that it names.
    #[derive(Clone, Default)]
    struct AsksANeighbour(Arc<OnceLock<BooksServiceClient<Neighbour>>>);

    impl Interceptor for AsksANeighbour {}

    #[async_trait]
    impl Extension for AsksANeighbour {
        async fn visible_in_mcp(
            &self,
            _: &Extensions,
            mut methods: Methods,
        ) -> Result<Methods, ConnectError> {
            let neighbour = self.0.get().unwrap();
            let found = neighbour.find_books(FindBooksRequest::default()).await?;
            let books = found.into_owned().books;
            methods.retain(|method| {
                books
                    .iter()
                    .any(|book| book.title.as_deref() == Some(name(method)))
            });
            Ok(methods)
        }
    }

    /// Remembers who has called, and for how many milliseconds they wait.
    #[derive(Clone, Default)]
    struct SeesWhoAsks(Arc<Mutex<Option<(String, u64)>>>);

    #[async_trait]
    impl Interceptor for SeesWhoAsks {
        async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            if head.extensions().get::<Arc<Method>>().is_some() {
                let caller = head.extensions().get::<Caller>();
                let waits = head.headers()["connect-timeout-ms"].to_str().unwrap();
                let waits = waits.parse().unwrap();
                *self.0.lock().unwrap() = caller.map(|caller| (caller.id.clone(), waits));
            }
            Ok(())
        }
    }

    impl Extension for SeesWhoAsks {}

    /// The program of the neighbour lets in only whoever is signed in, and sees them, and not this program.
    #[tokio::test]
    async fn a_neighbour_is_asked_in_the_name_of_whoever_asks() {
        let (issuer, key, auth) = signs_in().await;
        let settings = Settings::new(&issuer.url, "test", Uri::from_static("http://a.test/mcp"));
        let sees = SeesWhoAsks::default();
        let extensions: Vec<Arc<dyn Extension>> = vec![Arc::new(auth), Arc::new(sees.clone())];
        let there = stand_in::<FindBooks>(|_| {
            let book = Book::default().with_id("a").with_title("GetOrder");
            let book = book.with_author("a").with_copies(0);
            Ok(FindBooksResponse {
                books: vec![book.with_genre(books_api::Genre::GENRE_NOVEL)],
                ..FindBooksResponse::default()
            })
        });
        let there = Running::start(with_the_rest(extensions), there).await;

        let asks = AsksANeighbour::default();
        let extensions: Vec<Arc<dyn Extension>> = vec![
            Arc::new(Auth::new(&settings).unwrap()),
            Arc::new(asks.clone()),
        ];
        let contracts = [books_api::CONTRACT];
        let program = Program::new("test", "0.0.0", &contracts, with_the_rest(extensions));
        let program = program.unwrap();
        let neighbour = program.at(format!("http://{}", there.0).parse().unwrap());
        let client = neighbour.unwrap().client(BooksServiceClient::new);
        assert!(asks.0.set(client).is_ok());
        let running = Running::open(&program, all()).await;
        let token = key.sign(&issuer.claims());
        assert_eq!(
            running.shows(&token).await,
            shown("GetOrder", "", &[ORDERS])
        );
        let (caller, waits) = sees.0.lock().unwrap().clone().unwrap();
        assert_eq!(caller, PERSON);
        assert!(
            waits <= 30_000,
            "it is a part of the message, and not {waits}"
        );
    }

    /// What it says is for this program: whoever asks could take it for an answer of their own.
    #[tokio::test]
    async fn an_error_of_a_neighbour_goes_out_in_other_words() {
        for (code, status, message) in [
            (
                ErrorCode::Unavailable,
                503,
                "Something that the method needs does not answer.",
            ),
            (
                ErrorCode::Unauthenticated,
                500,
                "Something that the method needs failed.",
            ),
        ] {
            let there = stand_in::<FindBooks>(move |_| {
                let mut error = ConnectError::new(code, PRIVATE);
                let headers = error.response_headers_mut();
                headers.insert(WWW_AUTHENTICATE, "Bearer realm=\"inside\"".parse().unwrap());
                Err(error)
            });
            let asks = AsksANeighbour::default();
            let extensions = with_the_rest(vec![Arc::new(asks.clone())]);
            let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], extensions);
            let program = program.unwrap();
            let there = program.nearby(&program.component(there).unwrap());
            assert!(asks.0.set(there.client(BooksServiceClient::new)).is_ok());
            let running = Running::open(&program, all()).await;
            let answer = running.asks("tools/list", json!({})).send().await.unwrap();
            assert_eq!(answer.status(), status);
            let of_the_neighbour = |name: &http::HeaderName| {
                *name == WWW_AUTHENTICATE || name.as_str().starts_with("unisono")
            };
            assert!(!answer.headers().keys().any(of_the_neighbour), "{answer:?}");
            let said: Value = answer.json().await.unwrap();
            assert_eq!(said["message"], message, "{said}");
        }
    }

    /// Tells when it is dropped in the middle of its work.
    #[derive(Clone, Default)]
    struct Waits(Arc<(Notify, Notify)>);

    impl Interceptor for Waits {}

    #[async_trait]
    impl Extension for Waits {
        async fn visible_in_mcp(
            &self,
            _: &Extensions,
            _: Methods,
        ) -> Result<Methods, ConnectError> {
            struct Dropped(Waits);
            impl Drop for Dropped {
                fn drop(&mut self) {
                    self.0.0.1.notify_one();
                }
            }
            let _dropped = Dropped(self.clone());
            self.0.0.notify_one();
            pending().await
        }
    }

    #[tokio::test]
    async fn nobody_is_asked_any_longer_when_the_agent_hangs_up() {
        const SOON: Duration = Duration::from_secs(10);
        let waits = Waits::default();
        let extensions = with_the_rest(vec![Arc::new(waits.clone())]);
        let running = Running::start(extensions, all()).await;
        for call in [running.asks("tools/list", json!({})), running.greets()] {
            let call = tokio::spawn(call.send());
            let asked = timeout(SOON, waits.0.0.notified()).await;
            assert!(asked.is_ok(), "nobody was asked");
            call.abort();
            let stopped = timeout(SOON, waits.0.1.notified()).await;
            assert!(stopped.is_ok(), "it is still asked");
        }
    }
}
