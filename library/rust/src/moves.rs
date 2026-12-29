//! What moves on a connection, and when it is let go because nothing does.
//!
//! connect-rust lets a connection go that has no call for a while. For a call that never arrives as a
//! whole, and for an answer that nobody takes, it waits as long as whoever calls likes, also when the
//! program stops.

use std::{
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
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;

use crate::serve::IDLE;

/// How long nothing may move when the program has been told to stop. What is on its way over a slow
/// network arrives within it.
const AT_THE_END: Duration = Duration::from_secs(1);

/// What the program knows of one connection. Each request on it brings this along.
#[derive(Clone)]
pub(crate) struct Moves(Arc<Mutex<State>>);

struct State {
    /// The calls that have begun, and whose answer has not gone out as a whole.
    calls: usize,
    /// Those of them for which the program has to do the next step, and not whoever calls.
    at_work: usize,
    /// When a call has last come further.
    stepped: Instant,
    /// When the other side has last taken something, be it only a sign that the program is there.
    sent: Instant,
}

impl Moves {
    pub(crate) fn new() -> Self {
        let now = Instant::now();
        Self(Arc::new(Mutex::new(State {
            calls: 0,
            at_work: 0,
            stepped: now,
            sent: now,
        })))
    }

    pub(crate) fn sent(&self) {
        self.state().sent = Instant::now();
    }

    /// Ends when the connection is to be let go. A call at work is waited for, however silent it is.
    pub(crate) async fn stand_still(&self, stopped: &CancellationToken) {
        // Such a sign says nothing of an answer that is not taken, and without a call connect-rust
        // knows what to do.
        let usually = self.still_for(IDLE, |state| (state.calls > 0).then_some(state.stepped));
        if stopped.run_until_cancelled(usually).await.is_some() {
            return;
        }
        let told = Instant::now();
        let last = |state: &State| Some(told.max(state.stepped).max(state.sent));
        self.still_for(AT_THE_END, last).await;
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

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One direction of a call, which counts until this is dropped.
struct Call {
    moves: Moves,
    /// Whether the program has to do the next step.
    at_work: AtomicBool,
}

impl Call {
    fn begin(moves: &Moves, at_work: bool) -> Self {
        let mut state = moves.state();
        state.calls += 1;
        state.at_work += usize::from(at_work);
        state.stepped = Instant::now();
        Self {
            moves: moves.clone(),
            at_work: AtomicBool::new(at_work),
        }
    }

    /// It has come further, or somebody waits. Says who does the next step.
    fn step(&self, at_work: bool) {
        let mut state = self.moves.state();
        let was = self.at_work.swap(at_work, Relaxed);
        if was != at_work {
            state.at_work = state.at_work + usize::from(at_work) - usize::from(was);
        }
        state.stepped = Instant::now();
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.step(false);
        self.moves.state().calls -= 1;
    }
}

/// Stands around everything that the program answers, and sees whose step is the next.
pub(crate) async fn seen(mut request: Request, next: Next) -> Response {
    let Some(moves) = request.extensions_mut().remove::<Moves>() else {
        return next.run(request).await;
    };
    let works = Arc::new(Call::begin(&moves, true));
    // What is still read when the answer is there says nothing any more.
    let arrives = Arc::downgrade(&works);
    let arrives = move |waits: bool| {
        if let Some(call) = arrives.upgrade() {
            call.step(!waits);
        }
    };
    let answer = next.run(request.map(|body| Seen::body(body, arrives)));
    let answer = answer.await;
    let leaves = Call::begin(&moves, false);
    drop(works);
    answer.map(|body| Seen::body(body, move |waits| leaves.step(waits)))
}

/// A body that says of each step whether there is more of it, or whether it has to be waited for.
struct Seen<Step: Fn(bool)> {
    body: Body,
    step: Step,
    waits: bool,
}

impl<Step: Fn(bool) + Send + Unpin + 'static> Seen<Step> {
    fn body(body: Body, step: Step) -> Body {
        let waits = false;
        Body::new(Self { body, step, waits })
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
        let frame = Pin::new(&mut self.body).poll_frame(context);
        let waits = frame.is_pending();
        // It is asked again whenever anything happens on the connection, and that is no step.
        if !(waits && self.waits) {
            (self.step)(waits);
        }
        self.waits = waits;
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use std::{io, time::Duration};

    use axum::{
        body::{Body, Bytes},
        handler::Handler,
        middleware::from_fn,
    };
    use futures_util::stream;
    use http::Request;
    use http_body_util::BodyExt as _;
    use tokio::time::{Instant, sleep, timeout};
    use tokio_util::sync::CancellationToken;
    use tower::ServiceExt as _;

    use super::{Moves, seen};

    /// Calls it with a body of which nothing comes, takes the whole answer, and gives how many seconds
    /// went by until the connection was let go, or nothing when the answer was there before.
    async fn let_go_after<Input: 'static>(answers: impl Handler<Input, ()>) -> Option<u64> {
        let moves = Moves::new();
        let nothing = Body::from_stream(stream::pending::<io::Result<Bytes>>());
        let call = Request::post("/").extension(moves.clone()).body(nothing);
        let answer = answers.layer(from_fn(seen)).with_state(());
        let answer = answer.oneshot(call.unwrap());
        let (begun, stopped) = (Instant::now(), CancellationToken::new());
        tokio::select! {
            _ = async { answer.await.unwrap().into_body().collect().await } => None,
            () = moves.stand_still(&stopped) => Some(begun.elapsed().as_secs()),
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
        assert_eq!(let_go_after(asks).await, Some(100));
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
}
