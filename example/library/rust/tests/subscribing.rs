//! One component publishes, and another one has subscribed to the method that streams it: in the same
//! program, where the time is often that of Tokio, which goes on at once when nobody has anything to do, and
//! over the network.

#[cfg(test)]
mod subscribing {
    use std::{
        collections::HashMap,
        env,
        fmt::Display,
        future::ready,
        io,
        net::SocketAddr,
        process,
        sync::{Arc, Mutex, atomic::AtomicUsize, atomic::Ordering::Relaxed},
        time::Duration,
    };

    use books_api::{
        Book, BooksServiceClient, CopiesService, CopiesServiceExt as _, Genre, GetBookRequest,
        GetBookResponse, ReturnCopyRequest, ReturnCopyResponse, ReturnedBook, TakeCopyRequest,
        TakeCopyResponse, WatchReturnsRequest, WatchReturnsResponse,
        books_service::{GetBook, WatchReturns},
    };
    use connectrpc::{
        ConnectError, ErrorCode, Interceptor, Next, RequestContext, RequestHead, Response, Router,
        ServiceRequest, ServiceResult, ServiceStream, async_trait, handler_fn,
        interceptor::{UnaryRequest, UnaryResponse},
        streaming_handler_fn,
    };
    use futures_util::{StreamExt as _, stream};
    use serde_json::Value;
    use tokio::{
        io::AsyncWriteExt as _,
        net::{TcpListener, TcpStream},
        sync::{Notify, Semaphore},
        task::{JoinHandle, yield_now},
        time::{Instant, sleep, timeout},
    };
    use tower::ServiceExt as _;
    use unisono::{
        CancellationToken, Component, Delivery, End, Extension, Follow, InputCheck, Neighbour,
        Program, Publisher, Rpc as _, Subscriber, knowing,
        log::{self, Trace},
        test_support::stand_in,
    };

    /// What the data hold, as an error would quote it.
    const PRIVATE: &str = "somebody@example.test";

    const WATCH_RETURNS: &str = "/library.books.v1.BooksService/WatchReturns";

    /// How many messages may wait for a subscriber, beside the one that it is at.
    const MOST: u32 = 10_000;

    const SECOND: Duration = Duration::from_secs(1);

    fn book(id: impl Display) -> ReturnedBook {
        let (id, book) = (Some(id.to_string()), Book::default().with_title(PRIVATE));
        ReturnedBook {
            event_id: id,
            book: book.into(),
            ..ReturnedBook::default()
        }
    }

    fn told(returned: ReturnedBook) -> WatchReturnsResponse {
        WatchReturnsResponse {
            returned: returned.into(),
            ..WatchReturnsResponse::default()
        }
    }

    fn novel() -> Book {
        let book = Book::default().with_id("a-book").with_title("A title");
        let book = book.with_author("Somebody").with_copies(0);
        book.with_genre(Genre::GENRE_NOVEL)
    }

    /// Says of the options that are left that it carries them out.
    struct Ignores;

    impl Interceptor for Ignores {}

