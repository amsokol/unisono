//! The connections of callers. `axum::serve` would do most of this, but it lets a caller hold a
//! connection for as long as it likes, and nobody needs a token to open one.

use std::{
    io::{self, ErrorKind},
    pin::{Pin, pin},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    task::{Context, Poll},
    time::Duration,
};

use axum::Router;
use hyper::service::{Service, service_fn};
use hyper_util::{
    rt::{TokioExecutor, TokioIo, TokioTimer},
    server::conn::auto,
    service::TowerToHyperService,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::{Sleep, sleep},
};
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};
use tracing::warn;

/// What callers may do before anyone knows them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// The most connections at once; more wait to be taken.
    pub(crate) connections: usize,
    /// How long a caller may be silent: send no whole head of a call, or take nothing of its
    /// answer.
    pub(crate) silent_for: Duration,
    /// How long a connection that is no longer used may still take its last answer.
    pub(crate) last_answer: Duration,
    /// The same when the program was told to stop.
    pub(crate) at_the_end: Duration,
}

/// The connections need fewer open files than the 1024 that a program often gets.
/// The end comes sooner than the 10 seconds that many wait before they kill a program.
pub(crate) const LIMITS: Limits = Limits {
    connections: 1000,
    silent_for: Duration::from_secs(15),
    last_answer: Duration::from_mins(1),
    at_the_end: Duration::from_secs(2),
};

/// The most calls at once over one connection of HTTP/2.
const MOST_CALLS: u32 = 100;

/// The most bytes of the head of a call.
const LARGEST_HEAD: u16 = 32 * 1024;

/// The most bytes of bodies that a connection of HTTP/2 sends before anyone reads them, all its
/// calls together.
const AHEAD: u32 = 64 * 1024;

/// Takes connections until the program is told to stop, and then waits for the calls that have
/// begun.
pub(crate) async fn answer(
    listener: TcpListener,
    router: Router,
    limits: Limits,
    stop: &CancellationToken,
) {
    let (connections, places) = (
        TaskTracker::new(),
        Arc::new(Semaphore::new(limits.connections)),
    );
    loop {
        let next = async {
            let place = Arc::clone(&places).acquire_owned().await;
            (place, listener.accept().await)
        };
        let (place, connection) = tokio::select! {
            next = next => next,
            () = stop.cancelled() => break,
        };
        match connection {
            Ok((connection, _)) => {
                let talk = converse(connection, router.clone(), limits, stop.clone());
                connections.spawn(async move {
                    talk.await;
                    drop(place);
                });
            }
            // Mostly there are too many open files, and the next moment is soon enough to look
            // again.
            Err(error) => {
                warn!(%error, "a connection was not taken");
                sleep(Duration::from_millis(100)).await;
            }
        }
    }
    // From here on nobody reaches this program any more.
    drop(listener);
    connections.close();
    connections.wait().await;
}

/// The calls of one connection. Over HTTP/2 many are at work at once.
#[derive(Clone, Default)]
struct Calls {
    at_work: TaskTracker,
    begun: Arc<AtomicUsize>,
}

impl Calls {
    /// The call is at work until what this returns is dropped.
    fn begin(&self) -> TaskTrackerToken {
        self.begun.fetch_add(1, Relaxed);
        self.at_work.token()
    }

    /// Waits until no call has been at work for so long.
    async fn none_for(&self, time: Duration) {
        // Closed only means that the wait below may end. Calls still come.
        self.at_work.close();
        loop {
            self.at_work.wait().await;
            let begun = self.begun.load(Relaxed);
            sleep(time).await;
            if self.at_work.is_empty() && begun == self.begun.load(Relaxed) {
                break;
            }
        }
    }
}

