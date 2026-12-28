//! How a program made of components behaves, whatever they do. The component here is written by
//! hand in place of generated code, so that it can break in ways that no contract describes.

use std::{
    env, io,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use axum::{
    Router,
    extract::Request as Asked,
    response::{IntoResponse as _, Response},
    routing::post,
};
use reqwest::{Client, StatusCode};
use rmcp::ServerHandler;
use serde_json::{Value, json};
use tokio::{process::Command, sync::oneshot, task::JoinHandle, time::sleep};

use crate::{
    App, Component, Neighbours, Service, Settings, StartError, Unfinished, answer,
    generated::{Contract, Host, Listed},
    log,
};

/// What a caller sent, as an error or a panic would quote it.
const PRIVATE: &str = "somebody@example.test";

pub(crate) const DO: Listed = Listed {
    name: "Do",
    method: "POST",
    path: "/do/{what}",
    over_http: true,
    tool: None,
};

struct NoTools;

impl ServerHandler for NoTools {}

/// Does what the address says.
async fn logic(what: String) -> Response {
    answer(async {
        match what.as_str() {
            "panic" => panic!("cannot read {PRIVATE}"),
            "failure" => Err(io::Error::other(PRIVATE))?,
            "long" => sleep(Duration::from_millis(300)).await,
            _ => {}
        }
        Ok("done".into_response())
    })
    .await
}

/// A component with this operation, which does what the address says.
pub(crate) fn component(name: &'static str, listed: Listed) -> Component {
    component_with(name, listed, |_| logic)
}

/// The same with other logic, which can call neighbours.
pub(crate) fn component_with<Logic, Done>(
    name: &'static str,
    listed: Listed,
    logic: impl FnOnce(&mut Neighbours<'_>) -> Logic + Send + 'static,
) -> Component
where
    Logic: Fn(String) -> Done + Clone + Send + Sync + 'static,
    Done: Future<Output = Response> + Send + 'static,
{
    let document = json!({ "paths": { listed.path: { "post": {} } } }).to_string();
    let routes = move |logic: Logic, host: Host| {
        let call = async move |request: Asked| {
            let what = request.uri().path().rsplit('/').next().map(str::to_owned);
            let (parts, _) = request.into_parts();
            let rest = |_| logic(what.clone().unwrap_or_default());
            host.call(listed.name, parts.extensions, rest).await
        };
        Router::new().route(listed.path, post(call))
    };
    Component::new(name, move |neighbours| {
        let logic = logic(neighbours);
        let (for_routes, for_neighbours) = (logic.clone(), logic);
        let contract = move |name| Contract::read(name, &document, &[listed]);
        Service::new(
            contract,
            |_| NoTools,
            move |host| routes(for_routes, host),
            move |host| routes(for_neighbours, host),
        )
    })
}

/// A program that runs until it is told to stop.
struct Copy {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    ends: JoinHandle<Result<(), Unfinished>>,
}

impl Copy {
    async fn start(settings: Settings) -> Self {
        let settings = Settings {
            listen: Some("127.0.0.1:0".parse().unwrap()),
            ..settings
        };
        let app = App::new("test").component(component("one", DO));
        let running = app.start(&settings).await.unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        Self {
            address: running.address().unwrap(),
            stop,
            ends: tokio::spawn(running.until(async { stopped.await.unwrap_or_default() })),
        }
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        Client::new().post(format!("http://{}{path}", self.address))
    }

    async fn stop(self) -> Result<(), Unfinished> {
        self.stop.send(()).unwrap();
        self.ends.await.unwrap()
    }
}

async fn problem(answer: reqwest::Response) -> (u16, Value) {
    let status = answer.status().as_u16();
    (status, answer.json().await.expect("a problem"))
}

#[tokio::test]
async fn logic_that_breaks_is_answered_without_its_words_and_stops_no_one_else() {
    let copy = Copy::start(Settings::default()).await;
    for what in ["panic", "failure"] {
        let answer = copy.post(&format!("/do/{what}")).send().await.unwrap();
        let (status, said) = problem(answer).await;
        assert_eq!((status, &said["code"]), (500, &json!("INTERNAL_ERROR")));
        assert!(!said.to_string().contains(PRIVATE), "{what}: {said}");
    }
    let answer = copy.post("/do/nothing").send().await.unwrap();
    assert_eq!(answer.status(), 200);
}

/// The log is one for the whole program, so the test runs itself again as a program of its own.
#[tokio::test]
async fn the_log_says_where_the_code_broke_and_not_what_a_caller_sent() {
    const INSIDE: &str = "TEST_OF_THE_LOG_OF_A_PANIC";
    if env::var_os(INSIDE).is_some() {
        log::start(log::Format::Json, log::Level::INFO);
        let copy = Copy::start(Settings::default()).await;
        let call = copy.post("/do/panic").header("x-correlation-id", "call-7");
        assert_eq!(call.send().await.unwrap().status(), 500);
        return;
    }
    let this = "tests::the_log_says_where_the_code_broke_and_not_what_a_caller_sent";
    let program = Command::new(env::current_exe().unwrap())
        .args(["--exact", this, "--nocapture"])
        .env(INSIDE, "1")
        .output();
    let program = program.await.unwrap();
    let said = [program.stdout, program.stderr].concat();
    let said = String::from_utf8(said).unwrap();
    assert!(program.status.success(), "{said}");
    // Windows writes a path with `\\`, and JSON writes that twice.
    let place = file!().replace('\\', r"\\");
    assert!(said.contains(&place), "the place is missing: {said}");
    assert!(said.contains("call-7"), "the number is missing: {said}");
    assert!(!said.contains(PRIVATE), "{said}");
}

#[tokio::test]
async fn a_call_that_leads_nowhere_is_told_so() {
    let copy = Copy::start(Settings::default()).await;
    let get = Client::new().get(format!("http://{}/do/x", copy.address));
    let answer = get.send().await.unwrap();
    assert_eq!(answer.headers()["allow"], "POST");
    let (status, said) = problem(answer).await;
    assert_eq!((status, &said["code"]), (405, &json!("METHOD_NOT_ALLOWED")));
    let (status, said) = problem(copy.post("/elsewhere").send().await.unwrap()).await;
    assert_eq!((status, &said["code"]), (404, &json!("NO_SUCH_ADDRESS")));
}

#[tokio::test]
async fn every_call_has_a_number_and_only_one_that_can_stand_in_a_log() {
    let copy = Copy::start(Settings::default()).await;
    let number = async |sent: &str| {
        let call = copy.post("/do/x").header("x-correlation-id", sent);
        let answer = call.send().await.unwrap();
        let number = answer.headers()["x-correlation-id"].to_str();
        number.unwrap().to_owned()
    };
    assert_eq!(number("A-1.b:2_c").await, "A-1.b:2_c");
    for wrong in ["", "a b", "a\"b", &"a".repeat(129)] {
        let given = number(wrong).await;
        assert!(uuid::Uuid::parse_str(&given).is_ok(), "{wrong:?}: {given}");
    }
}

#[tokio::test]
async fn a_huge_call_is_refused() {
    let copy = Copy::start(Settings::default()).await;
    let of_size = |size| copy.post("/do/x").body("x".repeat(size)).send();
    let answer = of_size(1 << 20).await.unwrap();
    assert_eq!(answer.status(), 200, "the control: a large one is taken");
    let (status, said) = problem(of_size((1 << 20) + 1).await.unwrap()).await;
    assert_eq!((status, &said["code"]), (413, &json!("PAYLOAD_TOO_LARGE")));
}

/// Otherwise any page that somebody opens could use what their browser reaches.
#[tokio::test]
async fn a_page_from_elsewhere_does_not_get_to_the_tools() {
    let copy = Copy::start(Settings {
        pages: vec!["https://library.test".parse().unwrap()],
        ..Settings::default()
    })
    .await;
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let asked = |origin: &'static str| {
        let call = copy.post(crate::MCP).json(&list).header("origin", origin);
        let kinds = "application/json, text/event-stream";
        call.header("accept", kinds).send()
    };
    for (origin, status) in [
        ("https://library.test", 200),
        ("https://library.test:8443", 403),
        ("http://library.test", 403),
        ("https://elsewhere.test", 403),
        ("null", 403),
    ] {
        assert_eq!(asked(origin).await.unwrap().status(), status, "{origin}");
    }
}

#[tokio::test]
async fn a_call_that_has_begun_is_finished_before_the_program_ends() {
    let copy = Copy::start(Settings::default()).await;
    let call = tokio::spawn(copy.post("/do/long").send());
    sleep(Duration::from_millis(100)).await;
    copy.stop().await.expect("a good end");
    assert_eq!(call.await.unwrap().unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn two_that_nobody_could_tell_apart_keep_the_program_from_starting() {
    let start = async |components: [Component; 2]| {
        let settings = Settings {
            listen: Some("127.0.0.1:0".parse().unwrap()),
            ..Settings::default()
        };
        let app = App::new("test");
        let app = components.into_iter().fold(app, App::component);
        app.start(&settings).await.map(|_| ())
    };
    let tool = Listed {
        path: "/a",
        tool: Some("do"),
        ..DO
    };
    let other = |path| component("two", Listed { path, ..tool });
    let alone = |path| component("two", Listed { path, ..DO });

    let good = start([component("one", DO), alone("/do/it/now")]).await;
    good.expect("the control: these two differ");
    let same_name = start([component("one", DO), component("one", tool)]).await;
    assert!(matches!(same_name, Err(StartError::TwoComponents("one"))));
    let same_tool = start([component("one", tool), other("/b")]).await;
    assert!(matches!(same_tool, Err(StartError::TwoTools("do"))));
    let same_address = start([component("one", DO), alone("/do/{it}")]).await;
    assert!(matches!(same_address, Err(StartError::TwoAtOneAddress(_))));
}

#[tokio::test]
async fn a_program_without_an_address_does_not_start() {
    let app = App::new("test").component(component("one", DO));
    let started = app.start(&Settings::default()).await;
    assert!(matches!(started, Err(StartError::NoAddress)));
}

/// The first extension stands outside, and one that gives no way on ends the call there.
#[tokio::test]
async fn extensions_stand_one_inside_of_the_other() {
    use crate::{Extension, Next, Problem, Received};

    #[derive(Clone, Default)]
    struct Counts(Arc<AtomicUsize>);
    #[async_trait::async_trait]
    impl Extension for Counts {
        async fn received(&self, call: &mut Received, next: Next<'_>) -> Response {
            self.0.fetch_add(1, Relaxed);
            next.run(call).await
        }
    }
    struct Refuses;
    #[async_trait::async_trait]
    impl Extension for Refuses {
        async fn received(&self, _: &mut Received, _: Next<'_>) -> Response {
            Problem::new(StatusCode::TOO_MANY_REQUESTS, "TOO_MANY", "Wait.").into_response()
        }
    }
    let (outside, inside) = (Counts::default(), Counts::default());
    let app = App::new("test")
        .extension(outside.clone())
        .extension(Refuses)
        .extension(inside.clone())
        .component(component("one", DO));
    let settings = Settings {
        listen: Some("127.0.0.1:0".parse().unwrap()),
        ..Settings::default()
    };
    let running = app.start(&settings).await.unwrap();
    let address = running.address().unwrap();
    tokio::spawn(running.until(std::future::pending()));
    let call = Client::new().post(format!("http://{address}/do/panic"));
    let (status, said) = problem(call.send().await.unwrap()).await;
    assert_eq!((status, &said["code"]), (429, &json!("TOO_MANY")));
    assert_eq!((outside.0.load(Relaxed), inside.0.load(Relaxed)), (1, 0));
}
