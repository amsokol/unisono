//! The log. It goes to the standard output and never holds a token, a password or what a call or a
//! document says.

use std::{
    io::{self, IsTerminal as _},
    time::Instant,
};

use connectrpc::{ConnectError, Interceptor, RequestHead, async_trait};
use http::{Extensions, HeaderMap, HeaderValue};
use tracing::{Metadata, Span, error_span, info};
use tracing_subscriber::{
    Layer, Registry,
    filter::{FilterExt as _, Targets, filter_fn},
    fmt,
    layer::{Identity, SubscriberExt as _},
    util::SubscriberInitExt as _,
};
use uuid::Uuid;

pub use tracing::Level;
pub use tracing_subscriber::filter::LevelFilter;

use crate::{Delivery, End, Extension, Follow, Open, limits::wrong_fields, panic};

/// Libraries that see whole calls with their tokens, and the least important lines that each may
/// write, whatever the settings are. When they are asked for details, they write calls out; rmcp
/// does so already in a warning.
const SEE_WHOLE_CALLS: [(&str, LevelFilter); 8] = [
    ("axum", LevelFilter::WARN),
    ("connectrpc", LevelFilter::WARN),
    ("h2", LevelFilter::WARN),
    ("hyper", LevelFilter::WARN),
    ("hyper_util", LevelFilter::WARN),
    ("reqwest", LevelFilter::WARN),
    ("rmcp", LevelFilter::ERROR),
    ("tower", LevelFilter::WARN),
];

/// How the log is written.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Format {
    /// Lines for a person.
    #[default]
    Text,
    /// One JSON object in each line, for a program that collects logs.
    Json,
}

/// What the log of a program takes in, and how it is written.
#[derive(Clone, Debug)]
#[must_use = "it is only started by `start`"]
pub struct Log {
    format: Format,
    level: LevelFilter,
    at_most: Vec<(String, LevelFilter)>,
}

impl Log {
    /// A log with the lines of this level and those that matter more.
    pub fn new(format: Format, level: Level) -> Self {
        Self {
            format,
            level: LevelFilter::from_level(level),
            at_most: SEE_WHOLE_CALLS
                .map(|(library, most)| (library.to_owned(), most))
                .into(),
        }
    }

    /// Takes only the more important lines of a library, or of a part of it such as
    /// `unisono::places`, and none with [`LevelFilter::OFF`]. It never takes more than without it:
    /// where two of these say something, the one that takes less holds.
    pub fn with_at_most(mut self, library: &str, most: LevelFilter) -> Self {
        self.at_most.push((library.to_owned(), most));
        self
    }

    /// Which lines it takes, for whoever sends them to another place too.
    #[must_use]
    pub fn takes(&self) -> Targets {
        // Of several names that fit, the longest alone would count.
        let holds = |library: &str| {
            let names = self
                .at_most
                .iter()
                .filter(|(name, _)| library.starts_with(name));
            names
                .map(|(_, most)| *most)
                .fold(self.level, LevelFilter::min)
        };
        let names = self.at_most.iter();
        let targets = names.map(|(library, _)| (library.as_str(), holds(library)));
        Targets::new()
            .with_default(self.level)
            .with_targets(targets)
    }

    /// Starts it, and lets a panic be a line of it. A program calls it once, before anything else, or
    /// starts a log of its own.
    pub fn start(&self) {
        self.start_with(None::<Identity>);
    }

    /// Starts it together with a layer of `tracing` that takes what it needs by itself: the level of
    /// this log and its limits for libraries do not hold there.
    ///
    /// A span with the field `otel.kind` is a step for OpenTelemetry. The lines do not name it.
    pub fn start_with(&self, layer: impl Layer<Registry> + Send + Sync) {
        let lines = match self.format {
            Format::Text => fmt::layer().with_ansi(io::stdout().is_terminal()).boxed(),
            Format::Json => {
                let lines = fmt::layer().json().flatten_event(true);
                lines.with_current_span(false).boxed()
            }
        };
        // Without the hint every line down to `trace` would be made, only to be left out.
        let is_no_step = filter_fn(|of| !is_step(of)).with_max_level_hint(LevelFilter::TRACE);
        let lines = lines.with_filter(self.takes().and(is_no_step));
        let log = tracing_subscriber::registry().with(layer).with(lines);
        log.init();
        panic::log_the_place();
    }
}

