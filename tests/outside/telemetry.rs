//! What a collector of OpenTelemetry gets: one chain of steps through all programs, and the lines
//! of the log that belong to them.

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use futures_util::future::join_all;
use loans_api::{LendBookRequest, LoansServiceClient};
use reqwest::{Method, header::ACCEPT};
use serde_json::{Value, json};
use tokio::time::sleep;
use unisono_telemetry::test_support::{Behaviour, Collector, Line, Step};

use crate::{
    FIND_BOOKS, GET_BOOK, LEND_BOOK, LIST_LOANS, LIST_NEW_LOANS, LIST_RETURNED_BOOKS, NOVEL,
    TAKE_COPY,
    programs::{FORMS, Form, Library, Reply, ends},
    protocols::configs,
};

/// The step of somebody else that calls the library.
const CALLER: &str = "b7ad6b7169203331";

/// The number of a chain, and the header by which it comes.
fn chain(number: usize) -> (String, String) {
    let chain = format!("{number:032x}");
    let header = format!("00-{chain}-{CALLER}-01");
    (chain, header)
}

impl Library {
    /// Opens the library for this collector, and lets its programs read the keys of the issuer in calls
    /// that nobody records: else the first call of a test would have the questions for them in it.
    async fn ready(form: Form, collector: &Collector) -> Self {
        let library = Self::open_seen(form, collector).await;
        let parent = format!("00-{}-{CALLER}-00", "a".repeat(32));
        for method in [FIND_BOOKS, LIST_LOANS] {
            library.call_in(&parent, method, &json!({})).await.good();
        }
        library
    }

    /// Calls a method over Connect as a step of a chain.
    async fn call_in(&self, parent: &str, method: &str, input: &Value) -> Reply {
        let call = self.http.post(self.address(method)).json(input);
        let call = call.header("traceparent", parent);
        let call = call.bearer_auth(self.token("anna"));
        Reply::read(call.send().await.unwrap()).await
    }

    /// Calls a tool as a step of a chain.
    async fn tool_in(&self, parent: &str, tool: &str, input: &Value) -> Reply {
        let message = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": input },
        });
        let call = self.http.post(format!("{}/mcp", self.loans)).json(&message);
        let call = call.header(ACCEPT, "application/json, text/event-stream");
        let call = call.header("traceparent", parent);
        let call = call.bearer_auth(self.token("anna"));
        Reply::read(call.send().await.unwrap()).await
    }
}

/// How a book is lent: the loans take the copy from the books, wherever these are. The words at the
/// end say how the two methods end.
fn lent(form: Form, [lend, take]: [&str; 2]) -> Vec<String> {
    let (loans, books) = match form {
        Form::Together => ("library", "library"),
        Form::Apart | Form::ApartOver(_) => ("loans", "books"),
    };
    // On the side that calls every error is one. That there is no such book is none of the books.
    let failed = if take.is_empty() { "" } else { "!" };
    let mut steps = vec![
        format!("{loans} server {LEND_BOOK}{lend}"),
        format!("  {loans} client POST /access/v1/evaluation"),
        format!("  {loans} client {TAKE_COPY}{take}{failed}"),
    ];
    if form == Form::ApartOver("mcp") {
        steps.push("    books server POST /mcp".to_owned());
        steps.push(format!("      books server {TAKE_COPY}{take}"));
    } else {
        steps.push(format!("    {books} server {TAKE_COPY}{take}"));
    }
    steps
}

