//! The way to the collector, from the settings to the last step that is sent.

use std::{fmt::Display, thread, time::Duration};

use http::{Uri, uri::Scheme};
use opentelemetry::{InstrumentationScope, KeyValue, trace::TracerProvider as _};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_otlp::{
    ExporterBuildError, LogExporter, Protocol, SpanExporter, WithExportConfig as _,
    WithHttpConfig as _,
};
use opentelemetry_sdk::{
    Resource,
    error::OTelSdkResult,
    logs::SdkLoggerProvider,
    resource::TelemetryResourceDetector,
    trace::{Sampler, SdkTracer, SdkTracerProvider, SpanLimits},
};
use tokio::{sync::oneshot, time::timeout};
use tracing::{Level, warn};
use tracing_subscriber::{
    Layer, Registry,
    filter::{LevelFilter, filter_fn},
};
use unisono::log::Log;

use crate::{
    calls::{Calls, Names},
    queue,
    sender::Sender,
    within::Within,
};

/// How long the program waits for the last of it when it ends, and the collector for each time.
const TO_WAIT: Duration = Duration::from_secs(5);

/// Where it goes and in whose name. More settings may come, so it is made with [`Settings::new`].
#[derive(Clone, Debug)]
#[must_use = "it is only sent by `Telemetry::start`"]
pub struct Settings {
    address: Uri,
    attributes: Vec<KeyValue>,
    share: f64,
}

impl Settings {
    /// The address of the collector, such as `http://localhost:4318`, and the name and the version
    /// of the program. The steps go to `/v1/traces` there, and the lines to `/v1/logs`.
    pub fn new(address: Uri, name: impl Display, version: impl Display) -> Self {
        let settings = Self {
            address,
            attributes: Vec::new(),
            share: 1.0,
        };
        settings
            .with_attribute("service.name", name)
            .with_attribute("service.version", version)
    }

    /// Says more about the program, with a name that OpenTelemetry has for it, such as
    /// `deployment.environment.name`.
    pub fn with_attribute(mut self, name: &'static str, value: impl Display) -> Self {
        self.attributes.push(KeyValue::new(name, value.to_string()));
        self
    }

    /// Records only so many of the chains that begin in this program, from 0.0 to 1.0, instead of
    /// all. Of a chain that comes from another one, that one has decided. The lines all go.
    pub fn with_share_of_new_chains(self, share: f64) -> Self {
        Self { share, ..self }
    }
}

/// The settings cannot be used.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StartError {
    /// The collector cannot be reached so. The address is not shown: it may hold a password.
    #[error(
        "The address of the collector looks like http://localhost:4318, without https, a name, a \
         password or a question"
    )]
    Address,
    /// The share is none.
    #[error("The share of new chains goes from 0.0 to 1.0, and this is {0}")]
    Share(f64),
    /// The system does not give what the way needs.
    #[error("The way to the collector: {0}")]
    Way(String),
}

impl From<ExporterBuildError> for StartError {
    fn from(error: ExporterBuildError) -> Self {
        Self::Way(error.to_string())
    }
}

/// The way to the collector. It works beside the calls, in threads of its own.
#[derive(Clone, Debug)]
pub struct Telemetry {
    steps: SdkTracerProvider,
    lines: SdkLoggerProvider,
}

