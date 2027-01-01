//! The way of the loans to the books goes over TLS, which a proxy before the books takes away.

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
    io::{AsyncReadExt as _, AsyncWriteExt as _, copy, copy_bidirectional, sink},
    join,
    net::{TcpListener, TcpSocket, TcpStream},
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

/// What stands before a program and takes the TLS away.
struct Proxy {
    address: SocketAddr,
    /// What each caller has agreed on with it.
    spoken: Arc<Mutex<Vec<String>>>,
    answers: JoinHandle<()>,
}

impl Proxy {
    /// One that says which of these versions of HTTP the program behind it speaks.
    async fn before(program: &str, versions: &[&str]) -> Self {
        let behind = program.strip_prefix("http://").unwrap().to_owned();
        let pem = CERTIFICATE.replace("TESTING KEY", "PRIVATE KEY");
        let certificate = CertificateDer::from_pem_slice(pem.as_bytes()).unwrap();
        let key = PrivateKeyDer::from_pem_slice(pem.as_bytes()).unwrap();
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider()));
        let config = config.with_safe_default_protocol_versions().unwrap();
        let config = config.with_no_client_auth();
        let mut config = config.with_single_cert(vec![certificate], key).unwrap();
        config.alpn_protocols = versions.iter().map(|one| one.as_bytes().to_vec()).collect();
        let takes = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let spoken = Arc::default();
        let notes: Arc<Mutex<Vec<String>>> = Arc::clone(&spoken);
        let answers = tokio::spawn(async move {
            loop {
                let (caller, _) = listener.accept().await.unwrap();
                let (takes, behind) = (takes.clone(), behind.clone());
                let notes = Arc::clone(&notes);
                tokio::spawn(async move {
                    // It fails when the caller does not trust the certificate.
                    let Ok(mut caller) = takes.accept(caller).await else {
                        return;
                    };
                    // Who names no version speaks the one that was there before TLS could name it.
                    let agreed = caller.get_ref().1.alpn_protocol().unwrap_or(b"http/1.1");
                    let agreed = String::from_utf8_lossy(agreed).into_owned();
                    notes.lock().unwrap().push(agreed);
                    let mut program = TcpStream::connect(&behind).await.unwrap();
                    // How they part is their affair.
                    let _ = copy_bidirectional(&mut caller, &mut program).await;
                });
            }
        });
        Self {
            address,
            spoken,
            answers,
        }
    }

    fn spoken(&self) -> Vec<String> {
        self.spoken.lock().unwrap().clone()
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
    for form in [Form::Apart, Form::ApartOverMcp] {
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

#[tokio::test]
async fn a_neighbour_that_the_system_does_not_trust_is_not_called() {
    let elsewhere = ["127.0.0.1", "localhost"];
    for form in [Form::Apart, Form::ApartOverMcp] {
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
    let why = why.filter(|line| line.contains("why=") && line.contains(books));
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
    join!(asks(Form::Apart), asks(Form::ApartOverMcp));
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
    for said in [
        "HTTP/1.1 anna@library.test\r\n\r\n",
        "anna@library.test\r\n\r\n",
        "HTTP/1.1 200 OK\r\nanna@library.test\r\n\r\n",
    ] {
        let address = listening(Some(said)).await;
        let mut library = Library::open(Form::Apart).await;
        let there = format!("http://{address}");
        library.call_the_books_at(&there, None).await;
        let (anna, novel) = (library.token("anna"), json!({ "bookId": NOVEL }));
        let lost = library.call(LEND_BOOK, Some(&anna), &novel).await;
        assert_eq!(lost.refusal(), (503, "unavailable"), "{said}");
        why_unreached(&library, &address.to_string());
        let log = library.log("loans");
        assert!(!log.contains("anna"), "{said}: {log}");
    }
}
