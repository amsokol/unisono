//! The programs of the example, started for a test. Nothing here knows in what language they are
//! written: a folder with the three programs is all it needs, `PROGRAMS`, and without it those
//! are taken that Cargo has just built.

use std::{
    env,
    fs::{self, File},
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::PathBuf,
    process::{Child, Command, Output},
    sync::{
        LazyLock,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};

use connectrpc::ConnectError;
use reqwest::{Response, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use tokio::{
    net::{TcpSocket, TcpStream},
    time::{sleep, timeout},
};
use unisono::problem;
use unisono_otel::test_support::Collector;
use unisono_sign_in::test_support::{Issuer, Key};

/// For whom the tokens of the tests are meant.
const AUDIENCE: &str = "library";

/// How the components are spread over programs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Form {
    /// One program with both.
    Together,
    /// A program for each. The loans call the books over Connect.
    Apart,
    /// The same, but they call them over MCP.
    ApartOverMcp,
}

pub const FORMS: [Form; 3] = [Form::Together, Form::Apart, Form::ApartOverMcp];

/// A program of the example with these arguments.
fn program(name: &str, arguments: &[String]) -> Command {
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
    command.args(arguments);
    // Nothing that a program calls goes through a proxy that only the environment names.
    for of_a_proxy in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        command.env(of_a_proxy, "http://127.0.0.1:9");
    }
    command.env_remove("NO_PROXY").env_remove("no_proxy");
    // What it sends to a collector, and where that is, it does not learn there either.
    for (name, value) in [
        ("OTEL_BLRP_SCHEDULE_DELAY", "3600000"),
        ("OTEL_BSP_SCHEDULE_DELAY", "3600000"),
        ("OTEL_EXPORTER_OTLP_COMPRESSION", "gzip"),
        ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:9"),
        (
            "OTEL_EXPORTER_OTLP_HEADERS",
            "x-key=of-the-environment,content-type=text/plain",
        ),
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "grpc"),
        ("OTEL_EXPORTER_OTLP_TIMEOUT", "1"),
        ("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", "http://127.0.0.1:9"),
        ("OTEL_RESOURCE_ATTRIBUTES", "from=of-the-environment"),
        ("OTEL_SDK_DISABLED", "true"),
        ("OTEL_SERVICE_NAME", "of-the-environment"),
        ("OTEL_SPAN_ATTRIBUTE_COUNT_LIMIT", "0"),
        ("OTEL_TRACES_SAMPLER", "always_off"),
    ] {
        command.env(name, value);
    }
    command
}