/// Whether it is a span for OpenTelemetry.
fn is_step(of: &Metadata<'_>) -> bool {
    of.is_span() && of.fields().field("otel.kind").is_some()
}

/// The headers of W3C Trace Context, by which one call is known in every program that it goes
/// through.
const TRACEPARENT: &str = "traceparent";
const TRACESTATE: &str = "tracestate";

/// The most of `tracestate` that goes on. W3C lets a longer one be left out.
const LONGEST_STATE: usize = 512;

/// The place of a call in the chain of calls that it belongs to. The logic and other extensions find
/// it in the extensions of the call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Trace {
    /// The number of the chain: the same in every program that it goes through. 32 digits of the
    /// hexadecimal system.
    pub id: String,
    /// The step, and what else goes on as it came.
    parent: HeaderValue,
    state: Option<HeaderValue>,
}

impl Trace {
    /// The place that the headers name, and none when they name none as W3C has it.
    #[must_use]
    pub fn read(headers: &HeaderMap) -> Option<Self> {
        let mut parts = headers.get(TRACEPARENT)?.to_str().ok()?.split('-');
        let (version, id, step, flags) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let is = |text: &str, length| {
            text.len() == length
                && text
                    .bytes()
                    .all(|one| matches!(one, b'0'..=b'9' | b'a'..=b'f'))
        };
        let is_set = |text: &str| text.bytes().any(|digit| digit != b'0');
        let is_known =
            is(version, 2) && version != "ff" && is(id, 32) && is(step, 16) && is(flags, 2);
        if !is_known || !is_set(id) || !is_set(step) {
            return None;
        }
        let states: Vec<_> = headers.get_all(TRACESTATE).iter().collect();
        let states: Vec<_> = states.iter().map(|state| state.as_bytes()).collect();
        let state = states.join(&b',');
        let is_kept = !state.is_empty() && state.len() <= LONGEST_STATE;
        Some(Self {
            id: id.to_owned(),
            parent: parent(id, step, known(flags))?,
            state: HeaderValue::from_bytes(&state).ok().filter(|_| is_kept),
        })
    }

    /// Names the place in the headers of the next call.
    pub fn write(&self, headers: &mut HeaderMap) {
        headers.insert(TRACEPARENT, self.parent.clone());
        match &self.state {
            Some(state) => headers.insert(TRACESTATE, state.clone()),
            None => headers.remove(TRACESTATE),
        };
    }

    /// Where a call belongs: inside of a step of this program that has brought it here, or behind
    /// the one that its headers name. When these two are of different chains, as when an agent names
    /// one in its message and a gateway another, the headers count, and the step comes second.
    #[must_use]
    pub fn of(head: &RequestHead<'_>) -> (Option<Self>, Option<Self>) {
        let step = head.extensions().get::<Self>().cloned();
        match (step, Self::read(head.headers())) {
            (Some(step), Some(named)) if step.id != named.id => (Some(named), Some(step)),
            (step, named) => (step.or(named), None),
        }
    }

    /// The place of a call that belongs to no chain. Its flags say that nobody records it.
    fn new() -> Option<Self> {
        let (id, step) = (Uuid::now_v7().simple(), Uuid::now_v7().simple());
        let id = id.to_string();
        let parent = parent(&id, step.to_string().get(16..)?, "00")?;
        let state = None;
        Some(Self { id, parent, state })
    }
}

/// Those of the flags that this version of the header has. Another one may have more, and they would be
/// wrong in this one.
fn known(flags: &str) -> &'static str {
    match u8::from_str_radix(flags, 16).unwrap_or_default() & 0b11 {
        0b00 => "00",
        0b01 => "01",
        0b10 => "02",
        _ => "03",
    }
}

fn parent(id: &str, step: &str, flags: &str) -> Option<HeaderValue> {
    HeaderValue::from_str(&format!("00-{id}-{step}-{flags}")).ok()
}

/// The extension that writes a line for each call, however it ends, and gives a number to one that
/// brings none. The number goes along to the neighbours. There is a line too for each message that a
/// subscriber gets, with a number of its own. It has no options.
///
/// One that sends the steps of a call somewhere stands outside of it: that one begins the chain.
#[derive(Clone, Copy, Debug, Default)]
pub struct Calls {
    wrong_fields: bool,
}

