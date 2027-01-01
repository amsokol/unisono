//! The way of the loans to the books goes through a proxy, which takes TLS away and sees in which
//! version of HTTP they speak.

use std::{
    future::pending,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use rustls::{
    ServerConfig,
    crypto::aws_lc_rs::default_provider,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _},
};
use serde_json::json;
use tokio::{
    io::{
        AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, copy, copy_bidirectional,
        sink,
    },
    join,
    net::{TcpListener, TcpSocket, TcpStream},
    sync::Notify,
    task::JoinHandle,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

use crate::{
    LEND_BOOK, NOVEL,
    programs::{Form, Library},
};

/// The certificate for 127.0.0.1 and its key, which is no secret. It is good until 2126, for whoever
/// trusts the one in `root.pem`, whose key is thrown away. New ones come from `openssl req -x509`,
/// with `basicConstraints=critical,CA:true` for the root, and with `-CA`, `-CAkey` and
/// `subjectAltName=IP:127.0.0.1` for this one.
const CERTIFICATE: &str = include_str!("tls/books.pem");

/// The file with the certificates that are good, for a system that takes it from the environment.
const TRUSTED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../tests/outside/tls/root.pem"
);

/// What stands before a program.
struct Proxy {
    address: SocketAddr,
    /// The version of HTTP on each connection, as TLS names it.
    spoken: Arc<Mutex<Vec<String>>>,
    /// From then on nothing comes through the connections that are there.
    silence: Arc<Notify>,
    answers: JoinHandle<()>,
}

impl Proxy {
    /// One that takes the TLS away, and says which of these versions of HTTP the program speaks.
    async fn before(program: &str, versions: &[&str]) -> Self {
        let pem = CERTIFICATE.replace("TESTING KEY", "PRIVATE KEY");
        let certificate = CertificateDer::from_pem_slice(pem.as_bytes()).unwrap();
        let key = PrivateKeyDer::from_pem_slice(pem.as_bytes()).unwrap();
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider()));
        let config = config.with_safe_default_protocol_versions().unwrap();
        let config = config.with_no_client_auth();
        let mut config = config.with_single_cert(vec![certificate], key).unwrap();
        config.alpn_protocols = versions.iter().map(|one| one.as_bytes().to_vec()).collect();
        Self::of(program, Some(TlsAcceptor::from(Arc::new(config)))).await
    }

    /// One without TLS, where nobody names a version.
    async fn plain(program: &str) -> Self {
        Self::of(program, None).await
    }

    async fn of(program: &str, takes: Option<TlsAcceptor>) -> Self {
        let behind = program.strip_prefix("http://").unwrap().to_owned();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let spoken = Arc::default();
        let notes: Arc<Mutex<Vec<String>>> = Arc::clone(&spoken);
        let silence: Arc<Notify> = Arc::default();
        let falls_silent = Arc::clone(&silence);
        let answers = tokio::spawn(async move {
            loop {
                let (caller, _) = listener.accept().await.unwrap();
                let (takes, behind) = (takes.clone(), behind.clone());
                let (notes, falls_silent) = (Arc::clone(&notes), Arc::clone(&falls_silent));
                tokio::spawn(async move {
                    let Some(takes) = takes else {
                        // So begins HTTP/2, and no request of HTTP/1.1.
                        let mut first = [0; 3];
                        while caller.peek(&mut first).await.unwrap() < first.len() {}
                        let speaks = if &first == b"PRI" { "h2" } else { "http/1.1" };
                        notes.lock().unwrap().push(speaks.to_owned());
                        return pass(caller, &behind, &falls_silent).await;
                    };
                    // It fails when the caller does not trust the certificate.
                    let Ok(caller) = takes.accept(caller).await else {
                        return;
                    };
                    // Who names no version speaks the one that was there before TLS could name it.
                    let agreed = caller.get_ref().1.alpn_protocol().unwrap_or(b"http/1.1");
                    let agreed = String::from_utf8_lossy(agreed).into_owned();
                    notes.lock().unwrap().push(agreed);
                    pass(caller, &behind, &falls_silent).await;
                });
            }
        });
        Self {
            address,
            spoken,
            silence,
            answers,
        }
    }

    fn spoken(&self) -> Vec<String> {
        self.spoken.lock().unwrap().clone()
    }
}

/// Gives on what both say, until it is told to fall silent.
async fn pass(
    mut caller: impl AsyncRead + AsyncWrite + Unpin,
    program: &str,
    falls_silent: &Notify,
) {
    let mut program = TcpStream::connect(program).await.unwrap();
    tokio::select! {
        // How they part is their affair.
        _ = copy_bidirectional(&mut caller, &mut program) => {}
        () = falls_silent.notified() => pending().await,
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.answers.abort();
    }
}

