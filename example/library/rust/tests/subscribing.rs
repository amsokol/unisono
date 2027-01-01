//! One component publishes, and another one of the same program has subscribed. The time in these tests is
//! that of Tokio: it goes on at once when nobody has anything to do.

#[cfg(test)]
mod subscribing {
    use std::{
        env,
        fmt::Display,
        io,
        net::SocketAddr,
        process,
        sync::{Arc, Mutex, atomic::AtomicU32, atomic::Ordering::Relaxed},
        time::Duration,
    };

    use books_api::{
        Book, CopiesService, CopiesServiceExt as _, Genre, GetBookRequest, GetBookResponse,
        ReturnCopyRequest, ReturnCopyResponse, ReturnedBook, TakeCopyRequest, TakeCopyResponse,
        books_service::GetBook,
    };
    use connectrpc::{
        ConnectError, Interceptor, RequestContext, Response, Router, ServiceRequest, ServiceResult,
    };
    use loans_api::NewLoan;
    use serde_json::{Value, json};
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
        Program, Publisher, StartError, Subscriber, knowing,
        log::{self, Trace},
        test_support::stand_in,
    };

    /// What the data hold, as an error would quote it.
    const PRIVATE: &str = "somebody@example.test";

    /// How many messages a subscriber has in its queue, beside the one that it is at.
    const MOST: u32 = 1000;

    const SECOND: Duration = Duration::from_secs(1);

    fn book(id: impl Display) -> ReturnedBook {
        ReturnedBook {
            event_id: Some(format!("{id}")),
            book: Book::default().with_title(PRIVATE).into(),
            ..ReturnedBook::default()
        }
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

    fn shelf(program: &Program) -> Component {
        let answers = stand_in::<GetBook>(|_| Ok(GetBookResponse::default()));
        program.component(answers).unwrap()
    }

    /// A publisher of books in this program, and the way to whoever has it.
    fn published(program: &Program) -> (Publisher<ReturnedBook>, Neighbour) {
        let publisher = program.publisher().unwrap();
        (publisher, program.nearby(&shelf(program)))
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
                let id = request.id.unwrap_or_default();
                self.publisher.publish(book(id)).await;
            }
            Response::ok(ReturnCopyResponse {
                book: novel().into(),
                ..ReturnCopyResponse::default()
            })
        }
    }

    fn novel() -> Book {
        let book = Book::default().with_id("a-book").with_title("A title");
        let book = book.with_author("Somebody").with_copies(0);
        book.with_genre(Genre::GENRE_NOVEL)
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
    }

    impl Inbox {
        fn slow(takes: Duration) -> Arc<Self> {
            Arc::new(Self {
                takes,
                ..Self::default()
            })
        }

        /// Compares all that came since the last time.
        fn has<Id: ToString>(&self, expected: impl IntoIterator<Item = Id>) {
            let got = std::mem::take(&mut *self.got.lock().unwrap());
            let expected: Vec<_> = expected.into_iter().map(|id| id.to_string()).collect();
            assert_eq!(got, expected);
        }
    }

    impl Subscriber<ReturnedBook> for Inbox {
        type Error = Broken;

        async fn receive(&self, returned: &ReturnedBook) -> Result<(), Broken> {
            let id = returned.event_id.clone().unwrap_or_default();
            let is_first = {
                let mut got = self.got.lock().unwrap();
                got.push(id.clone());
                got.len() == 1
            };
            if let Some(goes) = self.goes.as_ref().filter(|_| is_first) {
                goes.notified().await;
            }
            sleep(self.takes).await;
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

    struct Same(Arc<Mutex<Vec<ReturnedBook>>>);

    #[expect(clippy::unused_async_trait_impl, reason = "it waits for nothing")]
    impl Subscriber<ReturnedBook> for Same {
        type Error = Broken;

        async fn receive(&self, returned: &ReturnedBook) -> Result<(), Broken> {
            self.0.lock().unwrap().push(returned.clone());
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_gets_the_very_data_that_were_published() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let got: Arc<Mutex<Vec<_>>> = Arc::default();
        for _ in 0..2 {
            let same = Same(Arc::clone(&got));
            program.subscribe::<ReturnedBook>(&to, same).unwrap();
        }
        publisher.publish(book("one")).await;
        program.delivered().await;
        // A message without any field is one too: the library looks at nothing in it.
        publisher.publish(ReturnedBook::default()).await;
        program.delivered().await;
        let none = ReturnedBook::default();
        let expected = [book("one"), book("one"), none.clone(), none];
        assert_eq!(*got.lock().unwrap(), expected);
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_subscriber_holds_nobody_up() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let (slow, quick) = (Inbox::slow(SECOND), Arc::new(Inbox::default()));
        for one in [&slow, &quick] {
            let one = Arc::clone(one);
            program.subscribe::<ReturnedBook>(&to, one).unwrap();
        }
        let begun = Instant::now();
        for id in 1..=20 {
            publisher.publish(book(id)).await;
        }
        assert_eq!(begun.elapsed(), Duration::ZERO, "whoever publishes waits");
        pass(Duration::ZERO).await;
        quick.has(1..=20);
        slow.has([1]);
        pass(Duration::from_mins(1)).await;
        slow.has(2..=20);
    }

    /// It is slow, and has a place again within the second that whoever publishes waits.
    #[tokio::test(start_paused = true)]
    async fn nothing_is_lost_when_a_queue_is_full() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let (slow, quick) = (Inbox::slow(SECOND * 9 / 10), Arc::new(Inbox::default()));
        for one in [&slow, &quick] {
            let one = Arc::clone(one);
            program.subscribe::<ReturnedBook>(&to, one).unwrap();
        }
        let all = tokio::spawn(async move {
            for id in 1..=MOST + 100 {
                publisher.publish(book(id)).await;
                // The first one leaves the queue.
                yield_now().await;
            }
        });
        sleep(Duration::from_millis(500)).await;
        // The one that waits for a place at the slow one is there already at the others.
        quick.has(1..=MOST + 2);
        all.await.unwrap();
        program.delivered().await;
        quick.has(MOST + 3..=MOST + 100);
        slow.has(1..=MOST + 100);
    }

    /// Whoever has called may have hung up right after the work was done, and the call is dropped at its
    /// next `await`.
    #[tokio::test(start_paused = true)]
    async fn data_come_also_when_nobody_waits_for_the_call_any_more() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let kept = Arc::new(Inbox::default());
        program
            .subscribe::<ReturnedBook>(&to, Arc::clone(&kept))
            .unwrap();
        for id in 1..=MOST {
            let _ = timeout(Duration::ZERO, publisher.publish(book(id))).await;
        }
        program.delivered().await;
        kept.has(1..=MOST);
    }

    /// A subscriber whose queue is full, until it is told to go on.
    async fn filled(
        program: &Program,
        publisher: &Publisher<ReturnedBook>,
        to: &Neighbour,
    ) -> (Arc<Inbox>, Arc<Notify>) {
        let goes = Arc::new(Notify::new());
        let stuck = Arc::new(Inbox {
            goes: Some(Arc::clone(&goes)),
            ..Inbox::default()
        });
        program
            .subscribe::<ReturnedBook>(to, Arc::clone(&stuck))
            .unwrap();
        for id in 1..=MOST + 1 {
            publisher.publish(book(id)).await;
            yield_now().await;
        }
        (stuck, goes)
    }

    #[test]
    fn what_finds_no_place_in_time_is_lost_and_the_log_counts_it() {
        let Some(said) = said_by("what_finds_no_place_in_time_is_lost_and_the_log_counts_it")
        else {
            return until_done(async {
                let program = with(vec![]);
                let (publisher, to) = published(&program);
                let (stuck, goes) = filled(&program, &publisher, &to).await;
                let other = Arc::new(Inbox::default());
                program
                    .subscribe::<ReturnedBook>(&to, Arc::clone(&other))
                    .unwrap();
                let short = SECOND * 3 / 10;
                for (id, limit, most) in [
                    // It is dropped while it waits, as a call is that nobody waits for any more. That says
                    // nothing of the subscriber, so the next one waits again.
                    ("short", short, short),
                    ("long", 3600 * SECOND, SECOND),
                    ("nobody waits any more", 3600 * SECOND, Duration::ZERO),
                ] {
                    let begun = Instant::now();
                    let _ = timeout(limit, publisher.publish(book(id))).await;
                    let took = begun.elapsed();
                    assert!(took.abs_diff(most) < SECOND / 10, "{id}: {took:?}");
                    pass(10 * SECOND).await;
                    other.has([id]);
                }
                // It would fill the log: a line comes at once, and the next one a second later, with all
                // until then.
                let begun = Instant::now();
                for id in 1..=97 {
                    publisher.publish(book(id)).await;
                }
                assert_eq!(begun.elapsed(), Duration::ZERO);
                pass(10 * SECOND).await;
                publisher.publish(book("one more")).await;
                goes.notify_one();
                pass(Duration::ZERO).await;
                // It has places again.
                let more = 2000..=2000 + MOST;
                for id in more.clone() {
                    publisher.publish(book(id)).await;
                    yield_now().await;
                }
                pass(Duration::ZERO).await;
                stuck.has((1..=MOST + 1).chain(more));
            });
        };
        assert!(!said.contains(PRIVATE), "{said}");
        let lost: Vec<_> = lines_of(&said, "ERROR").iter().map(what_of).collect();
        let text = "a subscriber has lost data: its queue is full";
        assert_eq!(lost, [1, 2, 3, 4, 100, 101].map(|many| (text, many)));
        let waits = lines_of(&said, "WARN");
        assert_eq!(waits.len(), 2, "{said}");
        assert_eq!(waits[0]["target"], "unisono::subscribe");
        let waits = &waits[0];
        assert_eq!(waits["data"], "library.books.v1.ReturnedBook");
        assert_eq!(waits["subscriber"], "subscribing::subscribing::Inbox");
    }

    /// What was lost, and how much.
    fn what_of(line: &Value) -> (&'static str, u64) {
        let text = line["message"].as_str().unwrap().to_owned();
        (text.leak(), line["lost"].as_u64().unwrap())
    }

    /// One that is stuck is the fault of its author alone: neither the calls that publish nor the others
    /// hear of it.
    #[tokio::test(start_paused = true)]
    async fn a_subscriber_that_is_stuck_does_not_stop_the_program() {
        let program = with(vec![]).with_calls_at_once(4.try_into().unwrap());
        let (publisher, to) = published(&program);
        let (stuck, goes) = filled(&program, &publisher, &to).await;
        let other = Arc::new(Inbox::default());
        program
            .subscribe::<ReturnedBook>(&to, Arc::clone(&other))
            .unwrap();
        let shelf = Returning {
            publisher,
            takes: Duration::ZERO,
            times: 1,
        };
        let copies = program.component(Arc::new(shelf).register(Router::new()));
        let opened = program.open(&[copies.unwrap()]).unwrap();
        let calls = |method: &str, id: &str| {
            let request = http::Request::post(format!("/library.books.v1.CopiesService/{method}"))
                .header("content-type", "application/json")
                .body(axum::body::Body::from(json!({ "id": id }).to_string()));
            let (answer, method) = (opened.clone().oneshot(request.unwrap()), method.to_owned());
            tokio::spawn(async move {
                let begun = Instant::now();
                let answer = answer.await.unwrap();
                assert_eq!(answer.status(), 200, "{method}");
                let took = begun.elapsed();
                assert!(took < 2 * SECOND, "{method}: {took:?}");
            })
        };
        let mut all: Vec<_> = (1..=40)
            .map(|id| calls("ReturnCopy", &id.to_string()))
            .collect();
        // All places are taken by now.
        pass(Duration::ZERO).await;
        all.push(calls("TakeCopy", "one"));
        for one in all {
            one.await.unwrap();
        }
        pass(Duration::ZERO).await;
        other
            .got
            .lock()
            .unwrap()
            .sort_by_key(|id| id.parse::<u32>().unwrap());
        other.has(1..=40);
        goes.notify_one();
        pass(Duration::ZERO).await;
        calls("ReturnCopy", "again").await.unwrap();
        pass(Duration::ZERO).await;
        let before = (1..=MOST + 1).map(|id| id.to_string());
        stuck.has(before.chain(["again".to_owned()]));
    }

    #[test]
    fn whoever_waits_for_a_place_gets_it_in_turn() {
        let Some(said) = said_by("whoever_waits_for_a_place_gets_it_in_turn") else {
            return until_done(async {
                let program = with(vec![]);
                let (publisher, to) = published(&program);
                let (stuck, goes) = filled(&program, &publisher, &to).await;
                for id in MOST + 2..=MOST + 20 {
                    let publisher = publisher.clone();
                    tokio::spawn(async move { publisher.publish(book(id)).await });
                    yield_now().await;
                }
                goes.notify_one();
                pass(Duration::ZERO).await;
                stuck.has(1..=MOST + 20);
            });
        };
        // The log does not hear it from each of them.
        assert_eq!(lines_of(&said, "WARN").len(), 1, "{said}");
    }

    /// The log hears of what is lost in a while, and a program that stops does not wait for that.
    #[test]
    fn a_program_that_stops_tells_of_all_that_was_lost() {
        let Some(said) = said_by("a_program_that_stops_tells_of_all_that_was_lost") else {
            return until_done(async {
                for serves in [true, false] {
                    let program = with(vec![]);
                    let (publisher, to) = published(&program);
                    let (_stuck, goes) = filled(&program, &publisher, &to).await;
                    for _ in 0..50 {
                        publisher.publish(book("lost")).await;
                    }
                    goes.notify_one();
                    if serves {
                        ends(serving(&program).await).await;
                    } else {
                        program.delivered().await;
                    }
                }
            });
        };
        let lost = lines_of(&said, "ERROR");
        let lost: Vec<_> = lost.iter().map(|line| &line["lost"]).collect();
        assert_eq!(lost, [1, 50, 1, 50], "{said}");
    }

    /// A subscriber that was stuck is one like all others as soon as it goes on.
    #[tokio::test(start_paused = true)]
    async fn whoever_publishes_waits_again_for_one_that_has_gone_on() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let (stuck, goes) = filled(&program, &publisher, &to).await;
        publisher.publish(book("lost")).await;
        goes.notify_one();
        pass(Duration::ZERO).await;
        // And now it is only slow.
        stuck.got.lock().unwrap().clear();
        for id in 1..=MOST + 1 {
            publisher.publish(book(id)).await;
            yield_now().await;
        }
        let last = tokio::spawn(async move { publisher.publish(book("the last")).await });
        sleep(SECOND / 2).await;
        goes.notify_one();
        last.await.unwrap();
        pass(Duration::ZERO).await;
        let all = (1..=MOST + 1).map(|id| id.to_string());
        stuck.has(all.chain(["the last".to_owned()]));
    }

    /// One with a full queue keeps nothing from another one that has a place again.
    #[tokio::test(start_paused = true)]
    async fn places_of_two_are_waited_for_side_by_side() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let (_stuck, _never) = filled(&program, &publisher, &to).await;
        let goes = Arc::new(Notify::new());
        let other = Arc::new(Inbox {
            goes: Some(Arc::clone(&goes)),
            ..Inbox::default()
        });
        program
            .subscribe::<ReturnedBook>(&to, Arc::clone(&other))
            .unwrap();
        for id in 1..=MOST + 1 {
            // For the first one all of them are lost.
            let _ = timeout(Duration::ZERO, publisher.publish(book(id))).await;
            yield_now().await;
        }
        let last = tokio::spawn(async move { publisher.publish(book("last")).await });
        pass(Duration::ZERO).await;
        goes.notify_one();
        pass(Duration::ZERO).await;
        let all = (1..=MOST + 1).map(|id| id.to_string());
        other.has(all.chain(["last".to_owned()]));
        assert!(!last.is_finished());
    }

    /// Publishes into the queue of another one as soon as it is told to go on.
    struct Answers<Other> {
        goes: Arc<Notify>,
        to: Publisher<Other>,
        got: Arc<AtomicU32>,
    }

    impl Subscriber<NewLoan> for Answers<ReturnedBook> {
        type Error = Broken;

        async fn receive(&self, _: &NewLoan) -> Result<(), Broken> {
            if self.got.fetch_add(1, Relaxed) == 0 {
                self.goes.notified().await;
                self.to.publish(book("from the other one")).await;
            }
            Ok(())
        }
    }

    impl Subscriber<ReturnedBook> for Answers<NewLoan> {
        type Error = Broken;

        async fn receive(&self, _: &ReturnedBook) -> Result<(), Broken> {
            if self.got.fetch_add(1, Relaxed) == 0 {
                self.goes.notified().await;
                self.to.publish(NewLoan::default()).await;
            }
            Ok(())
        }
    }

    /// Each publishes into the full queue of the other one, and neither looks at what it gets meanwhile.
    #[test]
    fn two_that_wait_for_each_other_go_on() {
        let Some(said) = said_by("two_that_wait_for_each_other_go_on") else {
            return until_done(async {
                let program = with(vec![]);
                let (books, to) = published(&program);
                let loans = program.publisher::<NewLoan>().unwrap();
                let goes = Arc::new(Notify::new());
                let (of_books, of_loans) = (Arc::default(), Arc::default());
                let one = Answers {
                    goes: Arc::clone(&goes),
                    to: loans.clone(),
                    got: Arc::clone(&of_books),
                };
                let other = Answers {
                    goes: Arc::clone(&goes),
                    to: books.clone(),
                    got: Arc::clone(&of_loans),
                };
                program.subscribe::<ReturnedBook>(&to, one).unwrap();
                program.subscribe::<NewLoan>(&to, other).unwrap();
                for id in 1..=MOST + 1 {
                    books.publish(book(id)).await;
                    loans.publish(NewLoan::default()).await;
                    yield_now().await;
                }
                goes.notify_waiters();
                timeout(3 * SECOND, program.delivered()).await.unwrap();
                for got in [of_books, of_loans] {
                    assert!(got.load(Relaxed) > MOST, "{got:?}");
                }
            });
        };
        let lost = lines_of(&said, "ERROR");
        assert!(!lost.is_empty(), "{said}");
        assert_eq!(lost[0]["lost"], 1);
    }

    #[test]
    fn an_error_and_a_panic_end_nothing_else() {
        let Some(said) = said_by("an_error_and_a_panic_end_nothing_else") else {
            return until_done(async {
                let program = with(vec![Arc::new(log::Calls::new())]);
                let (publisher, to) = published(&program);
                let bad = Arc::new(Inbox {
                    stumbles: true,
                    ..Inbox::default()
                });
                let good = Arc::new(Inbox::default());
                for one in [&bad, &good] {
                    let one = Arc::clone(one);
                    program.subscribe::<ReturnedBook>(&to, one).unwrap();
                }
                let all = ["first", "error", "second", "code", "panic", "last"];
                for id in all {
                    publisher.publish(book(id)).await;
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
                let fields = line;
                let what = fields["types"].as_str().or(fields["code"].as_str());
                what.or(fields["place"].as_str()).unwrap().to_owned()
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
        assert_eq!(of["data"], "library.books.v1.ReturnedBook");
        assert_eq!(of["trace"].as_str().unwrap().len(), 32);
        let received = lines_of(&said, "INFO");
        let codes: Vec<_> = received
            .iter()
            .filter(|line| line["message"] == "received")
            .map(|line| line["code"].as_str().unwrap())
            .collect();
        let count = |code| codes.iter().filter(|one| **one == code).count();
        assert_eq!(codes.len(), 12, "{said}");
        assert_eq!((count("ok"), count("unknown")), (9, 1));
        assert_eq!((count("unavailable"), count("internal")), (1, 1));
    }

    /// Works longer than a call may take, and tells when it is dropped.
    struct Deaf(Arc<Semaphore>);

    impl Subscriber<ReturnedBook> for Deaf {
        type Error = Broken;

        async fn receive(&self, returned: &ReturnedBook) -> Result<(), Broken> {
            if returned.event_id.as_deref() == Some("long") {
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
                let (publisher, to) = published(&program);
                let done = Arc::new(Semaphore::new(0));
                let deaf = Deaf(Arc::clone(&done));
                program.subscribe::<ReturnedBook>(&to, deaf).unwrap();
                let begun = Instant::now();
                publisher.publish(book("long")).await;
                publisher.publish(book("short")).await;
                program.delivered().await;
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

    impl Subscriber<ReturnedBook> for Falls {
        type Error = Broken;

        async fn receive(&self, returned: &ReturnedBook) -> Result<(), Broken> {
            self.0.receive(returned).await?;
            if returned.event_id.as_deref() == Some("1") {
                let _breaks = Breaks;
                sleep(3600 * SECOND).await;
            }
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_that_breaks_when_its_time_is_over_ends_nothing_else() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let kept = Arc::new(Inbox::default());
        let falls = Falls(Arc::clone(&kept));
        program.subscribe::<ReturnedBook>(&to, falls).unwrap();
        for id in 1..=3 {
            publisher.publish(book(id)).await;
        }
        let all = timeout(3600 * SECOND, program.delivered());
        all.await.unwrap();
        kept.has(1..=3);
    }

    /// A test has one for each of its parts, and what was published in the first is not done yet.
    #[test]
    fn a_runtime_that_ends_ends_no_subscription() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let kept = Arc::new(Inbox::default());
        program
            .subscribe::<ReturnedBook>(&to, Arc::clone(&kept))
            .unwrap();
        until_done(publisher.publish(book(1)));
        until_done(async {
            publisher.publish(book(2)).await;
            let all = timeout(3600 * SECOND, program.delivered());
            all.await.unwrap();
        });
        kept.has(1..=2);
    }

    /// Nobody makes a place in the queue any more then, so a message that finds none has to begin it anew.
    #[test]
    fn a_runtime_that_ends_when_the_queue_is_full_ends_no_subscription() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let mut kept = None;
        until_done(async { kept = Some(filled(&program, &publisher, &to).await.0) });
        until_done(async {
            for id in MOST + 2..=MOST + 11 {
                publisher.publish(book(id)).await;
            }
            let all = timeout(3600 * SECOND, program.delivered());
            all.await.unwrap();
        });
        kept.unwrap().has(1..=MOST + 11);
    }

    /// A test makes many programs, and a subscriber often has the way to the neighbour that publishes.
    #[tokio::test(start_paused = true)]
    async fn a_subscriber_goes_with_its_program() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let seen = Arc::new(Mutex::default());
        let asks = Asks(to.clone(), Arc::clone(&seen));
        program.subscribe::<ReturnedBook>(&to, asks).unwrap();
        publisher.publish(book("one")).await;
        program.delivered().await;
        // The last task has to end too.
        pass(Duration::ZERO).await;
        drop((program, publisher, to));
        assert_eq!(
            Arc::strong_count(&seen),
            1,
            "somebody still has the subscriber"
        );
    }

    /// It never waits for anything, and the runtime has one thread.
    struct Busy(Arc<Mutex<Vec<&'static str>>>);

    #[expect(clippy::unused_async_trait_impl, reason = "it waits for nothing")]
    impl Subscriber<ReturnedBook> for Busy {
        type Error = Broken;

        async fn receive(&self, _: &ReturnedBook) -> Result<(), Broken> {
            self.0.lock().unwrap().push("a message");
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn others_have_their_turn_between_two_messages() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let seen = Arc::<Mutex<Vec<_>>>::default();
        let busy = Busy(Arc::clone(&seen));
        program.subscribe::<ReturnedBook>(&to, busy).unwrap();
        for id in 1..=3 {
            publisher.publish(book(id)).await;
        }
        let also = Arc::clone(&seen);
        tokio::spawn(async move { also.lock().unwrap().push("another task") });
        program.delivered().await;
        let first = ["a message", "another task", "a message", "a message"];
        assert_eq!(*seen.lock().unwrap(), first);
    }

    #[derive(Clone)]
    struct Reader;

    /// Looks at what is known in its work, by a call that it makes.
    struct Asks(Neighbour, Arc<Mutex<Vec<String>>>);

    impl Subscriber<ReturnedBook> for Asks {
        type Error = Broken;

        async fn receive(&self, _: &ReturnedBook) -> Result<(), Broken> {
            let client = self.0.client(books_api::BooksServiceClient::new);
            let asked = client.get_book(GetBookRequest::default().with_id("one"));
            // The stand-in answers what breaks the contract, and the call was made all the same.
            let _ = knowing(Mark(Arc::clone(&self.1)), asked).await;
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

    /// Who has called stays with the call. Only its place in the chain of calls goes along.
    #[tokio::test(start_paused = true)]
    async fn a_subscriber_works_in_nobodys_name() {
        let program = with(vec![Arc::new(Notes)]);
        let (publisher, to) = published(&program);
        let seen = Arc::default();
        let asks = Asks(to.clone(), Arc::clone(&seen));
        program.subscribe::<ReturnedBook>(&to, asks).unwrap();
        let headers = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let headers = [(
            http::HeaderName::from_static("traceparent"),
            headers.parse().unwrap(),
        )];
        let trace = Trace::read(&http::HeaderMap::from_iter(headers)).unwrap();
        let in_a_call = publisher.publish(book("one"));
        knowing(Reader, knowing(trace.clone(), in_a_call)).await;
        program.delivered().await;
        let expected = format!("{} false", trace.id);
        assert_eq!(*seen.lock().unwrap(), [expected]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_empty_publisher_reaches_nobody() {
        Publisher::default().publish(book("one")).await;
        let program = with(vec![]);
        published(&program).0.publish(book("two")).await;
        program.delivered().await;
    }

    /// Publishes once more for each that it gets.
    struct Again(Publisher<NewLoan>, Arc<Inbox>);

    impl Subscriber<ReturnedBook> for Again {
        type Error = Broken;

        async fn receive(&self, returned: &ReturnedBook) -> Result<(), Broken> {
            self.1.receive(returned).await?;
            self.0.publish(NewLoan::default()).await;
            Ok(())
        }
    }

    struct Counts(Arc<AtomicU32>);

    impl Subscriber<NewLoan> for Counts {
        type Error = Broken;

        async fn receive(&self, _: &NewLoan) -> Result<(), Broken> {
            sleep(2 * SECOND).await;
            self.0.fetch_add(1, Relaxed);
            Ok(())
        }
    }

    type Serving = (CancellationToken, JoinHandle<io::Result<()>>);

    /// The program answers beside the test, until it is told to stop.
    async fn serving(program: &Program) -> Serving {
        serving_these(program, axum::Router::new()).await.0
    }

    async fn serving_these(program: &Program, routes: axum::Router) -> (Serving, SocketAddr) {
        let (program, stop) = (program.clone(), CancellationToken::new());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let until = stop.clone().cancelled_owned();
        let served = async move { program.serve(listener, routes, until).await };
        let served = tokio::spawn(served);
        yield_now().await;
        ((stop, served), address)
    }

    async fn ends((stop, served): Serving) -> Duration {
        let begun = Instant::now();
        stop.cancel();
        served.await.unwrap().unwrap();
        begun.elapsed()
    }

    fn is_about(took: Duration, expected: Duration) {
        assert!(took.abs_diff(expected) < SECOND / 2, "{took:?}");
    }

    /// First the calls end, and then the subscribers do what was published, also by one of them.
    #[tokio::test(start_paused = true)]
    async fn a_program_that_stops_does_what_was_published() {
        let program = with(vec![]);
        let publisher = program.publisher::<ReturnedBook>().unwrap();
        // The call is still at work when the program is told to stop, and publishes only then.
        let shelf = Returning {
            publisher,
            takes: SECOND,
            times: 5,
        };
        let copies = program.component(Arc::new(shelf).register(Router::new()));
        let to = program.nearby(&copies.unwrap());
        let (kept, counted) = (Inbox::slow(SECOND), Arc::default());
        let again = Again(program.publisher().unwrap(), Arc::clone(&kept));
        program.subscribe::<ReturnedBook>(&to, again).unwrap();
        let counts = Counts(Arc::clone(&counted));
        program.subscribe::<NewLoan>(&to, counts).unwrap();
        let serves = serving(&program).await;
        let client = to.client(books_api::CopiesServiceClient::new);
        let call = tokio::spawn(async move {
            let asked = ReturnCopyRequest::default().with_id("one");
            client.return_copy(asked).await.map(drop)
        });
        yield_now().await;
        // The first is done a second after the call, and then the other one works for two at each.
        is_about(ends(serves).await, 12 * SECOND);
        call.await.unwrap().unwrap();
        kept.has(["one"; 5]);
        assert_eq!(counted.load(Relaxed), 5);
    }

    #[test]
    fn a_program_that_stops_waits_for_subscribers_no_longer_than_its_time() {
        let Some(said) =
            said_by("a_program_that_stops_waits_for_subscribers_no_longer_than_its_time")
        else {
            return until_done(async {
                let program = with(vec![]).with_time_to_finish(5 * SECOND);
                let (publisher, to) = published(&program);
                let slow = Inbox::slow(2 * SECOND);
                program.subscribe::<ReturnedBook>(&to, slow).unwrap();
                let serves = serving(&program).await;
                for id in 1..=77 {
                    publisher.publish(book(id)).await;
                }
                is_about(ends(serves).await, 5 * SECOND);
            });
        };
        let warnings = lines_of(&said, "WARN");
        assert_eq!(warnings.len(), 1, "{said}");
        let fields = &warnings[0];
        assert_eq!(fields["message"], "subscribers did not finish in time");
        assert_eq!(fields["left"], 75);
    }

    /// As long as the program answers at another address, its subscribers go on, and nobody waits for them.
    #[tokio::test(start_paused = true)]
    async fn only_the_last_address_waits_for_the_subscribers() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let slow = Inbox::slow(10 * SECOND);
        program.subscribe::<ReturnedBook>(&to, slow).unwrap();
        let (first, last) = (serving(&program).await, serving(&program).await);
        publisher.publish(book("one")).await;
        is_about(ends(first).await, Duration::ZERO);
        is_about(ends(last).await, 10 * SECOND);
    }

    /// A handler of the application's own publishes when all addresses were told to stop already, and the
    /// one at which it is was the first of them.
    #[tokio::test(start_paused = true)]
    async fn the_address_that_ends_last_waits_for_the_subscribers() {
        let program = with(vec![]);
        let (publisher, to) = published(&program);
        let slow = Inbox::slow(SECOND);
        program.subscribe::<ReturnedBook>(&to, slow).unwrap();
        let begun = Arc::new(Notify::new());
        let begins = Arc::clone(&begun);
        let own = axum::routing::get(async move || {
            begins.notify_one();
            sleep(SECOND).await;
            publisher.publish(book("one")).await;
        });
        let routes = axum::Router::new().route("/", own);
        let (first, address) = serving_these(&program, routes).await;
        let second = serving(&program).await;
        let mut caller = TcpStream::connect(address).await.unwrap();
        let asks = b"GET / HTTP/1.1\r\nHost: library\r\n\r\n";
        caller.write_all(asks).await.unwrap();
        begun.notified().await;
        first.0.cancel();
        pass(Duration::ZERO).await;
        is_about(ends(second).await, Duration::ZERO);
        // A second for the handler, and one for the subscriber.
        is_about(ends(first).await, 2 * SECOND);
    }

    #[test]
    fn a_subscription_that_cannot_be_is_refused() {
        let (program, other) = (with(vec![]), with(vec![]));
        let to = program.nearby(&shelf(&program));
        let subscribes = |to: &Neighbour| {
            let refused = program.subscribe::<ReturnedBook>(to, Inbox::default());
            refused.err().map(|error| error.to_string())
        };
        let nobody = "Nobody in this program publishes library.books.v1.ReturnedBook: ask for its \
                      publisher before you subscribe";
        assert_eq!(subscribes(&to).as_deref(), Some(nobody));
        program.publisher::<ReturnedBook>().unwrap();
        let second = program.publisher::<ReturnedBook>().unwrap_err();
        let twice = "library.books.v1.ReturnedBook has a publisher already: who subscribes names one \
                     neighbour, and would get what another one publishes";
        assert_eq!(second.to_string(), twice);
        other.publisher::<ReturnedBook>().unwrap();
        for elsewhere in [
            program
                .at("http://127.0.0.1:9001".parse().unwrap())
                .unwrap(),
            other.nearby(&shelf(&other)),
            program.nearby(&shelf(&other)),
        ] {
            let far = "Nobody can subscribe to library.books.v1.ReturnedBook of a neighbour in another \
                       program yet: only to that of one in this program, to which nearby gives the way";
            assert_eq!(subscribes(&elsewhere).as_deref(), Some(far));
        }
        // None of them has left anything behind.
        assert_eq!(subscribes(&to), None);
        let none: Result<(), StartError> = program.subscribe::<ReturnedBook>(&to, Inbox::default());
        assert!(none.is_ok());
    }

    /// Writes down what it hears of a delivery.
    struct Follows {
        name: &'static str,
        seen: Arc<Mutex<Vec<String>>>,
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
            let seen = Arc::clone(&self.seen);
            Some(Box::new(Hears { name, seen }))
        }
    }

    struct Hears {
        name: &'static str,
        seen: Arc<Mutex<Vec<String>>>,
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
        let seen = Arc::<Mutex<Vec<String>>>::default();
        // One that breaks keeps the data from nobody: they come only once.
        let program = with(
            [("a", false), ("b", true), ("c", false)]
                .map(|(name, breaks)| {
                    let seen = Arc::clone(&seen);
                    Arc::new(Follows { name, seen, breaks }) as Arc<dyn Extension>
                })
                .into(),
        );
        let (publisher, to) = published(&program);
        let kept = Arc::new(Inbox {
            stumbles: true,
            ..Inbox::default()
        });
        program
            .subscribe::<ReturnedBook>(&to, Arc::clone(&kept))
            .unwrap();
        for (id, code) in [
            ("one", "ok"),
            ("error", "unknown"),
            ("code", "unavailable"),
            ("panic", "internal"),
        ] {
            publisher.publish(book(id)).await;
            program.delivered().await;
            kept.has([id]);
            let begins = |who| {
                format!(
                    "{who} begins library.books.v1.ReturnedBook for subscribing::subscribing::Inbox"
                )
            };
            let expected = [
                begins("a"),
                begins("ab"),
                begins("ac"),
                format!("c ends {code}"),
                format!("a ends {code}"),
            ];
            assert_eq!(std::mem::take(&mut *seen.lock().unwrap()), expected);
        }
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
