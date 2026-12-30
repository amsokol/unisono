//! What moves on a connection, and when it is let go because nothing does.
//!
//! connect-rust lets a connection go that has no call for a while. For a call that never arrives as a
//! whole, and for an answer that nobody takes, it waits as long as whoever calls likes, also when the
//! program stops.

use std::{
    mem,
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    body::{Body, Bytes},
    extract::Request,
    middleware::Next,
    response::Response,
};
use http_body::{Frame, SizeHint};
use tokio::{
    sync::Notify,
    time::{Instant, sleep_until},
};
use tokio_util::sync::CancellationToken;

/// How long an answer that is on its way may rest when its connection has to go soon: the program has
/// been told to stop, or another one needs the place. Over a slow network it goes on within it.
const ON_ITS_WAY: Duration = Duration::from_secs(1);

/// How long a call may rest that is just coming, when another connection needs the place. Nothing has
/// been done for it yet, so whoever calls can do it again.
pub(crate) const JUST_COMING: Duration = Duration::from_millis(200);

/// How much of a body is given on at once. Of an answer that comes as one piece nobody could say how
/// far it is.
const PIECE: usize = 16 * 1024;

/// What the program knows of one connection. Each request on it brings this along.
#[derive(Clone)]
pub(crate) struct Moves {
    state: Arc<Mutex<State>>,
    /// Is told when no call is at work any more.
    quiet: Arc<Notify>,
    /// How long nothing may move on it.
    pub(crate) to_rest: Duration,
}

struct State {
    /// The calls that have begun, and whose answer has not gone out as a whole.
    calls: usize,
    /// Those of them for which the program has to do the next step, and not whoever calls.
    at_work: usize,
    /// Those of them whose answer is going out.
    leave: usize,
    /// When the connection has begun.
    came: Instant,
    /// When the program has last had an answer.
    answered: Option<Instant>,
    /// When a call has last come further.
    stepped: Option<Instant>,
    /// When the other side has last taken something, be it only a sign that the program is there.
    sent: Option<Instant>,
    /// When it has last said something, be it only such a sign.
    heard: Option<Instant>,
}

impl Moves {
    pub(crate) fn new(quiet: Arc<Notify>, to_rest: Duration) -> Self {
        let state = State {
            calls: 0,
            at_work: 0,
            leave: 0,
            came: Instant::now(),
            answered: None,
            stepped: None,
            sent: None,
            heard: None,
        };
        let state = Arc::new(Mutex::new(state));
        Self {
            state,
            quiet,
            to_rest,
        }
    }

    pub(crate) fn sent(&self) {
        self.state().sent = Some(Instant::now());
    }

    pub(crate) fn heard(&self) {
        self.state().heard = Some(Instant::now());
    }

    /// Whether a call is at work on it, or an answer is on its way.
    pub(crate) fn has_calls(&self) -> bool {
        let state = self.state();
        state.at_work > 0 || state.leave > 0
    }

    /// Of several connections the one with the least has to go first when another one needs the place:
    /// one that is not taking an answer before the others, and of these the one that was answered the
    /// longest time ago. Without any answer it counts from when it came, so a new one is the last.
    /// None has to while a call is at work.
    pub(crate) fn turn(&self) -> Option<(bool, Instant)> {
        let state = self.state();
        let sent = state.sent.map(|sent| sent.elapsed());
        let takes = state.leave > 0 && sent.is_some_and(|sent| sent < ON_ITS_WAY);
        let turn = (takes, state.answered.unwrap_or(state.came));
        (state.at_work == 0).then_some(turn)
    }

    /// Ends when the connection is to be let go. A call at work is waited for, however silent it is.
    pub(crate) async fn stand_still(&self, goes: &CancellationToken, stopped: &CancellationToken) {
        // Such a sign says nothing of an answer that is not taken, and without a call connect-rust
        // knows what to do.
        let usually = self.still_for(self.to_rest, |state| {
            state.stepped.filter(|_| state.calls > 0)
        });
        if goes.run_until_cancelled(usually).await.is_some() {
            return;
        }
        // It goes for another one, or for the end of the program.
        if stopped.run_until_cancelled(self.make_way()).await.is_some() {
            return;
        }
        let told = Some(Instant::now());
        self.still_for(ON_ITS_WAY, |state| told.max(state.stepped).max(state.sent))
            .await;
    }

    /// Ends when so much time has gone by since the last move. Without one it begins anew.
    async fn still_for(&self, time: Duration, last: impl Fn(&State) -> Option<Instant>) {
        loop {
            let now = Instant::now();
            let until = {
                let state = self.state();
                let last = (state.at_work == 0).then(|| last(&state)).flatten();
                last.unwrap_or(now) + time
            };
            if until <= now {
                return;
            }
            sleep_until(until).await;
        }
    }

