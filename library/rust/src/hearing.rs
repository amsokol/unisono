//! A listener at work.

use std::{
    any::type_name,
    error::Error,
    panic::AssertUnwindSafe,
    sync::Arc,
    time::{Duration, Instant},
};

use buffa::HasMessageView;
use connectrpc::{
    ConnectError, ErrorCode, SpecOrigin,
    client::{CallOptions, UnaryResponse, call_unary},
};
use futures_util::FutureExt as _;
use tokio::{task::yield_now, time::timeout};
use tokio_util::sync::CancellationToken;
use tracing::{Instrument as _, Span, error, error_span, info, warn};
use uuid::Uuid;

use crate::{
    Event, Extension, Identity, Listener, Method, Neighbour,
    connections::unreached,
    current::{self, Call},
    follow::{End, Followers, Round},
    problem,
};

/// The part of the program that the log names.
const LISTEN: &str = "unisono::listen";

/// After an error a listener waits for so long, and for twice as long after each that follows.
const FIRST_PAUSE: Duration = Duration::from_secs(1);

/// It waits no longer than this.
const LONGEST_PAUSE: Duration = Duration::from_mins(1);

/// The most that it waits when it finds the mark once where its work has been done already. Mostly
/// another copy of the program is at it just now.
const SHORTEST_PAUSE: Duration = Duration::from_millis(10);

/// A listener, and all that it needs to hear.
pub(crate) struct Hearing<Told: Event, By, Own> {
    pub(crate) extensions: Arc<[Arc<dyn Extension>]>,
    /// How long the question and each of the functions may take.
    pub(crate) at_most: Duration,
    pub(crate) method: Arc<Method>,
    pub(crate) own: Own,
    pub(crate) neighbour: Neighbour,
    pub(crate) listener: By,
    pub(crate) only: Told::Input,
    /// How many events it takes at once when all is well.
    pub(crate) most: u32,
    /// How long it waits when there are no more.
    pub(crate) every: Duration,
}

/// How it stands.
struct State {
    most: u32,
    /// How many events it asks for now.
    next: u32,
    /// The errors one after the other.
    failed: u32,
    /// The mark at which the last work was done, or begun by another copy. When it still stands there,
    /// the work would be done again. It is empty at the beginning.
    done: Option<String>,
    /// How often that was so.
    stuck: u32,
    /// The pause for it is over.
    is_rested: bool,
    /// The beginnings one after the other, without an answer to a question with the mark of one.
    begun: u32,
}

/// Why a round came to nothing.
enum Failure {
    /// The listener was told to stop.
    Stopped,
    /// The neighbour does not take the question, and never will.
    Refused(ConnectError),
    Failed {
        what: &'static str,
        error: ConnectError,
        /// What the listener gave, when that is no error of Connect.
        of: Option<&'static str>,
    },
}

impl<Told: Event, By: Listener<Told>, Own: Identity> Hearing<Told, By, Own> {
    /// Hears until it is told to stop, and gives the error with which the neighbour has refused the
    /// question itself. What is said outside of a round names the listener in the line itself: see
    /// [`Self::span`].
    pub(crate) async fn until(&self, stopped: &CancellationToken) -> Result<(), ConnectError> {
        let (method, event, by) = self.names();
        info!(target: LISTEN, method, event, by, limit = self.most, every = ?self.every, "it listens");
        let rounds = self.own.during(self.rounds(stopped));
        let ended = rounds.instrument(self.span()).await;
        info!(target: LISTEN, method, event, by, "it listens no more");
        ended
    }

    /// Says that the neighbour has refused the question, and that it is asked again.
    pub(crate) fn is_refused(&self, refused: &ConnectError, again_in: Duration) {
        let (method, event, by) = self.names();
        let (code, name) = (refused.code.as_str(), problem::name(refused));
        error!(target: LISTEN, method, event, by, code, name, ?again_in, "the neighbour refuses what the listener asks");
    }

    fn names(&self) -> (&str, &'static str, &'static str) {
        (&self.method.path, Told::NAME, type_name::<By>())
    }