    impl Extension for Ignores {
        fn options(&self) -> &'static [&'static str] {
            &["unisono.auth.v1.callers", "library.journal.v1.journaled"]
        }
    }

    fn with(mut more: Vec<Arc<dyn Extension>>) -> Program {
        more.extend([
            Arc::new(Ignores) as Arc<dyn Extension>,
            Arc::new(InputCheck),
        ]);
        Program::new("test", "0.0.0", &[books_api::CONTRACT], more).unwrap()
    }

    type Stream = ServiceStream<WatchReturnsResponse>;

    /// The one method that streams, as this does it, and one that gives a book.
    fn streams(
        does: impl Fn(WatchReturnsRequest) -> Result<Stream, ConnectError> + Send + Sync + 'static,
    ) -> Router {
        let does = move |_: RequestContext, asked| ready(does(asked).and_then(Response::ok));
        let (service, method) = WATCH_RETURNS[1..].split_once('/').unwrap();
        let router = stand_in::<GetBook>(|_| {
            Ok(GetBookResponse {
                book: novel().into(),
                ..GetBookResponse::default()
            })
        });
        let router = router.route_server_stream(service, method, streaming_handler_fn(does));
        router.with_spec(WatchReturns::SPEC)
    }

    /// Tells of the books that come back.
    struct Shelf {
        returned: Publisher<ReturnedBook>,
        /// Whoever listens has one too.
        listen: Arc<()>,
    }

    impl Shelf {
        fn listen(&self) -> usize {
            Arc::strong_count(&self.listen) - 1
        }
    }

    fn shelf(program: &Program) -> (Shelf, Component) {
        let (returned, listen) = (program.publisher(), Arc::new(()));
        let (all, one) = (returned.clone(), Arc::downgrade(&listen));
        let answers = streams(move |asked| {
            let (all, one, book) = (all.all(), one.upgrade(), asked.book_id);
            let fits = move |it: &ReturnedBook| ready(book.is_none() || it.event_id == book);
            let tells = move |it| {
                assert!(one.is_some());
                Ok(told(it))
            };
            Ok(all.filter(fits).map(tells).boxed())
        });
        (
            Shelf { returned, listen },
            program.component(answers).unwrap(),
        )
    }

    fn near(program: &Program) -> (Shelf, Neighbour) {
        let (shelf, component) = shelf(program);
        (shelf, program.nearby(&component))
    }

    /// Lets the subscriber hear of all books that come back to this neighbour.
    async fn watches(
        program: &Program,
        to: &Neighbour,
        subscriber: impl Subscriber<WatchReturnsResponse>,
    ) -> Result<(), ConnectError> {
        let all = WatchReturnsRequest::default();
        program.subscribe::<WatchReturns>(to, all, subscriber).await
    }

    /// Publishes a book that is brought back, so many times, and only when its work is done.
    struct Returning {
        publisher: Publisher<ReturnedBook>,
        takes: Duration,
        times: usize,
    }

    #[expect(
        refining_impl_trait,
        reason = "the generated interface promises less than what stands here"
    )]
    impl CopiesService for Returning {
        #[expect(clippy::unused_async_trait_impl, reason = "it waits for nothing")]
        async fn take_copy(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, TakeCopyRequest>,
        ) -> ServiceResult<TakeCopyResponse> {
            Response::ok(TakeCopyResponse {
                book: novel().into(),
                ..TakeCopyResponse::default()
            })
        }

        async fn return_copy(
            &self,
            _: RequestContext,
            request: ServiceRequest<'_, ReturnCopyRequest>,
        ) -> ServiceResult<ReturnCopyResponse> {
            sleep(self.takes).await;
            for _ in 0..self.times {
                self.publisher.publish(book(request.id.unwrap_or_default()));
            }
            Response::ok(ReturnCopyResponse {
                book: novel().into(),
                ..ReturnCopyResponse::default()
            })
        }
    }

    #[derive(Debug, thiserror::Error)]
    enum Broken {
        #[error("{PRIVATE}")]
        Plain,
        #[error("a neighbour: {0}")]
        Neighbour(#[from] ConnectError),
    }

    /// Keeps the numbers of what it gets.
    #[derive(Default)]
    struct Inbox {
        got: Mutex<Vec<String>>,
        /// How long it takes for each.
        takes: Duration,
        /// It is stuck at the first one until then.
        goes: Option<Arc<Notify>>,
        /// It does not do what some of the data want.
        stumbles: bool,
        /// It publishes each once more.
        again: Publisher<ReturnedBook>,
    }

    impl Inbox {
        fn slow(takes: Duration) -> Arc<Self> {
            Arc::new(Self {
                takes,
                ..Self::default()
            })
        }

        fn many(&self) -> usize {
            self.got.lock().unwrap().len()
        }

        /// Compares all that came since the last time.
        fn has<Id: ToString>(&self, expected: impl IntoIterator<Item = Id>) {
            let got = std::mem::take(&mut *self.got.lock().unwrap());
            let expected: Vec<_> = expected.into_iter().map(|id| id.to_string()).collect();
            assert_eq!(got, expected);
        }
    }

    impl Subscriber<WatchReturnsResponse> for Inbox {
        type Error = Broken;

        async fn receive(&self, one: &WatchReturnsResponse) -> Result<(), Broken> {
            let id = one.returned.event_id.clone().unwrap_or_default();
            let is_first = {
                let mut got = self.got.lock().unwrap();
                got.push(id.clone());
                got.len() == 1
            };
            if let Some(goes) = self.goes.as_ref().filter(|_| is_first) {
                goes.notified().await;
            }
            if !self.takes.is_zero() {
                sleep(self.takes).await;
            }
            self.again.publish(book(&id));
            match id.as_str() {
                "error" if self.stumbles => Err(Broken::Plain),
                "code" if self.stumbles => Err(ConnectError::unavailable(PRIVATE).into()),
                "panic" if self.stumbles => panic!("{PRIVATE}"),
                _ => Ok(()),
            }
        }
    }

    /// Lets so much time go by, and all do what they have to do by then.
    async fn pass(most: Duration) {
        sleep(most + Duration::from_millis(1)).await;
    }

    /// Waits until this is so.
    async fn until(what: &str, is: impl Fn() -> bool) {
        let waits = async {
            while !is() {
                sleep(Duration::from_millis(2)).await;
            }
        };
        let came = timeout(20 * SECOND, waits).await;
        came.unwrap_or_else(|_| panic!("{what} does not come"));
    }

    /// A program that answers, until it is told to stop.
    struct There {
        address: SocketAddr,
        stop: CancellationToken,
        served: JoinHandle<io::Result<()>>,
    }

    impl There {
        async fn with(program: &Program, routes: axum::Router, at: &str) -> Self {
            let (program, stop) = (program.clone(), CancellationToken::new());
            let listener = TcpListener::bind(at).await.unwrap();
            let address = listener.local_addr().unwrap();
            let until = stop.clone().cancelled_owned();
            let served = async move { program.serve(listener, routes, until).await };
            let served = tokio::spawn(served);
            yield_now().await;
            Self {
                address,
                stop,
                served,
            }
        }

        async fn open(program: &Program, component: Component, at: &str) -> Self {
            Self::with(program, program.open(&[component]).unwrap(), at).await
        }

        /// It answers nobody, until it is told to stop.
        async fn quiet(program: &Program) -> Self {
            Self::with(program, axum::Router::new(), "127.0.0.1:0").await
        }

        async fn ends(self) -> Duration {
            let begun = Instant::now();
            self.stop.cancel();
            self.served.await.unwrap().unwrap();
            begun.elapsed()
        }

        /// Each way from another program.
        fn ways(&self, from: &Program) -> [(&'static str, Neighbour); 3] {
            let address = format!("http://{}", self.address);
            let to = || from.at(address.parse().unwrap()).unwrap();
            [
                ("HTTP/1.1", to()),
                ("HTTP/2", to().over_http2().unwrap()),
                ("gRPC", to().over_grpc().unwrap()),
            ]
        }
    }

    /// For a subscriber it is the same whether the neighbour lives in its program: each message comes once and
    /// in its order, for longer than any call may take and a connection rests, and whoever asks for one book
    /// hears of that one.
    #[tokio::test]
    async fn a_subscriber_gets_what_is_published_wherever_the_neighbour_lives() {
        const CALL: Duration = Duration::from_millis(300);
        let program = with(vec![]).with_time_for_a_call(CALL, CALL).unwrap();
        let program = program.with_time_to_rest(CALL);
        let (shelf, component) = shelf(&program);
        let to = program.nearby(&component);
        let there = There::open(&program, component, "127.0.0.1:0").await;
        let here = with(vec![]);
        let ways = there.ways(&here).map(|(how, to)| (how, &here, to));
        let mut all = Vec::new();
        for (how, by, to) in ways.into_iter().chain([("memory", &program, to)]) {
            let (every, seventh) = (Arc::<Inbox>::default(), Arc::<Inbox>::default());
            watches(by, &to, Arc::clone(&every)).await.unwrap();
            let asked = WatchReturnsRequest::default().with_book_id("7");
            let subscriber = Arc::clone(&seventh);
            let begun = by.subscribe::<WatchReturns>(&to, asked, subscriber).await;
            begun.unwrap();
            all.push((how, every, seventh));
        }
        until("the beginning", || shelf.listen() == 8).await;
        shelf.returned.publish(book(0));
        sleep(4 * CALL).await;
        for id in 1..=1000 {
            shelf.returned.publish(book(id));
        }
        // The program that publishes ends, and gives all the rest before.
        there.ends().await;
        for (how, every, seventh) in all {
            until(how, || every.many() >= 1001).await;
            every.has(0..=1000);
            seventh.has([7]);
        }
        here.finish().await;
    }

    /// Whoever publishes waits for nobody. One who is too slow gets what waits for them, without a hole, and
    /// then the end.
    #[test]
    fn the_stream_of_whoever_is_too_slow_ends_with_an_error() {
        let Some(said) = said_by("the_stream_of_whoever_is_too_slow_ends_with_an_error") else {
            return until_done(async {
                let program = with(vec![]);
                let (shelf, to) = near(&program);
                let goes = Arc::new(Notify::new());
                let slow = Arc::new(Inbox {
                    goes: Some(Arc::clone(&goes)),
                    ..Inbox::default()
                });
                let quick = Arc::new(Inbox::default());
                for one in [&slow, &quick] {
                    watches(&program, &to, Arc::clone(one)).await.unwrap();
                }
                for id in 0..=MOST + 5 {
                    shelf.returned.publish(book(id));
                    pass(Duration::ZERO).await;
                }
                quick.has(0..=MOST + 5);
                goes.notify_one();
                pass(Duration::ZERO).await;
                slow.has(0..=MOST);
                // It asks again by itself.
                pass(2 * SECOND).await;
                slow.got.lock().unwrap().push("before".to_owned());
                shelf.returned.publish(book("after it"));
                pass(Duration::ZERO).await;
                slow.has(["before", "after it"]);
                quick.has(["after it"]);
                program.finish().await;
            });
        };
        let warnings = lines_of(&said, "WARN");
        assert_eq!(warnings.len(), 1, "{said}");
        assert_eq!(warnings[0]["target"], "unisono::subscribe");
        assert_eq!(warnings[0]["code"], "resource_exhausted");
    }

    /// The same holds for a program that is none of ours, whatever it asks with.
    #[tokio::test]
    async fn whoever_listens_from_outside_hears_that_they_are_too_slow() {
        let (program, here) = (with(vec![]), with(vec![]));
        let (shelf, component) = shelf(&program);
        let there = There::open(&program, component, "127.0.0.1:0").await;
        let large = " ".repeat(4096);
        for (how, to) in there.ways(&here) {
            let client = to.client(BooksServiceClient::new);
            let asked = WatchReturnsRequest::default();
            let mut all = client.watch_returns(asked).await.unwrap();
            until("the beginning", || shelf.listen() == 1).await;
            let sent = 3 * MOST;
            for id in 0..sent {
                let mut one = book(id);
                one.book = Book::default().with_title(large.as_str()).into();
                shelf.returned.publish(one);
                if id % 100 == 0 {
                    yield_now().await;
                }
            }
            let mut next = 0;
            let error = loop {
                match all.message().await {
                    Ok(one) => {
                        let one = one.unwrap().to_owned_message();
                        assert_eq!(one.returned.event_id, Some(next.to_string()), "{how}");
                        next += 1;
                    }
                    Err(error) => break error,
                }
            };
            assert_eq!(error.code, ErrorCode::ResourceExhausted, "{how}: {error}");
            assert!(next >= MOST && next < sent, "{how}: {next}");
            until("its end", || shelf.listen() == 0).await;
        }
        there.ends().await;
    }

    #[test]
    fn an_error_and_a_panic_end_nothing_else() {
        let Some(said) = said_by("an_error_and_a_panic_end_nothing_else") else {
            return until_done(async {
                let program = with(vec![Arc::new(log::Calls::new())]);
                let (shelf, to) = near(&program);
                let bad = Arc::new(Inbox {
                    stumbles: true,
                    ..Inbox::default()
                });
                let good = Arc::new(Inbox::default());
                for one in [&bad, &good] {
                    watches(&program, &to, Arc::clone(one)).await.unwrap();
                }
                let all = ["first", "error", "second", "code", "panic", "last"];
                for id in all {
                    shelf.returned.publish(book(id));
                    pass(Duration::ZERO).await;
                }
                // Nothing is tried again.
                pass(3600 * SECOND).await;
                bad.has(all);
                good.has(all);
            });
        };
        assert!(!said.contains(PRIVATE), "{said}");
        let errors = lines_of(&said, "ERROR");
        let fields: Vec<_> = errors
            .iter()
            .map(|line| {
                let what = line["types"].as_str().or(line["code"].as_str());
                what.or(line["place"].as_str()).unwrap().to_owned()
            })
            .collect();
        let [types, code, place, broke] = &fields[..] else {
            panic!("{said}")
        };
        assert_eq!(types, "subscribing::subscribing::Broken");
        assert_eq!(code, "unavailable");
        assert!(place.contains("subscribing.rs:"), "{place}");
        assert_eq!(broke, "internal");
        // The lines of one delivery have the same number, and the name of the message.
        let span = |line: &Value| line["spans"][0].clone();
        let of = span(&errors[3]);
        assert_eq!(of, span(&errors[2]));
        assert_eq!(of["data"], "library.books.v1.WatchReturnsResponse");
        assert_eq!(of["trace"].as_str().unwrap().len(), 32);
        let received = lines_of(&said, "INFO");
        let received = received.iter().filter(|line| line["message"] == "received");
        let (mut codes, mut numbers) = (HashMap::new(), Vec::new());
        for line in received {
            *codes.entry(line["code"].as_str().unwrap()).or_insert(0) += 1;
            numbers.push(span(line)["trace"].to_string());
        }
        let expected = [
            ("ok", 9),
            ("unknown", 1),
            ("unavailable", 1),
            ("internal", 1),
        ];
        assert_eq!(codes, HashMap::from(expected));
        // Each begins a chain of its own.
        numbers.sort();
        numbers.dedup();
        assert_eq!(numbers.len(), 12);
    }

    /// Works longer than a call may take, and tells when it is dropped.
    struct Deaf(Arc<Semaphore>);

    impl Subscriber<WatchReturnsResponse> for Deaf {
        type Error = Broken;

        async fn receive(&self, one: &WatchReturnsResponse) -> Result<(), Broken> {
            if one.returned.event_id.as_deref() == Some("long") {
                sleep(3600 * SECOND).await;
            }
            self.0.add_permits(1);
            Ok(())
        }
    }

    #[test]
    fn a_subscriber_has_as_much_time_as_a_call() {
        let Some(said) = said_by("a_subscriber_has_as_much_time_as_a_call") else {
            return until_done(async {
                let program = with(vec![]).with_time_for_a_call(SECOND, 2 * SECOND);
                let program = program.unwrap();
                let (shelf, to) = near(&program);
                let done = Arc::new(Semaphore::new(0));
                watches(&program, &to, Deaf(Arc::clone(&done)))
                    .await
                    .unwrap();
                let begun = Instant::now();
                shelf.returned.publish(book("long"));
                shelf.returned.publish(book("short"));
                program.finish().await;
                assert_eq!(done.available_permits(), 1);
                assert!(begun.elapsed() >= 2 * SECOND && begun.elapsed() < 3 * SECOND);
            });
        };
        let errors = lines_of(&said, "ERROR");
        assert_eq!(errors.len(), 1, "{said}");
        assert_eq!(errors[0]["code"], "deadline_exceeded");
    }

    struct Breaks;

    impl Drop for Breaks {
        fn drop(&mut self) {
            panic!("{PRIVATE}");
        }
    }

    /// Takes too long for the first one, and breaks when that is dropped.
    struct Falls(Arc<Inbox>);

    impl Subscriber<WatchReturnsResponse> for Falls {
        type Error = Broken;

        async fn receive(&self, one: &WatchReturnsResponse) -> Result<(), Broken> {
            self.0.receive(one).await?;
            if one.returned.event_id.as_deref() == Some("1") {
                let _breaks = Breaks;
                sleep(3600 * SECOND).await;
            }
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_that_breaks_when_its_time_is_over_ends_nothing_else() {
        let program = with(vec![]);
        let (shelf, to) = near(&program);
        let kept = Arc::new(Inbox::default());
        watches(&program, &to, Falls(Arc::clone(&kept)))
            .await
            .unwrap();
        for id in 1..=3 {
            shelf.returned.publish(book(id));
        }
        timeout(3600 * SECOND, program.finish()).await.unwrap();
        kept.has(1..=3);
    }

    /// A test makes many programs, and a subscriber often has the way to the neighbour that publishes.
    #[tokio::test(start_paused = true)]
    async fn a_subscriber_goes_with_its_program() {
        let program = with(vec![]);
        let (shelf, to) = near(&program);
        let kept = Arc::new(Inbox::default());
        watches(&program, &to, Arc::clone(&kept)).await.unwrap();
        shelf.returned.publish(book("one"));
        program.finish().await;
        // The last task has to end too.
        pass(Duration::ZERO).await;
        kept.has(["one"]);
        let who = "somebody still has the subscriber";
        assert_eq!(Arc::strong_count(&kept), 1, "{who}");
        // Nobody is there any more.
        shelf.returned.publish(book("two"));
        pass(Duration::ZERO).await;
        kept.has([""; 0]);
    }

    /// It never waits for anything, neither does what it listens to, and the runtime has one thread.
    #[tokio::test]
    async fn a_busy_subscriber_leaves_others_their_turn() {
        let program = with(vec![]);
        let all = streams(|_| Ok(stream::repeat_with(|| Ok(told(book("one")))).boxed()));
        let to = program.nearby(&program.component(all).unwrap());
        let kept = Arc::new(Inbox::default());
        watches(&program, &to, Arc::clone(&kept)).await.unwrap();
        until("the first ones", || kept.many() > 1000).await;
        let ended = timeout(5 * SECOND, program.finish()).await;
        ended.unwrap();
        pass(Duration::ZERO).await;
        let many = kept.many();
        pass(SECOND / 10).await;
        assert_eq!(kept.many(), many, "it goes on");
    }

    #[derive(Clone)]
    struct Reader;

    /// Looks at what is known in its work, by a call that it makes.
    struct Asks(Neighbour, Arc<Mutex<Vec<String>>>);

    impl Subscriber<WatchReturnsResponse> for Asks {
        type Error = Broken;

        async fn receive(&self, _: &WatchReturnsResponse) -> Result<(), Broken> {
            let client = self.0.client(BooksServiceClient::new);
            let asked = client.get_book(GetBookRequest::default().with_id("one"));
            knowing(Mark(Arc::clone(&self.1)), asked).await?;
            Ok(())
        }
    }

    #[derive(Clone)]
    struct Mark(Arc<Mutex<Vec<String>>>);

    /// Notes what is known where a call goes out.
    struct Notes;

    impl Interceptor for Notes {}

    impl Extension for Notes {
        fn follow_out(&self, call: &mut unisono::Outgoing<'_>) -> Option<Box<dyn Follow>> {
            let Mark(seen) = call.answered.get()?;
            let trace = call.answered.get::<Trace>().map(|trace| trace.id.clone());
            let has_reader = call.answered.get::<Reader>().is_some();
            let known = format!("{} {has_reader}", trace.unwrap_or_default());
            seen.lock().unwrap().push(known);
            None
        }
    }

    /// Who has called stays with the call, and who has subscribed with the subscription.
    #[tokio::test(start_paused = true)]
    async fn a_subscriber_works_in_nobodys_name() {
        let program = with(vec![Arc::new(Notes)]);
        let (shelf, to) = near(&program);
        let seen = Arc::default();
        let asks = Asks(to.clone(), Arc::clone(&seen));
        let asked = Arc::default();
        let subscribes = knowing(Mark(Arc::clone(&asked)), watches(&program, &to, asks));
        Box::pin(knowing(Reader, subscribes)).await.unwrap();
        // The question has a name, and the work none.
        assert_eq!(*asked.lock().unwrap(), [" true"]);
        let headers = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let name = http::HeaderName::from_static("traceparent");
        let headers = [(name, headers.parse().unwrap())];
        let trace = Trace::read(&http::HeaderMap::from_iter(headers)).unwrap();
        let in_a_call = async { shelf.returned.publish(book("one")) };
        knowing(Reader, knowing(trace, in_a_call)).await;
        program.finish().await;
        assert_eq!(*seen.lock().unwrap(), [" false"]);
    }

    #[tokio::test]
    async fn an_empty_publisher_reaches_nobody() {
        let none = Publisher::default();
        none.publish(book("one"));
        assert_eq!(none.all().count().await, 0);
    }

    #[test]
    fn a_neighbour_in_the_program_refuses_the_one_who_subscribes() {
        let test = "a_neighbour_in_the_program_refuses_the_one_who_subscribes";
        let Some(said) = said_by(test) else {
            return until_done(async {
                let program = with(vec![]);
                let denied = ConnectError::permission_denied("Not today.");
                let refusal = Arc::new(Mutex::new(Some(denied)));
                let (publisher, kept) = (program.publisher(), Arc::new(Inbox::default()));
                let (returned, no) = (publisher.clone(), Arc::clone(&refusal));
                let all = streams(move |_| match &*no.lock().unwrap() {
                    Some(why) => Err(why.clone()),
                    None => Ok(returned.all().map(told).map(Ok).boxed()),
                });
                let to = program.nearby(&program.component(all).unwrap());
                let error = watches(&program, &to, Arc::clone(&kept)).await.unwrap_err();
                let said = (error.code, error.message.as_deref());
                assert_eq!(said, (ErrorCode::PermissionDenied, Some("Not today.")));
                let wrong = WatchReturnsRequest::default().with_book_id("NO SUCH NUMBER");
                let subscriber = Arc::clone(&kept);
                let refused = program.subscribe::<WatchReturns>(&to, wrong, subscriber);
                assert_eq!(refused.await.unwrap_err().code, ErrorCode::InvalidArgument);
                // Nobody has to begin before another one.
                *refusal.lock().unwrap() = Some(ConnectError::unavailable("Not yet."));
                watches(&program, &to, Arc::clone(&kept)).await.unwrap();
                pass(10 * SECOND).await;
                *refusal.lock().unwrap() = None;
                pass(2 * SECOND).await;
                publisher.publish(book("one"));
                pass(60 * SECOND).await;
                kept.has(["one"]);
            });
        };
        let warnings = lines_of(&said, "WARN");
        assert_eq!(warnings.len(), 1, "{said}");
        assert_eq!(warnings[0]["code"], "unavailable");
        let data = "library.books.v1.WatchReturnsResponse";
        assert_eq!(warnings[0]["data"], data);
        assert_eq!(warnings[0]["subscriber"], "subscribing::subscribing::Inbox");
        let good: Vec<_> = lines_of(&said, "INFO");
        assert_eq!(good.len(), 1, "{said}");
        assert_eq!(good[0]["message"], "the neighbour is heard again");
    }

    #[tokio::test]
    async fn nobody_subscribes_over_mcp() {
        let program = with(vec![]);
        let to = program.at("http://127.0.0.1:1".parse().unwrap()).unwrap();
        let to = to.over_mcp("/mcp").unwrap();
        let error = watches(&program, &to, Inbox::default()).await.unwrap_err();
        let said = (error.code, error.message.as_deref());
        let expected = "A tool of MCP does not stream.";
        assert_eq!(said, (ErrorCode::Unimplemented, Some(expected)));
    }

    type Last = Option<Result<WatchReturnsResponse, ConnectError>>;
    type Ends = fn() -> Last;

    /// A method that ends its stream by itself has said all. One that has broken has not.
    #[tokio::test]
    async fn only_a_stream_that_ends_well_is_over() {
        let gone = || Some(Err(ConnectError::permission_denied("Gone.")));
        let ends = [
            ("well", (|| None) as Ends, 1),
            ("with an error", gone, 2),
            ("with a panic", || panic!("{PRIVATE}"), 2),
        ];
        let mut all = Vec::new();
        for (name, end, times) in ends {
            for over_network in [false, true] {
                let (program, asked) = (with(vec![]), Arc::new(AtomicUsize::new(0)));
                let many = Arc::clone(&asked);
                let answers = streams(move |_| {
                    if many.fetch_add(1, Relaxed) > 0 {
                        return Ok(stream::pending().boxed());
                    }
                    let last = stream::once(ready(Ok(told(book("the last")))));
                    let end = stream::once(async move { end() }).filter_map(ready);
                    Ok(last.chain(end).boxed())
                });
                let component = program.component(answers).unwrap();
                let mut to = program.nearby(&component);
                let there = There::open(&program, component, "127.0.0.1:0").await;
                if over_network {
                    let [(_, over_http1), ..] = there.ways(&program);
                    to = over_http1;
                }
                let kept = Arc::new(Inbox::default());
                watches(&program, &to, Arc::clone(&kept)).await.unwrap();
                let which = format!("{name}, over the network: {over_network}");
                all.push((which, there, kept, asked, times));
            }
        }
        sleep(3 * SECOND).await;
        for (which, there, kept, asked, times) in all {
            assert_eq!(asked.load(Relaxed), times, "{which}");
            kept.has(["the last"]);
            let took = there.ends().await;
            assert!(took < SECOND, "{which}: it ends after {took:?}");
        }
    }

    /// What no protocol carries does not pass in memory either.
    #[test]
    fn a_stream_in_memory_holds_to_what_the_network_carries() {
        let Some(said) = said_by("a_stream_in_memory_holds_to_what_the_network_carries") else {
            return until_done(async {
                let program = with(vec![]).with_largest_message(1000);
                let mut large = book("large");
                large.book = Book::default().with_title(" ".repeat(2000)).into();
                let large = told(large);
                let all = streams(move |_| Ok(stream::iter([Ok(large.clone())]).boxed()));
                let to = program.nearby(&program.component(all).unwrap());
                let kept = Arc::new(Inbox::default());
                watches(&program, &to, Arc::clone(&kept)).await.unwrap();
                pass(Duration::ZERO).await;
                kept.has([""; 0]);
                let client = to.client(BooksServiceClient::new);
                let asked = WatchReturnsRequest::default();
                let mut read = client.watch_returns(asked).await.unwrap();
                let error = read.message().await.unwrap_err();
                assert_eq!(error.code, ErrorCode::ResourceExhausted);
            });
        };
        let warnings = lines_of(&said, "WARN");
        assert_eq!(warnings.len(), 1, "{said}");
        assert_eq!(warnings[0]["code"], "resource_exhausted");
    }

    /// An address that nobody takes while its program is away. Whoever asks the system for a free port, as
    /// all other tests do, gets one of 32768 or more.
    fn of_its_own() -> String {
        let begin = std::process::id() % 5000;
        let all = (0..100).map(|nth| format!("127.0.0.1:{}", 25_000 + (begin + nth) % 5000));
        let mut free = all.filter(|address| std::net::TcpListener::bind(address).is_ok());
        free.next().expect("no port is free")
    }

    /// A program is away for a while, and another one comes to its address.
    #[test]
    fn a_neighbour_that_comes_back_is_heard_again() {
        let Some(said) = said_by("a_neighbour_that_comes_back_is_heard_again") else {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            return runtime.block_on(async {
                let (first, second, here) = (with(vec![]), with(vec![]), with(vec![]));
                let (shelf_of_first, component) = shelf(&first);
                let address = of_its_own();
                let there = There::open(&first, component, &address).await;
                let ways = there.ways(&here);
                let kept = ways.each_ref().map(|_| Arc::new(Inbox::default()));
                for ((_, to), kept) in ways.iter().zip(&kept) {
                    watches(&here, to, Arc::clone(kept)).await.unwrap();
                }
                until("the beginning", || shelf_of_first.listen() == 3).await;
                shelf_of_first.returned.publish(book("before"));
                there.ends().await;
                sleep(4 * SECOND).await;
                let (shelf_of_second, component) = shelf(&second);
                let there = There::open(&second, component, &address).await;
                until("the beginning", || shelf_of_second.listen() == 3).await;
                shelf_of_second.returned.publish(book("after"));
                for kept in kept {
                    until("the message", || kept.many() == 2).await;
                    kept.has(["before", "after"]);
                }
                here.finish().await;
                there.ends().await;
            });
        };
        let warnings = lines_of(&said, "WARN");
        // That it has stopped, and that nobody is there. However often that is so, once is enough.
        assert_eq!(warnings.len(), 6, "{said}");
        for one in &warnings {
            assert_eq!(one["code"], "unavailable");
            assert_eq!(one["address"], "127.0.0.1");
        }
        let refused = warnings.iter().filter(|one| {
            let why = one["why"].as_str().unwrap_or_default();
            why.to_lowercase().contains("refused")
        });
        assert_eq!(refused.count(), 3, "{said}");
    }

    /// All that comes of it, and how it ends.
    async fn reads(to: Neighbour) -> (Vec<String>, Option<ConnectError>) {
        let books = to.client(BooksServiceClient::new);
        let all = WatchReturnsRequest::default();
        let mut answers = books.watch_returns(all).await.unwrap();
        let mut got = Vec::new();
        loop {
            match answers.message().await {
                Ok(Some(one)) => {
                    let one = one.to_owned_message();
                    got.push(one.returned.event_id.clone().unwrap_or_default());
                }
                end => return (got, end.err()),
            }
        }
    }

    /// Its stream ends when the last of both is out, and at once when something is missing in it.
    #[tokio::test(start_paused = true)]
    async fn a_method_may_listen_to_two_publishers() {
        let program = with(vec![]);
        let (one, other) = (program.publisher(), program.publisher());
        let (all, all_others) = (one.clone(), other.clone());
        let tells = streams(move |_| {
            let both = stream::select(all.all(), all_others.all());
            Ok(both.map(|one| Ok(told(one))).boxed())
        });
        let to = program.nearby(&program.component(tells).unwrap());
        let slow = tokio::spawn(reads(to.clone()));
        pass(SECOND).await;
        other.publish(book("first"));
        for id in 0..=MOST {
            one.publish(book(id));
        }
        other.publish(book("the other"));
        let (got, why) = slow.await.unwrap();
        assert_eq!(why.unwrap().code, ErrorCode::ResourceExhausted);
        assert!(got.len() > MOST as usize, "{}", got.len());
        assert!(!got.contains(&MOST.to_string()));
        let late = tokio::spawn(reads(to));
        pass(SECOND).await;
        one.publish(book("one"));
        for id in 1..=100 {
            other.publish(book(id));
        }
        program.finish().await;
        let (got, why) = late.await.unwrap();
        let why = why.unwrap();
        assert_eq!(
            why.message.as_deref(),
            Some("The program stops. Ask again.")
        );
        assert_eq!(got.len(), 101);
    }

    /// One that listens no more, and goes on by itself, does not hold up the end of the program.
    #[tokio::test(start_paused = true)]
    async fn a_method_may_stop_to_listen() {
        let program = with(vec![]);
        let returned = program.publisher();
        let all = returned.clone();
        let tells = streams(move |_| {
            let first = all.all().take(1).map(|one| Ok(told(one)));
            Ok(first.chain(stream::pending()).boxed())
        });
        let to = program.nearby(&program.component(tells).unwrap());
        let outside = tokio::spawn(reads(to));
        pass(SECOND).await;
        returned.publish(book("one"));
        pass(SECOND).await;
        let ended = timeout(SECOND, program.finish()).await;
        ended.expect("the stop waits for it");
        let (got, why) = outside.await.unwrap();
        assert_eq!(got, ["one"]);
        let why = why.unwrap();
        assert_eq!(
            why.message.as_deref(),
            Some("The program stops. Ask again.")
        );
    }

    /// What a subscription knows of whoever subscribes lasts as long as the program, and their place does not.
    #[tokio::test(start_paused = true)]
    async fn a_call_that_subscribes_gives_its_place_back() {
        let program = with(vec![]).with_calls_at_once(1.try_into().unwrap());
        let (shelf, to) = near(&program);
        let here = program.clone();
        let (service, method) = GetBook::SPEC.procedure[1..].split_once('/').unwrap();
        let subscribes = handler_fn(move |_: RequestContext, _: GetBookRequest| {
            let (here, to) = (here.clone(), to.clone());
            async move {
                watches(&here, &to, Inbox::default()).await?;
                Response::ok(GetBookResponse {
                    book: novel().into(),
                    ..GetBookResponse::default()
                })
            }
        });
        let book = Router::new().route_idempotent(service, method, subscribes);
        let component = program.component(book.with_spec(GetBook::SPEC));
        let routes = program.open(&[component.unwrap()]).unwrap();
        for which in 1..=3 {
            let request = http::Request::post(GetBook::SPEC.procedure);
            let request = request.header("content-type", "application/json");
            let request = request.body(axum::body::Body::from(r#"{"id":"a-book"}"#));
            let answer = routes.clone().oneshot(request.unwrap()).await.unwrap();
            assert_eq!(answer.status(), 200, "call {which}");
            assert_eq!(shelf.listen(), which);
        }
        let ended = timeout(SECOND, program.finish()).await;
        ended.expect("the stop waits for a call that is over");
    }

    /// Streams have places of their own, and take none of the calls.
    #[tokio::test(start_paused = true)]
    async fn a_program_has_a_thousand_streams() {
        let program = with(vec![]).with_calls_at_once(1.try_into().unwrap());
        let (shelf, component) = shelf(&program);
        let routes = program.open(&[component]).unwrap();
        let asks = async |path: &str, form: &str, body: &'static str| {
            let request = http::Request::post(path).header("content-type", form);
            let request = request.body(axum::body::Body::from(body)).unwrap();
            let answer = routes.clone().oneshot(request).await.unwrap();
            answer.into_body()
        };
        let asks_for_all = || {
            let form = "application/connect+json";
            asks(WATCH_RETURNS, form, "\0\0\0\0\x02{}")
        };
        let mut all = Vec::new();
        for _ in 0..1000 {
            all.push(asks_for_all().await);
        }
        assert_eq!(shelf.listen(), 1000);
        let text = async |body: axum::body::Body| {
            let all = axum::body::to_bytes(body, 1 << 20).await.unwrap();
            String::from_utf8_lossy(&all).into_owned()
        };
        let one_more = text(asks_for_all().await).await;
        let expected = "The program answers as many streams as it can. Try again later.";
        assert!(one_more.contains(expected), "{one_more}");
        assert!(one_more.contains("unavailable"), "{one_more}");
        let path = "/library.books.v1.BooksService/GetBook";
        let call = asks(path, "application/json", r#"{"id":"a-book"}"#).await;
        assert!(text(call).await.contains("A title"));
        // Each leaves nothing behind.
        drop(all);
        assert_eq!(shelf.listen(), 0);
        drop(asks_for_all().await);
        program.finish().await;
    }

    fn is_about(took: Duration, expected: Duration) {
        assert!(took.abs_diff(expected) < SECOND / 2, "{took:?}");
    }

    /// First the calls end, and then the subscribers do what was published, also by one of them.
    #[tokio::test(start_paused = true)]
    async fn a_program_that_stops_does_what_was_published() {
        let program = with(vec![]);
        let ((first, to_first), (second, to_second)) = (near(&program), near(&program));
        // The call is still at work when the program is told to stop, and publishes only then.
        let publisher = first.returned.clone();
        let returning = Returning {
            publisher,
            takes: SECOND,
            times: 5,
        };
        let copies = Arc::new(returning).register(Router::new());
        let copies = program.nearby(&program.component(copies).unwrap());
        let last = Inbox::slow(2 * SECOND);
        // The last of the chain has subscribed first.
        watches(&program, &to_second, Arc::clone(&last))
            .await
            .unwrap();
        let (takes, again) = (SECOND, second.returned.clone());
        let kept = Arc::new(Inbox {
            takes,
            again,
            ..Inbox::default()
        });
        watches(&program, &to_first, Arc::clone(&kept))
            .await
            .unwrap();
        let there = There::quiet(&program).await;
        let client = copies.client(books_api::CopiesServiceClient::new);
        let call = tokio::spawn(async move {
            let asked = ReturnCopyRequest::default().with_id("one");
            client.return_copy(asked).await.map(drop)
        });
        yield_now().await;
        // The first is done a second after the call, and then the other one works for two at each.
        is_about(there.ends().await, 12 * SECOND);
        call.await.unwrap().unwrap();
        kept.has(["one"; 5]);
        last.has(["one"; 5]);
    }

    #[test]
    fn a_program_that_stops_waits_for_subscribers_no_longer_than_its_time() {
        let test = "a_program_that_stops_waits_for_subscribers_no_longer_than_its_time";
        let Some(said) = said_by(test) else {
            return until_done(async {
                let program = with(vec![]).with_time_to_finish(5 * SECOND);
                let (shelf, to) = near(&program);
                let slow = Inbox::slow(2 * SECOND);
                watches(&program, &to, slow).await.unwrap();
                let there = There::quiet(&program).await;
                for id in 1..=77 {
                    shelf.returned.publish(book(id));
                }
                is_about(there.ends().await, 5 * SECOND);
            });
        };
        let warnings = lines_of(&said, "WARN");
        assert_eq!(warnings.len(), 1, "{said}");
        let late = "the program did not finish in time";
        assert_eq!(warnings[0]["message"], late);
    }

    /// As long as the program answers at another address, its subscribers go on, and nobody waits for them.
    #[tokio::test(start_paused = true)]
    async fn only_the_last_address_waits_for_the_subscribers() {
        let program = with(vec![]);
        let (shelf, to) = near(&program);
        let slow = Inbox::slow(10 * SECOND);
        watches(&program, &to, slow).await.unwrap();
        let (first, last) = (There::quiet(&program).await, There::quiet(&program).await);
        shelf.returned.publish(book("one"));
        is_about(first.ends().await, Duration::ZERO);
        is_about(last.ends().await, 10 * SECOND);
    }

    /// A handler of the application's own publishes when all addresses were told to stop already, and the
    /// one at which it is was the first of them.
    #[tokio::test(start_paused = true)]
    async fn the_address_that_ends_last_waits_for_the_subscribers() {
        let program = with(vec![]);
        let (shelf, to) = near(&program);
        let slow = Inbox::slow(SECOND);
        watches(&program, &to, slow).await.unwrap();
        let begun = Arc::new(Notify::new());
        let begins = Arc::clone(&begun);
        let own = axum::routing::get(async move || {
            begins.notify_one();
            sleep(SECOND).await;
            shelf.returned.publish(book("one"));
        });
        let routes = axum::Router::new().route("/", own);
        let first = There::with(&program, routes, "127.0.0.1:0").await;
        let second = There::quiet(&program).await;
        let mut caller = TcpStream::connect(first.address).await.unwrap();
        let asks = b"GET / HTTP/1.1\r\nHost: library\r\n\r\n";
        caller.write_all(asks).await.unwrap();
        begun.notified().await;
        first.stop.cancel();
        pass(Duration::ZERO).await;
        is_about(second.ends().await, Duration::ZERO);
        // A second for the handler, and one for the subscriber.
        is_about(first.ends().await, 2 * SECOND);
    }

    /// A program with a server of its own ends the streams in the same way.
    #[tokio::test]
    async fn a_server_of_the_application_ends_the_streams() {
        let (program, here) = (with(vec![]), with(vec![]));
        let (shelf, component) = shelf(&program);
        let routes = program.open(&[component]).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (ends, stop) = (program.clone(), CancellationToken::new());
        let stopped = stop.clone().cancelled_owned();
        let served = axum::serve(listener, routes).with_graceful_shutdown(async move {
            stopped.await;
            ends.finish().await;
        });
        let served = tokio::spawn(served.into_future());
        let kept = Arc::new(Inbox::default());
        let to = here.at(address.parse().unwrap()).unwrap();
        watches(&here, &to, Arc::clone(&kept)).await.unwrap();
        until("the beginning", || shelf.listen() == 1).await;
        for id in 1..=100 {
            shelf.returned.publish(book(id));
        }
        stop.cancel();
        until("the last message", || kept.many() == 100).await;
        here.finish().await;
        let ended = timeout(5 * SECOND, served).await;
        ended.unwrap().unwrap().unwrap();
    }

    type Seen = Arc<Mutex<Vec<String>>>;

    fn all_of(seen: &Seen) -> Vec<String> {
        std::mem::take(&mut *seen.lock().unwrap())
    }

    /// Writes down what it hears of a delivery.
    struct Follows {
        name: &'static str,
        seen: Seen,
        breaks: bool,
    }

    impl Interceptor for Follows {}

    impl Extension for Follows {
        fn follow_delivery(&self, delivery: &mut Delivery<'_>) -> Option<Box<dyn Follow>> {
            let before = delivery.known.get::<&str>().copied().unwrap_or_default();
            let (name, data, by) = (self.name, delivery.data, delivery.subscriber);
            let begins = format!("{before}{name} begins {data} for {by}");
            self.seen.lock().unwrap().push(begins);
            assert!(!self.breaks, "{PRIVATE}");
            delivery.known.insert(name);
            let (name, seen) = (name.to_owned(), Arc::clone(&self.seen));
            Some(Box::new(Hears { name, seen }))
        }
    }

    struct Hears {
        name: String,
        seen: Seen,
    }

    impl Follow for Hears {
        fn ended(self: Box<Self>, how: End<'_>) {
            let code = how.code().map_or("ok", |code| code.as_str());
            let said = format!("{} ends {code}", self.name);
            self.seen.lock().unwrap().push(said);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn extensions_follow_a_delivery() {
        let seen = Seen::default();
        // One that breaks keeps the data from nobody: they come only once.
        let all = [("a", false), ("b", true), ("c", false)].map(|(name, breaks)| {
            let seen = Arc::clone(&seen);
            Arc::new(Follows { name, seen, breaks }) as Arc<dyn Extension>
        });
        let program = with(all.into());
        let (shelf, to) = near(&program);
        let kept = Arc::new(Inbox {
            stumbles: true,
            ..Inbox::default()
        });
        watches(&program, &to, Arc::clone(&kept)).await.unwrap();
        for (id, code) in [
            ("one", "ok"),
            ("error", "unknown"),
            ("code", "unavailable"),
            ("panic", "internal"),
        ] {
            shelf.returned.publish(book(id));
            pass(Duration::ZERO).await;
            kept.has([id]);
            let begins = |who| {
                let (data, by) = (
                    "library.books.v1.WatchReturnsResponse",
                    "subscribing::subscribing::Inbox",
                );
                format!("{who} begins {data} for {by}")
            };
            let ends = ["c", "a"].map(|who| format!("{who} ends {code}"));
            let expected = [["a", "ab", "ac"].map(begins).to_vec(), ends.to_vec()].concat();
            assert_eq!(all_of(&seen), expected);
        }
    }

    /// Follows the calls of the one method that streams, and stands around its beginning.
    struct Around(Seen);

    #[async_trait]
    impl Interceptor for Around {
        async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
            head.extensions_mut().insert(Reader);
            Ok(())
        }

        async fn intercept_unary(
            &self,
            request: UnaryRequest,
            next: Next<'_>,
        ) -> Result<UnaryResponse, ConnectError> {
            let mut answer = next.run(request).await?;
            self.0.lock().unwrap().push("it is done".to_owned());
            answer.headers.insert("shelf", "3".parse().unwrap());
            Ok(answer)
        }
    }

    impl Extension for Around {
        fn follow(&self, head: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
            let _ = head;
            let (name, seen) = ("its work".to_owned(), Arc::clone(&self.0));
            Some(Box::new(Hears { name, seen }))
        }

        fn follow_out(&self, call: &mut unisono::Outgoing<'_>) -> Option<Box<dyn Follow>> {
            let (name, seen) = (format!("the call of {}", call.method), Arc::clone(&self.0));
            Some(Box::new(Hears { name, seen }))
        }
    }

    /// The extensions are done when the stream begins, and hear of its end.
    #[tokio::test]
    async fn the_extensions_stand_around_the_beginning_of_a_stream() {
        let seen = Seen::default();
        let program = with(vec![Arc::new(Around(Arc::clone(&seen)))]);
        let (notes, goes) = (Arc::clone(&seen), Arc::new(Notify::new()));
        let waits = Arc::clone(&goes);
        let answers = streams(move |_| {
            let (notes, waits) = (Arc::clone(&notes), Arc::clone(&waits));
            let all = stream::iter(["1", "2", "no more"]).then(move |id| {
                let (notes, waits) = (Arc::clone(&notes), Arc::clone(&waits));
                async move {
                    if id != "1" {
                        waits.notified().await;
                    }
                    notes.lock().unwrap().push(format!("it gives {id}"));
                    match id {
                        "no more" => Err(ConnectError::not_found("No more.")),
                        id => Ok(told(book(id))),
                    }
                }
            });
            Ok(all.boxed())
        });
        let component = program.component(answers).unwrap();
        let memory = ("memory", program.nearby(&component));
        let there = There::open(&program, component, "127.0.0.1:0").await;
        for (how, to) in there.ways(&program).into_iter().chain([memory]) {
            let client = to.client(BooksServiceClient::new);
            let asked = client.watch_returns(WatchReturnsRequest::default());
            let mut all = asked.await.unwrap();
            assert_eq!(all.headers()["shelf"], "3", "{how}");
            let first = all.message().await.unwrap().unwrap().to_owned_message();
            assert_eq!(first.returned.event_id.as_deref(), Some("1"), "{how}");
            assert_eq!(all_of(&seen), ["it is done", "it gives 1"], "{how}");
            goes.notify_one();
            assert!(all.message().await.unwrap().is_some(), "{how}");
            goes.notify_one();
            let error = all.message().await.unwrap_err();
            let said = (error.code, error.message.as_deref());
            assert_eq!(said, (ErrorCode::NotFound, Some("No more.")), "{how}");
            let out = format!("the call of {WATCH_RETURNS} ends not_found");
            let expected = [
                "it gives 2",
                "it gives no more",
                "its work ends not_found",
                &out,
            ];
            assert_eq!(all_of(&seen), expected, "{how}");
            // One who goes before the end is the reason for it.
            let mut left = client
                .watch_returns(WatchReturnsRequest::default())
                .await
                .unwrap();
            left.message().await.unwrap();
            drop(left);
            until("its end", || seen.lock().unwrap().len() == 4).await;
            let mut ends = all_of(&seen).split_off(2);
            ends.sort();
            let out = format!("the call of {WATCH_RETURNS} ends canceled");
            assert_eq!(ends, ["its work ends canceled", &out], "{how}");
        }
        there.ends().await;
    }

    /// Stands around the beginning, and does this there.
    struct Does(&'static str);

    #[async_trait]
    impl Interceptor for Does {
        async fn intercept_unary(
            &self,
            request: UnaryRequest,
            next: Next<'_>,
        ) -> Result<UnaryResponse, ConnectError> {
            let again = request.try_clone()?;
            let begun = next.clone().run(request).await;
            match self.0 {
                "says no" => Err(ConnectError::aborted("Somebody was faster.")),
                "breaks" => panic!("{PRIVATE}"),
                "tries again" => next.run(again).await,
                _ => begun,
            }
        }
    }

    impl Extension for Does {}

    #[tokio::test]
    async fn an_extension_has_the_last_word_before_a_stream_begins() {
        for (does, expected) in [
            ("says no", Err(ErrorCode::Aborted)),
            ("breaks", Err(ErrorCode::Internal)),
            ("tries again", Ok(1)),
            ("nothing", Ok(1)),
        ] {
            let program = with(vec![Arc::new(Does(does))]);
            let (shelf, to) = near(&program);
            let client = to.client(BooksServiceClient::new);
            let asked = client.watch_returns(WatchReturnsRequest::default());
            let mut all = asked.await.unwrap();
            shelf.returned.publish(book("one"));
            let got = all.message().await.map(|one| {
                let one = one.unwrap().to_owned_message();
                assert_eq!(one.returned.event_id.as_deref(), Some("one"));
                shelf.listen()
            });
            assert_eq!(got.map_err(|error| error.code), expected, "{does}");
            drop(all);
            assert_eq!(shelf.listen(), 0, "{does}: somebody still listens");
        }
    }

    /// What the method does while it streams belongs to the call that has asked for it.
    #[tokio::test]
    async fn a_stream_is_a_part_of_its_call() {
        let around = Around(Seen::default());
        let program = with(vec![Arc::new(around), Arc::new(Notes)]);
        let (_, asks) = near(&program);
        let seen = Seen::default();
        let notes = Arc::clone(&seen);
        let answers = streams(move |_| {
            let (asks, notes) = (asks.clone(), Arc::clone(&notes));
            let all = stream::once(async move {
                let client = asks.client(BooksServiceClient::new);
                let asked = client.get_book(GetBookRequest::default().with_id("one"));
                knowing(Mark(notes), asked).await?;
                Ok(told(book("one")))
            });
            Ok(all.boxed())
        });
        let to = program.nearby(&program.component(answers).unwrap());
        let kept = Arc::new(Inbox::default());
        watches(&program, &to, Arc::clone(&kept)).await.unwrap();
        until("the message", || kept.many() == 1).await;
        assert_eq!(*seen.lock().unwrap(), [" true"]);
    }

    fn until_done(work: impl Future<Output = ()>) {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = runtime.enable_all().start_paused(true).build();
        runtime.unwrap().block_on(work);
    }

    /// The log is one for the whole program, so a test of it runs itself again as a program of its own:
    /// there it gets nothing, and here what that program has said.
    fn said_by(test: &str) -> Option<String> {
        const INSIDE: &str = "TEST_OF_THE_LOG";
        if env::var_os(INSIDE).is_some() {
            log::Log::new(log::Format::Json, log::Level::INFO).start();
            return None;
        }
        let program = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", &format!("subscribing::{test}"), "--nocapture"])
            .env(INSIDE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8([program.stdout, program.stderr].concat()).unwrap();
        assert!(program.status.success(), "{said}");
        Some(said)
    }

    fn lines_of(said: &str, level: &str) -> Vec<Value> {
        said.lines()
            .filter_map(|line| serde_json::from_str::<Value>(&line[line.find('{')?..]).ok())
            .filter(|line| line["level"] == level)
            .collect()
    }
}
