//! A component that hears the events of another one. The time in these tests is that of Tokio: it goes
//! on at once when nobody has anything to do.

#[cfg(test)]
mod listening {
    use std::{
        env,
        future::pending,
        io, process,
        sync::{
            Arc, Mutex, MutexGuard,
            atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        },
        time::Duration,
    };

    use books_api::{
        ListOrderDecisionsRequest, ListOrderDecisionsResponse, Order, OrderDecision, OrderState,
        orders_service::ListOrderDecisions,
    };
    use connectrpc::{ConnectError, ErrorCode, Interceptor, async_trait};
    use http::{Extensions, HeaderMap, HeaderValue};
    use serde_json::Value;
    use tokio::{
        net::TcpListener,
        sync::Notify,
        task::{JoinHandle, yield_now},
        time::{Instant, sleep},
    };
    use unisono::{
        CancellationToken, End, Extension, Follow, Identity, InputCheck, ListenError, Listener,
        Neighbour, Nobody, Program, Round, StartError, knowing, log, test_support::stand_in,
    };

    /// What an event holds, as an error would quote it.
    const PRIVATE: &str = "somebody@example.test";

    const LIST_DECISIONS: &str = "/library.books.v1.OrdersService/ListOrderDecisions";

    type Says = Box<dyn Fn(&ListOrderDecisionsRequest) -> Result<(), ConnectError> + Send + Sync>;

    /// A source. Its events have the numbers from 1, and the mark is the number of the last one.
    struct Decided {
        now: Mutex<Journal>,
        /// Refuses a question.
        says: Says,
    }

    #[derive(Default)]
    struct Journal {
        /// It has forgotten all up to one, and there are so many.
        forgotten: usize,
        last: usize,
        /// The mark and the limit of each question, and after how long.
        asked: Vec<String>,
        begun: Option<Instant>,
    }

    impl Decided {
        fn with(last: usize) -> Arc<Self> {
            Self::saying(last, |_| Ok(()))
        }

        fn saying(
            last: usize,
            says: impl Fn(&ListOrderDecisionsRequest) -> Result<(), ConnectError>
            + Send
            + Sync
            + 'static,
        ) -> Arc<Self> {
            let journal = Journal {
                last,
                ..Journal::default()
            };
            Arc::new(Self {
                now: Mutex::new(journal),
                says: Box::new(says),
            })
        }

        fn now(&self) -> MutexGuard<'_, Journal> {
            self.now.lock().unwrap()
        }

        fn add(&self, many: usize) {
            self.now().last += many;
        }

        /// The questions since the last time.
        fn asked(&self) -> Vec<String> {
            std::mem::take(&mut self.now().asked)
        }

