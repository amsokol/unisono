//! The connections of a program: how many there may be, and which of them goes when one more comes.

use std::{collections::HashMap, future, io, net::SocketAddr, sync::Arc, time::Duration};

use connectrpc::server::{ConnectionConfig, ConnectionInfo, serve_connection};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Notify,
    task::{Id, JoinError, JoinSet},
    time::{Instant, sleep, sleep_until},
};
use tokio_util::{
    io::{InspectReader, InspectWriter},
    sync::CancellationToken,
};
use tracing::warn;

use crate::{
    bounds::Bounds,
    moves::{JUST_COMING, Moves},
};

pub(crate) struct Connections {
    /// How many may stay. While some of them go there may be a tenth more, so that the next one does
    /// not wait for them.
    most: usize,
    /// How long nothing may move on one of them.
    to_rest: Duration,
    routes: axum::Router,
    /// All that are there, also those that go.
    tasks: JoinSet<()>,
    /// Those that have not been told to go, and what tells them.
    stay: HashMap<Id, (Moves, CancellationToken)>,
    /// Tells that on one of them no call is at work any more.
    quiet: Arc<Notify>,
    stopped: CancellationToken,
    too_many: Seldom,
    none_given: Seldom,
}

impl Connections {
    pub(crate) fn new(bounds: &Bounds, routes: axum::Router) -> Self {
        Self {
            most: bounds.connections,
            to_rest: bounds.to_rest,
            routes,
            tasks: JoinSet::new(),
            stay: HashMap::new(),
            quiet: Arc::default(),
            stopped: CancellationToken::new(),
            too_many: Seldom::default(),
            none_given: Seldom::default(),
        }
    }

    /// Takes one after the other, and has no end. The next one waits until there is room for it.
    pub(crate) async fn take_all(&mut self, listener: &TcpListener) {
        loop {
            let (stream, address) = self.next(listener).await;
            self.make_room().await;
            let moves = Moves::new(Arc::clone(&self.quiet), self.to_rest);
            let goes = self.stopped.child_token();
            let told = (goes.clone(), self.stopped.clone());
            let answers = answer(stream, address, self.routes.clone(), moves.clone(), told);
            let task = self.tasks.spawn(answers);
            self.stay.insert(task.id(), (moves, goes));
        }
    }

    /// The program stops, and none is taken any more. Ends when the last of them has ended.
    pub(crate) async fn end(&mut self) {
        self.stopped.cancel();
        while self.tasks.join_next().await.is_some() {}
    }

    /// Whether there is a call on one of them that the program has not done with.
    pub(crate) fn have_calls(&self) -> bool {
        self.stay.values().any(|(moves, _)| moves.has_calls())
    }

    /// The next one that comes.
    async fn next(&mut self, listener: &TcpListener) -> (TcpStream, SocketAddr) {
        let mut again = false;
        loop {
            let error = tokio::select! {
                () = self.one_ends() => continue,
                connection = listener.accept() => match connection {
                    Ok(connection) => return connection,
                    Err(error) => error,
                },
            };
            // Whoever wanted this one has left already, and the next one may be there.
            if matches!(
                error.kind(),
                io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::Interrupted
            ) {
                continue;
            }
            if self.none_given.is_due() {
                warn!(%error, "the system gives no connection, and the program tries again");
            }
            // Each connection is a file. When that does not help, others use them up.
            let goes = !again && lacks_files(&error) && self.one_goes();
            tokio::select! {
                () = self.one_ends(), if goes => {}
                () = sleep(Duration::from_secs(1)) => {}
            }
            again = !again;
        }
    }

    /// Ends when there may be one more, for which another one may have to go.
    async fn make_room(&mut self) {
        // One that has ended takes no room, also when nobody has looked yet.
        while let Some(ended) = self.tasks.try_join_next_with_id() {
            self.forget(ended);
        }
        loop {
            let is_full = self.stay.len() >= self.most;
            if is_full && self.too_many.is_due() {
                let most = self.most;
                warn!(
                    most,
                    "there are as many connections as may be, and more come"
                );
            }
            if is_full && self.one_goes() {
                continue;
            }
            if !is_full && self.tasks.len() < self.most + self.most.div_ceil(10) {
                return;
            }
            let quiet = Arc::clone(&self.quiet);
            tokio::select! {
                () = self.one_ends() => {}
                () = quiet.notified() => {}
            }
        }
    }

    /// Tells one to go, and says whether there was one without a call at work.
    fn one_goes(&mut self) -> bool {
        let turns = self.stay.iter();
        let turns = turns.filter_map(|(id, (moves, _))| Some((moves.turn()?, *id)));
        let first = turns.min_by_key(|(turn, _)| *turn);
        let goes = first.and_then(|(_, id)| self.stay.remove(&id));
        if let Some((_, goes)) = &goes {
            goes.cancel();
        }
        goes.is_some()
    }

