//! What is said once for a call goes along with it, and with no other one.

use std::sync::OnceLock;

use books_api::{
    Book, CopiesServiceClient, GetBookRequest, GetBookResponse, ListOrderDecisionsRequest,
    OrdersServiceClient, ReturnCopyRequest, ReturnCopyResponse, TakeCopyRequest, TakeCopyResponse,
    books_service::GetBook,
    copies_service::{ReturnCopy, TakeCopy},
};
use buffa::Message;
use connectrpc::{
    IdempotencyLevel, JsonDeserialize, JsonSerialize, Response as Answered, client::CallOptions,
    handler_fn,
};
use futures_util::future::{join_all, select};
use loans_api::LoansServiceClient;
use tokio::{
    sync::{Notify, mpsc},
    time::sleep,
};
use unisono::Rpc;

use super::*;

type Done = Result<(), ConnectError>;

/// What a method does before it answers, with what is known of its call.
type Does = Arc<dyn Fn(Extensions) -> BoxFuture<'static, Done> + Send + Sync>;

/// How long the work of a method has.
#[derive(Clone)]
struct Until(Option<Instant>);

/// The permissions of the three components, as whoever decides is asked for them: in this order, and no
/// others.
const OF_THE_CHAIN: [&str; 4] = ["books.hear", "books.read", "copies.take", "loans.lend"];

const GET_BOOK: &str = "/library.books.v1.BooksService/GetBook";

/// The ways from one component to another.
struct Ways {
    copies: CopiesServiceClient<Neighbour>,
    books: BooksServiceClient<Neighbour>,
}

impl Ways {
    async fn take(&self) -> Done {
        let asked = TakeCopyRequest::default().with_id("dracula");
        self.copies.take_copy(asked).await.map(drop)
    }

    async fn read(&self) -> Done {
        let asked = GetBookRequest::default().with_id("dracula");
        self.books.get_book(asked).await.map(drop)
    }

    async fn back(&self) -> Done {
        let asked = ReturnCopyRequest::default().with_id("dracula");
        self.copies.return_copy(asked).await.map(drop)
    }

    /// Hears the whole stream.
    async fn hear(&self) -> Done {
        let asked = WatchReturnsRequest::default();
        let mut heard = self.books.watch_returns(asked).await?;
        while heard.message::<WatchReturnsResponse>().await?.is_some() {}
        Ok(())
    }
}

/// What the logic of the components does.
#[derive(Clone, Default)]
struct Steps {
    ways: Arc<OnceLock<Ways>>,
    does: Arc<Mutex<HashMap<&'static str, Does>>>,
}

impl Steps {
    fn ways(&self) -> &Ways {
        self.ways.get().unwrap()
    }

    /// From now on this method does so.
    fn on<Work>(
        &self,
        method: &'static str,
        does: impl Fn(Self, Extensions) -> Work + Send + Sync + 'static,
    ) where
        Work: Future<Output = Done> + Send + 'static,
    {
        // Its own steps would hold themselves.
        let does = Arc::new(does);
        let steps = Self {
            ways: Arc::clone(&self.ways),
            does: Arc::default(),
        };
        let does: Does = Arc::new(move |known| does(steps.clone(), known).boxed());
        self.does.lock().unwrap().insert(method, does);
    }

