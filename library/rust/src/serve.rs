//! How a program answers, until it is told to stop.

use std::{
    future::{self, IntoFuture as _},
    io,
    sync::Arc,
    time::Duration,
};

use connectrpc::server::ConnectionConfig;
use tokio::{net::TcpListener, time::sleep};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::Program;

impl Program {
    /// Answers with these routes, which [`Self::open`] gives, until the program is told to stop. The
    /// calls that have begun may then finish, also those whose callers have hung up, for as long as
    /// [`Self::with_time_to_finish`] has it.
    ///
    /// How many connections there are is the work of a proxy, such as Envoy, and so is keeping off
    /// whoever does not take their answer. A program that strangers can reach needs one beside it.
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
        let listening = Arc::new(self.listeners.begin());
        let ends = Arc::clone(&listening);
        let served = connectrpc::axum::serve(listener, routes)
            .with_connection_config(connections)
            .with_graceful_shutdown(async move {
                stop.await;
                info!("the program stops");
                tells.cancel();
                ends.end();
            });
        let mut ended = Ok(());
        let finished = async {
            ended = served.into_future().await.map_err(io::Error::other);
            // It may have broken without being told to stop.
            stopped.cancel();
            listening.end();
            // As long as the program answers elsewhere too, they hear on.
            if self.listeners.have_stopped() {
                self.listeners.all_done().await;
            }
            self.places.all_done().await;
        };
        let too_late = async {
            stopped.cancelled().await;
            sleep(self.bounds.to_finish).await;
        };
        let in_time = tokio::select! {
            () = finished => true,
            () = too_late => false,
        };
        if in_time {
            return ended;
        }
        // Whoever only stays connected has nothing to finish.
        if self.places.are_taken() {
            warn!("calls did not finish in time");
        }
        if self.listeners.have_stopped() && self.listeners.are_at_work() {
            warn!("listeners did not finish in time");
        }
        ended
    }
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
