//! The steps of calls, named as OpenTelemetry has it for Connect:
//! <https://opentelemetry.io/docs/specs/semconv/rpc/connect-rpc/>.

use std::{sync::Once, time::Duration};

use connectrpc::{ErrorCode, Interceptor, RequestHead};
use http::{HeaderMap, Method as Verb, Uri, uri::Scheme};
use opentelemetry::{
    Context, InstrumentationScope, KeyValue,
    logs::LogRecord as _,
    propagation::TextMapPropagator as _,
    trace::{Status, TraceContextExt as _},
};
use opentelemetry_http::{HeaderExtractor, HeaderInjector};
use opentelemetry_sdk::{
    error::OTelSdkResult,
    logs::{LogProcessor, SdkLogRecord},
    propagation::TraceContextPropagator,
};
use tracing::{Span, error, info_span};
use tracing_opentelemetry::OpenTelemetrySpanExt as _;
use unisono::{End, Extension, Follow, Open, Outgoing, Round, log::Trace};

/// The extension that makes a step of each call: of one that the program answers, wherever it comes
/// from, and of one that goes out to a neighbour. [`Telemetry::calls`](crate::Telemetry::calls) gives
/// it. It has no options.
#[derive(Clone, Copy, Debug, Default)]
pub struct Calls(());

/// The step that is current here, for a call that goes past the clients of unisono:
/// `current()` and then [`Trace::write`] into its headers. None is there outside of all steps.
#[must_use]
pub fn current() -> Option<Trace> {
    place(&Context::current())
}

/// The place of a step in its chain, as the next program hears of it.
fn place(step: &Context) -> Option<Trace> {
    let mut headers = HeaderMap::new();
    let mut into = HeaderInjector(&mut headers);
    TraceContextPropagator::new().inject_context(step, &mut into);
    Trace::read(&headers)
}

/// The step at this place, made here or in another program.
fn step(at: &Trace) -> Context {
    let mut headers = HeaderMap::new();
    at.write(&mut headers);
    TraceContextPropagator::new().extract(&HeaderExtractor(&headers))
}

/// What a step does, beside it in its context. All that is done inside of the step finds it there.
struct Name(KeyValue);

/// Says in each line of which call it is, also to whoever reads the line alone.
#[derive(Debug)]
pub(crate) struct Names;

impl LogProcessor for Names {
    fn emit(&self, line: &mut SdkLogRecord, _: &InstrumentationScope) {
        let current = Context::current();
        if let Some(Name(name)) = current.get() {
            line.add_attribute(name.key.clone(), name.value.as_str().into_owned());
        }
    }

    fn force_flush(&self) -> OTelSdkResult {
        Ok(())
    }

    fn shutdown_with_timeout(&self, _: Duration) -> OTelSdkResult {
        Ok(())
    }
}

/// The port of an address, also of one that does not say it.
fn port(address: &Uri) -> u16 {
    let usual = if address.scheme() == Some(&Scheme::HTTPS) {
        443
    } else {
        80
    };
    address.port_u16().unwrap_or(usual)
}

/// A verb for the name of a step and for its attribute. One that HTTP does not know may be anything
/// that a stranger has to say.
fn known(verb: Option<&Verb>) -> (&str, &str) {
    match verb {
        Some(
            verb @ &(Verb::CONNECT
            | Verb::DELETE
            | Verb::GET
            | Verb::HEAD
            | Verb::OPTIONS
            | Verb::PATCH
            | Verb::POST
            | Verb::PUT
            | Verb::TRACE),
        ) => (verb.as_str(), verb.as_str()),
        _ => ("HTTP", "_OTHER"),
    }
}

impl Interceptor for Calls {}

impl Extension for Calls {
    fn follow(&self, head: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
        let (belongs, brought) = Trace::of(head);
        let path = head.path();
        let (span, name) = if head.extensions().get::<Open>().is_some() {
            let (name, verb) = known(head.extensions().get());
            let span = info_span!(
                "call",
                otel.name = format!("{name} {path}"),
                otel.kind = "server",
                http.request.method = verb,
                http.route = path,
            );
            (span, KeyValue::new("http.route", path.to_owned()))
        } else {
            let method = path.trim_start_matches('/');
            let span = info_span!(
                "call",
                otel.name = method,
                otel.kind = "server",
                rpc.system.name = "connectrpc",
                rpc.method = method,
            );
            (span, KeyValue::new("rpc.method", method.to_owned()))
        };
        let belongs = belongs.map_or_else(Context::new, |belongs| step(&belongs));
        // It fails only when nobody takes the steps, and then `of` says so.
        let _ = span.set_parent(belongs.with_value(Name(name)));
        if let Some(brought) = brought {
            span.add_link(step(&brought).span().span_context().clone());
        }
        let (step, place) = Step::of(span, Kind::Call)?;
        head.extensions_mut().insert(place);
        Some(Box::new(step))
    }

    fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
        let method = call.method.trim_start_matches('/');
        let host = call.address.and_then(Uri::host);
        let port = call.address.map(port);
        let span = info_span!(
            "call",
            otel.name = method,
            otel.kind = "client",
            rpc.system.name = "connectrpc",
            rpc.method = method,
            server.address = host,
            server.port = port,
        );
        let (step, place) = Step::of(span, Kind::GoesOut)?;
        place.write(call.headers);
        Some(Box::new(step))
    }

    /// It begins a chain: what has begun the listener is long over. The step is named like those of
    /// messages: <https://opentelemetry.io/docs/specs/semconv/messaging/messaging-spans/>.
    fn follow_round(&self, round: &mut Round<'_>) -> Option<Box<dyn Follow>> {
        const HEAR: &str = "hear";
        let method = round.method.path.trim_start_matches('/');
        let span = info_span!(
            "round",
            otel.name = format!("{HEAR} {}", round.event),
            otel.kind = "consumer",
            rpc.method = method,
            messaging.system.name = "unisono",
            messaging.operation.name = HEAR,
            messaging.operation.type = "process",
            messaging.destination.name = round.event,
        );
        let name = Name(KeyValue::new("rpc.method", method.to_owned()));
        // It fails only when nobody takes the steps, and then `of` says so.
        let _ = span.set_parent(Context::new().with_value(name));
        let (step, place) = Step::of(span, Kind::Round)?;
        round.known.insert(place);
        Some(Box::new(step))
    }
}

/// What a step is of.
enum Kind {
    Call,
    GoesOut,
    Round,
}

/// The step of one call, or of one round of a listener.
struct Step {
    span: Span,
    kind: Kind,
}

impl Step {
    fn of(span: Span, kind: Kind) -> Option<(Self, Trace)> {
        static NOBODY: Once = Once::new();
        let Some(place) = place(&span.context()) else {
            NOBODY.call_once(|| {
                error!(
                    "no step of a call is recorded: the log has to be started with the layer of \
                     `Telemetry`"
                );
            });
            return None;
        };
        Some((Self { span, kind }, place))
    }

    /// Whether the step has failed. One that answers has done well also when it says no: that there
    /// is no such book is no fault of the program. So has a listener that is told to stop.
    fn is_broken(&self, code: ErrorCode) -> bool {
        match self.kind {
            Kind::GoesOut => true,
            Kind::Round => code != ErrorCode::Canceled,
            Kind::Call => matches!(
                code,
                ErrorCode::Unknown
                    | ErrorCode::DeadlineExceeded
                    | ErrorCode::Unimplemented
                    | ErrorCode::Internal
                    | ErrorCode::Unavailable
                    | ErrorCode::DataLoss
            ),
        }
    }
}

impl Follow for Step {
    fn span(&self) -> Option<Span> {
        Some(self.span.clone())
    }

    fn ended(self: Box<Self>, how: End<'_>) {
        if let Some(code) = how.code() {
            self.span.set_attribute("rpc.status_code", code.as_str());
            if self.is_broken(code) {
                self.span.set_attribute("error.type", code.as_str());
                self.span.set_status(Status::error(""));
            }
        }
        // By itself it would end only with the last task that the logic has begun in it.
        self.span.context().span().end();
    }
}

#[cfg(test)]
mod tests {
    use connectrpc::ErrorCode;
    use http::Uri;
    use tracing::Span;

    use super::{Kind, Step, port};

    #[test]
    fn a_listener_that_is_told_to_stop_has_done_well() {
        let step = Step {
            span: Span::none(),
            kind: Kind::Round,
        };
        assert!(!step.is_broken(ErrorCode::Canceled));
        assert!(step.is_broken(ErrorCode::NotFound));
    }

    #[test]
    fn a_step_names_the_port_that_the_address_leaves_out() {
        for (address, expected) in [
            ("http://books.test", 80),
            ("https://books.test/books", 443),
            ("https://books.test:9001", 9001),
        ] {
            assert_eq!(port(&Uri::from_static(address)), expected, "{address}");
        }
    }
}