    fn answers<Method>(&self, name: &'static str, answer: Method::Answer) -> Router
    where
        Method: Rpc,
        Method::Input: Message + JsonDeserialize + Send + 'static,
        Method::Answer: Message + JsonSerialize + Clone + Send + Sync + 'static,
    {
        let steps = self.clone();
        let logic = handler_fn(move |call: RequestContext, _: Method::Input| {
            let does = steps.does.lock().unwrap().get(name).cloned();
            let answer = answer.clone();
            async move {
                if let Some(does) = does {
                    let mut known = call.extensions().clone();
                    known.insert(Until(call.deadline()));
                    does(known).await?;
                }
                Answered::ok(answer)
            }
        });
        let (service, method) = Method::SPEC.procedure[1..].split_once('/').unwrap();
        let services = Router::new();
        let services = if Method::SPEC.idempotency_level == IdempotencyLevel::NoSideEffects {
            services.route_idempotent(service, method, logic)
        } else {
            services.route(service, method, logic)
        };
        services.with_spec(Method::SPEC)
    }

    /// The books, and a stream of what comes back that the test sends.
    fn books(&self) -> Router {
        let steps = self.clone();
        let tells = move |call: RequestContext, _: WatchReturnsRequest| {
            let does = steps.does.lock().unwrap().get("watch").cloned().unwrap();
            let known = call.extensions().clone();
            async move {
                does(known.clone()).await?;
                // The second message comes when the same is done once more, after the answer has begun.
                let next =
                    async move { does(known).await.map(|()| WatchReturnsResponse::default()) };
                let first = stream::iter([Ok(WatchReturnsResponse::default())]);
                let all: ServiceStream<_> = Box::pin(first.chain(stream::once(next)));
                Answered::ok(all)
            }
        };
        let (service, method) = WatchReturns::SPEC.procedure[1..].split_once('/').unwrap();
        let books = Router::new().route_server_stream(service, method, streaming_handler_fn(tells));
        let answer = GetBookResponse {
            book: dracula_itself().into(),
            ..GetBookResponse::default()
        };
        books
            .with_spec(WatchReturns::SPEC)
            .merge(self.answers::<GetBook>("read", answer))
    }

    fn copies(&self) -> Router {
        let answer = TakeCopyResponse {
            book: dracula_itself().into(),
            ..TakeCopyResponse::default()
        };
        let back = ReturnCopyResponse {
            book: dracula_itself().into(),
            ..ReturnCopyResponse::default()
        };
        self.answers::<TakeCopy>("take", answer)
            .merge(self.answers::<ReturnCopy>("return", back))
    }

    fn loans(&self) -> Router {
        let loan = Loan::default()
            .with_book_id("dracula")
            .with_title("Dracula");
        let loan = Loan {
            due: Timestamp {
                seconds: 1,
                ..Timestamp::default()
            }
            .into(),
            ..loan
        };
        let answer = LendBookResponse {
            loan: loan.into(),
            ..LendBookResponse::default()
        };
        self.answers::<LendBook>("lend", answer)
    }

    /// A method that needs no permission.
    fn orders(&self) -> Router {
        let answer = ListOrderDecisionsResponse::default().with_mark("now");
        self.answers::<ListOrderDecisions>("list", answer)
    }
}

fn dracula_itself() -> Book {
    Book {
        genre: Some(books_api::Genre::Novel.into()),
        ..Book::default()
            .with_id("dracula")
            .with_title("Dracula")
            .with_author("Bram Stoker")
            .with_copies(1)
    }
}

/// A program in which the loans call the copies and these the books, as long as a test says nothing else.
struct Chain {
    steps: Steps,
    program: Program,
    address: String,
    issuer: Arc<Issuer>,
    /// The loans and the orders, and the books and the copies, as the way of each leads in this program.
    desk: Neighbour,
    shelves: Option<Neighbour>,
}

/// The contract of the books, where some methods need what is no part of the question: a permission on one
/// thing, and one of a component that is not here.
fn of_books() -> Contract {
    changed(books(), |methods, _| {
        for method in methods {
            let name = method.name.clone().unwrap();
            let options = method.options.get_or_insert_default();
            let said = match &*name {
                "GetBook" => needs("books.read"),
                "WatchReturns" => {
                    options.set_extension(&CALLERS, SIGNED_IN);
                    needs("books.hear")
                }
                "TakeCopy" => needs("copies.take"),
                "ReturnCopy" => ToCall {
                    right: Some(ToCallRight::Needs("copies.return".to_owned())),
                    ..on("book", "id")
                },
                "DecideOrder" => needs("orders.decide"),
                _ => ToCall {
                    right: Some(ToCallRight::NeedsNothing(true)),
                    ..ToCall::default()
                },
            };
            options.set_extension(&TO_CALL, said);
        }
    })
}

impl Chain {
    async fn start(authz: Authz) -> Self {
        let (issuer, auth) = signs_in().await;
        Self::with(Arc::new(issuer), auth, authz, Vec::new(), None).await
    }

    /// With these extensions between the sign-in and the rights. The books and the copies are at that
    /// address, when there is one.
    async fn with(
        issuer: Arc<Issuer>,
        auth: Auth,
        authz: Authz,
        between: Vec<Arc<dyn Extension>>,
        elsewhere: Option<&str>,
    ) -> Self {
        let mut extensions: Vec<Arc<dyn Extension>> = vec![Arc::new(auth)];
        extensions.extend(between);
        extensions.push(Arc::new(Keeps(&[JOURNAL])));
        extensions.push(Arc::new(InputCheck));
        extensions.push(Arc::new(authz));
        let of_loans = contract(|lend, _| {
            lend.set_extension(&TO_CALL, needs("loans.lend"));
        });
        let contracts = [of_loans, of_books()];
        let program = Program::new("library", "0.0.0", &contracts, extensions).unwrap();
        let steps = Steps::default();
        steps.on("lend", async |steps: Steps, _| steps.ways().take().await);
        steps.on("take", async |steps: Steps, _| steps.ways().read().await);
        let desk = program
            .component(steps.loans().merge(steps.orders()))
            .unwrap();
        let mut open = vec![desk.clone()];
        let (way, shelves) = if let Some(address) = elsewhere {
            (program.at(address.parse().unwrap()).unwrap(), None)
        } else {
            let shelves = program
                .component(steps.books().merge(steps.copies()))
                .unwrap();
            open.push(shelves.clone());
            let way = program.nearby(&shelves);
            (way.clone(), Some(way))
        };
        let ways = Ways {
            copies: way.client(CopiesServiceClient::new),
            books: way.client(BooksServiceClient::new),
        };
        assert!(steps.ways.set(ways).is_ok());
        let routes = program.open(&open).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let serves = program.clone();
        tokio::spawn(async move { serves.serve(listener, routes, pending()).await });
        Self {
            desk: program.nearby(&desk),
            steps,
            program,
            address,
            issuer,
            shelves,
        }
    }

