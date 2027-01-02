//! How many calls a program answers at once. Each takes memory, and one whose caller has hung up
//! may still be at work, so connections cannot be counted instead.

use std::{
    num::NonZeroU32,
    sync::Arc,
    time::{Duration, Instant},
};

use connectrpc::ConnectError;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::timeout_at,
};
use tokio_util::task::{TaskTracker, task_tracker::TaskTrackerToken};
use tracing::warn;

/// How many there are when the program does not say it.
const USUALLY: usize = 100;

/// How many may listen from outside at once.
const LISTEN: usize = 1000;

/// Which part of the places may have what the program asks for its agents. The rest is for those who
/// wait for an answer.
const FOR_AGENTS: usize = 4;

/// How long a call waits until one is free, when the program does not say it.
const TO_WAIT: Duration = Duration::from_secs(10);

/// The places for calls. Whoever comes from outside brings them to the work, and waits there.
#[derive(Clone)]
pub(crate) struct Places {
    free: Arc<Semaphore>,
    /// The calls that are at work.
    calls: TaskTracker,
    /// Those, and what was published and is not done yet.
    at_work: TaskTracker,
    /// How long a call waits until one is free.
    to_wait: Duration,
    /// The places for those who listen from outside, and all who listen.
    free_to_listen: Arc<Semaphore>,
    streams: TaskTracker,
    /// The places for agents that hear events over a stream, and for the questions of all of these.
    free_for_agents: Arc<Semaphore>,
    free_to_ask: Arc<Semaphore>,
}

/// The place of a call, for as long as anything of the call is at work.
#[derive(Clone)]
pub(crate) struct Place {
    _held: Option<Arc<Held>>,
    /// None for what the program asks for an agent: nobody waits for it when the program stops.
    _call: Option<TaskTrackerToken>,
    _at_work: TaskTrackerToken,
}

/// What nobody else can have in the meantime.
struct Held {
    _place: OwnedSemaphorePermit,
    _to_ask: Option<OwnedSemaphorePermit>,
}

/// That of a stream.
pub(crate) struct PlaceToListen {
    _held: Option<OwnedSemaphorePermit>,
    _one: TaskTrackerToken,
}

impl Default for Places {
    fn default() -> Self {
        Self {
            free: Arc::new(Semaphore::new(USUALLY)),
            calls: TaskTracker::new(),
            at_work: TaskTracker::new(),
            to_wait: TO_WAIT,
            free_to_listen: Arc::new(Semaphore::new(LISTEN)),
            streams: TaskTracker::new(),
            free_for_agents: Arc::new(Semaphore::new(0)),
            free_to_ask: Arc::new(Semaphore::new(USUALLY / FOR_AGENTS)),
        }
    }
}

impl Places {
    /// So many of them. The calls that are at work stay known.
    pub(crate) fn with(self, most: NonZeroU32) -> Self {
        let most = most.get() as usize;
        Self {
            free: Arc::new(Semaphore::new(most)),
            free_to_ask: Arc::new(Semaphore::new((most / FOR_AGENTS).max(1))),
            ..self
        }
    }

    /// So many agents may hear events over a stream.
    pub(crate) fn with_agents(self, most: u32) -> Self {
        Self {
            free_for_agents: Arc::new(Semaphore::new(most as usize)),
            ..self
        }
    }

    /// A call waits so long for one of them.
    pub(crate) fn waiting(self, to_wait: Duration) -> Self {
        Self { to_wait, ..self }
    }

    /// A place for a call that has arrived as a whole. One that has not takes none: whoever sends
    /// slowly would keep the others out. Whoever calls waits until then.
    pub(crate) async fn take(&self, until: Instant) -> Result<Place, ConnectError> {
        if self.free.available_permits() == 0 {
            warn!("the program answers as many calls as it can, and another one has come");
        }
        let given_up = Instant::now() + self.to_wait;
        let place = Arc::clone(&self.free).acquire_owned();
        let place = timeout_at(until.min(given_up).into(), place).await;
        let Ok(Ok(held)) = place else {
            if until <= given_up {
                return Err(too_late());
            }
            let text = "The program answers as many calls as it can. Try again later.";
            return Err(ConnectError::unavailable(text));
        };
        let held = Held {
            _place: held,
            _to_ask: None,
        };
        Ok(self.given(Some(Arc::new(held))))
    }

    /// For what the program asks by itself for an agent. It stands back: there is none when whoever waits
    /// for an answer would have to wait for it.
    pub(crate) fn to_ask(&self) -> Option<Place> {
        let to_ask = Arc::clone(&self.free_to_ask).try_acquire_owned().ok()?;
        let held = Held {
            _place: Arc::clone(&self.free).try_acquire_owned().ok()?,
            _to_ask: Some(to_ask),
        };
        Some(Place {
            _held: Some(Arc::new(held)),
            _call: None,
            _at_work: self.at_work.token(),
        })
    }

    /// For a call from inside of the program, which never waits: the one that needs its answer may
    /// have the last place.
    pub(crate) fn beside(&self) -> Place {
        self.given(None)
    }

    fn given(&self, held: Option<Arc<Held>>) -> Place {
        Place {
            _held: held,
            _call: Some(self.calls.token()),
            _at_work: self.at_work.token(),
        }
    }

    /// For a message that was published, which takes none.
    pub(crate) fn message(&self) -> TaskTrackerToken {
        self.at_work.token()
    }

    /// For somebody who listens, for as long as they do.
    pub(crate) fn listens(&self, is_from_outside: bool) -> Result<PlaceToListen, ConnectError> {
        let one = || Arc::clone(&self.free_to_listen).try_acquire_owned();
        let held = is_from_outside.then(one).transpose().map_err(|_| {
            warn!("the program answers as many streams as it can, and another one has come");
            let text = "The program answers as many streams as it can. Try again later.";
            ConnectError::unavailable(text)
        })?;
        Ok(PlaceToListen {
            _held: held,
            _one: self.streams.token(),
        })
    }

    /// For an agent that hears events over a stream, for as long as it does.
    pub(crate) fn hears(&self) -> Option<PlaceToListen> {
        let held = Arc::clone(&self.free_for_agents).try_acquire_owned();
        let held = held.inspect_err(|_| {
            warn!(
                "as many agents hear events over a stream as may do so, and another one has come"
            );
        });
        Some(PlaceToListen {
            _held: Some(held.ok()?),
            _one: self.streams.token(),
        })
    }

    /// Counts what was published for the subscribers of this program.
    pub(crate) fn messages(&self) -> TaskTracker {
        self.at_work.clone()
    }

    /// Whether a call is still at work.
    pub(crate) fn are_taken(&self) -> bool {
        !self.calls.is_empty()
    }

    /// Waits until no call is at work any more.
    pub(crate) async fn calls_done(&self) {
        self.calls.close();
        self.calls.wait().await;
    }

    /// Waits until also nothing that was published is left to do.
    pub(crate) async fn all_done(&self) {
        self.at_work.close();
        self.at_work.wait().await;
    }

    /// Waits until nobody listens any more.
    pub(crate) async fn streams_done(&self) {
        self.streams.close();
        self.streams.wait().await;
    }
}

/// What a caller is told whose time was over before there was a place for them.
pub(crate) fn too_late() -> ConnectError {
    let text = "The time for the call was over before it began. Nothing was done.";
    ConnectError::deadline_exceeded(text)
}