/// Answers the calls of one connection. The first bytes say whether the caller speaks HTTP/1.1 or
/// HTTP/2. There is no TLS here that could say so: it ends before the program.
async fn converse(connection: TcpStream, router: Router, limits: Limits, stop: CancellationToken) {
    // An answer is sent at once, not when there is more to send with it.
    let _ = connection.set_nodelay(true);
    let (router, calls) = (TowerToHyperService::new(router), Calls::default());
    let service = service_fn(|call| {
        let (answer, begun) = (router.call(call), calls.begin());
        async move {
            let answer = answer.await;
            drop(begun);
            answer
        }
    });
    let mut http = auto::Builder::new(TokioExecutor::new());
    http.http1()
        .timer(TokioTimer::new())
        .header_read_timeout(limits.silent_for)
        .max_buf_size(LARGEST_HEAD.into());
    http.http2()
        .timer(TokioTimer::new())
        .keep_alive_interval(limits.silent_for)
        .keep_alive_timeout(limits.silent_for)
        .max_concurrent_streams(MOST_CALLS)
        .max_header_list_size(LARGEST_HEAD.into())
        .initial_stream_window_size(AHEAD)
        .initial_connection_window_size(AHEAD);
    let connection = TokioIo::new(Impatient {
        connection,
        silent_for: limits.silent_for,
        waits: None,
    });
    let mut talk = pin!(http.serve_connection(connection, service));
    // An error here means that the caller went away or did not speak HTTP. The log has a line for
    // every call anyway.
    let last_answer = tokio::select! {
        _ = talk.as_mut() => return,
        () = stop.cancelled() => limits.at_the_end,
        () = calls.none_for(limits.silent_for) => limits.last_answer,
    };
    talk.as_mut().graceful_shutdown();
    tokio::select! {
        _ = talk => {}
        () = calls.none_for(last_answer) => {}
    }
}

/// A connection that breaks when the caller takes nothing of what is sent to it.
struct Impatient {
    connection: TcpStream,
    silent_for: Duration,
    /// How long it still waits for the caller. `None` as long as the caller takes everything.
    waits: Option<Pin<Box<Sleep>>>,
}

impl Impatient {
    fn sent<T>(
        &mut self,
        sent: Poll<io::Result<T>>,
        context: &mut Context<'_>,
    ) -> Poll<io::Result<T>> {
        if sent.is_ready() {
            self.waits = None;
            return sent;
        }
        let waits = self
            .waits
            .get_or_insert_with(|| Box::pin(sleep(self.silent_for)));
        waits
            .as_mut()
            .poll(context)
            .map(|()| Err(ErrorKind::TimedOut.into()))
    }
}

impl AsyncRead for Impatient {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.connection).poll_read(context, buffer)
    }
}

impl AsyncWrite for Impatient {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let sent = Pin::new(&mut self.connection).poll_write(context, bytes);
        self.sent(sent, context)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let sent = Pin::new(&mut self.connection).poll_flush(context);
        self.sent(sent, context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let sent = Pin::new(&mut self.connection).poll_shutdown(context);
        self.sent(sent, context)
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use reqwest::{Client, StatusCode, Version};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpSocket,
        task::{JoinHandle, JoinSet},
        time::{Instant, pause, resume, timeout},
    };

    use super::*;

    /// What a caller sends who then says nothing more.
    const HALF_A_HEAD: &str = "GET /health/live HTTP/1.1\r\nhost: x\r\n";

    /// How a caller begins who speaks HTTP/2: a greeting and its settings, which change nothing.
    const HTTP_2: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0";

    /// Then it takes answers of no more than 0 bytes and asks for `/health/live`.
    const TAKES_NOTHING: &[u8] = b"\0\0\x06\x04\0\0\0\0\0\0\x04\0\0\0\0\
        \0\0\x13\x01\x05\0\0\0\x01\x82\x86\x04\x0c/health/live\x41\x01x";

    /// A program that says "yes" to every call, and to `/slowly` after a while.
    struct Program {
        address: SocketAddr,
        stop: CancellationToken,
        ends: JoinHandle<()>,
    }

    impl Program {
        async fn start(limits: Limits) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let slowly = async || {
                sleep(Duration::from_secs(1)).await;
                "yes"
            };
            let router = Router::new()
                .route("/slowly", axum::routing::get(slowly))
                .fallback(async || "yes");
            let stop = CancellationToken::new();
            let ends = tokio::spawn({
                let stop = stop.clone();
                async move { answer(listener, router, limits, &stop).await }
            });
            Self {
                address,
                stop,
                ends,
            }
        }

        async fn connect(&self) -> TcpStream {
            TcpStream::connect(self.address).await.unwrap()
        }

        /// Says this over a connection of its own and returns all that comes back until the
        /// other side closes it.
        async fn say(&self, text: &str) -> String {
            let mut connection = self.connect().await;
            connection.write_all(text.as_bytes()).await.unwrap();
            let mut answer = String::new();
            let read = connection.read_to_string(&mut answer);
            let closed = timeout(Duration::from_mins(1), read).await;
            closed.expect("the program closes it").unwrap();
            answer
        }