    /// The ways from outside.
    fn ways(&self) -> [(&'static str, Neighbour); 4] {
        let at = || self.program.at(self.address.parse().unwrap()).unwrap();
        [
            ("Connect", at()),
            ("HTTP/2", at().over_http2().unwrap()),
            ("gRPC", at().over_grpc().unwrap()),
            ("MCP", at().over_mcp("/mcp").unwrap()),
        ]
    }

    fn by(&self, person: &str) -> CallOptions {
        let mut claims = self.issuer.claims();
        claims["sub"] = person.into();
        let token = format!("Bearer {}", KEY.sign(&claims));
        CallOptions::default().with_header("authorization", token)
    }

    async fn lend(&self, way: &Neighbour, by: CallOptions) -> Said {
        let client = way.client(LoansServiceClient::new);
        let asked = LendBookRequest::default().with_book_id("dracula");
        words_of(client.lend_book_with_options(asked, by).await.map(drop))
    }

    /// Anna lends a book, through the memory.
    async fn lends(&self) -> Said {
        self.lend(&self.desk, self.by("anna")).await
    }

    /// Somebody calls the method that needs no permission.
    async fn lists(&self, person: &str) -> Said {
        let client = self.desk.client(OrdersServiceClient::new);
        let asked = ListOrderDecisionsRequest::default();
        let heard = client.list_order_decisions_with_options(asked, self.by(person));
        words_of(heard.await.map(drop))
    }
}

fn give_all(rights: &Rights) {
    for permission in OF_THE_CHAIN {
        rights.give("anna", permission, library());
    }
}

/// Takes a copy a hundred times, a part of them side by side.
async fn a_hundred(steps: Steps) -> Done {
    let some = (0..20).map(|_| {
        let steps = steps.clone();
        async move {
            for _ in 0..5 {
                steps.ways().take().await?;
            }
            Ok(())
        }
    });
    join_all(some).await.into_iter().collect()
}

/// However many components a call goes through, and however often, whoever decides is asked once.
#[tokio::test]
async fn a_call_asks_once() {
    let (authz, rights) = asked().await;
    give_all(&rights);
    let chain = Chain::start(authz).await;
    let actions =
        OF_THE_CHAIN.map(|one| json!({"action": {"name": one, "properties": {"to": "call"}}}));
    let question = json!({
        "subject": {"type": "user", "id": "anna", "properties": {"client": "an-agent"}},
        "resource": {"type": "application", "id": "library"},
        "evaluations": actions,
    });
    let once = async |what: &str| {
        let ways = chain.ways();
        for (how, way) in [("memory", chain.desk.clone())].into_iter().chain(ways) {
            let said = chain.lend(&way, chain.by("anna")).await;
            assert_eq!(said, "ok", "{what} over {how}");
            let asked = rights.asked();
            assert_eq!(asked.len(), 1, "{what} over {how}");
            assert_eq!(asked[0].path, "/access/v1/evaluations");
            assert_eq!(asked[0].body, question);
        }
    };
    once("one after the other").await;
    chain.steps.on("lend", async |steps: Steps, _| {
        steps.ways().take().await?;
        steps.ways().read().await
    });
    once("two in a row").await;
    chain.steps.on("lend", |steps, _| a_hundred(steps));
    once("a hundred").await;

    // A permission that is taken away is gone with the next call.
    rights.take_all();
    for permission in &OF_THE_CHAIN[..3] {
        rights.give("anna", permission, library());
    }
    assert_eq!(chain.lends().await, MAY_NOT);
    rights.take_all();
    rights.give("anna", "loans.lend", library());
    chain.steps.on("lend", async |steps: Steps, _| {
        let refused = words_of(steps.ways().take().await);
        assert_eq!(refused, MAY_NOT);
        Ok(())
    });
    let _ = rights.asked();
    assert_eq!(chain.lends().await, "ok");
    assert_eq!(rights.asked().len(), 1, "to be refused");
}

/// Whoever needs nothing asks nobody, and the first neighbour that needs something asks for all of them.
#[tokio::test]
async fn a_method_that_needs_nothing_asks_nobody() {
    let (authz, rights) = asked().await;
    give_all(&rights);
    let chain = Chain::start(authz).await;
    assert_eq!(chain.lists("anna").await, "ok");
    assert_eq!(rights.asked().len(), 0);
    chain
        .steps
        .on("list", async |steps: Steps, _| steps.ways().read().await);
    assert_eq!(chain.lists("anna").await, "ok");
    assert_eq!(rights.asked().len(), 1);
    chain.steps.on("list", |steps, _| a_hundred(steps));
    assert_eq!(chain.lists("anna").await, "ok");
    assert_eq!(rights.asked().len(), 1);
}

/// A permission on a thing is asked for by itself, and every time: only the input says what it is about.
#[tokio::test]
async fn a_permission_on_a_thing_is_asked_for_each_time() {
    let (authz, rights) = asked().await;
    give_all(&rights);
    rights.give("anna", "copies.return", dracula());
    let chain = Chain::start(authz).await;
    chain.steps.on("lend", async |steps: Steps, _| {
        for _ in 0..2 {
            steps.ways().back().await?;
        }
        Ok(())
    });
    assert_eq!(chain.lends().await, "ok");
    let paths: Vec<_> = rights.asked().into_iter().map(|one| one.path).collect();
    let (list, one) = ("/access/v1/evaluations", "/access/v1/evaluation");
    assert_eq!(paths, [list, one, one]);
}

/// In another program the neighbour asks by itself, once for the call that has come there. So it is too
/// when both live in one process.
#[tokio::test]
async fn each_program_asks_once() {
    let (of_books, rights_of_books) = asked().await;
    give_all(&rights_of_books);
    let elsewhere = Chain::start(of_books).await;
    let signs_in = || {
        let mcp = Uri::from_static("https://library.test/mcp");
        Auth::new(&unisono_auth::Settings::new(
            &elsewhere.issuer.url,
            "library",
            mcp,
        ))
        .unwrap()
    };
    let (of_loans, rights_of_loans) = asked().await;
    give_all(&rights_of_loans);
    let issuer = Arc::clone(&elsewhere.issuer);
    let at = Some(&*elsewhere.address);
    let here = Chain::with(issuer, signs_in(), of_loans, Vec::new(), at).await;
    here.steps.on("lend", async |steps: Steps, _| {
        steps.ways().take().await?;
        steps.ways().take().await
    });
    assert_eq!(here.lends().await, "ok");
    // Of the permissions of the other program this one does not ask, though it knows their contract.
    let asked_here = rights_of_loans.asked();
    assert_eq!(asked_here.len(), 1);
    assert_eq!(asked_here[0].path, "/access/v1/evaluation");
    assert_eq!(asked_here[0].body["action"]["name"], "loans.lend");
    assert_eq!(rights_of_books.asked().len(), 2, "for two calls");

    let refused = async |steps: Steps, _| {
        assert_eq!(words_of(steps.ways().take().await), MAY_NOT);
        Ok(())
    };
    rights_of_books.take_all();
    here.steps.on("lend", refused);
    assert_eq!(here.lends().await, "ok");

    // In the memory nothing but the pass could tell them apart.
    let (beside, rights_beside) = asked().await;
    give_all(&rights_beside);
    let issuer = Arc::clone(&elsewhere.issuer);
    let beside = Chain::with(issuer, signs_in(), beside, Vec::new(), None).await;
    let way = elsewhere.shelves.as_ref().unwrap();
    let copies = way.client(CopiesServiceClient::new);
    let _ = rights_of_books.asked();
    beside.steps.on("lend", move |_, _| {
        let asked = TakeCopyRequest::default().with_id("dracula");
        let copies = copies.clone();
        async move {
            let said = copies.take_copy(asked).await.map(drop);
            assert_eq!(words_of(said), MAY_NOT);
            Ok(())
        }
    });
    assert_eq!(beside.lends().await, "ok");
    assert_eq!(rights_beside.asked().len(), 1);
    assert_eq!(rights_of_books.asked().len(), 1);
}

/// Keeps the headers of the last call through the memory to one method.
#[derive(Clone, Default)]
struct Overhears(Arc<Mutex<Option<HeaderMap>>>);

#[async_trait]
impl Interceptor for Overhears {
    async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
        if head.path() == GET_BOOK && head.extensions().get::<Carried>().is_some() {
            *self.0.lock().unwrap() = Some(head.headers().clone());
        }
        Ok(())
    }
}

impl Extension for Overhears {}

/// All that goes along with a call to a neighbour in this program gives no pass when somebody sends it from
/// outside.
#[tokio::test]
async fn a_pass_does_not_come_ways() {
    let (authz, rights) = asked().await;
    give_all(&rights);
    let (issuer, auth) = signs_in().await;
    let heard = Overhears::default();
    let between: Vec<Arc<dyn Extension>> = vec![Arc::new(heard.clone())];
    let chain = Chain::with(Arc::new(issuer), auth, authz, between, None).await;
    assert_eq!(chain.lends().await, "ok");
    let sent = heard.0.lock().unwrap().take().unwrap();
    assert!(sent.contains_key("authorization"), "{sent:?}");
    let again = async |way: &Neighbour| {
        let mut options = CallOptions::default();
        for (name, value) in &sent {
            // These are of the message, and of the way.
            if !name.as_str().starts_with("content-") {
                options = options.with_header(name, value);
            }
        }
        let asked = GetBookRequest::default().with_id("dracula");
        let books = way.client(BooksServiceClient::new);
        words_of(books.get_book_with_options(asked, options).await.map(drop))
    };
    for (how, way) in chain.ways() {
        let _ = rights.asked();
        assert_eq!(again(&way).await, "ok", "{how}");
        assert_eq!(rights.asked().len(), 1, "{how}");
    }
    assert!(
        heard.0.lock().unwrap().is_none(),
        "one has come from outside"
    );
    rights.take_all();
    for (how, way) in chain.ways() {
        assert_eq!(again(&way).await, MAY_NOT, "{how}");
    }
}

/// With it a call to a neighbour goes out with another token.
#[derive(Clone)]
struct Shown(String);

struct Shows;

impl Interceptor for Shows {}

#[async_trait]
impl Extension for Shows {
    async fn send(
        &self,
        answered: &Extensions,
        headers: &mut HeaderMap,
    ) -> Result<(), ConnectError> {
        if let Some(Shown(token)) = answered.get() {
            headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
        }
        Ok(())
    }
}

/// What one caller may do is nothing to another one: not to the program itself, nor to the same person
/// with a token that says something else of them.
#[tokio::test]
async fn the_pass_is_of_one_caller() {
    let (authz, rights) = asked().await;
    give_all(&rights);
    let rights = Arc::new(rights);
    let (issuer, auth) = signs_in().await;
    issuer.know("nightly", "secret", &KEY, Duration::from_hours(1));
    let own = OwnToken::new(&issuer.url, "nightly", "secret").unwrap();
    let between: Vec<Arc<dyn Extension>> = vec![Arc::new(Shows)];
    let chain = Chain::with(Arc::new(issuer), auth, authz, between, None).await;
    let asked_for = || {
        let all = rights.asked().into_iter();
        let all = all.map(|one| one.body["subject"]["id"].as_str().unwrap().to_owned());
        all.collect::<Vec<_>>()
    };
    let (gives, itself) = (Arc::clone(&rights), own.clone());
    chain.steps.on("lend", move |steps, _| {
        let (gives, itself) = (Arc::clone(&gives), itself.clone());
        async move {
            let ways = steps.ways();
            assert_eq!(words_of(itself.during(ways.take()).await), MAY_NOT);
            gives.give("nightly", "copies.take", library());
            gives.give("nightly", "books.read", library());
            itself.during(ways.take()).await?;
            ways.take().await
        }
    });
    assert_eq!(chain.lends().await, "ok");
    assert_eq!(asked_for(), ["anna", "nightly", "nightly"]);

    // The other way round: the program calls, and goes on in the name of a person who may not.
    rights.give("nightly", "loans.lend", library());
    let token = |change: fn(&mut Value)| {
        let mut claims = chain.issuer.claims();
        claims["sub"] = "anna".into();
        change(&mut claims);
        Shown(KEY.sign(&claims))
    };
    let boris = token(|claims| claims["sub"] = "boris".into());
    chain.steps.on("lend", move |steps, _| {
        let boris = boris.clone();
        async move {
            let refused = knowing(boris, steps.ways().take()).await;
            assert_eq!(words_of(refused), MAY_NOT);
            steps.ways().take().await
        }
    });
    let itself = chain.lend(&chain.desk, CallOptions::default());
    assert_eq!(own.during(itself).await, "ok");
    assert_eq!(asked_for(), ["nightly", "boris"]);

    let another = token(|claims| claims["scope"] = "only to read".into());
    chain.steps.on("lend", move |steps, _| {
        let another = another.clone();
        async move { knowing(another, steps.ways().take()).await }
    });
    assert_eq!(chain.lends().await, "ok");
    assert_eq!(asked_for(), ["anna", "anna"]);
}

/// In which of several libraries a call is: the one that the program hands on, or that of the header.
#[derive(Clone)]
struct Branch(String);

struct Branches;

#[async_trait]
impl Interceptor for Branches {
    async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
        let said = head.headers().get("branch");
        let said = said.map(|said| Branch(said.to_str().unwrap().to_owned()));
        if let (None, Some(said)) = (head.extensions().get::<Branch>(), said) {
            head.extensions_mut().insert(said);
        }
        Ok(())
    }
}