impl Calls {
    /// The line of a call says its number, its method, how it ended and how long it took: of a method
    /// that streams it comes with the end of the stream. The address of MCP has one only when a message
    /// there ends badly: a tool has the line of its method.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes also which fields of an input break the contract, and which rules, such as
    /// `title: string.max_len`. Never what stands in them.
    #[must_use]
    pub fn with_wrong_fields(self) -> Self {
        Self { wrong_fields: true }
    }
}

#[async_trait]
impl Extension for Calls {
    fn follow(&self, head: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
        let (trace, _) = Trace::of(head);
        let trace = trace.or_else(Trace::new)?;
        // It stands in each line that is written during the call, also in a log that takes only
        // errors, or none of the lines of this module.
        let method = head.path();
        let span = error_span!(target: "unisono::call", "call", method, trace = trace.id);
        head.extensions_mut().insert(trace);
        Some(Box::new(Line {
            span,
            begun: Instant::now(),
            is_of_mcp: head.extensions().get::<Open>().is_some(),
            wrong_fields: self.wrong_fields,
        }))
    }

    fn follow_delivery(&self, delivery: &mut Delivery<'_>) -> Option<Box<dyn Follow>> {
        let (data, trace) = (delivery.data, delivery.known.get::<Trace>().cloned());
        // An extension that makes a step of it has put its place there.
        let trace = trace.or_else(Trace::new)?;
        let span = error_span!(target: "unisono::call", "delivery", data, trace = trace.id);
        delivery.known.insert(trace);
        Some(Box::new(Received {
            span,
            subscriber: delivery.subscriber,
            begun: Instant::now(),
        }))
    }

    async fn send(
        &self,
        answered: &Extensions,
        headers: &mut HeaderMap,
    ) -> Result<(), ConnectError> {
        // An extension that has made a step of the call has written it.
        if let Some(trace) = answered.get::<Trace>()
            && !headers.contains_key(TRACEPARENT)
        {
            trace.write(headers);
        }
        Ok(())
    }
}

impl Interceptor for Calls {}

/// The line of a call.
struct Line {
    span: Span,
    begun: Instant,
    is_of_mcp: bool,
    wrong_fields: bool,
}

impl Follow for Line {
    fn span(&self) -> Option<Span> {
        Some(self.span.clone())
    }

    fn ended(self: Box<Self>, how: End<'_>) {
        let ms = self.begun.elapsed().as_secs_f64() * 1000.0;
        let code = how.code().map_or("ok", |code| code.as_str());
        self.span.in_scope(|| match how {
            End::Answered if self.is_of_mcp => {}
            End::Answered => info!(code, ms, "answered"),
            End::Failed(error) => {
                let wrong = self.wrong_fields.then(|| wrong_fields(error)).flatten();
                info!(code, ms, wrong, "answered");
            }
            End::Stopped(_) => info!(code, ms, "stopped"),
        });
    }
}

/// The line of what a subscriber has done with one message.
struct Received {
    span: Span,
    subscriber: &'static str,
    begun: Instant,
}

impl Follow for Received {
    fn span(&self) -> Option<Span> {
        Some(self.span.clone())
    }

    fn ended(self: Box<Self>, how: End<'_>) {
        let ms = self.begun.elapsed().as_secs_f64() * 1000.0;
        let code = how.code().map_or("ok", |code| code.as_str());
        let subscriber = self.subscriber;
        self.span
            .in_scope(|| info!(subscriber, code, ms, "received"));
    }
}

#[cfg(test)]
mod tests {
    use connectrpc::RequestHead;
    use http::{Extensions, HeaderMap};
    use tracing::Level;

    use super::{Format, LevelFilter, Log, Trace};

    /// A program can make a library quieter and never louder, however it names it.
    #[test]
    fn no_program_makes_a_library_louder_that_sees_whole_calls() {
        let log = Log::new(Format::Json, Level::INFO)
            .with_at_most("hyper::client", LevelFilter::TRACE)
            .with_at_most("rmcp", LevelFilter::TRACE)
            .with_at_most("everything", LevelFilter::TRACE)
            .with_at_most("queue", LevelFilter::WARN)
            .with_at_most("unisono::places", LevelFilter::OFF);
        let taken = log.takes();
        for (library, level, is_taken) in [
            ("hyper::client", Level::WARN, true),
            ("hyper::client", Level::INFO, false),
            ("h2::codec", Level::INFO, false),
            ("rmcp", Level::ERROR, true),
            ("rmcp", Level::WARN, false),
            ("everything", Level::INFO, true),
            ("everything", Level::DEBUG, false),
            ("queue::channel", Level::WARN, true),
            ("queue::channel", Level::INFO, false),
            ("unisono::places", Level::ERROR, false),
            ("unisono::serve", Level::INFO, true),
        ] {
            let found = taken.would_enable(library, &level);
            assert_eq!(found, is_taken, "{library} at {level}");
        }
    }