/// Other systems take the certificates from where a test cannot put one.
#[cfg_attr(not(target_os = "linux"), ignore = "it does not take the file")]
#[tokio::test]
async fn a_neighbour_is_called_over_tls() {
    for form in [Form::Apart, Form::ApartOver("mcp")] {
        // Over HTTP/2 a call might wait for one that is slow, and over HTTP/1.1 none does.
        for versions in [&["h2", "http/1.1"][..], &["http/1.1"], &[]] {
            let mut library = Library::open(form).await;
            let proxy = Proxy::before(&library.books, versions).await;
            let books = format!("https://{}", proxy.address);
            library.call_the_books_at(&books, Some(TRUSTED)).await;
            let (anna, novel) = (library.token("anna"), json!({ "bookId": NOVEL }));
            for _ in 0..3 {
                library.call(LEND_BOOK, Some(&anna), &novel).await.good();
            }
            assert_eq!(library.times("COPY_TAKEN"), 3, "{form:?}");
            assert_eq!(
                proxy.spoken(),
                ["http/1.1"],
                "{form:?}: one connection for all"
            );
        }
    }
}

/// Without TLS nobody can agree on a version, and it is that of the caller.
#[tokio::test]
async fn a_neighbour_is_called_over_what_the_program_chooses() {
    for (form, chosen) in [
        (Form::Apart, "http/1.1"),
        (Form::ApartOver("http1"), "http/1.1"),
        (Form::ApartOver("http2"), "h2"),
        (Form::ApartOver("grpc"), "h2"),
        (Form::ApartOver("mcp"), "http/1.1"),
    ] {
        let mut library = Library::open(form).await;
        let proxy = Proxy::plain(&library.books).await;
        let books = format!("http://{}", proxy.address);
        library.call_the_books_at(&books, None).await;
        let (anna, novel) = (library.token("anna"), json!({ "bookId": NOVEL }));
        for _ in 0..3 {
            library.call(LEND_BOOK, Some(&anna), &novel).await.good();
        }
        assert_eq!(proxy.spoken(), [chosen], "{form:?}: one connection for all");
    }
}

/// With TLS the other side takes one of those that the caller names, and no other one is tried.
#[cfg_attr(not(target_os = "linux"), ignore = "it does not take the file")]
#[tokio::test]
async fn a_neighbour_is_called_over_tls_over_what_the_program_chooses() {
    for (way, chosen) in [("http1", "http/1.1"), ("http2", "h2"), ("grpc", "h2")] {
        let mut library = Library::open(Form::ApartOver(way)).await;
        let (anna, novel) = (library.token("anna"), json!({ "bookId": NOVEL }));
        let proxy = Proxy::before(&library.books, &["h2", "http/1.1"]).await;
        let books = format!("https://{}", proxy.address);
        library.call_the_books_at(&books, Some(TRUSTED)).await;
        library.call(LEND_BOOK, Some(&anna), &novel).await.good();
        assert_eq!(proxy.spoken(), [chosen], "{way}");
        if chosen == "http/1.1" {
            continue;
        }
        // The other side speaks only this one, or does not say what it speaks.
        for versions in [&["http/1.1"][..], &[]] {
            let proxy = Proxy::before(&library.books, versions).await;
            let books = proxy.address.to_string();
            let there = format!("https://{books}");
            library.call_the_books_at(&there, Some(TRUSTED)).await;
            let refused = library.call(LEND_BOOK, Some(&anna), &novel).await;
            let which = format!("{way} {versions:?}");
            assert_eq!(refused.refusal(), (503, "unavailable"), "{which}");
            assert_eq!(library.times("COPY_TAKEN"), 1, "{which}");
            why_unreached(&library, &books);
        }
    }
}

/// As when a machine is switched off. The calls on a connection of HTTP/2 would wait on it until the
/// system gives it up, after minutes.
#[tokio::test]
async fn a_connection_that_has_died_without_a_word_is_given_up() {
    let mut library = Library::open(Form::ApartOver("http2")).await;
    let proxy = Proxy::plain(&library.books).await;
    let books = format!("http://{}", proxy.address);
    library.call_the_books_at(&books, None).await;
    let (anna, novel) = (library.token("anna"), json!({ "bookId": NOVEL }));
    library.call(LEND_BOOK, Some(&anna), &novel).await.good();
    proxy.silence.notify_waiters();
    // Sooner than the time of a call is over, which is 30 seconds.
    let lost = library.call(LEND_BOOK, Some(&anna), &novel).await;
    assert_eq!(lost.refusal(), (503, "unavailable"));
    library.call(LEND_BOOK, Some(&anna), &novel).await.good();
    assert_eq!(proxy.spoken().len(), 2);
}

#[tokio::test]
async fn a_neighbour_that_the_system_does_not_trust_is_not_called() {
    let elsewhere = ["127.0.0.1", "localhost"];
    for form in [Form::Apart, Form::ApartOver("mcp")] {
        // The system knows nothing of the certificate, or it knows it, but not for this name.
        for (host, trusted) in elsewhere.into_iter().zip([None, Some(TRUSTED)]) {
            let mut library = Library::open(form).await;
            let proxy = Proxy::before(&library.books, &["h2", "http/1.1"]).await;
            let books = format!("{host}:{}", proxy.address.port());
            let there = format!("https://{books}");
            library.call_the_books_at(&there, trusted).await;
            let (anna, novel) = (library.token("anna"), json!({ "bookId": NOVEL }));
            let refused = library.call(LEND_BOOK, Some(&anna), &novel).await;
            assert_eq!(refused.refusal(), (503, "unavailable"), "{form:?} {host}");
            assert_eq!(library.times("COPY_TAKEN"), 0, "{form:?} {host}");
            assert!(proxy.spoken().is_empty(), "{form:?} {host}");
            // Whoever runs the program reads why.
            let why = why_unreached(&library, &books);
            assert!(why.contains("certificate"), "{form:?} {host}: {why}");
        }
    }
}