impl Extension for Branches {
    fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
        let branch = call.answered.get::<Branch>()?.clone();
        call.nearby.as_mut()?.insert(branch);
        None
    }
}

/// A function of the application may look at more than who calls. What it says for one library is nothing to
/// another one.
#[tokio::test]
async fn the_pass_is_within_one_library() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let writes = Arc::clone(&heard);
    let authz = Authz::by_within(
        |known| Some(known.get::<Branch>()?.0.clone()),
        move |mut asked| {
            let within = asked.within.unwrap_or_default();
            if within == "south" {
                asked.permissions.retain(|one| one != "copies.take");
            }
            writes.lock().unwrap().push(within);
            ready(Ok::<_, &str>(asked.permissions))
        },
    );
    let (issuer, auth) = signs_in().await;
    let between: Vec<Arc<dyn Extension>> = vec![Arc::new(Branches)];
    let chain = Chain::with(Arc::new(issuer), auth, authz, between, None).await;
    chain.steps.on("lend", async |steps: Steps, _| {
        let ways = steps.ways();
        let south = || Branch("south".to_owned());
        assert_eq!(words_of(knowing(south(), ways.take()).await), MAY_NOT);
        knowing(south(), ways.read()).await?;
        ways.take().await
    });
    for (how, way) in chain.ways() {
        let by = chain.by("anna").with_header("branch", "north");
        assert_eq!(chain.lend(&way, by).await, "ok", "{how}");
        let heard = std::mem::take(&mut *heard.lock().unwrap());
        assert_eq!(heard, ["north", "south", "south"], "{how}");
    }
    // So it is for a permission on one thing, and for a list of MCP.
    chain.steps.on("lend", async |steps: Steps, _| {
        let east = Branch("east".to_owned());
        knowing(east, steps.ways().back()).await
    });
    assert_eq!(chain.lends().await, "ok");
    assert_eq!(std::mem::take(&mut *heard.lock().unwrap()), ["", "east"]);
    let mut claims = chain.issuer.claims();
    claims["sub"] = "anna".into();
    let list = reqwest::Client::new()
        .post(format!("{}/mcp", chain.address))
        .header("accept", "application/json, text/event-stream")
        .header("branch", "west")
        .bearer_auth(KEY.sign(&claims))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
    assert_eq!(list.send().await.unwrap().status(), StatusCode::OK);
    assert_eq!(*heard.lock().unwrap(), ["west"]);
}