    /// Names the listener in the log around every line that it writes in a round, or that is written for
    /// it.
    fn span(&self) -> Span {
        let (method, event, by) = self.names();
        error_span!(target: LISTEN, "listener", method, event, by)
    }

    async fn rounds(&self, stopped: &CancellationToken) -> Result<(), ConnectError> {
        let mut state = State {
            most: self.most,
            next: self.most,
            failed: 0,
            done: None,
            stuck: 0,
            is_rested: false,
            begun: 0,
        };
        while !stopped.is_cancelled() {
            // It is large, and whoever listens would carry it in its own future. After a panic only the
            // numbers of the state are used again.
            let round = AssertUnwindSafe(self.round(&mut state, stopped).boxed());
            let pause = round.catch_unwind().await.unwrap_or_else(|_| {
                let error = ConnectError::internal("The round broke.");
                Ok(state.fails("an extension broke around a listener", &error, None))
            })?;
            if pause.is_zero() {
                // When nothing in a round has to wait, nobody else in this task has had a turn.
                yield_now().await;
            } else {
                // It ends sooner when the listener is told to stop.
                let _ = timeout(pause, stopped.cancelled()).await;
            }
        }
        Ok(())
    }

    /// Asks once, and does what comes of it. It says how long to wait until the next one.
    async fn round(
        &self,
        state: &mut State,
        stopped: &CancellationToken,
    ) -> Result<Duration, ConnectError> {
        let mut known = current::current().known;
        let (followers, span) = Followers::begin(&self.extensions, |extension| {
            extension.follow_round(&mut Round {
                method: &self.method,
                event: Told::NAME,
                known: &mut known,
            })
        });
        let round = async {
            match self.once(state, stopped).await {
                Ok(pause) => {
                    followers.ended(End::Answered);
                    if state.failed > 0 {
                        info!(target: LISTEN, "it hears again");
                    }
                    state.failed = 0;
                    state.next = state.next.saturating_mul(2).min(state.most);
                    Ok(pause)
                }
                // Those who follow it hear that it was stopped.
                Err(Failure::Stopped) => Ok(Duration::ZERO),
                Err(Failure::Refused(error)) => {
                    followers.ended(End::Failed(&error));
                    Err(error)
                }
                Err(Failure::Failed { what, error, of }) => {
                    followers.ended(End::Failed(&error));
                    Ok(state.fails(what, &error, of))
                }
            }
        };
        let call = Call { known, until: None };
        current::during(call, round).instrument(span).await
    }

    async fn once(
        &self,
        state: &mut State,
        stopped: &CancellationToken,
    ) -> Result<Duration, Failure> {
        let mark = self.does("the listener gave no mark", self.listener.mark());
        let mark = unless(stopped, mark).await?;
        let after = mark.unwrap_or_default();
        let is_same = state.done.as_ref() == Some(&after);
        if is_same || state.begun > 1 {
            if !state.is_rested {
                state.is_rested = true;
                return Ok(state.stays(is_same));
            }
        } else {
            state.stuck = 0;
        }
        state.done = None;
        state.is_rested = false;
        if after.is_empty() {
            return self.begins(state, after, stopped).await;
        }
        let (news, asked) = match self.asks(state, &after, stopped).await? {
            Ok(news) => news,
            Err(error) if error.code == ErrorCode::OutOfRange => {
                warn!(
                    target: LISTEN,
                    "the neighbour does not know any more what came after the mark, and the listener \
                     begins anew"
                );
                return self.begins(state, after, stopped).await;
            }
            Err(error) => return Err(not_answered(error)),
        };
        state.begun = 0;
        let (events, mark) = Told::told(&news);
        if mark.is_empty() {
            return Err(no_mark());
        }
        if mark == after && events == 0 {
            return Ok(self.every);
        }
        let begun = Instant::now();
        let work = self.listener.heard(&after, news);
        let what = "the listener did not do its work";
        let moved = self.works(stopped, what, work).await?;
        state.done = Some(after);
        if !moved {
            return Ok(Duration::ZERO);
        }
        if events > 0 {
            let ms = begun.elapsed().as_secs_f64() * 1000.0;
            info!(target: LISTEN, events, ms, "heard");
        }
        let is_full = u32::try_from(events).is_ok_and(|events| events >= asked);
        Ok(if is_full { Duration::ZERO } else { self.every })
    }

