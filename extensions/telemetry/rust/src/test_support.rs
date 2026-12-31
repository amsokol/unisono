//! A collector made up for a test. It keeps what it gets, and can behave as badly as a real one.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "a test fails by them"
)]

use std::{
    collections::BTreeMap,
    fmt::Debug,
    future::pending,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::{Request, State},
    http::{StatusCode, Uri, header::CONTENT_TYPE},
};
use opentelemetry_proto::tonic::{
    collector::{logs::v1::ExportLogsServiceRequest, trace::v1::ExportTraceServiceRequest},
    common::v1::{AnyValue, KeyValue, any_value::Value},
    resource::v1::Resource,
    trace::v1::status::StatusCode as How,
};
use prost::Message;
use tokio::{net::TcpListener, time::sleep};

/// A step of a chain, as it came.
#[derive(Clone, Debug)]
pub struct Step {
    /// The name of the program, `service.name`.
    pub program: String,
    /// The number of the chain.
    pub chain: String,
    /// The number of the step.
    pub id: String,
    /// The number of the step in which it was made. It is empty when the chain begins here.
    pub parent: String,
    /// The numbers of other chains that it has to do with.
    pub links: Vec<String>,
    /// Its name.
    pub name: String,
    /// `server`, `client`, `internal`, `producer` or `consumer`.
    pub kind: String,
    /// What else is said of it.
    pub attributes: BTreeMap<String, String>,
    /// Whether it counts as an error.
    pub has_failed: bool,
    /// How long it took.
    pub took: Duration,
    begun: u64,
}

/// A line of the log, as it came.
#[derive(Clone, Debug)]
pub struct Line {
    /// The name of the program, `service.name`.
    pub program: String,
    /// The number of the chain. It is empty when the line belongs to none.
    pub chain: String,
    /// The number of the step in which it was written.
    pub step: String,
    /// Such as `INFO`.
    pub level: String,
    /// What it says.
    pub text: String,
    /// Its fields.
    pub fields: BTreeMap<String, String>,
}

/// How the collector behaves.
#[derive(Clone, Copy, Debug, Default)]
pub enum Behaviour {
    /// It takes what it gets.
    #[default]
    Good,
    /// It takes nothing and answers with this status.
    Refuses(u16),
    /// It takes nothing and never answers.
    Silent,
    /// It takes what it gets, and answers only after this time.
    Slow(Duration),
}

#[derive(Debug, Default)]
struct Got {
    behaviour: Behaviour,
    steps: Vec<Step>,
    lines: Vec<Line>,
    raw: Vec<String>,
    asked: usize,
}

/// The collector.
#[derive(Clone, Debug)]
pub struct Collector {
    /// Its address, as a program gets it.
    pub address: Uri,
    got: Arc<Mutex<Got>>,
}

impl Collector {
    /// A collector at an address of its own.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let collector = Self {
            address: address.parse().unwrap(),
            got: Arc::default(),
        };
        let router = Router::new().fallback(take).with_state(collector.clone());
        tokio::spawn(async { axum::serve(listener, router).await });
        collector
    }

    /// From now on it behaves like this.
    pub fn behave(&self, behaviour: Behaviour) {
        self.got.lock().unwrap().behaviour = behaviour;
    }

    /// Every step that it has taken.
    #[must_use]
    pub fn steps(&self) -> Vec<Step> {
        self.got.lock().unwrap().steps.clone()
    }

    /// Every line of a log that it has taken.
    #[must_use]
    pub fn lines(&self) -> Vec<Line> {
        self.got.lock().unwrap().lines.clone()
    }

    /// Everything that it was sent, with the headers, for whoever looks for what must not be there.
    #[must_use]
    pub fn raw(&self) -> String {
        self.got.lock().unwrap().raw.join("\n")
    }

    /// How often it was sent something, taken or not.
    #[must_use]
    pub fn asked(&self) -> usize {
        self.got.lock().unwrap().asked
    }

    /// The steps of a chain in the order in which they began, each beneath the one in which it was
    /// made and two places further in, such as `library client library.books.v1.CopiesService/TakeCopy
    /// not_found!`. The mark says that it counts as an error. The parent of the first may be one that
    /// no program here has sent.
    #[must_use]
    pub fn chain(&self, number: &str) -> Vec<String> {
        let mut steps = self.steps();
        steps.retain(|step| step.chain == number);
        steps.sort_by_key(|step| step.begun);
        let is_known = |id: &str| steps.iter().any(|step| step.id == id);
        let first = steps.iter().filter(|step| !is_known(&step.parent));
        let mut told = Vec::new();
        for step in first {
            tell(step, &steps, 0, &mut told);
        }
        told
    }

    /// Waits until it has what is looked for. What a program sends takes a second.
    pub async fn until<Found>(&self, find: impl Fn(&Self) -> Option<Found>) -> Found {
        for _ in 0..500 {
            if let Some(found) = find(self) {
                return found;
            }
            sleep(Duration::from_millis(20)).await;
        }
        let (steps, lines) = (self.steps(), self.lines());
        panic!("the collector never got it, but {steps:#?} and {lines:#?}");
    }
}