    /// Ends when a connection has ended, and never when there is none.
    async fn one_ends(&mut self) {
        match self.tasks.join_next_with_id().await {
            Some(ended) => self.forget(ended),
            None => future::pending().await,
        }
    }

    /// How it has ended is of interest to nobody: connect-rust answers for a panic.
    fn forget(&mut self, ended: Result<(Id, ()), JoinError>) {
        let id = ended.map_or_else(|error| error.id(), |(id, ())| id);
        self.stay.remove(&id);
    }
}

/// Whether the program, or the whole system, has as many open files as it may.
fn lacks_files(error: &io::Error) -> bool {
    // The standard library has no name for it.
    const NUMBERS: &[i32] = if cfg!(windows) { &[10024] } else { &[23, 24] };
    let number = error.raw_os_error();
    number.is_some_and(|number| NUMBERS.contains(&number))
}

/// Lets a line into the log once a minute, so that nobody can fill it by coming.
#[derive(Default)]
struct Seldom(Option<Instant>);

impl Seldom {
    fn is_due(&mut self) -> bool {
        let last = self.0.map(|last| last.elapsed());
        let is_due = last.is_none_or(|last| last >= Duration::from_mins(1));
        if is_due {
            self.0 = Some(Instant::now());
        }
        is_due
    }
}

/// Answers all that comes over one connection, until it ends or is let go.
async fn answer(
    stream: TcpStream,
    address: SocketAddr,
    routes: axum::Router,
    moves: Moves,
    (goes, stopped): (CancellationToken, CancellationToken),
) {
    // Otherwise the small frames of HTTP/2 wait for each other. Without it all works, but later.
    let _ = stream.set_nodelay(true);
    let settings = ConnectionConfig::new()
        .with_header_read_timeout(moves.to_rest)
        .with_max_connection_idle(moves.to_rest)
        .with_http2_keepalive_interval(Duration::from_secs(30));
    let mut known = ConnectionInfo::new().with_peer_addr(address);
    known.extensions_mut().insert(moves.clone());
    let (hears, sees) = (moves.clone(), moves.clone());
    let stream = InspectReader::new(stream, move |said: &[u8]| {
        if !said.is_empty() {
            hears.heard();
        }
    });
    let stream = InspectWriter::new(stream, move |_: &[u8]| sees.sent());
    let (begun, go) = (Instant::now(), goes.clone());
    let told = async move {
        go.cancelled().await;
        // Before the first call connect-rust would end it at once, and not look whether one is there.
        sleep_until(begun + JUST_COMING).await;
    };
    tokio::select! {
        // connect-rust says over HTTP/2 that no more calls are taken, before the connection ends.
        biased;
        _ = serve_connection(stream, known, routes, settings, told) => {}
        () = moves.stand_still(&goes, &stopped) => {}
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use tokio::{
        net::{TcpListener, TcpStream},
        time::timeout,
    };
    use tokio_util::sync::CancellationToken;

    use super::{Connections, answer};
    use crate::{Program, bounds::Bounds, moves::Moves};

    /// They have some time for it, and others come faster than that.
    #[tokio::test]
    async fn no_more_than_a_tenth_go_at_the_same_time() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut there = Vec::new();
        for _ in 0..40 {
            there.push(TcpStream::connect(address).await.unwrap());
        }
        let bounds = Bounds {
            connections: 20,
            ..Bounds::default()
        };
        let mut connections = Connections::new(&bounds, axum::Router::new());
        let takes = connections.take_all(&listener);
        assert!(timeout(Duration::from_millis(50), takes).await.is_err());
        assert_eq!(connections.tasks.len(), 22);
    }

    /// connect-rust panics when it is told such a time, and only somebody who comes would see it.
    #[tokio::test]
    async fn a_program_whose_connections_may_not_rest_does_not_break() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let program = Program::new("test", "0.0.0", &[], Vec::new()).unwrap();
        let bounds = program.with_time_to_rest(Duration::ZERO).bounds;
        let _there = TcpStream::connect(listener.local_addr().unwrap()).await;
        let (stream, address) = listener.accept().await.unwrap();
        let moves = Moves::new(Arc::default(), bounds.to_rest);
        let told = (CancellationToken::new(), CancellationToken::new());
        let answers = answer(stream, address, axum::Router::new(), moves, told);
        let ended = timeout(Duration::from_secs(5), tokio::spawn(answers)).await;
        ended.expect("it is let go").expect("no panic");
    }
}