    /// Takes the mark of now, and only then lets the listener look how things stand.
    async fn begins(
        &self,
        state: &mut State,
        after: String,
        stopped: &CancellationToken,
    ) -> Result<Duration, Failure> {
        state.begun = state.begun.saturating_add(1);
        let now = self.question(None, 1, stopped).await?;
        let now = now.map_err(not_answered)?;
        let (_, mark) = Told::told(&now);
        if mark.is_empty() {
            return Err(no_mark());
        }
        let work = self
            .listener
            .begin(Some(&*after).filter(|after| !after.is_empty()), mark);
        let moved = self.works(stopped, "the listener did not begin", work);
        if moved.await? {
            info!(target: LISTEN, "it begins with what is new from now on");
        }
        state.done = Some(after);
        Ok(Duration::ZERO)
    }

    /// Asks for news, and says for how many events. While the programs are replaced, that of the
    /// neighbour may allow fewer of them than the contract does here, and only then a question for one is
    /// not refused.
    async fn asks(
        &self,
        state: &mut State,
        after: &str,
        stopped: &CancellationToken,
    ) -> Result<Result<(Told::Answer, u32), ConnectError>, Failure> {
        let asked = state.next;
        let news = self.question(Some(after), asked, stopped).await?;
        let is_refused =
            matches!(&news, Err(error) if error.code == ErrorCode::InvalidArgument) && asked > 1;
        if !is_refused {
            return Ok(news.map(|news| (news, asked)));
        }
        let news = self.question(Some(after), 1, stopped).await?;
        if news.is_ok() {
            (state.most, state.next) = (asked / 2, 1);
            let limit = state.most;
            warn!(target: LISTEN, limit, "the neighbour does not give so many events at once");
        }
        Ok(news.map(|news| (news, 1)))
    }

    async fn question(
        &self,
        after: Option<&str>,
        limit: u32,
        stopped: &CancellationToken,
    ) -> Result<Result<Told::Answer, ConnectError>, Failure> {
        let mut question = self.only.clone();
        Told::ask(
            &mut question,
            after,
            i32::try_from(limit).unwrap_or(i32::MAX),
        );
        let (spec, options) = (
            Told::SPEC.with_origin(SpecOrigin::Client),
            CallOptions::default(),
        );
        let news = call_unary::<_, _, <Told::Answer as HasMessageView>::View<'static>>(
            &self.neighbour,
            self.neighbour.config(),
            spec,
            question,
            options,
        )
        .boxed();
        let news = async { Ok(self.in_time(news).await) };
        let news = unless(stopped, news).await?;
        Ok(news
            .unwrap_or_else(|| Err(too_long()))
            .map(UnaryResponse::into_owned))
    }

    /// Lets the listener do something at its mark. It is carried to its end also when the listener is told
    /// to stop meanwhile.
    async fn works(
        &self,
        stopped: &CancellationToken,
        what: &'static str,
        work: impl Future<Output = Result<bool, By::Error>> + Send,
    ) -> Result<bool, Failure> {
        if stopped.is_cancelled() {
            return Err(Failure::Stopped);
        }
        self.does(what, work).await
    }

    /// Does one thing that the listener has to do, in its time, and a panic ends nothing else.
    async fn does<Done>(
        &self,
        what: &'static str,
        work: impl Future<Output = Result<Done, By::Error>> + Send,
    ) -> Result<Done, Failure> {
        let fails = |error| {
            Err(Failure::Failed {
                what,
                error,
                of: None,
            })
        };
        // Nobody touches again what a panic has left half done.
        match AssertUnwindSafe(self.in_time(work)).catch_unwind().await {
            Ok(Some(Ok(done))) => Ok(done),
            Ok(Some(Err(error))) => match of_connect(&error) {
                Some(error) => fails(error),
                None => Err(Failure::Failed {
                    what,
                    error: ConnectError::new(ErrorCode::Unknown, "").with_source(error),
                    of: Some(type_name::<By::Error>()),
                }),
            },
            Ok(None) => fails(too_long()),
            Err(_) => fails(ConnectError::internal("The listener broke.")),
        }
    }

    /// None is said when it took too long. Whatever calls a neighbour in it has no more time.
    async fn in_time<Work: Future>(&self, work: Work) -> Option<Work::Output> {
        let call = Call {
            until: Some(Instant::now() + self.at_most),
            ..current::current()
        };
        let work = current::during(call, work);
        timeout(self.at_most, work).await.ok()
    }
}