#[tokio::test]
async fn a_call_is_one_chain_through_all_programs_with_its_lines() {
    for form in FORMS {
        let collector = Collector::start().await;
        let library = Library::ready(form, &collector).await;
        let anna = format!("Bearer {}", library.token("anna"));
        let mut expected = Vec::new();
        for (number, (how, http, config)) in configs(&library.loans).into_iter().enumerate() {
            let (chain, parent) = chain(number + 1);
            let config = config.with_default_header("authorization", &anna);
            let config = config.with_default_header("traceparent", &parent);
            let loans = LoansServiceClient::new(http, config);
            let lent = loans.lend_book(LendBookRequest::default().with_book_id(NOVEL));
            lent.await.unwrap();
            expected.push((how, chain, self::lent(form, ["", ""])));
        }
        let (chain, parent) = chain(9);
        let input = json!({ "bookId": NOVEL });
        library.tool_in(&parent, "LendBook", &input).await.good();
        let mut by_tool = lent(form, ["", ""]);
        let program = by_tool[0].split(' ').next().unwrap().to_owned();
        for step in &mut by_tool {
            step.insert_str(0, "  ");
        }
        by_tool.insert(0, format!("{program} server POST /mcp"));
        expected.push(("a tool".to_owned(), chain, by_tool));

        for (how, chain, expected) in expected {
            let seen = |collector: &Collector| (collector.chain(&chain) == expected).then_some(());
            collector.until(seen).await;
            let steps = collector.steps().into_iter();
            let steps: Vec<_> = steps.filter(|step| step.chain == chain).collect();
            let first = steps.iter().filter(|step| step.parent == CALLER);
            assert_eq!(first.count(), 1, "{form:?} {how}");

            // The log has a line for each call that comes to a method, and it belongs to its step.
            let methods = steps.iter().filter(|step| step.kind == "server");
            let methods = methods.filter(|step| step.name != "POST /mcp");
            let methods: BTreeSet<_> = methods.map(|step| &step.id).collect();
            let of_chain = |collector: &Collector| {
                let mut lines = collector.lines();
                lines.retain(|line| line.chain == chain);
                (lines.len() >= methods.len()).then_some(lines)
            };
            let lines = collector.until(of_chain).await;
            let belong: BTreeSet<_> = lines.iter().map(|line| &line.step).collect();
            assert_eq!(belong, methods, "{form:?} {how}");
            assert_eq!(lines.len(), methods.len(), "{form:?} {how}");
            for line in lines {
                let step = steps.iter().find(|step| step.id == line.step).unwrap();
                assert_eq!(line.text, "answered", "{form:?} {how}");
                assert_eq!(line.fields["rpc.method"], step.name, "{form:?} {how}");
            }
        }
    }
}

/// Nobody calls a listener, so what it does begins a chain. What it asks and what it does then is in it.
#[tokio::test]
async fn what_a_listener_hears_is_a_chain_through_all_programs() {
    join_all(FORMS.map(async |form| {
        let collector = Collector::start().await;
        let mut library = Library::ready(form, &collector).await;
        library.start_the_notices(form).await;
        let [notices, loans, books] = match form {
            Form::Together => ["library"; 3],
            Form::Apart | Form::ApartOver(_) => ["notices", "loans", "books"],
        };
        for (source, event, method) in [
            (loans, "loan.begun", LIST_NEW_LOANS),
            (books, "book.returned", LIST_RETURNED_BOOKS),
        ] {
            let mut expected = vec![
                format!("{notices} consumer hear {event}"),
                format!("  {notices} client {method}"),
            ];
            if form == Form::ApartOver("mcp") {
                expected.push(format!("    {source} server POST /mcp"));
                expected.push(format!("      {source} server {method}"));
            } else {
                expected.push(format!("    {source} server {method}"));
            }
            if event == "loan.begun" {
                let may = format!("{source} client POST /access/v1/evaluation");
                let depth = expected.last().unwrap().find(source).unwrap() + 2;
                expected.push(format!("{}{may}", " ".repeat(depth)));
            }
            let seen = |collector: &Collector| {
                let steps = collector.steps().into_iter();
                let mut rounds = steps.filter(|step| step.name == format!("hear {event}"));
                rounds.find(|step| collector.chain(&step.chain) == expected)
            };
            let round = collector.until(seen).await;
            assert_eq!(round.parent, "", "{form:?} {event}");
        }
    }))
    .await;
}

#[tokio::test]
async fn a_step_says_what_the_conventions_want() {
    let collector = Collector::start().await;
    let library = Library::ready(Form::Apart, &collector).await;
    let (chain, parent) = chain(1);
    let input = json!({ "bookId": "no-such-book" });
    library.call_in(&parent, LEND_BOOK, &input).await;
    let expected = lent(Form::Apart, [" failed_precondition", " not_found"]);
    let seen = |collector: &Collector| (collector.chain(&chain) == expected).then_some(());
    collector.until(seen).await;

    let port = library.books.rsplit(':').next().unwrap();
    let said = |kind: &str, method: &str| {
        let mut steps = collector.steps().into_iter();
        let step = steps.find(|step| step.kind == kind && step.name == method);
        let said = step.unwrap().attributes.into_iter();
        said.map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
    };
    let of_books = [
        format!("rpc.method={TAKE_COPY}"),
        "rpc.status_code=not_found".to_owned(),
        "rpc.system.name=connectrpc".to_owned(),
    ];
    assert_eq!(said("server", TAKE_COPY), of_books);
    let of_loans = [
        "error.type=not_found".to_owned(),
        format!("rpc.method={TAKE_COPY}"),
        "rpc.status_code=not_found".to_owned(),
        "rpc.system.name=connectrpc".to_owned(),
        "server.address=127.0.0.1".to_owned(),
        format!("server.port={port}"),
    ];
    assert_eq!(said("client", TAKE_COPY), of_loans);
}