/// A stream may go on for days. What it does before its answer begins belongs to the call that has opened
/// it, and each call that it makes later asks anew.
#[tokio::test]
async fn a_stream_keeps_no_pass() {
    let (authz, rights) = asked().await;
    give_all(&rights);
    let chain = Chain::start(authz).await;
    chain.steps.on("watch", async |steps: Steps, _| {
        steps.ways().take().await?;
        steps.ways().take().await
    });
    let shelves = chain.shelves.clone().unwrap();
    let ways = chain.ways().into_iter();
    let ways = ways.filter(|(how, _)| *how != "MCP");
    for (how, way) in [("memory", shelves)].into_iter().chain(ways) {
        let client = way.client(BooksServiceClient::new);
        let asked = WatchReturnsRequest::default();
        let heard = client.watch_returns_with_options(asked, chain.by("anna"));
        let mut heard = heard.await.unwrap();
        let first = heard.message::<WatchReturnsResponse>().await.unwrap();
        assert!(first.is_some(), "{how}");
        let second = heard.message::<WatchReturnsResponse>().await.unwrap();
        assert!(second.is_some(), "{how}");
        // One for the call, and one for each of the two that come after its answer has begun.
        assert_eq!(rights.asked().len(), 3, "{how}");
    }
}

/// Nobody can keep the pass for longer than the call for which it was made: not a neighbour that got it,
/// and not one whose caller has hung up.
#[tokio::test]
async fn the_pass_ends_with_the_call() {
    let (authz, rights) = asked().await;
    give_all(&rights);
    let chain = Chain::start(authz).await;
    let (keeps, mut kept) = mpsc::unbounded_channel();
    let of_neighbour = keeps.clone();
    chain.steps.on("take", move |_, known| {
        // While the call goes on the pass holds, also when this neighbour is done.
        let carried = known.get::<Carried>().cloned().unwrap();
        assert!(carried.to_neighbour().is_some());
        of_neighbour.send(carried).unwrap();
        ready(Ok(()))
    });
    chain.steps.on("lend", async |steps: Steps, _| {
        steps.ways().take().await?;
        steps.ways().take().await
    });
    assert_eq!(chain.lends().await, "ok");
    assert_eq!(rights.asked().len(), 1);
    for _ in 0..2 {
        assert!(kept.recv().await.unwrap().to_neighbour().is_none());
    }

    // What only reads is dropped when its caller leaves.
    chain.steps.on("list", move |_, known| {
        keeps.send(known.get().cloned().unwrap()).unwrap();
        pending()
    });
    let lists = Box::pin(chain.lists("anna"));
    let heard = Box::pin(kept.recv());
    let futures_util::future::Either::Right((Some(carried), lists)) = select(lists, heard).await
    else {
        panic!("it has answered");
    };
    assert!(carried.to_neighbour().is_some());
    drop(lists);
    assert!(carried.to_neighbour().is_none());
}

