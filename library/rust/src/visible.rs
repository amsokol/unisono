//! Which tools and events of MCP whoever asks gets to see: the extensions say it.

use std::{
    panic::AssertUnwindSafe,
    sync::{Arc, OnceLock},
    time::Instant,
};

use connectrpc::ConnectError;
use connectrpc_mcp::Visible;
use futures_util::FutureExt as _;
use http::Extensions;
use tokio::time::timeout_at;
use tracing::{Instrument as _, Span};

use crate::{
    Extension, Program,
    contract::Methods,
    current::{self, Call},
    problem::of_an_extension,
    program::took_too_long,
    work::broken,
};

/// Asks the extensions for one message of MCP.
pub(crate) struct Asks {
    methods: Arc<Methods>,
    extensions: Arc<[Arc<dyn Extension>]>,
    /// What they know of the message.
    asking: Extensions,
    until: Instant,
    span: Span,
    /// Why nobody could say it.
    failed: OnceLock<ConnectError>,
}

impl Asks {
    /// For a message of which so much is known, and that has time until then.
    pub(crate) fn new(program: &Program, asking: Extensions, until: Instant) -> Arc<Self> {
        Arc::new(Self {
            methods: Arc::clone(&program.methods),
            extensions: Arc::clone(&program.extensions),
            asking,
            until,
            span: Span::current(),
            failed: OnceLock::new(),
        })
    }

    /// What the server of MCP asks. It does so in a task of its own, which knows nothing of the message.
    pub(crate) fn visible(self: &Arc<Self>) -> Visible {
        let asks = Arc::clone(self);
        Visible::new(move |methods| {
            let asks = Arc::clone(&asks);
            async move {
                let seen = asks.ask(methods).instrument(asks.span.clone()).await;
                if let Err(error) = &seen {
                    // There is one list in an answer, so there is no other error.
                    asks.failed.get_or_init(|| error.clone());
                }
                seen
            }
        })
    }

    /// Why whoever asks gets no list. The answer of MCP says no more than the status.
    pub(crate) fn failed(&self) -> Option<ConnectError> {
        self.failed.get().cloned()
    }

    async fn ask(&self, methods: Vec<String>) -> Result<Vec<String>, ConnectError> {
        // A neighbour is asked in the name of whoever asks, and no longer than they wait.
        let call = Call {
            known: self.asking.clone(),
            until: Some(self.until),
        };
        let seen = current::during(call, self.ask_each(methods));
        let seen = timeout_at(self.until.into(), seen);
        // The extensions are not touched again in this call, and the log says where it was.
        let seen = AssertUnwindSafe(seen).catch_unwind().await;
        let seen = seen.map_err(|_| broken())?;
        let seen = seen.map_err(|_| took_too_long())?;
        seen.map_err(of_an_extension)
    }

    async fn ask_each(&self, methods: Vec<String>) -> Result<Vec<String>, ConnectError> {
        let known = methods.iter().filter_map(|path| self.methods.get(path));
        let mut seen: Vec<_> = known.cloned().collect();
        for extension in self.extensions.iter() {
            let left = extension.visible_in_mcp(&self.asking, seen.clone()).await?;
            // What one has left out no other brings back.
            seen.retain(|method| left.iter().any(|left| left.path == method.path));
        }
        Ok(seen.iter().map(|method| method.path.clone()).collect())
    }
}