/// A call may wait for the issuer of the tokens, and then it says so.
#[tokio::test]
async fn what_a_program_asks_the_issuer_is_a_step_of_the_call_that_waits_for_it() {
    let collector = Collector::start().await;
    let library = Library::open_seen(Form::Apart, &collector).await;
    let (chain, parent) = chain(1);
    let input = json!({ "bookId": NOVEL });
    library.call_in(&parent, LEND_BOOK, &input).await.good();
    let questions = |into: &str, program: &str| {
        ["/.well-known/openid-configuration", "/keys"]
            .map(|path| format!("{into}{program} client GET /issuer{path}"))
    };
    let mut expected = lent(Form::Apart, ["", ""]);
    // Each program checks the token itself, and reads the keys for it once.
    expected.extend(questions("      ", "books"));
    expected.splice(1..1, questions("  ", "loans"));
    let seen = |collector: &Collector| (collector.chain(&chain) == expected).then_some(());
    collector.until(seen).await;

    let mut steps = collector.steps().into_iter();
    let keys = steps.find(|step| step.name == "GET /issuer/keys").unwrap();
    let said = keys.attributes.into_iter();
    let said: Vec<_> = said
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    let port = library.issuer.url.split([':', '/']).nth(4).unwrap();
    let expected = [
        "http.request.method=GET".to_owned(),
        "http.response.status_code=200".to_owned(),
        "server.address=127.0.0.1".to_owned(),
        format!("server.port={port}"),
    ];
    assert_eq!(said, expected);
}

/// Whoever looks for a call has to find it, also one that never came to its method.
#[tokio::test]
async fn a_call_that_is_refused_or_finds_nobody_is_seen_too() {
    let collector = Collector::start().await;
    let mut library = Library::ready(Form::Apart, &collector).await;
    let seen = async |number, expected: &[String]| {
        let chain = chain(number).0;
        let seen = |collector: &Collector| (collector.chain(&chain) == expected).then_some(());
        collector.until(seen).await;
    };

    let stranger = library.http.post(library.address(LIST_LOANS));
    let stranger = stranger.header("traceparent", chain(1).1).json(&json!({}));
    assert_eq!(stranger.send().await.unwrap().status(), 401);
    let step = |method, how| format!("loans server {method} {how}");
    seen(1, &[step(LIST_LOANS, "unauthenticated")]).await;

    let unreadable = library.http.post(library.address(LIST_LOANS)).body("[");
    let unreadable = unreadable.header("content-type", "application/json");
    let unreadable = unreadable.bearer_auth(library.token("anna"));
    let unreadable = unreadable.header("traceparent", chain(2).1);
    assert_eq!(unreadable.send().await.unwrap().status(), 400);
    seen(2, &[step(LIST_LOANS, "invalid_argument")]).await;

    // The word of a stranger would be the name of a step.
    let strange = Method::from_bytes(b"SAID-BY-A-STRANGER").unwrap();
    let strange = library
        .http
        .request(strange, format!("{}/mcp", library.loans));
    let strange = strange.header("traceparent", chain(4).1).send().await;
    assert_eq!(strange.unwrap().status(), 401);
    seen(4, &["loans server HTTP /mcp unauthenticated".to_owned()]).await;
    let steps = collector.steps().into_iter();
    let mut steps = steps.filter(|step| step.name == "HTTP /mcp");
    let verb = &steps.next().unwrap().attributes["http.request.method"];
    assert_eq!(verb, "_OTHER");
    assert!(!collector.raw().contains("STRANGER"));

    library.stop("books");
    let input = json!({ "bookId": NOVEL });
    let nobody = library.call_in(&chain(3).1, LEND_BOOK, &input).await;
    assert_eq!(nobody.refusal(), (503, "unavailable"));
    let expected = [
        step(LEND_BOOK, "unavailable!"),
        "  loans client POST /access/v1/evaluation".to_owned(),
        format!("  loans client {TAKE_COPY} unavailable!"),
    ];
    seen(3, &expected).await;
}