/// A task of its own answers no call, so it has neither its caller nor the pass.
#[tokio::test]
async fn a_task_of_its_own_has_no_pass() {
    let (authz, rights) = asked().await;
    give_all(&rights);
    let chain = Chain::start(authz).await;
    chain.steps.on("lend", async |steps: Steps, _| {
        let task = tokio::spawn(async move { words_of(steps.ways().read().await) });
        assert!(task.await.unwrap().starts_with("unauthenticated: "));
        Ok(())
    });
    assert_eq!(chain.lends().await, "ok");
}

/// Those who wait for an answer hear the same error, and nobody keeps it.
#[tokio::test]
async fn an_error_is_not_kept() {
    let (authz, rights) = asked().await;
    give_all(&rights);
    let chain = Chain::start(authz).await;
    rights.answer_with(with(500, ""));
    assert_eq!(chain.lends().await, NOBODY_SAYS);
    rights.answer_after(Duration::from_millis(200));
    let _ = rights.asked();
    let rights = Arc::new(rights);
    let later = Arc::clone(&rights);
    chain.steps.on("list", move |steps, _| {
        let rights = Arc::clone(&later);
        async move {
            let reads = (0..20).map(|_| steps.ways().read());
            for said in join_all(reads).await {
                assert_eq!(words_of(said), NOBODY_SAYS);
            }
            rights.answer_as_before();
            steps.ways().read().await
        }
    });
    assert_eq!(chain.lists("anna").await, "ok");
    assert_eq!(rights.asked().len(), 2);
}

/// Whoever asks may hang up, and the others want to know it all the same. When nobody waits any more, the
/// next one does not get a question that has stood still.
#[tokio::test]
async fn whoever_asks_may_hang_up() {
    let (asked, goes_on) = (Arc::new(AtomicUsize::new(0)), Arc::new(Notify::new()));
    let (counts, waits) = (Arc::clone(&asked), Arc::clone(&goes_on));
    let chain = Chain::start(Authz::by(move |question| {
        let nth = counts.fetch_add(1, Ordering::Relaxed);
        let waits = Arc::clone(&waits);
        async move {
            if nth < 2 {
                waits.notified().await;
            }
            Ok::<_, &str>(question.permissions)
        }
    }));
    let chain = chain.await;
    let goes = Arc::clone(&goes_on);
    chain.steps.on("list", move |steps, _| {
        let goes = Arc::clone(&goes);
        async move {
            let hangs_up = async {
                let first = tokio::time::timeout(Duration::from_millis(50), steps.ways().read());
                assert!(first.await.is_err());
                goes.notify_one();
            };
            let others = async {
                sleep(Duration::from_millis(10)).await;
                join_all((0..10).map(|_| steps.ways().read())).await
            };
            let ((), others) = tokio::join!(hangs_up, others);
            others.into_iter().collect()
        }
    });
    assert_eq!(chain.lists("anna").await, "ok");
    assert_eq!(asked.load(Ordering::Relaxed), 1);

    chain.steps.on("list", async |steps: Steps, _| {
        let alone = tokio::time::timeout(Duration::from_millis(20), steps.ways().read());
        assert!(alone.await.is_err());
        // For longer than whoever decides has.
        sleep(Duration::from_millis(3100)).await;
        steps.ways().read().await
    });
    assert_eq!(chain.lists("anna").await, "ok");
    assert_eq!(asked.load(Ordering::Relaxed), 3);
}