    const NUMBER: &str = "0af7651916cd43dd8448eb211c80319c";

    fn headers(parent: &str, states: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("traceparent", parent.parse().unwrap());
        for state in states {
            headers.append("tracestate", state.parse().unwrap());
        }
        headers
    }

    fn read(header: &str) -> Option<Trace> {
        Trace::read(&headers(header, &[]))
    }

    /// Nobody here makes a step of it, so the next program has to hear of the one that came.
    #[test]
    fn a_place_goes_on_as_it_came() {
        let came = format!("00-{NUMBER}-b7ad6b7169203331-01");
        let trace = Trace::read(&headers(&came, &["a=1", "b=2"])).unwrap();
        assert_eq!(trace.id, NUMBER);
        let mut goes = headers("of-another", &["c=3"]);
        trace.write(&mut goes);
        assert_eq!(goes, headers(&came, &["a=1,b=2"]));
        let long = "a".repeat(513);
        Trace::read(&headers(&came, &[&long]))
            .unwrap()
            .write(&mut goes);
        assert_eq!(goes, headers(&came, &[]));
    }

    /// It goes on as the version of W3C that is known here, and that one has two flags.
    #[test]
    fn a_flag_of_a_later_version_goes_no_further() {
        let step = format!("-{NUMBER}-b7ad6b7169203331-");
        for (came, goes_on) in [
            (format!("00{step}ff"), "03"),
            (format!("cc{step}09-more"), "01"),
            (format!("00{step}02"), "02"),
            (format!("00{step}a4"), "00"),
        ] {
            let mut goes = HeaderMap::new();
            read(&came).unwrap().write(&mut goes);
            assert_eq!(goes, headers(&format!("00{step}{goes_on}"), &[]), "{came}");
        }
    }

    #[test]
    fn a_new_place_is_one_that_others_can_read() {
        let new = Trace::new().unwrap();
        let mut goes = HeaderMap::new();
        new.write(&mut goes);
        assert_eq!(Trace::read(&goes), Some(new));
    }

    #[test]
    fn a_call_belongs_to_the_step_that_brought_it_and_to_the_chain_that_it_names() {
        let step = read(&format!("00-{NUMBER}-1111111111111111-01")).unwrap();
        let same = format!("00-{NUMBER}-2222222222222222-01");
        let other = format!("00-{}-3333333333333333-01", "a".repeat(32));
        for (step, header, belongs, second) in [
            (None, None, None, None),
            (None, Some(&same), read(&same), None),
            (Some(&step), None, Some(step.clone()), None),
            (Some(&step), Some(&same), Some(step.clone()), None),
            (Some(&step), Some(&other), read(&other), Some(step.clone())),
        ] {
            let headers = header.map_or_else(HeaderMap::new, |header| headers(header, &[]));
            let mut known = Extensions::new();
            if let Some(step) = step {
                known.insert(step.clone());
            }
            let head = RequestHead::new("/", &headers, &mut known);
            assert_eq!(Trace::of(&head), (belongs, second), "{step:?} {header:?}");
        }
    }

    /// It stands in every line of the log, so nothing else may come in with it.
    #[test]
    fn what_is_no_number_is_not_taken() {
        for wrong in [
            "",
            "call-7",
            &format!("00-{NUMBER}-b7ad6b7169203331"),
            &format!("ff-{NUMBER}-b7ad6b7169203331-01"),
            &format!("00-{}-b7ad6b7169203331-01", "0".repeat(32)),
            &format!("00-{NUMBER}-{}-01", "0".repeat(16)),
            &format!("00-{}-b7ad6b7169203331-01", "A".repeat(32)),
            &format!("00-{}-b7ad6b7169203331-01", &NUMBER[1..]),
        ] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }
}