        /// Asks again and again and reads no answer, until nothing more can be sent.
        async fn read_nothing(&self) -> TcpStream {
            let socket = TcpSocket::new_v4().unwrap();
            socket.set_recv_buffer_size(4096).unwrap();
            let mut connection = socket.connect(self.address).await.unwrap();
            let call = format!("{HALF_A_HEAD}x: {}\r\n\r\n", "x".repeat(8000));
            let moment = Duration::from_millis(300);
            while let Ok(sent) = timeout(moment, connection.write_all(call.as_bytes())).await {
                sent.unwrap();
            }
            connection
        }

        /// How long it takes to stop.
        async fn stop(self) -> Duration {
            let begun = Instant::now();
            self.stop.cancel();
            self.ends.await.unwrap();
            begun.elapsed()
        }
    }

    /// Both protocols come to the same address. Over HTTP/2 a hundred calls go side by side
    /// through one connection.
    #[tokio::test]
    async fn a_client_may_speak_http_2() {
        let program = Program::start(LIMITS).await;
        let address = |path: &str| format!("http://{}{path}", program.address);
        let client = Client::builder().http2_prior_knowledge().build().unwrap();
        let mut waiting = JoinSet::new();
        for _ in 0..99 {
            waiting.spawn(client.get(address("/slowly")).send());
        }
        sleep(Duration::from_millis(200)).await;
        // Larger than what may be sent before anyone reads it.
        let large = client.post(address("/")).body("x".repeat(1_000_000));
        let answer = large.send().await.unwrap();
        let said = (answer.version(), answer.status());
        assert_eq!(said, (Version::HTTP_2, StatusCode::OK));
        assert!(waiting.try_join_next().is_none(), "the others still wait");
        while let Some(answer) = waiting.join_next().await {
            assert_eq!(answer.unwrap().unwrap().status(), 200);
        }
        let huge = client.get(address("/")).header("x", "x".repeat(100_000));
        let huge = huge.send().await;
        assert!(huge.is_err() || huge.unwrap().status() == 431);
    }

    /// Such connections would use up the open files of the program, and nobody needs a token
    /// to open them. The time is real: one that jumps on when nobody has anything to do does not
    /// wait for what is still on its way through the system.
    #[tokio::test]
    async fn a_connection_that_says_nothing_more_is_closed() {
        let limits = Limits {
            silent_for: Duration::from_millis(200),
            ..LIMITS
        };
        let program = Program::start(limits).await;
        for text in ["", "G", HALF_A_HEAD] {
            let answer = program.say(text).await;
            assert!(!answer.contains(" 200 "), "{text:?}: {answer}");
        }
        let answer = program.say(&format!("{HALF_A_HEAD}\r\n")).await;
        let good = answer.starts_with("HTTP/1.1 200 ");
        assert!(good, "the control, closed after its answer: {answer}");
    }

    /// Answers whether the caller is still there, as every client of HTTP/2 does by itself,
    /// until the program closes the connection.
    async fn stay(connection: &mut TcpStream) {
        let mut head = [0; 9];
        while connection.read_exact(&mut head).await.is_ok() {
            let [_, size @ .., kind, flags, _, _, _, _] = head;
            let mut text = vec![0; u16::from_be_bytes(size).into()];
            connection.read_exact(&mut text).await.unwrap();
            if (kind, flags) == (6, 0) {
                head[4] = 1;
                let echo = [&head[..], &text].concat();
                connection.write_all(&echo).await.unwrap();
            }
        }
    }

    /// The same over HTTP/2, where a client also says how much of an answer it is ready to
    /// take: here nothing.
    #[tokio::test]
    async fn a_silent_connection_of_http_2_is_closed_too() {
        let short = Duration::from_millis(200);
        let limits = Limits {
            silent_for: short,
            last_answer: short * 2,
            ..LIMITS
        };
        let program = Program::start(limits).await;
        for bytes in [HTTP_2, &[HTTP_2, TAKES_NOTHING].concat()] {
            let mut connection = program.connect().await;
            connection.write_all(bytes).await.unwrap();
            let begun = Instant::now();
            let closed = timeout(short * 25, stay(&mut connection)).await;
            closed.expect("the program closes the connection");
            assert!(begun.elapsed() >= short, "the control: not at once");
        }
    }

    /// Only silence ends a connection, not its age.
    #[tokio::test]
    async fn a_connection_in_use_is_not_closed() {
        let second = Duration::from_secs(1);
        let limits = Limits {
            silent_for: second,
            last_answer: Duration::ZERO,
            ..LIMITS
        };
        let program = Program::start(limits).await;
        let mut connection = program.connect().await;
        let call = format!("{HALF_A_HEAD}\r\n");
        for _ in 0..8 {
            connection.write_all(call.as_bytes()).await.unwrap();
            let mut answer = Vec::new();
            while !answer.ends_with(b"yes") {
                let read = connection.read_buf(&mut answer).await.unwrap();
                assert_ne!(read, 0, "the program closed the connection");
            }
            sleep(second / 4).await;
        }
    }

    /// Whoever takes no answers holds a connection like one that says nothing. Here the time is
    /// real, because the buffers of the system fill in their own.
    #[tokio::test]
    async fn a_caller_that_does_not_read_is_not_waited_for() {
        let program = Program::start(LIMITS).await;
        let mut connection = program.read_nothing().await;
        pause();
        sleep(Duration::from_secs(20)).await;
        resume();
        let closed = async {
            while connection.write_all(b"x").await.is_ok() {
                sleep(Duration::from_millis(10)).await;
            }
        };
        let closed = timeout(Duration::from_secs(5), closed).await;
        closed.expect("the program closed the connection");
    }

    /// Nobody needs a token for any of these. Whoever stops a program often waits no longer
    /// than 10 seconds.
    #[tokio::test]
    async fn strangers_do_not_hold_up_the_end() {
        let program = Program::start(LIMITS).await;
        let mut connections = vec![program.read_nothing().await];
        let both = [HTTP_2, TAKES_NOTHING].concat();
        for bytes in [b"", b"G".as_slice(), HALF_A_HEAD.as_bytes(), HTTP_2, &both] {
            let mut connection = program.connect().await;
            connection.write_all(bytes).await.unwrap();
            connections.push(connection);
        }
        sleep(Duration::from_millis(100)).await;
        let took = program.stop().await;
        assert!(took < Duration::from_secs(4), "it took {took:?}");
    }

    /// A client keeps its connection for the next call. It is told at once that there will be
    /// none.
    #[tokio::test]
    async fn a_connection_without_a_call_does_not_hold_up_the_end() {
        let program = Program::start(LIMITS).await;
        let mut connection = program.connect().await;
        let call = format!("{HALF_A_HEAD}\r\n");
        connection.write_all(call.as_bytes()).await.unwrap();
        let mut begin = [0; 12];
        connection.read_exact(&mut begin).await.unwrap();
        assert_eq!(&begin, b"HTTP/1.1 200");
        let took = program.stop().await;
        assert!(took < Duration::from_secs(1), "it took {took:?}");
    }

    /// Otherwise the program runs out of open files, and then it reaches nobody any more.
    #[tokio::test]
    async fn more_connections_than_allowed_wait_for_a_place() {
        let limits = Limits {
            connections: 1,
            ..LIMITS
        };
        let program = Program::start(limits).await;
        let first = program.connect().await;
        sleep(Duration::from_millis(100)).await;

        let mut second = program.connect().await;
        let call = format!("{HALF_A_HEAD}\r\n");
        second.write_all(call.as_bytes()).await.unwrap();
        let mut begin = [0; 12];
        let early = timeout(Duration::from_millis(300), second.read_exact(&mut begin)).await;
        assert!(early.is_err(), "there is one place");
        drop(first);
        let later = timeout(Duration::from_secs(5), second.read_exact(&mut begin)).await;
        later.expect("its turn has come").unwrap();
        assert_eq!(&begin, b"HTTP/1.1 200");
    }

    /// Otherwise strangers fill the memory with heads that never end.
    #[tokio::test]
    async fn a_head_that_does_not_end_is_refused() {
        let program = Program::start(LIMITS).await;
        // Not a byte more: when a program closes a connection with something in it that it has
        // not read, some systems throw the answer away.
        let long = format!("{HALF_A_HEAD}x: ");
        let long = format!("{long:x<0$}", usize::from(LARGEST_HEAD));
        let answer = program.say(&long).await;
        assert!(answer.starts_with("HTTP/1.1 431 "), "{answer}");
    }
}