/// Nor does anybody wait for ever for an answer when the function breaks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nobody_waits_for_one_that_has_broken() {
    let authz = Authz::by(async |question: Question| {
        if question.on.is_none() {
            sleep(Duration::from_millis(10)).await;
            // In the meantime the others come to look.
            std::thread::sleep(Duration::from_millis(50));
            panic!("the directory is broken");
        }
        Ok::<_, &str>(question.permissions)
    });
    let chain = Chain::start(authz).await;
    let read = async |steps: Steps, _| steps.ways().read().await;
    chain.steps.on("return", read);
    chain.steps.on("list", async |steps: Steps, _| {
        // Each of them is a task of its own.
        for said in join_all((0..4).map(|_| steps.ways().back())).await {
            let said = words_of(said);
            assert!(said.starts_with("internal: "), "{said}");
        }
        Ok(())
    });
    let lists = tokio::time::timeout(Duration::from_secs(5), chain.lists("anna"));
    assert_eq!(lists.await.expect("somebody still waits"), "ok");
}

/// Whoever decides may ask a neighbour, which needs a permission of its own. It is asked for that one alone,
/// else it would ask the neighbour again for the others, and so on.
#[tokio::test]
async fn whoever_decides_may_ask_a_neighbour() {
    let (heard, steps) = (Arc::new(Mutex::new(Vec::new())), Arc::new(OnceLock::new()));
    let (writes, way) = (Arc::clone(&heard), Arc::<OnceLock<Steps>>::clone(&steps));
    let authz = Authz::by(move |question| {
        writes.lock().unwrap().push(question.permissions.join(" "));
        let way = Arc::clone(&way);
        async move {
            let ways = way.get().unwrap().ways();
            for one in &question.permissions {
                let asks: BoxFuture<'_, Done> = match one.as_str() {
                    // This one calls the books itself, and goes on with it after its answer has begun.
                    "loans.lend" => ways.hear().boxed(),
                    "books.hear" => ways.take().boxed(),
                    "copies.take" => ways.read().boxed(),
                    _ => ready(Ok(())).boxed(),
                };
                asks.await.map_err(|error| error.to_string())?;
            }
            Ok::<_, String>(question.permissions)
        }
    });
    let chain = Chain::start(authz).await;
    assert!(steps.set(chain.steps.clone()).is_ok());
    let take = async |steps: Steps, _| steps.ways().take().await;
    chain.steps.on("watch", take);
    chain.steps.on("list", take);
    assert_eq!(chain.lists("anna").await, "ok");
    let heard = heard.lock().unwrap();
    assert_eq!(heard[0], OF_THE_CHAIN.join(" "));
    let is_one = heard[1..].iter().all(|one| !one.contains(' '));
    assert!(is_one, "it was asked for many again, {} times", heard.len());
}

/// It asks the neighbour in the name of whoever calls, wherever the call comes from, and in that of the
/// program when it says so.
#[tokio::test]
async fn whoever_decides_asks_a_neighbour_in_the_name_of_whoever_calls() {
    let all = OF_THE_CHAIN.join(" ");
    for who in ["anna", "nightly"] {
        let (issuer, auth) = signs_in().await;
        issuer.know("nightly", "secret", &KEY, Duration::from_hours(1));
        let own = OwnToken::new(&issuer.url, "nightly", "secret").unwrap();
        let (heard, steps) = (Arc::new(Mutex::new(Vec::new())), Arc::new(OnceLock::new()));
        let (writes, way) = (Arc::clone(&heard), Arc::<OnceLock<Steps>>::clone(&steps));
        let authz = Authz::by(move |question| {
            let asked = (question.caller.id.clone(), question.permissions.join(" "));
            writes.lock().unwrap().push(asked);
            let (way, own) = (Arc::clone(&way), own.clone());
            async move {
                if question.permissions.len() > 1 {
                    let take: BoxFuture<'_, Done> = way.get().unwrap().ways().take().boxed();
                    let taken = if who == "anna" {
                        take.await
                    } else {
                        own.during(take).await
                    };
                    taken.map_err(|error| error.to_string())?;
                }
                Ok::<_, String>(question.permissions)
            }
        });
        let chain = Chain::with(Arc::new(issuer), auth, authz, Vec::new(), None).await;
        assert!(steps.set(chain.steps.clone()).is_ok());
        chain
            .steps
            .on("list", async |steps: Steps, _| steps.ways().take().await);
        let expected = [("anna", &*all), (who, "copies.take"), (who, "books.read")];
        let asked = |how| {
            let heard = std::mem::take(&mut *heard.lock().unwrap());
            let heard = heard.iter().map(|(who, what)| (&**who, &**what));
            assert_eq!(heard.collect::<Vec<_>>(), expected, "{how}");
        };
        let memory = ("memory", chain.desk.clone());
        for (how, way) in chain.ways().into_iter().chain([memory]) {
            assert_eq!(chain.lend(&way, chain.by("anna")).await, "ok", "{how}");
            asked(how);
        }
        assert_eq!(chain.lists("anna").await, "ok");
        asked("a component");
    }
}

/// Two neighbours wait for the same answer, and the first has little time. That is its own trouble.
#[tokio::test]
async fn one_who_is_in_a_hurry_does_not_hurry_the_others() {
    let steps = Arc::new(OnceLock::new());
    let way = Arc::<OnceLock<Steps>>::clone(&steps);
    let authz = Authz::by(move |question: Question| {
        let way = Arc::clone(&way);
        async move {
            if question.permissions.len() > 1 {
                let take: BoxFuture<'_, Done> = way.get().unwrap().ways().take().boxed();
                take.await.map_err(|error| error.to_string())?;
            }
            Ok::<_, String>(question.permissions)
        }
    });
    let chain = Chain::start(authz).await;
    assert!(steps.set(chain.steps.clone()).is_ok());
    chain.steps.on("take", async |_, _| {
        sleep(Duration::from_millis(1000)).await;
        Ok(())
    });
    chain.steps.on("list", async |steps: Steps, _| {
        let hurries = CallOptions::default().with_timeout(Duration::from_millis(200));
        let asked = GetBookRequest::default().with_id("dracula");
        let first = steps.ways().books.get_book_with_options(asked, hurries);
        let (first, second) = tokio::join!(first, steps.ways().read());
        let first = words_of(first.map(drop));
        assert!(first.starts_with("deadline_exceeded: "), "{first}");
        second
    });
    assert_eq!(chain.lists("anna").await, "ok");
}