    /// Ends at once when nothing has moved for a while. Otherwise what moves has some time, but not for
    /// as long as it likes, and so has the answer of a call that is at work.
    async fn make_way(&self) {
        let mut told = Instant::now();
        loop {
            let now = Instant::now();
            let until = {
                let state = self.state();
                if state.at_work > 0 {
                    told = now + ON_ITS_WAY;
                    told
                } else {
                    let comes = state.heard.unwrap_or(state.came).min(told) + JUST_COMING;
                    let leaves = state.answered.max(state.answered.and(state.sent));
                    leaves.map_or(comes, |leaves| comes.max(leaves.min(told) + ON_ITS_WAY))
                }
            };
            if until <= now {
                return;
            }
            sleep_until(until).await;
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One direction of a call, which counts until this is dropped.
struct Call {
    moves: Moves,
    /// Whether it is the answer.
    leaves: bool,
    /// Whether the program has to do the next step.
    at_work: AtomicBool,
}

impl Call {
    /// The program does the next step for a call, and whoever calls takes the answer.
    fn begin(moves: &Moves, leaves: bool) -> Self {
        let now = Some(Instant::now());
        let mut state = moves.state();
        state.calls += 1;
        state.stepped = now;
        if leaves {
            state.leave += 1;
            state.answered = now;
        } else {
            state.at_work += 1;
        }
        Self {
            moves: moves.clone(),
            leaves,
            at_work: AtomicBool::new(!leaves),
        }
    }

    /// It has come further, or somebody waits. Says who does the next step.
    fn step(&self, at_work: bool) {
        let mut state = self.moves.state();
        let was = self.at_work.swap(at_work, Relaxed);
        if was != at_work {
            state.at_work = state.at_work + usize::from(at_work) - usize::from(was);
            if state.at_work == 0 {
                self.moves.quiet.notify_one();
            }
        }
        state.stepped = Some(Instant::now());
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.step(false);
        let mut state = self.moves.state();
        state.calls -= 1;
        if self.leaves {
            state.leave -= 1;
        }
    }
}

/// Stands around everything that the program answers, and sees whose step is the next.
pub(crate) async fn seen(mut request: Request, next: Next) -> Response {
    let Some(moves) = request.extensions_mut().remove::<Moves>() else {
        return next.run(request).await;
    };
    let works = Arc::new(Call::begin(&moves, false));
    // What is still read when the answer is there says nothing any more.
    let arrives = Arc::downgrade(&works);
    let arrives = move |waits: bool| {
        if let Some(call) = arrives.upgrade() {
            call.step(!waits);
        }
    };
    let answer = next.run(request.map(|body| Seen::body(body, arrives)));
    let answer = answer.await;
    let leaves = Call::begin(&moves, true);
    drop(works);
    answer.map(|body| Seen::body(body, move |waits| leaves.step(waits)))
}

/// A body that says of each step whether there is more of it, or whether it has to be waited for.
struct Seen<Step: Fn(bool)> {
    body: Body,
    /// What the body has given and nobody has taken yet.
    rest: Bytes,
    step: Step,
    waits: bool,
}

impl<Step: Fn(bool) + Send + Unpin + 'static> Seen<Step> {
    fn body(body: Body, step: Step) -> Body {
        Body::new(Self {
            body,
            rest: Bytes::new(),
            step,
            waits: false,
        })
    }
}

impl<Step: Fn(bool)> Drop for Seen<Step> {
    /// Nobody waits for it any more.
    fn drop(&mut self) {
        (self.step)(false);
    }
}

impl<Step: Fn(bool) + Unpin> http_body::Body for Seen<Step> {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let frame = if self.rest.is_empty() {
            Pin::new(&mut self.body).poll_frame(context)
        } else {
            let rest = mem::take(&mut self.rest);
            Poll::Ready(Some(Ok(Frame::data(rest))))
        };
        let frame = frame.map_ok(|frame| match frame.into_data() {
            Ok(mut data) => {
                self.rest = data.split_off(data.len().min(PIECE));
                Frame::data(data)
            }
            Err(other) => other,
        });
        let waits = frame.is_pending();
        // It is asked again whenever anything happens on the connection, and that is no step.
        if !(waits && self.waits) {
            (self.step)(waits);
        }
        self.waits = waits;
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.rest.is_empty() && self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let (rest, body) = (self.rest.len() as u64, self.body.size_hint());
        let mut whole = SizeHint::new();
        if let Some(upper) = body.upper() {
            whole.set_upper(upper + rest);
        }
        whole.set_lower(body.lower() + rest);
        whole
    }
}

#[cfg(test)]
mod tests {
    use std::{future::pending, io, sync::Arc, time::Duration};