fn tell(step: &Step, all: &[Step], depth: usize, told: &mut Vec<String>) {
    let code = step.attributes.get("rpc.status_code");
    let code = code.map_or_default(|code| format!(" {code}"));
    let mark = if step.has_failed { "!" } else { "" };
    let (
        into,
        Step {
            program,
            kind,
            name,
            ..
        },
    ) = ("  ".repeat(depth), step);
    told.push(format!("{into}{program} {kind} {name}{code}{mark}"));
    for inside in all.iter().filter(|one| one.parent == step.id) {
        tell(inside, all, depth + 1, told);
    }
}

async fn take(State(collector): State<Collector>, request: Request) -> (StatusCode, Bytes) {
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    let behaviour = {
        let mut got = collector.got.lock().unwrap();
        got.asked += 1;
        got.raw.push(format!("{} {:?}", parts.uri, parts.headers));
        got.raw.push(String::from_utf8_lossy(&body).into_owned());
        got.behaviour
    };
    match behaviour {
        Behaviour::Good => {}
        Behaviour::Refuses(status) => {
            return (StatusCode::from_u16(status).unwrap(), Bytes::new());
        }
        Behaviour::Silent => pending().await,
        Behaviour::Slow(time) => sleep(time).await,
    }
    // A real one reads nothing else, and looks at this alone.
    if parts
        .headers
        .get(CONTENT_TYPE)
        .is_none_or(|form| form != "application/x-protobuf")
    {
        return (StatusCode::UNSUPPORTED_MEDIA_TYPE, Bytes::new());
    }
    let mut got = collector.got.lock().unwrap();
    match parts.uri.path() {
        "/v1/traces" => got.steps.append(&mut steps(&body)),
        "/v1/logs" => got.lines.append(&mut lines(&body)),
        _ => return (StatusCode::NOT_FOUND, Bytes::new()),
    }
    (StatusCode::OK, Bytes::new())
}

fn steps(body: &[u8]) -> Vec<Step> {
    let sent = ExportTraceServiceRequest::decode(body).unwrap();
    let mut steps = Vec::new();
    for of_one in sent.resource_spans {
        let program = program(of_one.resource);
        for step in of_one.scope_spans.into_iter().flat_map(|part| part.spans) {
            let kind = step.kind().as_str_name().trim_start_matches("SPAN_KIND_");
            let took = step.end_time_unix_nano - step.start_time_unix_nano;
            steps.push(Step {
                program: program.clone(),
                chain: number(&step.trace_id),
                id: number(&step.span_id),
                parent: number(&step.parent_span_id),
                links: step
                    .links
                    .iter()
                    .map(|link| number(&link.trace_id))
                    .collect(),
                kind: kind.to_lowercase(),
                has_failed: step.status.is_some_and(|how| how.code() == How::Error),
                attributes: said(step.attributes),
                name: step.name,
                took: Duration::from_nanos(took),
                begun: step.start_time_unix_nano,
            });
        }
    }
    steps
}

fn lines(body: &[u8]) -> Vec<Line> {
    let sent = ExportLogsServiceRequest::decode(body).unwrap();
    let mut lines = Vec::new();
    for of_one in sent.resource_logs {
        let program = program(of_one.resource);
        for line in of_one
            .scope_logs
            .into_iter()
            .flat_map(|part| part.log_records)
        {
            lines.push(Line {
                program: program.clone(),
                chain: number(&line.trace_id),
                step: number(&line.span_id),
                level: line.severity_text,
                text: text(line.body),
                fields: said(line.attributes),
            });
        }
    }
    lines
}

fn program(resource: Option<Resource>) -> String {
    let mut said = said(resource.unwrap_or_default().attributes);
    said.remove("service.name").unwrap_or_default()
}

fn number(bytes: &[u8]) -> String {
    let digit = |half: u8| char::from_digit(half.into(), 16).unwrap();
    let digits = bytes.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    digits.map(digit).collect()
}

fn said(attributes: Vec<KeyValue>) -> BTreeMap<String, String> {
    let mut said = BTreeMap::new();
    for KeyValue { key, value, .. } in attributes {
        // OTLP forbids it, and each collector makes something else of it.
        assert!(!said.contains_key(&key), "{key} is there twice");
        said.insert(key, text(value));
    }
    said
}

fn text(value: Option<AnyValue>) -> String {
    match value.and_then(|value| value.value) {
        None => String::new(),
        Some(Value::StringValue(text)) => text,
        Some(Value::BoolValue(is)) => is.to_string(),
        Some(Value::IntValue(number)) => number.to_string(),
        Some(Value::DoubleValue(number)) => number.to_string(),
        Some(other) => format!("{other:?}"),
    }
}