        fn answer(
            &self,
            asked: &ListOrderDecisionsRequest,
        ) -> Result<ListOrderDecisionsResponse, ConnectError> {
            let mut now = self.now();
            let begun = *now.begun.get_or_insert_with(Instant::now);
            let (after, limit) = (asked.after.as_deref(), asked.limit.unwrap());
            let at = begun.elapsed().as_secs();
            now.asked
                .push(format!("{}+{limit} at {at}", after.unwrap_or_default()));
            (self.says)(asked)?;
            let mut mark = now.last;
            let mut events = Vec::new();
            if let Some(after) = after {
                let after = after.parse().ok();
                let after = after.filter(|after| (now.forgotten..=now.last).contains(after));
                mark = after.ok_or_else(|| ConnectError::out_of_range("It is not known."))?;
                while mark < now.last && events.len() < usize::try_from(limit).unwrap() {
                    mark += 1;
                    let order = Order::default().with_order_id(format!("order-{mark}"));
                    if asked.order_id.is_none() || asked.order_id == order.order_id {
                        let order = order.with_title(PRIVATE);
                        let order = order.with_state(OrderState::ORDER_STATE_APPROVED);
                        events.push(OrderDecision {
                            event_id: Some(mark.to_string()),
                            happened_at: buffa_types::google::protobuf::Timestamp::default().into(),
                            order: order.into(),
                            ..OrderDecision::default()
                        });
                    }
                }
            }
            Ok(ListOrderDecisionsResponse {
                events,
                mark: Some(mark.to_string()),
                ..ListOrderDecisionsResponse::default()
            })
        }
    }

    /// A program with these extensions, and the way in it to this source.
    fn with(source: &Arc<Decided>, mut more: Vec<Arc<dyn Extension>>) -> (Program, Neighbour) {
        more.extend([
            Arc::new(Ignores) as Arc<dyn Extension>,
            Arc::new(InputCheck),
        ]);
        let program = Program::new("test", "0.0.0", &[books_api::CONTRACT], more).unwrap();
        let source = Arc::clone(source);
        let answers = stand_in::<ListOrderDecisions>(move |asked| source.answer(&asked));
        let way = program.nearby(&program.component(answers).unwrap());
        (program, way)
    }

    /// Says of the options that are left that it carries them out.
    struct Ignores;

    impl Interceptor for Ignores {}

    impl Extension for Ignores {
        fn options(&self) -> &'static [&'static str] {
            &["unisono.auth.v1.callers", "library.journal.v1.journaled"]
        }
    }

    type Fails = Box<dyn Fn(&str) -> Result<(), Broken> + Send + Sync>;

    /// What a listener keeps: its mark, and the work that it has done.
    struct Kept {
        now: Mutex<Work>,
        /// Breaks the work for an event, or for `mark`.
        fails: Fails,
        only: ListOrderDecisionsRequest,
        limit: u32,
        every: Duration,
        /// How long the work takes.
        takes: Duration,
    }

    #[derive(Default)]
    struct Work {
        mark: String,
        done: Vec<String>,
        /// The marks, old and new, with which it has begun.
        begins: Vec<String>,
    }

    #[derive(Debug, thiserror::Error)]
    enum Broken {
        #[error("{PRIVATE}")]
        Plain,
        #[error("a neighbour: {0}")]
        Neighbour(#[from] ConnectError),
    }

    impl Kept {
        fn at(mark: &str) -> Self {
            Self {
                now: Mutex::new(Work {
                    mark: mark.to_owned(),
                    ..Work::default()
                }),
                fails: Box::new(|_| Ok(())),
                only: ListOrderDecisionsRequest::default(),
                limit: 100,
                every: Duration::from_secs(1),
                takes: Duration::ZERO,
            }
        }

        fn failing(
            mark: &str,
            fails: impl Fn(&str) -> Result<(), Broken> + Send + Sync + 'static,
        ) -> Self {
            let fails = Box::new(fails);
            Self {
                fails,
                ..Self::at(mark)
            }
        }

        fn now(&self) -> MutexGuard<'_, Work> {
            self.now.lock().unwrap()
        }

        /// Compares the work that is done, in its order.
        fn has(&self, from: usize, to: usize) {
            let expected: Vec<_> = (from..=to).map(|event| event.to_string()).collect();
            assert_eq!(self.now().done, expected);
        }
    }

    impl Listener<ListOrderDecisions> for Kept {
        type Error = Broken;

        fn only(&self) -> ListOrderDecisionsRequest {
            self.only.clone()
        }

        fn limit(&self) -> u32 {
            self.limit
        }

        fn every(&self) -> Duration {
            self.every
        }

        async fn mark(&self) -> Result<Option<String>, Broken> {
            yield_now().await;
            (self.fails)("mark")?;
            Ok(Some(self.now().mark.clone()))
        }

        async fn heard(
            &self,
            after: &str,
            news: ListOrderDecisionsResponse,
        ) -> Result<bool, Broken> {
            let mut done = Vec::new();
            for event in news.events {
                let event = event.event_id.unwrap();
                (self.fails)(&event)?;
                done.push(event);
            }
            sleep(self.takes).await;
            let mut now = self.now();
            if now.mark != after {
                return Ok(false);
            }
            now.mark = news.mark.unwrap();
            now.done.extend(done);
            Ok(true)
        }

        async fn begin(&self, after: Option<&str>, mark: &str) -> Result<bool, Broken> {
            yield_now().await;
            let mut now = self.now();
            if now.mark != after.unwrap_or_default() {
                return Ok(false);
            }
            let began = format!("{} to {mark}", now.mark);
            now.begins.push(began);
            mark.clone_into(&mut now.mark);
            Ok(true)
        }
    }

    /// One that hears beside the test.
    struct Hears {
        stop: CancellationToken,
        ended: JoinHandle<Result<(), ListenError>>,
    }

    impl Hears {
        fn with(
            (program, way): &(Program, Neighbour),
            listener: impl Listener<ListOrderDecisions>,
        ) -> Self {
            let (program, way, stop) = (program.clone(), way.clone(), CancellationToken::new());
            let until = stop.clone().cancelled_owned();
            let ended =
                tokio::spawn(
                    async move { program.listen_until(until, &Nobody, &way, listener).await },
                );
            Self { stop, ended }
        }

        async fn ends(self) {
            let begun = Instant::now();
            self.stop.cancel();
            self.ended.await.unwrap().unwrap();
            assert!(begun.elapsed() < ms(1000), "it goes on waiting");
        }
    }

    const fn ms(many: u64) -> Duration {
        Duration::from_millis(many)
    }

    #[tokio::test(start_paused = true)]
    async fn a_listener_begins_with_the_mark_of_now_and_asks_again_and_again() {
        let (source, kept) = (Decided::with(3), Arc::new(Kept::at("")));
        let hears = Hears::with(&with(&source, vec![]), Arc::clone(&kept));
        sleep(ms(1500)).await;
        assert_eq!(kept.now().begins, [" to 3"]);
        // As many as the contract allows, after the first one for the mark alone.
        assert_eq!(source.asked(), ["+1 at 0", "3+100 at 0", "3+100 at 1"]);
        source.add(250);
        sleep(ms(1000)).await;
        // It waits only when there is no more.
        let expected = ["3+100 at 2", "103+100 at 2", "203+100 at 2"];
        assert_eq!(source.asked(), expected);
        kept.has(4, 253);
        hears.ends().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_listener_says_which_events_how_many_and_how_often() {
        let source = Decided::with(0);
        let kept = Arc::new(Kept {
            only: ListOrderDecisionsRequest::default().with_order_id("order-5"),
            limit: 2,
            every: Duration::from_hours(1),
            ..Kept::at("0")
        });
        let hears = Hears::with(&with(&source, vec![]), Arc::clone(&kept));
        sleep(ms(500)).await;
        source.add(7);
        sleep(Duration::from_hours(1)).await;
        assert_eq!(source.asked(), ["0+2 at 0", "0+2 at 3600"]);
        kept.has(5, 5);
        // It goes on past what does not fit, also without any event.
        assert_eq!(kept.now().mark, "7");
        source.add(2);
        sleep(Duration::from_hours(1)).await;
        kept.has(5, 5);
        assert_eq!(kept.now().mark, "9");
        hears.ends().await;
    }

    /// What comes before a bad event is done, and not done again with it.
    #[tokio::test(start_paused = true)]
    async fn an_event_that_fails_lets_the_listener_stand() {
        let this = "an_event_that_fails_lets_the_listener_stand";
        if let Some(said) = said_by(this) {
            let lines = lines_of(&said, "ERROR");
            assert!(lines.len() > 9, "{said}");
            for line in lines {
                let (span, types) = (&line["spans"][0], line["types"].to_string());
                assert_eq!(span["method"], LIST_DECISIONS, "{said}");
                assert_eq!(span["event"], "order.decided", "{said}");
                assert!(span["by"].to_string().contains("Kept"), "{said}");
                assert!(types.contains("Broken"), "{said}");
                assert_eq!(
                    line["spans"][1]["trace"].to_string().len(),
                    32 + 2,
                    "{said}"
                );
            }
            assert!(said.contains("it hears again"), "{said}");
            assert!(!said.contains(PRIVATE), "{said}");
            return;
        }
        let (source, is_mended) = (Decided::with(9), Arc::new(AtomicBool::default()));
        let mended = Arc::clone(&is_mended);
        let kept = Arc::new(Kept::failing("0", move |event| {
            if event == "6" && !mended.load(Relaxed) {
                return Err(Broken::Plain);
            }
            Ok(())
        }));
        let program = with(&source, vec![Arc::new(log::Calls::new())]);
        let hears = Hears::with(&program, Arc::clone(&kept));
        sleep(Duration::from_secs(4 * 60 + 30)).await;
        kept.has(1, 5);
        assert_eq!(
            source.asked(),
            [
                "0+100 at 0",
                "0+1 at 1",
                "1+2 at 1",
                "3+4 at 1",
                "3+1 at 2",
                "4+2 at 2",
                "4+1 at 3",
                "5+2 at 3",
                "5+1 at 4",
                "5+1 at 6",
                "5+1 at 10",
                "5+1 at 18",
                "5+1 at 34",
                "5+1 at 66",
                "5+1 at 126",
                "5+1 at 186",
                "5+1 at 246"
            ]
        );
        is_mended.store(true, Relaxed);
        sleep(Duration::from_mins(1)).await;
        kept.has(1, 9);
        hears.ends().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_listener_without_its_mark_asks_nothing() {
        let (source, is_mended) = (Decided::with(3), Arc::new(AtomicBool::default()));
        let mended = Arc::clone(&is_mended);
        let kept = Arc::new(Kept::failing("2", move |_| {
            mended.load(Relaxed).then_some(()).ok_or(Broken::Plain)
        }));
        let hears = Hears::with(&with(&source, vec![]), Arc::clone(&kept));
        sleep(ms(2500)).await;
        assert_eq!(source.asked(), [""; 0]);
        is_mended.store(true, Relaxed);
        sleep(ms(2000)).await;
        assert_eq!(kept.now().begins, [""; 0]);
        kept.has(3, 3);
        hears.ends().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_panic_of_a_listener_is_an_error_like_any_other() {
        let this = "a_panic_of_a_listener_is_an_error_like_any_other";
        if let Some(said) = said_by(this) {
            let lines = lines_of(&said, "ERROR");
            let told = |line: &&Value| {
                line["message"] == "the listener did not do its work" && line["code"] == "internal"
            };
            assert_eq!(lines.iter().filter(told).count(), 2, "{said}");
            return;
        }
        let source = Decided::with(1);
        let times = AtomicU32::default();
        let kept = Arc::new(Kept::failing("0", move |event| {
            assert!(
                event == "mark" || times.fetch_add(1, Relaxed) >= 2,
                "{PRIVATE}"
            );
            Ok(())
        }));
        let hears = Hears::with(&with(&source, vec![]), Arc::clone(&kept));
        sleep(ms(2500)).await;
        kept.has(1, 0);
        sleep(ms(1000)).await;
        kept.has(1, 1);
        hears.ends().await;
    }

    #[tokio::test(start_paused = true)]
    async fn two_copies_do_each_piece_of_work_once() {
        let source = Decided::with(0);
        let kept = Arc::new(Kept {
            limit: 7,
            takes: ms(1),
            ..Kept::at("")
        });
        let program = with(&source, vec![]);
        let first = Hears::with(&program, Arc::clone(&kept));
        let second = Hears::with(&program, Arc::clone(&kept));
        sleep(ms(50)).await;
        assert_eq!(kept.now().begins, [" to 0"]);
        for _ in 0..50 {
            source.add(9);
            sleep(ms(100)).await;
        }
        first.ends().await;
        source.add(50);
        sleep(ms(2000)).await;
        kept.has(1, 500);
        second.ends().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_listener_begins_anew_when_the_neighbour_has_forgotten() {
        let (source, kept) = (Decided::with(5), Arc::new(Kept::at("2")));
        source.now().forgotten = 5;
        let hears = Hears::with(&with(&source, vec![]), Arc::clone(&kept));
        sleep(ms(500)).await;
        assert_eq!(kept.now().begins, ["2 to 5"]);
        source.add(1);
        sleep(ms(1000)).await;
        kept.has(6, 6);
        hears.ends().await;
    }

    /// So it is when each copy of the source has a journal of its own, and knows no mark of the others.
    #[tokio::test(start_paused = true)]
    async fn a_listener_that_begins_again_and_again_asks_less_and_less() {
        let (times, is_one) = (AtomicU32::default(), Arc::new(AtomicBool::default()));
        let knows = Arc::clone(&is_one);
        let source = Decided::saying(0, move |asked| {
            // Time stands still for whoever never rests, so it gets its answer one day.
            let is_known = asked.after.is_none() || knows.load(Relaxed);
            if is_known || times.fetch_add(1, Relaxed) > 1000 {
                return Ok(());
            }
            Err(ConnectError::out_of_range("It is a mark of somebody else."))
        });
        let kept = Arc::new(Kept::at(""));
        let hears = Hears::with(&with(&source, vec![]), Arc::clone(&kept));
        for _ in 0..1000 {
            sleep(ms(10)).await;
            // The mark of now is another one each time.
            source.add(1);
        }
        let many = source.asked().len();
        assert!(
            (9..60).contains(&many),
            "it has asked {many} times at first"
        );
        // It is another one all the time.
        for _ in 0..3600 {
            sleep(ms(1000)).await;
            source.add(1);
        }
        let many = source.asked().len();
        assert!(
            (60..500).contains(&many),
            "it has asked {many} times in an hour"
        );
        // It hears again as soon as its mark is known, and the next time it begins anew at once.
        is_one.store(true, Relaxed);
        sleep(Duration::from_mins(2)).await;
        kept.now().done.clear();
        source.add(1);
        sleep(ms(1000)).await;
        assert_eq!(kept.now().done.len(), 1);
        drop(source.asked());
        source.add(1);
        let last = source.now().last;
        source.now().forgotten = last;
        sleep(ms(1000)).await;
        assert_eq!(source.asked().len(), 3, "it has not begun anew at once");
        hears.ends().await;
    }

    /// Is always done at once, and the source in the same program is too.
    #[derive(Default)]
    struct Hurries(Mutex<String>);

    #[expect(clippy::unused_async_trait_impl, reason = "it waits for nothing")]
    impl Listener<ListOrderDecisions> for Hurries {
        type Error = Broken;

        async fn mark(&self) -> Result<Option<String>, Broken> {
            Ok(Some(self.0.lock().unwrap().clone()))
        }

        async fn heard(&self, _: &str, news: ListOrderDecisionsResponse) -> Result<bool, Broken> {
            *self.0.lock().unwrap() = news.mark.unwrap();
            Ok(true)
        }

        async fn begin(&self, _: Option<&str>, _: &str) -> Result<bool, Broken> {
            unreachable!("it has a mark")
        }
    }

    /// There is always more, and nothing that it has to wait for.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_listener_in_a_hurry_hears_that_it_is_to_stop() {
        let source = Decided::with(5_000_000);
        let hurries = Hurries(Mutex::new("0".to_owned()));
        let hears = Hears::with(&with(&source, vec![]), hurries);
        sleep(ms(100)).await;
        hears.ends().await;
        let asked = source.asked();
        let last = asked.last().unwrap();
        assert!(!last.starts_with("5000000+"), "it has heard all before");
    }

    /// Keeps no mark, whatever it says.
    struct Forgets {
        mark: &'static str,
        says: bool,
    }

    #[expect(clippy::unused_async_trait_impl, reason = "it waits for nothing")]
    impl Listener<ListOrderDecisions> for Forgets {
        type Error = Broken;

        async fn mark(&self) -> Result<Option<String>, Broken> {
            Ok(Some(self.mark.to_owned()).filter(|mark| !mark.is_empty()))
        }

        async fn heard(&self, _: &str, _: ListOrderDecisionsResponse) -> Result<bool, Broken> {
            Ok(self.says)
        }

        async fn begin(&self, _: Option<&str>, _: &str) -> Result<bool, Broken> {
            Ok(self.says)
        }
    }

    /// Else it would do the same work for ever, as fast as it can.
    #[tokio::test(start_paused = true)]
    async fn a_mark_that_does_not_move_is_asked_for_less_and_less() {
        let this = "a_mark_that_does_not_move_is_asked_for_less_and_less";
        if let Some(said) = said_by(this) {
            let told = lines_of(&said, "WARN")
                .iter()
                .filter(|line| line["message"].to_string().contains("does not move"))
                .count();
            assert!(told > 20, "{said}");
            return;
        }
        for mark in ["", "0"] {
            for says in [true, false] {
                let source = Decided::with(1);
                let hears = Hears::with(&with(&source, vec![]), Forgets { mark, says });
                sleep(Duration::from_hours(1)).await;
                let many = source.asked().len();
                assert!(
                    (60..400).contains(&many),
                    "{mark:?}, {says}: it has asked {many} times"
                );
                hears.ends().await;
            }
        }
    }

    /// Finds a few times that another copy is at it.
    struct Late {
        kept: Arc<Kept>,
        times: AtomicU32,
    }

    impl Listener<ListOrderDecisions> for Late {
        type Error = Broken;

        fn mark(&self) -> impl Future<Output = Result<Option<String>, Broken>> + Send {
            self.kept.mark()
        }

        async fn heard(
            &self,
            after: &str,
            news: ListOrderDecisionsResponse,
        ) -> Result<bool, Broken> {
            if self.times.fetch_add(1, Relaxed) < 4 {
                return Ok(false);
            }
            self.kept.heard(after, news).await
        }

        async fn begin(&self, after: Option<&str>, mark: &str) -> Result<bool, Broken> {
            self.kept.begin(after, mark).await
        }
    }

    /// Another copy may just be about to move it, and that is nothing to speak of.
    #[tokio::test(start_paused = true)]
    async fn a_mark_that_moves_soon_is_asked_for_at_once() {
        let (source, kept) = (Decided::with(200), Arc::new(Kept::at("0")));
        let late = Late {
            kept: Arc::clone(&kept),
            times: AtomicU32::default(),
        };
        let hears = Hears::with(&with(&source, vec![]), late);
        sleep(ms(900)).await;
        kept.has(1, 200);
        // It is no failure.
        let asked = source.asked();
        assert!(asked.iter().all(|one| one.contains("+100 ")), "{asked:?}");
        hears.ends().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_question_that_is_refused_ends_the_listener() {
        for code in [ErrorCode::NotFound, ErrorCode::InvalidArgument] {
            for mark in ["", "0"] {
                let source =
                    Decided::saying(0, move |_| Err(ConnectError::new(code, "No such order.")));
                let (program, way) = with(&source, vec![]);
                let said = program.listen_until(pending(), &Nobody, &way, Kept::at(mark));
                let Err(ListenError::Refused(said)) = said.await else {
                    panic!("{code:?}: it goes on")
                };
                assert_eq!(said.code, code);
            }
        }
    }

    /// As when the programs are replaced, one after the other.
    #[tokio::test(start_paused = true)]
    async fn a_listener_waits_for_what_may_come_back() {
        for code in [
            ErrorCode::Unavailable,
            ErrorCode::PermissionDenied,
            ErrorCode::Unauthenticated,
            ErrorCode::Unimplemented,
            ErrorCode::Internal,
            ErrorCode::DeadlineExceeded,
        ] {
            let is_back = Arc::new(AtomicBool::default());
            let is_there = Arc::clone(&is_back);
            let source = Decided::saying(2, move |_| {
                let error = ConnectError::new(code, "Not now.");
                is_there.load(Relaxed).then_some(()).ok_or(error)
            });
            let kept = Arc::new(Kept::at("0"));
            let hears = Hears::with(&with(&source, vec![]), Arc::clone(&kept));
            sleep(Duration::from_secs(20)).await;
            assert_eq!(source.asked().len(), 5, "{code:?}");
            is_back.store(true, Relaxed);
            sleep(Duration::from_mins(1)).await;
            kept.has(1, 2);
            hears.ends().await;
        }
    }

    /// As when the contract of the listener is newer.
    #[tokio::test(start_paused = true)]
    async fn a_neighbour_may_allow_fewer_events() {
        let source = Decided::saying(300, |asked| {
            let error = ConnectError::invalid_argument("So many are not given.");
            (asked.limit <= Some(30)).then_some(()).ok_or(error)
        });
        let kept = Arc::new(Kept::at("0"));
        let hears = Hears::with(&with(&source, vec![]), Arc::clone(&kept));
        sleep(ms(500)).await;
        kept.has(1, 300);
        let asked = source.asked();
        assert!(asked.len() < 40, "{asked:?}");
        hears.ends().await;
    }

    tokio::task_local! {
        static ORGANISATION: &'static str;
    }

    /// A name in which a program calls.
    #[derive(Clone)]
    struct Me;

    impl Identity for Me {
        async fn during<Work>(&self, work: Work) -> Work::Output
        where
            Work: Future<Output: Send> + Send,
        {
            knowing(Self, work).await
        }
    }

    /// Notes for whom each call goes out, and in whose name.
    #[derive(Clone, Default)]
    struct Sees(Arc<Mutex<Vec<String>>>);

    impl Sees {
        fn note(&self, what: &str, of_me: bool) {
            let organisation = ORGANISATION.try_with(|one| *one).unwrap_or("nobody");
            let note = format!("{what} for {organisation}, {of_me}");
            let mut seen = self.0.lock().unwrap();
            if !seen.contains(&note) {
                seen.push(note);
            }
        }
    }

    #[async_trait]
    impl Interceptor for Sees {}

    #[async_trait]
    impl Extension for Sees {
        async fn send(
            &self,
            answered: &Extensions,
            headers: &mut HeaderMap,
        ) -> Result<(), ConnectError> {
            headers.insert("name", HeaderValue::from_static("me"));
            self.note("a call", answered.get::<Me>().is_some());
            Ok(())
        }
    }

    /// Calls a neighbour in each of its functions.
    struct Calling {
        kept: Arc<Kept>,
        sees: Sees,
        way: Neighbour,
    }

    impl Calling {
        async fn calls(&self, what: &str) {
            let orders = self.way.client(books_api::OrdersServiceClient::new);
            let asked = ListOrderDecisionsRequest::default().with_limit(1);
            drop(orders.list_order_decisions(asked).await.unwrap());
            self.sees.note(what, true);
        }
    }

    impl Listener<ListOrderDecisions> for Calling {
        type Error = Broken;

        async fn mark(&self) -> Result<Option<String>, Broken> {
            self.calls("the mark").await;
            self.kept.mark().await
        }

        async fn heard(
            &self,
            after: &str,
            news: ListOrderDecisionsResponse,
        ) -> Result<bool, Broken> {
            self.calls("the work").await;
            self.kept.heard(after, news).await
        }

        async fn begin(&self, after: Option<&str>, mark: &str) -> Result<bool, Broken> {
            self.calls("the beginning").await;
            self.kept.begin(after, mark).await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn what_stands_around_a_listener_is_there_for_all_of_it() {
        let (source, sees) = (Decided::with(0), Sees::default());
        let (program, way) = with(&source, vec![Arc::new(sees.clone())]);
        let stop = CancellationToken::new();
        let hears = ["one", "two"].map(|organisation| {
            let listener = Calling {
                kept: Arc::new(Kept::at("")),
                sees: sees.clone(),
                way: way.clone(),
            };
            let (program, way) = (program.clone(), way.clone());
            let until = stop.clone().cancelled_owned();
            tokio::spawn(ORGANISATION.scope(organisation, async move {
                program.listen_until(until, &Me, &way, listener).await
            }))
        });
        sleep(ms(500)).await;
        source.add(1);
        sleep(ms(1000)).await;
        stop.cancel();
        for one in hears {
            one.await.unwrap().unwrap();
        }
        let mut noted = sees.0.lock().unwrap().clone();
        noted.sort();
        let all = ["a call", "the beginning", "the mark", "the work"];
        let expected = all.map(|what| ["one", "two"].map(|of| format!("{what} for {of}, true")));
        assert_eq!(noted, expected.concat());
    }

    /// Listeners come and go while the program runs, and none minds the others.
    #[tokio::test(start_paused = true)]
    async fn a_listener_that_ends_touches_no_other() {
        let source = Decided::with(0);
        let program = with(&source, vec![]);
        let all = [
            Arc::new(Kept::at("")),
            Arc::new(Kept::failing("", |_| panic!("{PRIVATE}"))),
            Arc::new(Kept::at("")),
            Arc::new(Kept::at("")),
        ];
        let [ending, failing, staying, coming] = &all;
        let first = Hears::with(&program, Arc::clone(ending));
        let second = Hears::with(&program, Arc::clone(failing));
        let third = Hears::with(&program, Arc::clone(staying));
        sleep(ms(500)).await;
        first.ends().await;
        source.add(1);
        let fourth = Hears::with(&program, Arc::clone(coming));
        sleep(ms(1000)).await;
        source.add(1);
        sleep(ms(1000)).await;
        ending.has(1, 0);
        failing.has(1, 0);
        staying.has(1, 2);
        coming.has(2, 2);
        for one in [second, third, fourth] {
            one.ends().await;
        }
    }

    /// The program answers beside the test, until it is told to stop.
    async fn serving(program: &Program) -> (CancellationToken, JoinHandle<io::Result<()>>) {
        let (program, stop) = (program.clone(), CancellationToken::new());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let until = stop.clone().cancelled_owned();
        let served = async move { program.serve(listener, axum::Router::new(), until).await };
        (stop, tokio::spawn(served))
    }

    #[tokio::test(start_paused = true)]
    async fn a_listener_hears_for_as_long_as_the_program_answers() {
        let source = Decided::with(0);
        let (program, way) = with(&source, vec![]);
        let (before, after) = (Arc::new(Kept::at("")), Arc::new(Kept::at("")));
        program
            .listen(&Nobody, &way, Arc::clone(&before))
            .expect("it is whole");
        sleep(Duration::from_mins(1)).await;
        assert_eq!(source.asked(), [""; 0]);
        for round in 1..3 {
            let (stop, served) = serving(&program).await;
            sleep(ms(500)).await;
            if round == 1 {
                let late = program.listen(&Nobody, &way, Arc::clone(&after));
                late.expect("it is whole");
                sleep(ms(100)).await;
            }
            source.add(1);
            sleep(ms(1000)).await;
            stop.cancel();
            served.await.unwrap().unwrap();
            assert!(source.asked().len() > 3);
            sleep(Duration::from_mins(1)).await;
            assert_eq!(source.asked(), [""; 0]);
            before.has(1, round);
            after.has(1, round);
        }
    }

    /// One address may go while another one stays, and the listeners hear on.
    #[tokio::test(start_paused = true)]
    async fn one_address_of_many_waits_for_no_listener() {
        let source = Decided::with(0);
        let (program, way) = with(&source, vec![]);
        let kept = Arc::new(Kept::at(""));
        program.listen(&Nobody, &way, Arc::clone(&kept)).unwrap();
        let addresses = [serving(&program).await, serving(&program).await];
        sleep(ms(100)).await;
        for (stop, served) in addresses {
            source.add(1);
            sleep(ms(1000)).await;
            let begun = Instant::now();
            stop.cancel();
            served.await.unwrap().unwrap();
            assert!(
                begun.elapsed() < ms(1000),
                "it has ended after {:?}",
                begun.elapsed()
            );
        }
        kept.has(1, 2);
    }

    #[tokio::test]
    async fn what_a_listener_holds_goes_with_the_program() {
        let source = Decided::with(0);
        let (program, way) = with(&source, vec![]);
        let kept = Arc::new(Kept::at(""));
        program.listen(&Nobody, &way, Arc::clone(&kept)).unwrap();
        drop((program, way));
        assert_eq!(Arc::strong_count(&kept), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_work_of_a_listener_is_done_before_the_program_ends() {
        for is_short in [true, false] {
            let source = Decided::with(200);
            let (program, way) = with(&source, vec![]);
            let kept = Arc::new(Kept {
                takes: Duration::from_secs(15),
                ..Kept::at("0")
            });
            let listener = Arc::clone(&kept);
            if is_short {
                program.listen(&Nobody, &way, listener).unwrap();
            }
            let (stop, served) = serving(&program).await;
            let hears = async {
                if !is_short {
                    // Nothing tells it to stop but the program.
                    let listener = Arc::clone(&kept);
                    let hears = program.listen_until(pending(), &Nobody, &way, listener);
                    hears.await.unwrap();
                }
            };
            let stops = async {
                sleep(Duration::from_secs(5)).await;
                let begun = Instant::now();
                stop.cancel();
                served.await.unwrap().unwrap();
                begun.elapsed().as_secs()
            };
            let ((), took) = tokio::join!(hears, stops);
            assert_eq!(took, 10, "{is_short}");
            kept.has(1, 100);
            // And none begins when it has stopped.
            drop(source.asked());
            let late = program.listen_until(pending(), &Nobody, &way, Arc::clone(&kept));
            late.await.unwrap();
            assert_eq!(source.asked(), [""; 0]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_short_form_asks_again_what_was_refused() {
        let this = "the_short_form_asks_again_what_was_refused";
        if let Some(said) = said_by(this) {
            let lines = lines_of(&said, "ERROR");
            assert!(
                lines
                    .iter()
                    .any(|line| line["code"] == "not_found" && line["by"].is_string()),
                "{said}"
            );
            return;
        }
        let source = Decided::saying(0, |_| Err(ConnectError::not_found("No such order.")));
        let (program, way) = with(&source, vec![]);
        program.listen(&Nobody, &way, Kept::at("")).unwrap();
        let (stop, served) = serving(&program).await;
        sleep(Duration::from_secs(90)).await;
        assert_eq!(source.asked(), ["+1 at 0", "+1 at 60"]);
        stop.cancel();
        served.await.unwrap().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn the_work_of_a_listener_has_an_end() {
        let source = Decided::with(1);
        let (program, way) = with(&source, vec![]);
        let times = program.with_time_for_a_call(ms(1000), ms(5000));
        let kept = Arc::new(Kept {
            takes: Duration::from_secs(7),
            ..Kept::at("0")
        });
        let hears = Hears::with(&(times.unwrap(), way), Arc::clone(&kept));
        sleep(Duration::from_secs(12)).await;
        kept.has(1, 0);
        assert_eq!(source.asked(), ["0+100 at 0", "0+1 at 6"]);
        hears.ends().await;
    }

    /// Notes each round and its end.
    #[derive(Clone, Default)]
    struct Rounds(Arc<Mutex<Vec<String>>>);

    impl Interceptor for Rounds {}

    impl Extension for Rounds {
        fn follow_round(&self, round: &mut Round<'_>) -> Option<Box<dyn Follow>> {
            let trace = round.known.get::<log::Trace>().map(|trace| trace.id.len());
            let what = format!("{} {} {trace:?}", round.method.path, round.event);
            Some(Box::new(Noted(what, self.clone())))
        }
    }

    struct Noted(String, Rounds);

    impl Follow for Noted {
        fn ended(self: Box<Self>, how: End<'_>) {
            let code = how.code().map_or("ok", |code| code.as_str());
            (self.1.0.lock().unwrap()).push(format!("{} {code}", self.0));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_extension_follows_each_round_of_a_listener() {
        let (source, rounds) = (Decided::with(0), Rounds::default());
        let more: Vec<Arc<dyn Extension>> =
            vec![Arc::new(log::Calls::new()), Arc::new(rounds.clone())];
        let kept = Kept::failing("", |event| match event {
            "mark" => Ok(()),
            "1" => Err(ConnectError::data_loss(PRIVATE).into()),
            _ => Err(Broken::Plain),
        });
        let hears = Hears::with(&with(&source, more), kept);
        sleep(ms(500)).await;
        source.add(1);
        sleep(ms(1000)).await;
        hears.ends().await;
        let round = format!("{LIST_DECISIONS} order.decided Some(32)");
        let expected = ["ok", "ok", "data_loss"].map(|how| format!("{round} {how}"));
        assert_eq!(*rounds.0.lock().unwrap(), expected);
    }

    /// Breaks as soon as a round begins.
    struct Breaks(AtomicU32);

    impl Interceptor for Breaks {}

    impl Extension for Breaks {
        fn follow_round(&self, _: &mut Round<'_>) -> Option<Box<dyn Follow>> {
            assert!(self.0.fetch_add(1, Relaxed) > 0, "{PRIVATE}");
            None
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_extension_that_breaks_ends_no_listener() {
        let (source, kept) = (Decided::with(1), Arc::new(Kept::at("0")));
        let program = with(&source, vec![Arc::new(Breaks(AtomicU32::default()))]);
        let hears = Hears::with(&program, Arc::clone(&kept));
        sleep(ms(1500)).await;
        kept.has(1, 1);
        hears.ends().await;
    }

    /// Only what is broken is loud: else nobody would look at the log any more.
    #[tokio::test(start_paused = true)]
    async fn a_listener_that_is_told_to_stop_says_no_error() {
        let this = "a_listener_that_is_told_to_stop_says_no_error";
        if let Some(said) = said_by(this) {
            let lines = lines_of(&said, "ERROR");
            assert!(
                lines.len() == 1 && lines[0]["code"] == "data_loss",
                "{said}"
            );
            return;
        }
        // It is told to stop while it asks, and while it works.
        let (source, asks) = (Decided::with(1), Arc::new(Notify::new()));
        let hears = Hears::with(
            &with(&source, vec![Arc::new(Holds(Arc::clone(&asks)))]),
            Kept::at("0"),
        );
        asks.notified().await;
        hears.ends().await;
        let hears = Hears::with(&with(&source, vec![]), InVain);
        sleep(ms(500)).await;
        hears.ends().await;
    }

    /// Lets no call out.
    struct Holds(Arc<Notify>);

    impl Interceptor for Holds {}

    #[async_trait]
    impl Extension for Holds {
        async fn send(&self, _: &Extensions, _: &mut HeaderMap) -> Result<(), ConnectError> {
            self.0.notify_one();
            pending().await
        }
    }

    /// Works for a second, in vain.
    struct InVain;

    #[expect(clippy::unused_async_trait_impl, reason = "it waits for nothing")]
    impl Listener<ListOrderDecisions> for InVain {
        type Error = Broken;

        async fn mark(&self) -> Result<Option<String>, Broken> {
            Ok(Some("0".to_owned()))
        }

        async fn heard(&self, _: &str, _: ListOrderDecisionsResponse) -> Result<bool, Broken> {
            sleep(ms(1000)).await;
            Err(ConnectError::data_loss(PRIVATE).into())
        }

        async fn begin(&self, _: Option<&str>, _: &str) -> Result<bool, Broken> {
            Ok(false)
        }
    }

    #[tokio::test]
    async fn a_listener_that_is_not_whole() {
        let source = Decided::with(0);
        let (program, way) = with(&source, vec![]);
        let why = |said: Result<(), StartError>| said.unwrap_err().to_string();
        let most = |limit| Kept {
            limit,
            ..Kept::at("")
        };
        let only = |only| Kept {
            only,
            ..Kept::at("")
        };
        let asks = ListOrderDecisionsRequest::default;
        let of_the_library = "`only` says which events it wants, and not `after` or `limit`: those the \
                              program says itself";
        for (listener, expected) in [
            (
                most(101),
                "it takes 101 events at once, and the contract allows from 1 to 100",
            ),
            (
                most(0),
                "it takes 0 events at once, and the contract allows from 1 to 100",
            ),
            (
                Kept {
                    every: Duration::ZERO,
                    ..Kept::at("")
                },
                "it cannot ask again without a pause",
            ),
            (only(asks().with_limit(0)), of_the_library),
            (only(asks().with_after("")), of_the_library),
        ] {
            let listener = Arc::new(listener);
            let expected = format!("The listener to {LIST_DECISIONS}: {expected}");
            let said = program.listen(&Nobody, &way, Arc::clone(&listener));
            assert_eq!(why(said), expected);
            let said = program.listen_until(pending(), &Nobody, &way, listener);
            assert_eq!(said.await.unwrap_err().to_string(), expected);
        }
        let stranger = Program::new("test", "0.0.0", &[], vec![]).unwrap();
        let said = stranger.listen(&Nobody, &way, Kept::at(""));
        let expected = "The program does not know the contract of library.books.v1.OrdersService/ListOrderDecisions";
        assert_eq!(why(said), expected);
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
            .args(["--exact", &format!("listening::{test}"), "--nocapture"])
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
