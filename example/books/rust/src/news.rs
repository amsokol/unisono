//! What has happened, for those who ask for it again and again.

use buffa_types::google::protobuf;
use connectrpc::ConnectError;
use jiff::Timestamp;

/// How many events are told at once when whoever calls does not say it. The contract tells of it.
const USUALLY: i32 = 100;

/// Events in the order in which they happened. The mark after one is its place here, and 0 stands before
/// all.
pub(crate) struct News<Event> {
    /// When the program has started. All stands in memory, so the numbers begin anew then, and this tells
    /// the marks and the events of now from those that somebody has from before.
    begun: i64,
    all: Vec<Event>,
}

impl<Event: Clone> News<Event> {
    pub(crate) fn new() -> Self {
        Self {
            begun: Timestamp::now().as_millisecond(),
            all: Vec::new(),
        }
    }

    /// Tells of one more event, which gets this number and happens now, and gives it back.
    pub(crate) fn add(
        &mut self,
        event: impl FnOnce(String, protobuf::Timestamp) -> Event,
    ) -> Event {
        let now = protobuf::Timestamp {
            seconds: Timestamp::now().as_second(),
            ..protobuf::Timestamp::default()
        };
        let event = event(self.mark(self.all.len() + 1), now);
        self.all.push(event.clone());
        event
    }

    /// The events since this mark that fit, and the mark behind them.
    pub(crate) fn since(
        &self,
        after: Option<&str>,
        limit: Option<i32>,
        fits: impl Fn(&Event) -> bool,
    ) -> Result<(Vec<&Event>, String), ConnectError> {
        let mut mark = self.all.len();
        let mut found = Vec::new();
        if let Some(after) = after {
            let after = self.place(after).ok_or_else(|| {
                ConnectError::out_of_range("Nobody knows any more what came after this mark.")
            })?;
            let limit = usize::try_from(limit.unwrap_or(USUALLY)).unwrap_or_default();
            let chosen = self.all.iter().zip(1..).skip(after);
            for (event, place) in chosen.filter(|(event, _)| fits(event)).take(limit) {
                found.push(event);
                if found.len() == limit {
                    mark = place;
                }
            }
        }
        Ok((found, self.mark(mark)))
    }

    fn mark(&self, place: usize) -> String {
        format!("{}-{place}", self.begun)
    }

    /// The place that a mark names, when it is one of now.
    fn place(&self, mark: &str) -> Option<usize> {
        let (begun, place) = mark.split_once('-')?;
        let is_of_now = begun.parse() == Ok(self.begun);
        let place = place.parse().ok()?;
        (is_of_now && place <= self.all.len()).then_some(place)
    }
}
