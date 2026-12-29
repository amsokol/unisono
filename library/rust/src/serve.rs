//! How a program answers, until it is told to stop.

use std::{
    future::{self, IntoFuture as _},
    io,
    time::Duration,
};

use connectrpc::server::ConnectionConfig;
use tokio::{net::TcpListener, sync::watch};
use tracing::{info, warn};

use crate::Program;

/// How long an answer may take when whoever calls does not say it.
pub(crate) const USUALLY: Duration = Duration::from_secs(30);

/// How long it may take, whatever they say.
pub(crate) const AT_MOST: Duration = Duration::from_secs(60);

/// A client that keeps connections for later calls gives them up before this.
const IDLE: Duration = Duration::from_secs(100);

/// How long the calls that have begun may still take when the program stops.
const TO_FINISH: Duration = Duration::from_secs(20);

impl Program {
    /// Answers with these routes, which [`Self::open`] gives, until the program is told to stop. The
    /// calls that have begun may then finish, also those whose callers have hung up.
    ///
    /// # Errors
    ///
    /// When the system gives no connections any more.
    pub async fn serve(
        &self,
        listener: TcpListener,
        routes: axum::Router,
        stop: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        info!(address = %listener.local_addr()?, "the program answers");
        let connections = ConnectionConfig::new()
            .with_header_read_timeout(IDLE)
            .with_max_connection_idle(IDLE)
            .with_http2_keepalive_interval(Duration::from_secs(30));
        let (told, mut hears) = watch::channel(false);
        let served = connectrpc::axum::serve(listener, routes)
            .with_connection_config(connections)
            .with_graceful_shutdown(async move {
                stop.await;
                info!("the program stops");
                let _ = told.send(true);
            });
        let finished = async {
            let served = served.into_future().await.map_err(io::Error::other);
            self.places.all_done().await;
            served
        };
        let too_late = async {
            // The other end is only gone when `served` has ended by itself.
            if hears.wait_for(|told| *told).await.is_err() {
                future::pending::<()>().await;
            }
            tokio::time::sleep(TO_FINISH).await;
        };
        tokio::select! {
            ended = finished => ended,
            () = too_late => {
                warn!("calls did not finish in time");
                Ok(())
            }
        }
    }
}

/// Waits until the system or a person at the keyboard tells the program to stop.
pub async fn told_to_stop() {
    let keyboard = async {
        // Without it there is nothing to wait for on this way.
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let system = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut told) => {
                told.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let system = std::future::pending::<()>();
    tokio::select! {
        () = keyboard => {}
        () = system => {}
    }
}