/// Nobody waits longer for them, so the neighbour would work for an answer that no one hears.
#[tokio::test]
async fn a_neighbour_that_whoever_decides_asks_has_no_longer_than_they() {
    let steps = Arc::new(OnceLock::new());
    let way = Arc::<OnceLock<Steps>>::clone(&steps);
    let authz = Authz::by(move |question: Question| {
        let way = Arc::clone(&way);
        async move {
            if question.permissions.len() > 1 {
                let read: BoxFuture<'_, Done> = way.get().unwrap().ways().read().boxed();
                read.await.map_err(|error| error.to_string())?;
            }
            Ok::<_, String>(question.permissions)
        }
    });
    let chain = Chain::start(authz).await;
    assert!(steps.set(chain.steps.clone()).is_ok());
    let heard = Arc::new(Mutex::new(Vec::new()));
    let writes = Arc::clone(&heard);
    chain.steps.on("read", move |_, known| {
        let until = known.get::<Until>().unwrap().0.unwrap();
        let has = until.saturating_duration_since(Instant::now());
        writes.lock().unwrap().push(has);
        ready(Ok(()))
    });
    for (how, way) in chain.ways() {
        assert_eq!(chain.lend(&way, chain.by("anna")).await, "ok", "{how}");
        let heard = std::mem::take(&mut *heard.lock().unwrap());
        assert!(heard[0] <= Duration::from_secs(3), "{how}: {heard:?}");
    }
}

/// One permission that whoever decides does not know, or cannot answer, is the trouble of its method alone.
#[tokio::test]
async fn one_permission_without_an_answer() {
    for none in [
        r#"{"decision":false,"context":{"error":{"status":400,"message":"relation not found"}}}"#,
        r#"{"decision":true,"context":{"error":{"status":500,"message":"no database"}}}"#,
        "{}",
        r#"{"decision":null}"#,
    ] {
        let none: Value = serde_json::from_str(none).unwrap();
        let (authz, rights) = asked().await;
        rights.answer_with(move |_| {
            let all = OF_THE_CHAIN.map(|one| match one {
                "copies.take" => none.clone(),
                _ => json!({ "decision": true, "context": { "error": null } }),
            });
            axum::Json(json!({ "evaluations": all })).into_response()
        });
        let chain = Chain::start(authz).await;
        chain.steps.on("lend", async |steps: Steps, _| {
            for _ in 0..2 {
                assert_eq!(words_of(steps.ways().take().await), NOBODY_SAYS);
            }
            steps.ways().read().await
        });
        assert_eq!(chain.lends().await, "ok");
        assert_eq!(rights.asked().len(), 3);
    }
}

/// Not everybody who decides takes a list, or one that is so long, or one with a permission that they do not
/// know. Then those are asked for that are needed, each once for a call.
#[tokio::test]
async fn whoever_takes_no_list() {
    for status in [400, 403, 404, 405, 410, 413, 414, 415, 422, 501] {
        let (authz, rights) = asked().await;
        rights.answer_with(move |asked| {
            if asked.path == "/access/v1/evaluations" {
                with(status, "51 checks, the maximum allowed is 50")(asked)
            } else {
                with(200, r#"{"decision":true}"#)(asked)
            }
        });
        let decides = Arc::clone(&authz.decides);
        let chain = Chain::start(authz).await;
        chain.steps.on("lend", async |steps: Steps, _| {
            // Of those who wait together each may need to know something else.
            let ways = steps.ways();
            let both = (0..10).map(|_| async { tokio::try_join!(ways.take(), ways.read()) });
            let all: Result<Vec<_>, _> = join_all(both).await.into_iter().collect();
            all.map(drop)
        });
        let paths = || {
            let all = rights.asked();
            let lists = all.iter().filter(|one| one.path.ends_with('s')).count();
            (lists, all.len() - lists)
        };
        assert_eq!(chain.lends().await, "ok", "{status}");
        assert_eq!(paths(), (1, 3), "{status}");
        assert_eq!(chain.lends().await, "ok", "{status}");
        assert_eq!(paths(), (0, 3), "{status}: it is not tried at every call");
        // But once in a while: there may be another version of whoever decides.
        let Who::Service(service) = &decides.who else {
            panic!("it is a service");
        };
        service.list_was_not_taken_long_ago();
        assert_eq!(chain.lends().await, "ok", "{status}");
        assert_eq!(paths(), (1, 3), "{status}");
    }
}

/// An answer that says nothing of the question is none, and nobody asks for each by itself.
#[tokio::test]
async fn whoever_is_busy_is_not_asked_more() {
    for status in [401, 408, 429, 500, 503] {
        let (authz, rights) = asked().await;
        rights.answer_with(with(status, ""));
        let chain = Chain::start(authz).await;
        for _ in 0..2 {
            assert_eq!(chain.lends().await, NOBODY_SAYS, "{status}");
            let paths: Vec<_> = rights.asked().into_iter().map(|one| one.path).collect();
            assert_eq!(paths, ["/access/v1/evaluations"], "{status}");
        }
    }
}
