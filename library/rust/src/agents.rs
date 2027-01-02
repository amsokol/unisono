//! What a program gives to the streams over which agents hear events.

use std::{pin::Pin, time::Duration};

use connectrpc_mcp::Streams;
use http::Extensions;
use tokio_util::sync::CancellationToken;

use crate::{
    Program,
    log::Trace,
    places::{Place, Places},
};

/// Those of one program.
pub(crate) struct EventStreams {
    at_most: u32,
    places: Places,
    to_take: Duration,
    /// Told when nothing more comes from other programs. An agent comes again with its mark, and so its
    /// stream need not wait for what is still published.
    stops: CancellationToken,
}

impl EventStreams {
    /// None when the program has not switched them on.
    pub(crate) fn of(program: &Program) -> Option<Self> {
        (program.event_streams > 0).then(|| Self {
            at_most: program.event_streams,
            places: program.places.clone(),
            to_take: program.bounds.at_most,
            stops: program.ends.hearing.clone(),
        })
    }
}

impl Streams for EventStreams {
    fn at_most(&self) -> u32 {
        self.at_most
    }

    fn begins(&self, known: &mut Extensions) -> Option<Box<dyn Send + Sync>> {
        // The message that has opened it is a call, and that one is over now.
        known.remove::<Place>();
        known.remove::<Trace>();
        Some(Box::new(self.places.hears()?))
    }

    fn asks(&self, known: &mut Extensions) -> bool {
        let place = self.places.to_ask();
        let is_free = place.is_some();
        place.map(|place| known.insert(place));
        is_free
    }

    fn to_take(&self) -> Duration {
        self.to_take
    }

    fn stops(&self) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(self.stops.clone().cancelled_owned())
    }
}
