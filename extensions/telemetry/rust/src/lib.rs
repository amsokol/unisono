//! What a program does, for whoever has to find out later: each call is a step in a chain that goes
//! through all programs, and a line of the log belongs to the step in which it was written. Both go
//! to a collector of OpenTelemetry at the one address that the program names, by OTLP over HTTP.
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use unisono::log;
//! use unisono_telemetry::{Settings, Telemetry};
//!
//! # async fn example() -> Result<(), unisono_telemetry::StartError> {
//! let settings = Settings::new("http://localhost:4318".parse().unwrap(), "library", "1.0.0");
//! let telemetry = Telemetry::start(&settings)?;
//! let log = log::Log::new(log::Format::Json, log::Level::INFO);
//! log.start_with(telemetry.layer(&log));
//! let extensions: Vec<Arc<dyn unisono::Extension>> =
//!     vec![Arc::new(telemetry.calls()), Arc::new(log::Calls::new())];
//! // The program runs, and then:
//! telemetry.finish().await;
//! # Ok(())
//! # }
//! ```
//!
//! **What goes there.** Of a call its method, how it ended, how long it took and the address of the
//! neighbour. The same of a question to the issuer of the tokens, with the path in place of a method.
//! Of the log what the program itself writes. Never what a call or an answer holds, no token, and no
//! header but those of the chain, `traceparent` and `tracestate`.
//!
//! **A step of your own** is a span of `tracing` with the field `otel.kind`, such as
//! `info_span!("close a key", otel.kind = "internal")`, and its fields go along. Any other span
//! stays in the program: `#[instrument]` writes down the arguments of a function, and they may be
//! what nobody else should see.
//!
//! **When the collector is not there,** no call waits and none fails. What cannot be sent is lost,
//! and a line of the log tells how much. The variables `OTEL_…` change nothing.

mod calls;
mod queue;
mod sender;
mod telemetry;
#[cfg(any(test, feature = "test_support"))]
pub mod test_support;
mod within;

pub use calls::{Calls, current};
pub use telemetry::{Settings, StartError, Telemetry};