impl Telemetry {
    /// Opens the way. The collector need not be there yet.
    ///
    /// # Errors
    ///
    /// When the settings cannot be used.
    pub fn start(settings: &Settings) -> Result<Self, StartError> {
        let Settings {
            address,
            attributes,
            share,
        } = settings;
        let base = base(address).ok_or(StartError::Address)?;
        if !(0.0..=1.0).contains(share) {
            return Err(StartError::Share(*share));
        }
        let sender = Sender::new(TO_WAIT).map_err(StartError::Way)?;
        let of_the_program = Resource::builder_empty()
            .with_detector(Box::new(TelemetryResourceDetector))
            .with_attributes(attributes.clone())
            .build();

        // All that a variable of the environment could say otherwise is said here.
        let steps = SpanExporter::builder()
            .with_http()
            .with_http_client(sender.clone())
            .with_endpoint(format!("{base}/v1/traces"))
            .with_protocol(Protocol::HttpBinary)
            .with_timeout(TO_WAIT)
            .build()?;
        let share = Sampler::TraceIdRatioBased(*share);
        let steps = SdkTracerProvider::builder()
            .with_span_processor(queue::steps(steps))
            .with_sampler(Sampler::ParentBased(Box::new(share)))
            .with_span_limits(SpanLimits::default())
            .with_resource(of_the_program.clone())
            .build();
        let lines = LogExporter::builder()
            .with_http()
            .with_http_client(sender)
            .with_endpoint(format!("{base}/v1/logs"))
            .with_protocol(Protocol::HttpBinary)
            .with_timeout(TO_WAIT)
            .build()?;
        let lines = SdkLoggerProvider::builder()
            .with_log_processor(Names)
            .with_log_processor(queue::lines(lines))
            .with_resource(of_the_program)
            .build();
        Ok(Self { steps, lines })
    }

    /// The layer that takes the steps and the lines, for [`Log::start_with`]. It takes the lines that
    /// this log takes, and each goes with the step in which it was written.
    #[must_use]
    pub fn layer(&self, log: &Log) -> impl Layer<Registry> + Send + Sync + use<> {
        let takes = log.takes();
        let is_step = filter_fn(|of| {
            of.is_span() && of.fields().field("otel.kind").is_some() && *of.level() <= Level::INFO
        });
        let steps = tracing_opentelemetry::layer()
            .with_tracer(self.tracer())
            // Where the code is and in which thread it ran says nothing of a call.
            .with_location(false)
            .with_threads(false)
            .with_target(false)
            .with_tracked_inactivity(false)
            .with_filter(is_step.with_max_level_hint(LevelFilter::INFO));
        let lines = OpenTelemetryTracingBridge::new(&self.lines).with_filter(takes.clone());
        // Every span that there is, for the log or for the steps.
        let most = Layer::<Registry>::max_level_hint(&takes);
        let most = most.map_or(LevelFilter::TRACE, |most| most.max(LevelFilter::INFO));
        let is_there = filter_fn(move |of| {
            of.is_span()
                && (*of.level() <= Level::INFO || takes.would_enable(of.target(), of.level()))
        });
        let within = Within::default().with_filter(is_there.with_max_level_hint(most));
        steps.and_then(lines).and_then(within)
    }

    fn tracer(&self) -> SdkTracer {
        let of_the_steps = InstrumentationScope::builder(env!("CARGO_PKG_NAME"))
            .with_version(env!("CARGO_PKG_VERSION"))
            .build();
        self.steps.tracer_with_scope(of_the_steps)
    }

    /// The extension that makes a step of every call. It stands before all others, so that a chain
    /// begins with it, and what the others do and refuse is a part of the step.
    #[must_use]
    pub fn calls(&self) -> Calls {
        Calls::default()
    }

    /// Sends what is left, and gives up after 5 seconds. A program waits for it as the last thing that
    /// it does: what is written afterwards may be lost.
    pub async fn finish(&self) {
        let (steps, lines) = (self.steps.clone(), self.lines.clone());
        let both = (
            beside(move || steps.force_flush()),
            beside(move || lines.force_flush()),
        );
        let both = async { (both.0.await, both.1.await) };
        if !matches!(timeout(TO_WAIT, both).await, Ok((Ok(Ok(())), Ok(Ok(()))))) {
            warn!("the last steps and lines did not reach the collector of OpenTelemetry");
        }
    }
}

/// Runs it in a thread that nobody has to wait for: the runtime would, before it ends.
fn beside(
    work: impl FnOnce() -> OTelSdkResult + Send + 'static,
) -> oneshot::Receiver<OTelSdkResult> {
    let (done, hears) = oneshot::channel();
    thread::spawn(move || drop(done.send(work())));
    hears
}

/// The address without a slash at its end.
fn base(address: &Uri) -> Option<String> {
    let is_plain = address.scheme() == Some(&Scheme::HTTP)
        && address.query().is_none()
        && address
            .authority()
            .is_some_and(|at| !at.as_str().contains('@'));
    is_plain.then(|| address.to_string().trim_end_matches('/').to_owned())
}