/// The line of the log that says why the books at this address could not be asked.
fn why_unreached(library: &Library, books: &str) -> String {
    let log = library.log("loans");
    let mut lines = log.lines();
    let why = lines.find(|line| line.contains("gave on an error of a neighbour"));
    let why = why.filter(|line| {
        let (at, why) = line.split_once(" why=").unwrap_or_default();
        let at = at.rsplit_once(" at=").unwrap_or_default().1;
        at.contains(books) && !why.is_empty()
    });
    why.unwrap_or_else(|| panic!("{log}")).to_owned()
}

/// Somebody who answers this to the first thing that a caller says, or nothing, and leaves the
/// connection open.
async fn listening(answers: Option<&'static str>) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut caller, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                if let Some(answers) = answers {
                    caller.read_buf(&mut Vec::new()).await.unwrap();
                    caller.write_all(answers.as_bytes()).await.unwrap();
                }
                let _: u64 = copy(&mut caller, &mut sink()).await.unwrap_or_default();
                pending::<()>().await;
            });
        }
    });
    address
}

/// Whoever calls has a minute, and would else hear of it only then, and the log say nothing.
#[tokio::test]
async fn a_neighbour_that_gives_no_sign_is_given_up_soon() {
    let address = listening(None).await;
    let asks = async |form| {
        let mut library = Library::open(form).await;
        let there = format!("https://{address}");
        library.call_the_books_at(&there, None).await;
        let (anna, novel) = (library.token("anna"), json!({ "bookId": NOVEL }));
        let begun = Instant::now();
        let lost = library.call(LEND_BOOK, Some(&anna), &novel).await;
        assert_eq!(lost.refusal(), (503, "unavailable"), "{form:?}");
        assert!(begun.elapsed() < Duration::from_secs(15), "{form:?}");
        why_unreached(&library, &address.to_string());
    };
    join!(asks(Form::Apart), asks(Form::ApartOver("mcp")));
}

/// As behind a firewall that says nothing. How many may wait to be taken is for the system to say,
/// and only Linux says nothing to one more.
#[cfg_attr(not(target_os = "linux"), ignore = "it refuses them")]
#[tokio::test]
async fn a_neighbour_that_cannot_be_reached_is_given_up_soon() {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let full = socket.listen(1).unwrap();
    let address = full.local_addr().unwrap();
    let mut wait = Vec::new();
    while let Ok(one) = timeout(Duration::from_millis(300), TcpStream::connect(address)).await {
        wait.push(one.unwrap());
    }
    let mut library = Library::open(Form::Apart).await;
    let there = format!("http://{address}");
    library.call_the_books_at(&there, None).await;
    let (anna, novel) = (library.token("anna"), json!({ "bookId": NOVEL }));
    let begun = Instant::now();
    let lost = library.call(LEND_BOOK, Some(&anna), &novel).await;
    assert_eq!(lost.refusal(), (503, "unavailable"));
    assert!(begun.elapsed() < Duration::from_secs(10));
    why_unreached(&library, &address.to_string());
}

/// It may be somebody else who answers there, and say what is not for the log.
#[tokio::test]
async fn the_log_does_not_hold_what_a_neighbour_says() {
    /// The settings of HTTP/2, none, and the end of the connection, which may be said in words.
    const GOES_AWAY: &str = "\0\0\0\x04\0\0\0\0\0\
                             \0\0\x19\x07\0\0\0\0\0\0\0\0\0\0\0\0\x0banna@library.test";
    for (way, said) in [
        ("http1", "HTTP/1.1 anna@library.test\r\n\r\n"),
        ("http1", "anna@library.test\r\n\r\n"),
        ("http1", "HTTP/1.1 200 OK\r\nanna@library.test\r\n\r\n"),
        ("http2", GOES_AWAY),
        ("grpc", GOES_AWAY),
    ] {
        let address = listening(Some(said)).await;
        let mut library = Library::open(Form::ApartOver(way)).await;
        let there = format!("http://{address}");
        library.call_the_books_at(&there, None).await;
        let (anna, novel) = (library.token("anna"), json!({ "bookId": NOVEL }));
        let lost = library.call(LEND_BOOK, Some(&anna), &novel).await;
        assert_eq!(lost.refusal(), (503, "unavailable"), "{way}: {said:?}");
        why_unreached(&library, &address.to_string());
        let log = library.log("loans");
        assert!(!log.contains("anna"), "{way}: {said:?}: {log}");
    }
}
