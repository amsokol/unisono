//! What waits to be sent. It takes a limited part of the memory, and what finds no place is counted:
//! the SDK would drop it in silence.

use std::{
    fmt::Debug,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use opentelemetry::{Context, InstrumentationScope};
use opentelemetry_sdk::{
    Resource,
    error::OTelSdkResult,
    logs::{self, BatchLogProcessor, LogBatch, LogExporter, LogProcessor, SdkLogRecord},
    trace::{self, BatchSpanProcessor, Span, SpanData, SpanExporter, SpanProcessor},
};
use tracing::{info, warn};

/// How many may wait, how many go at once, and how long the first of them waits for others.
const PLACES: usize = 4096;
const AT_ONCE: usize = 512;
const TO_GATHER: Duration = Duration::from_secs(1);

/// The steps, on their way through a thread of their own.
pub(crate) fn steps(exporter: impl SpanExporter + 'static) -> impl SpanProcessor {
    let way = Arc::new(Way::new("steps"));
    let settings = trace::BatchConfigBuilder::default()
        .with_max_queue_size(PLACES)
        .with_max_export_batch_size(AT_ONCE)
        .with_scheduled_delay(TO_GATHER)
        .build();
    let exporter = Counted(exporter, Arc::clone(&way));
    let batches = BatchSpanProcessor::builder(exporter);
    Counted(batches.with_batch_config(settings).build(), way)
}

/// The lines of the log, in the same way.
pub(crate) fn lines(exporter: impl LogExporter + 'static) -> impl LogProcessor {
    let way = Arc::new(Way::new("lines"));
    let settings = logs::BatchConfigBuilder::default()
        .with_max_queue_size(PLACES)
        .with_max_export_batch_size(AT_ONCE)
        .with_scheduled_delay(TO_GATHER)
        .build();
    let exporter = Counted(exporter, Arc::clone(&way));
    let batches = BatchLogProcessor::builder(exporter);
    Counted(batches.with_batch_config(settings).build(), way)
}

/// What is known of the way to the collector.
#[derive(Debug)]
struct Way {
    what: &'static str,
    waiting: AtomicUsize,
    lost: AtomicU64,
    is_closed: AtomicBool,
}

impl Way {
    fn new(what: &'static str) -> Self {
        Self {
            what,
            waiting: AtomicUsize::new(0),
            lost: AtomicU64::new(0),
            is_closed: AtomicBool::new(false),
        }
    }

    /// Whether there is a place for one more.
    fn has_place(&self) -> bool {
        if self.waiting.fetch_add(1, Relaxed) < PLACES {
            return true;
        }
        self.waiting.fetch_sub(1, Relaxed);
        self.lost.fetch_add(1, Relaxed);
        false
    }

    /// So many have been sent, or not. The log hears of it once when it begins and once when it ends:
    /// it would be full of it otherwise.
    fn sent(&self, many: usize, how: &OTelSdkResult) {
        self.waiting.fetch_sub(many, Relaxed);
        let what = self.what;
        if let Err(why) = how {
            self.lost.fetch_add(many as u64, Relaxed);
            if !self.is_closed.swap(true, Relaxed) {
                warn!(
                    what,
                    %why,
                    "the collector of OpenTelemetry does not take them, and they are lost until it does"
                );
            }
            return;
        }
        let lost = self.lost.swap(0, Relaxed);
        if self.is_closed.swap(false, Relaxed) {
            info!(
                what,
                lost, "the collector of OpenTelemetry takes them again"
            );
        } else if lost > 0 {
            warn!(what, lost, "there were more of them than can be sent");
        }
    }
}

/// Something of the SDK that keeps this count.
#[derive(Debug)]
struct Counted<Inside>(Inside, Arc<Way>);

impl<Inside: SpanProcessor> SpanProcessor for Counted<Inside> {
    fn on_start(&self, step: &mut Span, context: &Context) {
        self.0.on_start(step, context);
    }

    fn on_end(&self, step: SpanData) {
        if self.1.has_place() {
            self.0.on_end(step);
        }
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.0.force_flush()
    }

    fn shutdown_with_timeout(&self, to_wait: Duration) -> OTelSdkResult {
        self.0.shutdown_with_timeout(to_wait)
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.0.set_resource(resource);
    }
}

impl<Inside: SpanExporter> SpanExporter for Counted<Inside> {
    async fn export(&self, steps: Vec<SpanData>) -> OTelSdkResult {
        let many = steps.len();
        let how = self.0.export(steps).await;
        self.1.sent(many, &how);
        how
    }

    fn shutdown_with_timeout(&self, to_wait: Duration) -> OTelSdkResult {
        self.0.shutdown_with_timeout(to_wait)
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.0.set_resource(resource);
    }
}

impl<Inside: LogProcessor> LogProcessor for Counted<Inside> {
    fn emit(&self, line: &mut SdkLogRecord, by: &InstrumentationScope) {
        if self.1.has_place() {
            self.0.emit(line, by);
        }
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.0.force_flush()
    }

    fn shutdown_with_timeout(&self, to_wait: Duration) -> OTelSdkResult {
        self.0.shutdown_with_timeout(to_wait)
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.0.set_resource(resource);
    }
}

impl<Inside: LogExporter> LogExporter for Counted<Inside> {
    async fn export(&self, lines: LogBatch<'_>) -> OTelSdkResult {
        let many = lines.iter().count();
        let how = self.0.export(lines).await;
        self.1.sent(many, &how);
        how
    }

    fn shutdown_with_timeout(&self, to_wait: Duration) -> OTelSdkResult {
        self.0.shutdown_with_timeout(to_wait)
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.0.set_resource(resource);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::ready,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering::Relaxed},
        },
    };

    use opentelemetry::{
        logs::{Logger as _, LoggerProvider as _},
        trace::{Tracer as _, TracerProvider as _},
    };
    use opentelemetry_sdk::{
        error::OTelSdkResult,
        logs::{LogBatch, LogExporter, SdkLoggerProvider},
        trace::{SdkTracerProvider, SpanData, SpanExporter},
    };

    use super::{AT_ONCE, PLACES};

    /// Takes nothing until it is let go.
    #[derive(Clone, Debug, Default)]
    struct Waits(Arc<Mutex<()>>, Arc<AtomicUsize>);

    impl Waits {
        fn take(&self, many: usize) {
            drop(self.0.lock());
            self.1.fetch_add(many, Relaxed);
        }

        /// Gives it more than there are places for, and one more when they are free again.
        fn is_full_of(&self, give: impl Fn(), flush: impl Fn() -> OTelSdkResult) {
            let stands = self.0.lock().unwrap();
            for _ in 0..PLACES + AT_ONCE {
                give();
            }
            drop(stands);
            flush().unwrap();
            assert_eq!(self.1.load(Relaxed), PLACES);
            give();
            flush().unwrap();
            assert_eq!(self.1.load(Relaxed), PLACES + 1);
        }
    }

    impl SpanExporter for Waits {
        fn export(&self, steps: Vec<SpanData>) -> impl Future<Output = OTelSdkResult> + Send {
            self.take(steps.len());
            ready(Ok(()))
        }
    }

    impl LogExporter for Waits {
        fn export(&self, lines: LogBatch<'_>) -> impl Future<Output = OTelSdkResult> + Send {
            self.take(lines.iter().count());
            ready(Ok(()))
        }
    }

    #[test]
    fn more_steps_than_there_are_places_are_lost() {
        let waits = Waits::default();
        let steps = SdkTracerProvider::builder().with_span_processor(super::steps(waits.clone()));
        let steps = steps.build();
        let tracer = steps.tracer("test");
        waits.is_full_of(|| drop(tracer.start("a step")), || steps.force_flush());
    }

    #[test]
    fn more_lines_than_there_are_places_are_lost() {
        let waits = Waits::default();
        let lines = SdkLoggerProvider::builder().with_log_processor(super::lines(waits.clone()));
        let lines = lines.build();
        let log = lines.logger("test");
        waits.is_full_of(|| log.emit(log.create_log_record()), || lines.force_flush());
    }
}
