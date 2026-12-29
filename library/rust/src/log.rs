//! The log. It goes to the standard output and never holds a token, a password or what a call or a
//! document says.

use std::{
    io::{self, IsTerminal as _},
    sync::Arc,
    time::Instant,
};

use connectrpc::{
    ConnectError, ErrorCode, Interceptor, Next, RequestHead, async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use http::{Extensions, HeaderMap, HeaderValue};
use tracing::{Instrument as _, Span, error_span, info};
use tracing_subscriber::{
    filter::Targets, fmt, layer::SubscriberExt as _, util::SubscriberInitExt as _,
};
use uuid::Uuid;

pub use tracing::Level;
pub use tracing_subscriber::filter::LevelFilter;

use crate::{Extension, Method, limits::wrong_fields, panic};

/// Libraries that see whole calls with their tokens, and the least important lines that each may
/// write, whatever the settings are. When they are asked for details, they write calls out; rmcp
/// does so already in a warning.
const SEE_WHOLE_CALLS: [(&str, LevelFilter); 7] = [
    ("axum", LevelFilter::WARN),
    ("connectrpc", LevelFilter::WARN),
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

    /// Which lines it takes.
    fn taken(&self) -> Targets {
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
        let log = tracing_subscriber::registry().with(self.taken());
        match self.format {
            Format::Text => log
                .with(fmt::layer().with_ansi(io::stdout().is_terminal()))
                .init(),
            Format::Json => log
                .with(
                    fmt::layer()
                        .json()
                        .flatten_event(true)
                        .with_current_span(false),
                )
                .init(),
        }
        panic::log_the_place();
    }
}

/// The header of W3C Trace Context, by which one call is known in every program that it goes
/// through.
const TRACEPARENT: &str = "traceparent";

/// The number of a call: the same in every program that the call goes through. The logic and other
/// extensions find it in the extensions of the call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Trace {
    /// 32 digits of the hexadecimal system.
    pub id: String,
    flags: String,
}

impl Trace {
    /// The number that came with the call.
    fn read(header: &HeaderValue) -> Option<Self> {
        let mut parts = header.to_str().ok()?.split('-');
        let (version, id, span, flags) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let is = |text: &str, length| {
            text.len() == length
                && text
                    .bytes()
                    .all(|one| matches!(one, b'0'..=b'9' | b'a'..=b'f'))
        };
        let is_known =
            is(version, 2) && version != "ff" && is(id, 32) && is(span, 16) && is(flags, 2);
        let is_set = id.bytes().any(|digit| digit != b'0');
        (is_known && is_set).then(|| Self {
            id: id.to_owned(),
            flags: flags.to_owned(),
        })
    }

    fn new() -> Self {
        Self {
            id: Uuid::now_v7().simple().to_string(),
            flags: "00".to_owned(),
        }
    }

    /// The header for the next program.
    fn write(&self) -> Option<HeaderValue> {
        let span = &Uuid::now_v7().simple().to_string()[16..];
        HeaderValue::from_str(&format!("00-{}-{span}-{}", self.id, self.flags)).ok()
    }
}

/// The extension that writes a line for each call, and gives each a number that goes along to the
/// neighbours. It has no options.
#[derive(Clone, Copy, Debug, Default)]
pub struct Calls {
    wrong_fields: bool,
}

impl Calls {
    /// The line of a call says its number, its method, how it ended and how long it took.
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

/// What stands in each line that is written during the call, also in a log that takes only errors, or
/// none of the lines of this module.
fn call(method: &str, known: &Extensions) -> Span {
    let trace = known.get::<Trace>().map_or("", |trace| &trace.id);
    error_span!(target: "unisono::call", "call", method, trace)
}

#[async_trait]
impl Extension for Calls {
    fn send(&self, answered: &Extensions, headers: &mut HeaderMap) {
        if let Some(header) = answered.get::<Trace>().and_then(Trace::write) {
            headers.insert(TRACEPARENT, header);
        }
    }

    async fn refused(&self, head: &RequestHead<'_>, error: &ConnectError) {
        let code = error.code.as_str();
        call(head.path(), head.extensions()).in_scope(|| info!(code, "refused"));
    }
}

#[async_trait]
impl Interceptor for Calls {
    async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
        let trace = head.header(TRACEPARENT).and_then(Trace::read);
        head.extensions_mut()
            .insert(trace.unwrap_or_else(Trace::new));
        Ok(())
    }

    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let known = request.ctx.extensions();
        let method = known.get::<Arc<Method>>().map_or("", |method| &method.path);
        let span = call(method, known);
        let line = Line {
            begun: Instant::now(),
            until: request.ctx.deadline(),
            code: None,
            wrong: None,
        };
        async {
            let mut line = line;
            let answer = next.run(request).await;
            let error = answer.as_ref().err();
            line.code = Some(error.map_or("ok", |error| error.code.as_str()));
            line.wrong = error.filter(|_| self.wrong_fields).and_then(wrong_fields);
            answer
        }
        .instrument(span)
        .await
    }
}

/// The line of a call. It is written also when the call is stopped and has no answer.
struct Line {
    begun: Instant,
    until: Option<Instant>,
    code: Option<&'static str>,
    wrong: Option<String>,
}

impl Drop for Line {
    fn drop(&mut self) {
        let ms = self.begun.elapsed().as_secs_f64() * 1000.0;
        if let Some(code) = self.code {
            info!(code, ms, wrong = self.wrong, "answered");
            return;
        }
        let is_late = self.until.is_some_and(|until| until <= Instant::now());
        let why = if is_late {
            ErrorCode::DeadlineExceeded
        } else {
            ErrorCode::Canceled
        };
        info!(code = why.as_str(), ms, "stopped");
    }
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;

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
        let taken = log.taken();
        for (library, level, is_taken) in [
            ("hyper::client", Level::WARN, true),
            ("hyper::client", Level::INFO, false),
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

    fn read(header: &str) -> Option<Trace> {
        Trace::read(&HeaderValue::from_str(header).unwrap())
    }

    #[test]
    fn a_number_goes_on_with_its_flags_and_another_step() {
        let came = format!("00-{NUMBER}-b7ad6b7169203331-01");
        let trace = read(&came).unwrap();
        let goes = trace.write().unwrap();
        assert_ne!(goes, came);
        assert_eq!(read(goes.to_str().unwrap()), Some(trace));
        let new = Trace::new();
        assert_eq!(read(new.write().unwrap().to_str().unwrap()), Some(new));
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
            &format!("00-{}-b7ad6b7169203331-01", "A".repeat(32)),
            &format!("00-{}-b7ad6b7169203331-01", &NUMBER[1..]),
        ] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }
}
