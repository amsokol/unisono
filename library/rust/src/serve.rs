//! How a program answers, until it is told to stop.

use std::{
    future::{self, IntoFuture as _},
    io,
    pin::pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering::AcqRel},
    },
    time::Duration,
};

use axum::{
    extract::{Request, State},
    middleware::{Next, from_fn_with_state},
    response::Response,
};
use connectrpc::server::ConnectionConfig;
use socket2::{SockRef, TcpKeepalive};
use tokio::{
    net::TcpListener,
    time::{Instant, timeout_at},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::{info, warn};

use crate::{Program, contract::Methods};

impl Program {
    /// Answers with these routes, which [`Self::open`] gives, until the program is told to stop. The
    /// calls that have begun may then finish, also those whose callers have hung up, for as long as
    /// [`Self::with_time_to_finish`] has it, and then the subscriptions and the streams end, as
    /// [`Self::finish`] says: when the program answers at several addresses, with the last one of them.
    ///
    /// How many connections there are is the work of a proxy, such as Envoy, and so is keeping off
    /// whoever does not take their answer, or what a method streams. A program that strangers can reach
    /// needs one beside it.
    ///
    /// # Errors
    ///
    /// When the listener has no address, or the system says that it can give no connections any more. That
    /// the program has too many files open is none: it takes the next connection when one is closed.
    pub async fn serve(
        &self,
        listener: TcpListener,
        routes: axum::Router,
        stop: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        info!(address = %listener.local_addr()?, "the program answers");
        // Nobody else notices that somebody who listens over HTTP/1.1 has gone without a word. Each
        // connection has it from the listener.
        let asks = TcpKeepalive::new().with_time(SILENT).with_interval(SILENT);
        SockRef::from(&listener).set_tcp_keepalive(&asks)?;
        let connections = ConnectionConfig::new()
            .with_header_read_timeout(self.bounds.to_rest)
            .with_max_connection_idle(self.bounds.to_rest)
            // A connection rests for connect-rust as soon as the program has handed over the answer, also
            // when the caller has not taken it yet.
            .with_max_connection_age_grace(self.bounds.at_most)
            .with_http2_keepalive_interval(Duration::from_secs(30))
            // Over HTTP/1.1 a head may be larger than hyper usually takes over HTTP/2, and a call that is
            // refused only there looks like a wrong one. So much Envoy lets through.
            .with_http2_max_header_list_size(64 * 1024);
        let stopped = CancellationToken::new();
        let tells = stopped.clone();
        let mut serving = self.ends.serves();
        let arriving = (TaskTracker::new(), Arc::clone(&self.methods));
        let routes = routes.layer(from_fn_with_state(arriving.clone(), arrives));
        let served = connectrpc::axum::serve(listener, routes)
            .with_connection_config(connections)
            .with_graceful_shutdown(async move {
                stop.await;
                info!("the program stops");
                tells.cancel();
            });
        let mut served = pin!(served.into_future());
        let broken = tokio::select! {
            // Nobody has told it to stop.
            ended = &mut served => Some(ended),
            () = stopped.cancelled() => None,
        };
        let until = Instant::now() + self.bounds.to_finish;
        let ends = async {
            let calls_end = async {
                arriving.0.close();
                arriving.0.wait().await;
                self.places.calls_done().await;
            };
            // Whoever only stays connected has nothing to finish.
            let are_late = timeout_at(until, calls_end).await.is_err() && self.places.are_taken();
            if are_late {
                warn!("calls did not finish in time");
            }
            // Until now what has come to this address may have published something, and calls that come to
            // another one may do so on and on.
            let is_last = serving.ends();
            if is_last && timeout_at(until, self.finish()).await.is_err() && !are_late {
                warn!("the program did not finish in time");
            }
        };
        // Somebody who listens here gets also what is published until all of it ends.
        let served = async {
            match broken {
                Some(ended) => ended,
                None => timeout_at(until, served).await.unwrap_or(Ok(())),
            }
        };
        let (served, ()) = tokio::join!(served, ends);
        served.map_err(io::Error::other)
    }

    /// Ends the subscriptions of the program and the streams of its methods: first nothing more comes from
    /// other programs, and nothing more goes to agents that hear events over a stream. Then the subscribers
    /// do all that was published in this one, also by one of them meanwhile, and then whoever listens from
    /// outside gets the rest and the end.
    ///
    /// [`Self::serve`] does it by itself. It is for a test, and for a program that has a server of its own,
    /// when its calls have ended. Give it a time, for it waits as long as somebody is at work:
    /// `timeout(seconds, program.finish())`.
    pub async fn finish(&self) {
        self.ends.hearing.cancel();
        self.places.all_done().await;
        // Whoever listens asks then why it has ended.
        self.ends.publishing.cancel();
        self.ends.told().iter().for_each(|tell| tell());
        self.places.streams_done().await;
    }
}

/// The two moments at the end of a program.
#[derive(Default)]
pub(crate) struct Ends {
    /// Nothing more comes from other programs.
    pub(crate) hearing: CancellationToken,
    /// All is done that was published.
    pub(crate) publishing: CancellationToken,
    /// What the publishers do then.
    told: Mutex<Vec<Box<dyn Fn() + Send + Sync>>>,
    /// At how many addresses the program answers.
    serving: AtomicUsize,
}

impl Ends {
    pub(crate) fn tells(&self, one: Box<dyn Fn() + Send + Sync>) {
        self.told().push(one);
    }

    fn told(&self) -> MutexGuard<'_, Vec<Box<dyn Fn() + Send + Sync>>> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The program begins to answer at one more address.
    fn serves(self: &Arc<Self>) -> Serving {
        self.serving.fetch_add(1, AcqRel);
        Serving(Some(Arc::clone(self)))
    }
}

/// One address at which the program answers.
struct Serving(Option<Arc<Ends>>);

impl Serving {
    /// It ends there, and tells whether that was the last address. Only the first time counts.
    fn ends(&mut self) -> bool {
        let all = self.0.take();
        all.is_some_and(|all| all.serving.fetch_sub(1, AcqRel) == 1)
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.ends();
    }
}

/// How long nothing comes over a connection until the system asks whether anybody is there.
const SILENT: Duration = Duration::from_secs(15);

/// Counts a call from its first moment on. A stream ends only with the program.
async fn arrives(
    State((arriving, methods)): State<(TaskTracker, Arc<Methods>)>,
    request: Request,
    next: Next,
) -> Response {
    let method = methods.get(request.uri().path());
    let is_call = method.is_none_or(|method| !method.streams());
    let _one = is_call.then(|| arriving.token());
    next.run(request).await
}

/// Ends when the system or a person at the keyboard tells the program to stop. It listens from the
/// moment it is called, so a program calls it first, and then nothing that it is told while it still
/// prepares itself is lost. From then on that alone does not end the program any more, so a
/// preparation that can take long is waited for together with it:
///
/// ```no_run
/// # async fn wait_for_the_database() {}
/// # async fn start(program: unisono::Program, listener: tokio::net::TcpListener, routes: axum::Router) -> std::io::Result<()> {
/// let mut stop = Box::pin(unisono::told_to_stop());
/// tokio::select! {
///     () = &mut stop => return Ok(()),
///     () = wait_for_the_database() => {}
/// }
/// program.serve(listener, routes, stop).await
/// # }
/// ```
///
/// # Panics
///
/// Outside of a runtime of Tokio.
pub fn told_to_stop() -> impl Future<Output = ()> + Send + 'static {
    // Where the system does not let the program listen, nothing comes on this way.
    #[cfg(unix)]
    let (keyboard, system) = {
        use tokio::signal::unix::{SignalKind, signal};
        let listen = |kind| {
            let signal = signal(kind);
            async move {
                match signal {
                    Ok(mut signal) => drop(signal.recv().await),
                    Err(_) => future::pending().await,
                }
            }
        };
        (
            listen(SignalKind::interrupt()),
            listen(SignalKind::terminate()),
        )
    };
    #[cfg(windows)]
    let (keyboard, system) = {
        let signal = tokio::signal::windows::ctrl_c();
        let keyboard = async move {
            match signal {
                Ok(mut signal) => drop(signal.recv().await),
                Err(_) => future::pending().await,
            }
        };
        (keyboard, future::pending::<()>())
    };
    async {
        tokio::select! {
            () = keyboard => {}
            () = system => {}
        }
    }
}