impl State {
    /// Says so loudly, and how long to wait. The next question is for one event, so that all that stand
    /// before a bad one are done, and not done again with it.
    fn fails(
        &mut self,
        what: &'static str,
        error: &ConnectError,
        of: Option<&'static str>,
    ) -> Duration {
        let pause = FIRST_PAUSE.saturating_mul(1 << self.failed.min(6));
        let pause = pause.min(LONGEST_PAUSE);
        self.failed += 1;
        self.next = 1;
        self.done = None;
        if let Some(types) = of {
            // Its words may quote an event.
            error!(target: LISTEN, types, again_in = ?pause, "{what}");
        } else {
            let (code, name) = (error.code.as_str(), problem::name(error));
            let (at, why) = unreached(error).unzip();
            error!(target: LISTEN, code, name, at, why, again_in = ?pause, "{what}");
        }
        pause
    }

    /// How long to wait when the mark still stands where the work was done. Another copy may be about to
    /// move it, and then it is a moment. When nobody does, as when the row for it is missing, the same
    /// work would be done for ever. And so it would when it begins again and again, because the neighbour
    /// does not know the mark that it has just given: each copy of the neighbour may have a journal of
    /// its own.
    fn stays(&mut self, is_same: bool) -> Duration {
        let most = SHORTEST_PAUSE.saturating_mul(1 << self.stuck.min(13));
        let most = most.min(LONGEST_PAUSE);
        self.stuck += 1;
        if is_same && most >= FIRST_PAUSE {
            let times = self.stuck;
            warn!(
                target: LISTEN,
                times,
                "the mark does not move, though the listener has done its work there"
            );
        }
        // Two copies that have met once shall not meet again. So many bits of it are by chance.
        let chance = Uuid::now_v7().as_u128() & u128::from(u16::MAX);
        let chance = u32::try_from(chance).unwrap_or_default();
        most * chance / u32::from(u16::MAX)
    }
}

/// Waits for this, and no longer when the listener is told to stop.
async fn unless<Done>(
    stopped: &CancellationToken,
    work: impl Future<Output = Result<Done, Failure>>,
) -> Result<Done, Failure> {
    tokio::select! {
        biased;
        () = stopped.cancelled() => Err(Failure::Stopped),
        done = work => done,
    }
}

fn not_answered(error: ConnectError) -> Failure {
    match error.code {
        ErrorCode::NotFound | ErrorCode::InvalidArgument => Failure::Refused(error),
        _ => Failure::Failed {
            what: "the neighbour does not tell the listener what is new",
            error,
            of: None,
        },
    }
}

fn no_mark() -> Failure {
    Failure::Failed {
        what: "the neighbour gave no mark",
        error: ConnectError::internal("The neighbour gave no mark."),
        of: None,
    }
}

fn too_long() -> ConnectError {
    ConnectError::deadline_exceeded("It took too long.")
}

/// The error of Connect that stands behind one of the listener, such as of a neighbour that it has
/// called.
fn of_connect(error: &(dyn Error + 'static)) -> Option<ConnectError> {
    if let Some(error) = error.downcast_ref::<ConnectError>() {
        return Some(error.clone());
    }
    of_connect(error.source()?)
}
