//! How a program answers, until it is told to stop.

use std::{future, io, time::Duration};

use axum::middleware;
use tokio::{net::TcpListener, time::timeout};
use tracing::{info, warn};

use crate::{Program, connections::Connections, moves::seen};

/// How long an answer may take when whoever calls does not say it.
pub(crate) const USUALLY: Duration = Duration::from_secs(30);

/// How long it may take, whatever they say.
pub(crate) const AT_MOST: Duration = Duration::from_secs(60);

/// How long a connection stays on which nothing moves. A client that keeps connections for later calls
/// gives them up before this.
pub(crate) const IDLE: Duration = Duration::from_secs(100);

/// How long the calls that have begun may still take when the program stops.
const TO_FINISH: Duration = Duration::from_secs(20);

impl Program {
    /// Answers with these routes, which [`Self::open`] gives, until the program is told to stop. The
    /// calls that have begun may then finish, also those whose callers have hung up. Nobody else is
    /// waited for: a connection without a call at work ends when nothing moves on it for a second.
    ///
    /// When the system gives no connection, such as when the program has too many open files, the log
    /// says so, one is closed as [`Self::with_connections_at_once`] has it, and the program tries again.
    ///
    /// # Errors
    ///
    /// When the listener has no address.
    pub async fn serve(
        &self,
        listener: TcpListener,
        routes: axum::Router,
        stop: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        info!(address = %listener.local_addr()?, "the program answers");
        let routes = routes.layer(middleware::from_fn(seen));
        let mut connections = Connections::new(self.connections, routes);
        tokio::select! {
            biased;
            () = stop => {}
            () = connections.take_all(&listener) => {}
        }
        info!("the program stops");
        drop(listener);
        let finished = async {
            connections.end().await;
            self.places.all_done().await;
        };
        if timeout(TO_FINISH, finished).await.is_err() {
            warn!("calls did not finish in time");
        }
        Ok(())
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