/// The variables of the environment would have sent a header, a name and attributes along.
#[tokio::test]
async fn the_collector_learns_nothing_that_is_said_in_a_call_or_in_the_environment() {
    for form in FORMS {
        let collector = Collector::start().await;
        let library = Library::ready(form, &collector).await;
        let anna = library.token("anna");
        let (chain, parent) = chain(1);
        let input = json!({ "bookId": NOVEL, "days": 29 });
        library.call_in(&parent, LEND_BOOK, &input).await.good();
        library.tool_in(&parent, "LendBook", &input).await.good();
        let input = json!({ "id": "NOT A NUMBER" });
        library.call_in(&parent, GET_BOOK, &input).await;
        let asked = library
            .http
            .post(format!("{}?key=in-the-address", library.address(GET_BOOK)));
        let asked = asked.bearer_auth(&anna).header("traceparent", &parent);
        let asked = asked
            .header("x-key", "in-a-header")
            .json(&json!({ "id": NOVEL }));
        assert_eq!(asked.send().await.unwrap().status(), 200);
        let calls = |collector: &Collector| {
            let steps = collector.steps().into_iter();
            let steps = steps.filter(|step| step.chain == chain && step.name == GET_BOOK);
            let lines = collector.lines().into_iter();
            let method = |line: &Line| line.fields.get("rpc.method").cloned();
            let lines = lines.filter(|line| method(line).as_deref() == Some(GET_BOOK));
            (steps.count() == 2 && lines.count() == 2).then_some(())
        };
        collector.until(calls).await;
        let raw = collector.raw();
        assert!(raw.contains(GET_BOOK));
        for secret in [
            &anna[..],
            "anna",
            "earer",
            NOVEL,
            "Pride and Prejudice",
            "NOT A NUMBER",
            "in-the-address",
            "in-a-header",
            "of-the-environment",
        ] {
            assert!(!raw.contains(secret), "{form:?}: {secret} in {raw}");
        }
    }
}

/// How long it takes to lend a book so often, each time in a chain of its own.
async fn lends_often(library: &Library) -> Duration {
    let input = json!({ "bookId": NOVEL });
    let begun = Instant::now();
    for number in 0..200 {
        let parent = chain(number + 1).1;
        library.call_in(&parent, LEND_BOOK, &input).await.good();
    }
    begun.elapsed()
}

/// A slow machine needs seconds for so many calls, so they are held against those of a library that
/// sends nothing to anybody.
async fn takes_no_longer(library: &Library, form: Form) {
    let without = lends_often(&Library::open(form).await).await;
    let took = lends_often(library).await;
    let most = 2 * without + Duration::from_secs(4);
    assert!(took < most, "{took:?}, and {without:?} without a collector");
}

/// The library is there for its readers, and the collector only for whoever looks after it.
async fn nobody_waits(collector: &Collector) {
    let library = Library::ready(Form::Apart, collector).await;
    takes_no_longer(&library, Form::Apart).await;
    // Whoever looks after the program reads it there, once for the steps and once for the lines.
    let told = until(async || {
        let log = library.log("loans");
        (log.matches("does not take them").count() >= 2).then_some(log)
    });
    told.await;
    #[cfg(unix)]
    {
        let mut library = library;
        let input = json!({ "bookId": NOVEL });
        library.call_in(&chain(1).1, LEND_BOOK, &input).await.good();
        let begun = Instant::now();
        assert!(library.tell_to_stop("loans").await.success());
        let took = begun.elapsed().as_secs();
        assert!(took < 8, "{took} seconds");
        let log = library.log("loans");
        assert!(log.contains("did not reach the collector"), "{log}");
        assert_eq!(log.matches("does not take them").count(), 2, "{log}");
    }
}

#[tokio::test]
async fn nobody_waits_for_a_collector_that_is_not_there() {
    let mut collector = Collector::start().await;
    collector.address = "http://127.0.0.1:9".parse().unwrap();
    nobody_waits(&collector).await;
}