    use axum::{
        body::{Body, Bytes},
        handler::Handler,
        middleware::from_fn,
    };
    use futures_util::stream;
    use http::Request;
    use http_body_util::BodyExt as _;
    use tokio::{
        sync::Notify,
        time::{Instant, sleep, timeout},
    };
    use tokio_util::sync::CancellationToken;
    use tower::ServiceExt as _;

    use super::{JUST_COMING, Moves, seen};

    const TO_REST: Duration = Duration::from_secs(100);

    /// Calls it with a body of which nothing comes, takes the whole answer, and gives how long it
    /// took until the connection was let go, or nothing when the answer was there before.
    async fn let_go_after<Input: 'static>(answers: impl Handler<Input, ()>) -> Option<Duration> {
        let_go(answers, &CancellationToken::new()).await
    }

    /// The same for a connection that has just said something, and goes when it is told.
    async fn let_go<Input: 'static>(
        answers: impl Handler<Input, ()>,
        goes: &CancellationToken,
    ) -> Option<Duration> {
        let moves = Moves::new(Arc::default(), TO_REST);
        moves.heard();
        let nothing = Body::from_stream(stream::pending::<io::Result<Bytes>>());
        let call = Request::post("/").extension(moves.clone()).body(nothing);
        let answer = answers.layer(from_fn(seen)).with_state(());
        let answer = answer.oneshot(call.unwrap());
        let (begun, never) = (Instant::now(), CancellationToken::new());
        tokio::select! {
            _ = async { answer.await.unwrap().into_body().collect().await } => None,
            () = moves.stand_still(goes, &never) => Some(begun.elapsed()),
        }
    }

    /// All that happens on a connection has the program ask again, its own timers too.
    #[tokio::test(start_paused = true)]
    async fn to_ask_again_for_what_does_not_come_is_no_move() {
        let asks = async |mut body: Body| {
            for _ in 0..50 {
                let _ = timeout(Duration::from_secs(7), body.frame()).await;
            }
        };
        assert_eq!(let_go_after(asks).await, Some(Duration::from_secs(100)));
    }

    /// It may give the head of an answer first, and be long at work for the rest.
    #[tokio::test(start_paused = true)]
    async fn an_answer_that_the_program_still_writes_is_its_own_step() {
        let writes = async || {
            Body::from_stream(stream::once(async {
                sleep(Duration::from_mins(5)).await;
                io::Result::Ok(Bytes::from("the rest"))
            }))
        };
        assert_eq!(let_go_after(writes).await, None);
    }

    /// Its change is made, so whoever has asked for it has to hear of it.
    #[tokio::test(start_paused = true)]
    async fn a_call_that_begins_when_its_connection_is_told_to_go_is_answered() {
        let goes = CancellationToken::new();
        goes.cancel();
        let works = async || sleep(Duration::from_secs(5)).await;
        assert_eq!(let_go(works, &goes).await, None);
        let waits = async |body: Body| drop(body.collect().await);
        assert_eq!(let_go(waits, &goes).await, Some(JUST_COMING));
    }

    /// connect-rust may still write the end of an answer when it has taken all of it.
    #[tokio::test(start_paused = true)]
    async fn when_the_program_stops_whoever_still_takes_something_may_stay() {
        let (moves, stopped) = (
            Moves::new(Arc::default(), TO_REST),
            CancellationToken::new(),
        );
        stopped.cancel();
        let begun = Instant::now();
        let takes = async {
            for _ in 0..10 {
                sleep(Duration::from_millis(600)).await;
                moves.sent();
            }
            pending::<()>().await;
        };
        tokio::select! {
            () = takes => {}
            () = moves.stand_still(&stopped, &stopped) => {}
        }
        assert_eq!(begun.elapsed().as_secs(), 7);
    }

    /// Whoever waits for a place would otherwise look again only a second later.
    #[tokio::test]
    async fn the_end_of_the_last_call_is_told() {
        let quiet = Arc::new(Notify::new());
        let call = Request::post("/").extension(Moves::new(Arc::clone(&quiet), TO_REST));
        let answers = async || "an answer";
        let answers = answers.layer(from_fn(seen)).with_state(());
        let answer = answers.oneshot(call.body(Body::empty()).unwrap()).await;
        answer.unwrap().into_body().collect().await.unwrap();
        let told = timeout(Duration::from_secs(1), quiet.notified()).await;
        assert!(told.is_ok());
    }
}