#[cfg(test)]
mod tests {
    use std::{
        io,
        sync::{Arc, Mutex},
    };

    use connectrpc::RequestHead;
    use http::{Extensions, HeaderMap};
    use tracing::subscriber::{set_default, with_default};
    use tracing_subscriber::layer::SubscriberExt as _;
    use unisono::{
        End, Extension as _,
        log::{Format, Level, Log, Trace},
    };

    use super::{Settings, StartError, Telemetry};
    use crate::{Calls, test_support::Collector};

    fn settings(address: &str) -> Settings {
        Settings::new(address.parse().unwrap(), "test", "0.0.0")
    }

    #[test]
    fn what_cannot_be_used_is_refused() {
        let good = "http://collector.test:4318/";
        Telemetry::start(&settings(good)).unwrap();
        for wrong in [
            "https://collector.test",
            "collector.test:4318",
            "/v1/traces",
            "http://me:it@collector.test",
            "http://collector.test/?key=1",
        ] {
            let refused = Telemetry::start(&settings(wrong)).unwrap_err();
            assert!(matches!(refused, StartError::Address), "{wrong}");
            assert!(
                !refused.to_string().contains("me:it"),
                "it may hold a password"
            );
        }
        for wrong in [-0.1, 1.1, f64::NAN] {
            let settings = settings(good).with_share_of_new_chains(wrong);
            let refused = Telemetry::start(&settings).unwrap_err();
            assert!(matches!(refused, StartError::Share(_)), "{wrong}");
        }
    }

    /// One call, with the header by which it comes.
    fn call(calls: Calls, parent: Option<&str>) -> Option<Trace> {
        let mut headers = HeaderMap::new();
        if let Some(parent) = parent {
            headers.insert("traceparent", parent.parse().unwrap());
        }
        let mut known = Extensions::new();
        let mut head = RequestHead::new("/a/Method", &headers, &mut known);
        calls.follow(&mut head)?.ended(End::Answered);
        known.get().cloned()
    }

    #[tokio::test]
    async fn only_new_chains_are_left_out_and_the_address_may_have_a_path() {
        const NUMBER: &str = "0af7651916cd43dd8448eb211c80319c";
        let collector = Collector::start().await;
        let settings = settings(&collector.address.to_string());
        let settings = settings.with_attribute("deployment.environment.name", "of-the-test");
        let telemetry = Telemetry::start(&settings.with_share_of_new_chains(0.0)).unwrap();
        let log = Log::new(Format::Json, Level::INFO);
        let seen = tracing_subscriber::registry().with(telemetry.layer(&log));
        with_default(seen, || {
            // It has a number all the same, for the log and for the neighbours.
            assert!(call(telemetry.calls(), None).is_some());
            let parent = format!("00-{NUMBER}-b7ad6b7169203331-01");
            let goes_on = call(telemetry.calls(), Some(&parent)).unwrap();
            assert_eq!(goes_on.id, NUMBER);
        });
        telemetry.finish().await;
        let steps = collector.steps();
        assert_eq!(steps.len(), 1, "{steps:?}");
        assert_eq!(steps[0].chain, NUMBER);
        assert!(collector.raw().contains("of-the-test"));
    }

    /// Otherwise somebody looks for the steps in vain and does not learn why.
    #[test]
    fn a_log_that_was_started_without_the_layer_says_so() {
        /// Keeps what the log writes.
        #[derive(Clone, Default)]
        struct Said(Arc<Mutex<Vec<u8>>>);

        impl io::Write for Said {
            fn write(&mut self, part: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().write(part)
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let said = Said::default();
        let writes = said.clone();
        let log = tracing_subscriber::fmt().with_writer(move || writes.clone());
        let _log = set_default(log.finish());
        assert_eq!(call(Calls::default(), None), None);
        assert_eq!(call(Calls::default(), None), None);
        let said = String::from_utf8(said.0.lock().unwrap().clone()).unwrap();
        assert_eq!(
            said.matches("no step of a call is recorded").count(),
            1,
            "{said}"
        );
    }
}