#[tokio::test]
async fn nobody_waits_for_a_collector_that_never_answers() {
    let collector = Collector::start().await;
    collector.behave(Behaviour::Silent);
    nobody_waits(&collector).await;
}

#[tokio::test]
async fn nobody_waits_for_a_collector_that_refuses() {
    let collector = Collector::start().await;
    collector.behave(Behaviour::Refuses(503));
    nobody_waits(&collector).await;
}

/// It gets all of it in the end.
#[tokio::test]
async fn nobody_waits_for_a_collector_that_is_slow() {
    let collector = Collector::start().await;
    collector.behave(Behaviour::Slow(Duration::from_secs(1)));
    let library = Library::ready(Form::Together, &collector).await;
    takes_no_longer(&library, Form::Together).await;
    // The chains of what a listener hears have numbers by chance.
    let is_ours = |step: &&Step| step.chain.starts_with("00000000");
    let all = |collector: &Collector| {
        let steps = collector.steps();
        (steps.iter().filter(is_ours).count() == 800).then_some(())
    };
    collector.until(all).await;
}

#[tokio::test]
async fn what_was_lost_is_told_when_the_collector_is_back() {
    let collector = Collector::start().await;
    // After some others, such as 503, it would be sent again within the next seconds.
    collector.behave(Behaviour::Refuses(400));
    let library = Library::ready(Form::Apart, &collector).await;
    let input = json!({ "bookId": NOVEL });
    let lend = async |number| {
        library
            .call_in(&chain(number).1, LEND_BOOK, &input)
            .await
            .good()
    };
    lend(1).await;
    let lost = async || {
        let says = |log: String| log.contains("does not take them") && log.contains("steps");
        let all = ["books", "loans"].map(|program| says(library.log(program)));
        (all == [true; 2]).then_some(())
    };
    until(lost).await;
    collector.behave(Behaviour::Good);
    lend(2).await;
    let expected = lent(Form::Apart, ["", ""]);
    let seen = |collector: &Collector| (collector.chain(&chain(2).0) == expected).then_some(());
    collector.until(seen).await;
    assert_eq!(collector.chain(&chain(1).0), [""; 0]);
    let again = until(async || {
        let log = library.log("loans");
        let mut lines = log.lines().map(str::to_owned);
        lines.find(|line| line.contains("takes them again") && line.contains("steps"))
    });
    let again = again.await;
    assert!(again.contains("lost=3"), "{again}");
    // What the way to the collector has to say does not go that way.
    assert!(!collector.raw().contains("collector"));
}

/// What a program does last is there too.
#[cfg(unix)]
#[tokio::test]
async fn a_program_sends_the_last_of_it_when_it_is_told_to_stop() {
    let collector = Collector::start().await;
    let mut library = Library::ready(Form::Together, &collector).await;
    let (chain, parent) = chain(1);
    let input = json!({ "bookId": NOVEL });
    library.call_in(&parent, LEND_BOOK, &input).await.good();
    assert!(library.tell_to_stop("library").await.success());
    assert_eq!(collector.chain(&chain), lent(Form::Together, ["", ""]));
    assert_eq!(
        collector
            .lines()
            .iter()
            .filter(|line| line.chain == chain)
            .count(),
        2
    );
}

#[test]
fn an_address_that_cannot_be_used_is_refused_at_the_start() {
    for wrong in [
        "https://collector.test",
        "collector.test:4318",
        "http://me@collector.test",
    ] {
        let (code, said) = ends(
            "books",
            &[
                ["--listen", "127.0.0.1:0"],
                ["--mcp-address", "http://library.test/mcp"],
                ["--issuer", "http://issuer.test"],
                ["--audience", "library"],
                ["--authz", "http://rights.test"],
                ["--journal", "journal-that-is-never-written.jsonl"],
                ["--telemetry", wrong],
            ]
            .concat(),
        );
        assert_eq!(code, Some(1), "{said}");
        assert!(said.contains("http://localhost:4318"), "{said}");
    }
}

/// Asks again and again, for at most 10 seconds.
async fn until<Found>(find: impl AsyncFn() -> Option<Found>) -> Found {
    for _ in 0..500 {
        if let Some(found) = find().await {
            return found;
        }
        sleep(Duration::from_millis(20)).await;
    }
    panic!("it never came");
}
