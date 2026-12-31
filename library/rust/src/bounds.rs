//! The times and sizes that a program can set, and what they are when it does not.

use std::time::Duration;

use connectrpc_mcp::LARGEST_MESSAGE;

/// Longer than anything here takes. It can be added to the time of now, and the largest that Rust
/// knows cannot.
const A_YEAR: Duration = Duration::from_hours(365 * 24);

#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    /// How long a call may take when whoever calls does not say it.
    pub(crate) usually: Duration,
    /// How long it may take, whatever they say.
    pub(crate) at_most: Duration,
    /// How long the calls that have begun may still take when the program stops.
    pub(crate) to_finish: Duration,
    /// How long a connection stays without a call. A client that keeps connections for later calls gives
    /// them up before this.
    pub(crate) to_rest: Duration,
    /// How many bytes a message may have, one that comes and the answer of a neighbour.
    pub(crate) message: usize,
    /// How many a message of MCP may have.
    pub(crate) message_over_mcp: usize,
}

impl Bounds {
    /// How many bytes the parts of a message may take in the memory when it is read. An empty one has
    /// two bytes on its way, or three in JSON, and as many as any other in the memory.
    pub(crate) fn parts(&self) -> usize {
        const USUALLY: usize = 32 * 1024 * 1024;
        self.message.saturating_mul(8).max(USUALLY)
    }
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            usually: Duration::from_secs(30),
            at_most: Duration::from_mins(1),
            to_finish: Duration::from_secs(20),
            to_rest: Duration::from_secs(100),
            message: 4 * 1024 * 1024,
            message_over_mcp: LARGEST_MESSAGE,
        }
    }
}

/// The time that the program has said, as one that it can reckon with.
pub(crate) fn time(said: Duration) -> Duration {
    said.min(A_YEAR)
}