/// The same, and the system gives it no more open files than so many.
#[cfg(unix)]
fn with_files(most: u32, program: &Command) -> Command {
    let mut command = Command::new("sh");
    let then = "ulimit -n \"$0\" && exec \"$@\"";
    command.args(["-c", then, &most.to_string()]);
    command.arg(program.get_program()).args(program.get_args());
    for (name, value) in program.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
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

/// An address that is free now and that no other test has been given. Its port is below those that
/// a system hands out by itself: with one of them somebody else may answer for a moment, and the
/// program seems to run before it does.
pub fn free() -> SocketAddr {
    const PORTS: u16 = 200;
    /// Each run of the tests has ports of its own, and holds the first of them until it ends.
    static FIRST: LazyLock<TcpListener> = LazyLock::new(|| {
        let mut firsts = (20_000..30_000).step_by(PORTS.into());
        let held = firsts.find_map(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok());
        held.expect("a run of the tests finds ports")
    });
    static GIVEN: AtomicU16 = AtomicU16::new(0);
    let mut address = FIRST.local_addr().unwrap();
    let first = address.port();
    loop {
        let given = GIVEN.fetch_add(1, Ordering::Relaxed);
        address.set_port(first + 1 + given % (PORTS - 1));
        // It must not listen: a program that another test starts at this moment has it open too, and
        // would answer for a while.
        let tried = TcpSocket::new_v4().unwrap();
        // On Windows it would take a port that somebody has.
        #[cfg(not(windows))]
        tried.set_reuseaddr(true).unwrap();
        if tried.bind(address).is_ok() {
            return address;
        }
    }
}

/// Where a program at this address writes something.
fn file_of(address: SocketAddr, what: &str) -> PathBuf {
    let folder = env::temp_dir().join("unisono-tests");
    fs::create_dir_all(&folder).unwrap();
    folder.join(format!("{}-{what}", address.port()))
}

/// The library, in one of its forms.
pub struct Library {
    /// Where the books are reached, and where the loans.
    pub books: String,
    pub loans: String,
    /// Who issues the tokens, and the key that signs them.
    pub issuer: Issuer,
    pub key: Key,
    pub http: reqwest::Client,
    journals: Vec<PathBuf>,
    running: Vec<(&'static str, Vec<String>, SocketAddr, Option<Running>)>,
    /// What every program gets besides.
    more: Vec<String>,
    /// How many files each may have open, when it is not what the system says.
    #[cfg(unix)]
    files: Option<u32>,
}

impl Library {
    pub async fn open(form: Form) -> Self {
        Self::open_with(form, Vec::new()).await
    }

    /// The same, and it sends what it does to a collector.
    pub async fn open_seen(form: Form, by: &Collector) -> Self {
        let address = by.address.to_string();
        Self::open_with(form, vec!["--telemetry".to_owned(), address]).await
    }

    async fn open_with(form: Form, more: Vec<String>) -> Self {
        let issuer = Issuer::start(AUDIENCE, "a-program").await;
        let key = Key::new("current");
        issuer.publish(Some(vec![key.published()]));
        let mut library = Self {
            books: String::new(),
            loans: String::new(),
            issuer,
            key,
            http: reqwest::Client::new(),
            journals: Vec::new(),
            running: Vec::new(),
            more,
            #[cfg(unix)]
            files: None,
        };
        if form == Form::Together {
            library.books = library.start("library", &[]).await;
            library.loans.clone_from(&library.books);
            return library;
        }
        library.books = library.start("books", &[]).await;
        let mut way = vec!["--books".to_owned(), library.books.clone()];
        if form == Form::ApartOverMcp {
            way.push("--over-mcp".to_owned());
        }
        library.loans = library.start("loans", &way).await;
        library
    }

    async fn start(&mut self, name: &'static str, more: &[String]) -> String {
        let address = free();
        let mut arguments = self.arguments(address);
        arguments.extend_from_slice(more);
        arguments.extend_from_slice(&self.more);
        self.running.push((name, arguments, address, None));
        self.start_again(name).await;
        format!("http://{address}")
    }

    /// What every program needs to know.
    fn arguments(&mut self, address: SocketAddr) -> Vec<String> {
        let journal = file_of(address, "journal.jsonl");
        // One of an earlier run may lie there.
        let _ = fs::remove_file(&journal);
        let arguments = [
            ("--listen", address.to_string()),
            ("--mcp-address", format!("http://{address}/mcp")),
            ("--issuer", self.issuer.url.clone()),
            ("--audience", AUDIENCE.to_owned()),
            ("--journal", journal.display().to_string()),
        ];
        self.journals.push(journal);
        let arguments = arguments.into_iter();
        arguments
            .flat_map(|(name, value)| [name.to_owned(), value])
            .collect()
    }

    /// Starts the program anew, and the system gives it no more open files than so many.
    #[cfg(unix)]
    pub async fn start_with_files(&mut self, name: &str, most: u32) {
        self.stop(name);
        self.files = Some(most);
        self.start_again(name).await;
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
        #[cfg(unix)]
        if let Some(most) = self.files {
            command = with_files(most, &command);
        }
        let log = File::create(file_of(*address, "log")).unwrap();
        *running = Some(Running(command.stdout(log).spawn().unwrap()));
        for _ in 0..500 {
            if TcpStream::connect(*address).await.is_ok() {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("{name} does not answer at {address}");
    }

    /// Tells it to stop, as whoever runs it would, and gives how it ends.
    #[cfg(unix)]
    pub async fn tell_to_stop(&mut self, name: &str) -> std::process::ExitStatus {
        let program = self.running.iter_mut().find(|one| one.0 == name);
        let mut running = program.unwrap().3.take().unwrap();
        let number = running.0.id().to_string();
        let told = Command::new("kill").args(["-TERM", &number]).status();
        assert!(told.unwrap().success());
        // What it says last may go to somebody in this test, who has to answer meanwhile.
        loop {
            if let Some(how) = running.0.try_wait().unwrap() {
                return how;
            }
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// The log of a program since it was started.
    pub fn log(&self, name: &str) -> String {
        let program = self.running.iter().find(|one| one.0 == name);
        fs::read_to_string(file_of(program.unwrap().2, "log")).unwrap()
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

    /// The address of a method, such as `library.books.v1.BooksService/GetBook`.
    pub fn address(&self, method: &str) -> String {
        let program = if method.starts_with("library.loans.") {
            &self.loans
        } else {
            &self.books
        };
        format!("{program}/{method}")
    }

    /// Calls a method over Connect, in the name of somebody or as a stranger.
    pub async fn call(&self, method: &str, token: Option<&str>, input: &Value) -> Reply {
        let mut request = self.http.post(self.address(method)).json(input);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        Reply::read(request.send().await.unwrap()).await
    }

    /// So many come who say nothing, and afterwards the program has to answer a call. Gives how many of
    /// them are still there, and the log.
    #[cfg(unix)]
    pub async fn with_silent_ones(&self, many: usize) -> (usize, String) {
        let address = self.books.strip_prefix("http://").unwrap();
        let mut there = Vec::new();
        for _ in 0..many {
            there.push(TcpStream::connect(address).await.unwrap());
        }
        let everything = json!({});
        let call = self.call("library.books.v1.BooksService/FindBooks", None, &everything);
        let answer = timeout(Duration::from_secs(5), call).await;
        answer.expect("the program answers").good();
        // Those that go may take a moment for it.
        sleep(Duration::from_millis(500)).await;
        let is_there = |one: &&TcpStream| {
            let read = one.try_read(&mut [0]);
            read.is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
        };
        (there.iter().filter(is_there).count(), self.log("library"))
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

    /// How often this event stands in the journals.
    pub fn times(&self, event: &str) -> usize {
        let journal = self.journal();
        journal.iter().filter(|line| line["event"] == event).count()
    }
}

/// An answer over HTTP.
#[derive(Debug)]
pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Reply {
    pub async fn read(response: Response) -> Self {
        let (status, headers) = (response.status(), response.headers().clone());
        let body = response.bytes().await.unwrap();
        let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
        Self {
            status,
            headers,
            body,
        }
    }

    /// What a good answer brings.
    pub fn good(self) -> Value {
        assert_eq!(self.status, 200, "{self:?}");
        self.body
    }

    /// The status and the code of an error of Connect.
    pub fn refusal(&self) -> (u16, &str) {
        assert_eq!(self.header("content-type"), "application/json");
        let code = self.body["code"].as_str().unwrap_or_default();
        (self.status.as_u16(), code)
    }

    /// The name that the contract gives the error.
    pub fn problem(&self) -> Option<String> {
        let error: ConnectError = serde_json::from_value(self.body.clone()).unwrap();
        problem::name(&error)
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
