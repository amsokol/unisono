//! The programs of the example, started for a test. Nothing here knows in what language they are
//! written: a folder with the three programs is all it needs, `PROGRAMS`, and without it those
//! are taken that Cargo has just built.

use std::{
    collections::BTreeSet,
    env, fs,
    net::{SocketAddr, TcpListener},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::Mutex,
    time::Duration,
};

use reqwest::{Method, Response, StatusCode, header::ACCEPT};
use serde_json::Value;
use tokio::{net::TcpStream, time::sleep};
use unisono_sign_in::testing::{Issuer, Key};

/// For whom the tokens of the tests are meant.
const AUDIENCE: &str = "library";

/// How the components are spread over programs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Form {
    /// One program with both.
    Together,
    /// A program for each.
    Apart,
}

pub const FORMS: [Form; 2] = [Form::Together, Form::Apart];

/// A program of the example with these arguments.
pub fn program(name: &str, arguments: &[String]) -> Command {
    let built = match name {
        "books" => env!("CARGO_BIN_EXE_books"),
        "loans" => env!("CARGO_BIN_EXE_loans"),
        _ => env!("CARGO_BIN_EXE_library"),
    };
    let path = env::var_os("PROGRAMS").map_or_else(
        || PathBuf::from(built),
        |folder| PathBuf::from(folder).join(name),
    );
    let mut command = Command::new(path);
    command.arg("serve").args(arguments);
    command
}

/// A program that runs until this is dropped.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // It may have ended by itself, and then there is nothing to stop.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// An address that is free now and that no other test has been given.
pub fn free() -> SocketAddr {
    static GIVEN: Mutex<BTreeSet<SocketAddr>> = Mutex::new(BTreeSet::new());
    loop {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        if GIVEN.lock().unwrap().insert(address) {
            return address;
        }
    }
}

/// The library, in one of its forms.
pub struct Library {
    /// Where everybody reaches the books, and where the loans.
    pub books: String,
    pub loans: String,
    /// Where neighbours reach the books, when they live in another program.
    pub books_for_neighbours: Option<String>,
    /// Who issues the tokens, and the key that signs them.
    pub issuer: Issuer,
    pub key: Key,
    journals: Vec<PathBuf>,
    http: reqwest::Client,
    running: Vec<(&'static str, Vec<String>, SocketAddr, Option<Running>)>,
}

impl Library {
    pub async fn open(form: Form) -> Self {
        Self::open_with(form, &[]).await
    }

    /// Starts the programs, each with these arguments too.
    pub async fn open_with(form: Form, more: &[&str]) -> Self {
        let issuer = Issuer::start(AUDIENCE, "a-program").await;
        let key = Key::new("current");
        issuer.publish(Some(vec![key.published()]));
        let mut library = Self {
            books: String::new(),
            loans: String::new(),
            books_for_neighbours: None,
            issuer,
            key,
            journals: Vec::new(),
            http: reqwest::Client::new(),
            running: Vec::new(),
        };
        match form {
            Form::Together => {
                library.books = library.start("library", more).await;
                library.loans.clone_from(&library.books);
            }
            Form::Apart => {
                let neighbours = free();
                let at = format!("http://{neighbours}");
                let to_neighbours = ["--listen-to-neighbours", &neighbours.to_string()];
                library.books = library
                    .start("books", &[&to_neighbours, more].concat())
                    .await;
                let books = format!("books={at}");
                library.loans = library
                    .start("loans", &[&["--at", &books], more].concat())
                    .await;
                library.books_for_neighbours = Some(at);
            }
        }
        library
    }

    async fn start(&mut self, name: &'static str, more: &[&str]) -> String {
        let address = free();
        let arguments = self.arguments(name, address, more);
        self.running.push((name, arguments, address, None));
        self.start_again(name).await;
        format!("http://{address}")
    }

