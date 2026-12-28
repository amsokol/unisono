//! The log. It goes to the standard output and never holds a token, a password or what a call or a
//! document says.

use std::io::{self, IsTerminal as _};

pub use tracing::Level;
use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    fmt,
    layer::SubscriberExt as _,
    util::SubscriberInitExt as _,
};

use crate::panic;

/// Libraries that see whole calls with their tokens, and the least important lines that each may
/// write, whatever the settings are. When they are asked for details, they write calls out; rmcp
/// does so already in a warning.
const SEE_WHOLE_CALLS: [(&str, LevelFilter); 6] = [
    ("axum", LevelFilter::WARN),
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

/// Starts the log, with the lines of this level and those that matter more. A program calls it
/// once, before anything else, or starts a log of its own.
pub fn start(format: Format, level: Level) {
    let level = LevelFilter::from_level(level);
    let quiet = SEE_WHOLE_CALLS.map(|(library, most)| (library, level.min(most)));
    let log =
        tracing_subscriber::registry().with(Targets::new().with_default(level).with_targets(quiet));
    match format {
        Format::Text => log
            .with(fmt::layer().with_ansi(io::stdout().is_terminal()))
            .init(),
        Format::Json => log
            .with(
                fmt::layer()
                    .json()
                    .flatten_event(true)
                    .with_span_list(false),
            )
            .init(),
    }
    panic::log_the_place();
}