    /// What every program needs to know.
    fn arguments(&mut self, name: &str, address: SocketAddr, more: &[&str]) -> Vec<String> {
        let folder = env::temp_dir().join("unisono-tests");
        fs::create_dir_all(&folder).unwrap();
        let journal = folder.join(format!("{name}-{}.jsonl", address.port()));
        // One of an earlier run may lie there.
        let _ = fs::remove_file(&journal);
        let arguments = [
            ("--listen", address.to_string()),
            ("--public-address", format!("http://{address}")),
            ("--issuer", self.issuer.url.clone()),
            ("--audience", AUDIENCE.to_owned()),
            ("--journal", journal.display().to_string()),
        ];
        self.journals.push(journal);
        let arguments = arguments
            .into_iter()
            .flat_map(|(name, value)| [name.to_owned(), value]);
        arguments
            .chain(more.iter().map(|&one| one.to_owned()))
            .collect()
    }

    /// Stops the program as somebody would who pulls the plug.
    pub fn stop(&mut self, name: &str) {
        let program = self.running.iter_mut().find(|one| one.0 == name);
        program.unwrap().3 = None;
    }

    /// Starts it at the address that it had.
    pub async fn start_again(&mut self, name: &str) {
        let program = self.running.iter_mut().find(|one| one.0 == name);
        let (name, arguments, address, running) = program.unwrap();
        let mut command = self::program(name, arguments);
        *running = Some(Running(command.stdout(Stdio::null()).spawn().unwrap()));
        for _ in 0..500 {
            if TcpStream::connect(*address).await.is_ok() {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("{name} does not answer at {address}");
    }

    /// The token of somebody.
    pub fn token(&self, person: &str) -> String {
        let mut claims = self.issuer.claims();
        claims["sub"] = person.into();
        self.key.sign(&claims)
    }

    /// A token that nobody has given out.
    pub fn false_token(&self) -> String {
        Key::new("current").sign(&self.issuer.claims())
    }

    /// From now on nobody can read the keys of the issuer.
    pub fn lose_the_issuer(&self) {
        self.issuer.publish(None);
    }

    /// Calls an address, in the name of somebody or as a stranger.
    pub async fn call(
        &self,
        method: Method,
        address: String,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Reply {
        let mut request = self.http.request(method, address);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.header(ACCEPT, "application/json, text/event-stream");
            request = request.json(body);
        }
        Reply::read(request.send().await.unwrap()).await
    }

    /// The same with a number for the call.
    pub async fn lend_as_number(&self, number: &str, token: &str, body: &Value) -> Reply {
        let request = self.http.post(format!("{}/loans", self.loans));
        let request = request.bearer_auth(token).json(body);
        let request = request.header("x-correlation-id", number);
        Reply::read(request.send().await.unwrap()).await
    }

    /// Every line of the journals, those of each program after the other.
    pub fn journal(&self) -> Vec<Value> {
        let journals = self.journals.iter().map(fs::read_to_string);
        let lines: Vec<String> = journals.map(Result::unwrap_or_default).collect();
        let lines = lines.iter().flat_map(|text| text.lines());
        lines
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// An answer over HTTP.
#[derive(Debug)]
pub struct Reply {
    pub status: StatusCode,
    pub headers: reqwest::header::HeaderMap,
    pub body: Value,
}

impl Reply {
    async fn read(response: Response) -> Self {
        let (status, headers) = (response.status(), response.headers().clone());
        let body = response.bytes().await.unwrap();
        let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
        Self {
            status,
            headers,
            body,
        }
    }

    /// The status and the code of an error.
    pub fn refusal(&self) -> (u16, &str) {
        // Whoever made it, it has the type that every contract promises.
        assert_eq!(self.header("content-type"), "application/json");
        let code = self.body["code"].as_str().unwrap_or_default();
        (self.status.as_u16(), code)
    }

    pub fn header(&self, name: &str) -> &str {
        let value = self.headers.get(name);
        value.map_or("", |value| value.to_str().unwrap())
    }
}

/// What a program says that is expected to end at once.
pub fn ends(name: &str, arguments: &[&str]) -> (Option<i32>, String) {
    let arguments: Vec<_> = arguments.iter().map(|&one| one.to_owned()).collect();
    let Output {
        status,
        stdout,
        stderr,
    } = program(name, &arguments).output().unwrap();
    let said = [stdout, stderr].concat();
    (status.code(), String::from_utf8_lossy(&said).into_owned())
}
