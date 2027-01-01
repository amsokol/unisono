//! What the programs of the library have in common: the command line and the extensions.

use std::{io, net::SocketAddr, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

use books_api::books_service::ListReturnedBooks;
use clap::{Parser, ValueEnum};
use http::Uri;
use journal::Journal;
use loans_api::loans_service::ListNewLoans;
use notices::Notices;
use tokio::net::TcpListener;
use unisono::{
    Component, Extension, InputCheck, Neighbour, Program, StartError,
    log::{self, Log},
};
use unisono_auth::{Auth, OwnToken, Settings};
use unisono_authz::{Authz, Thing};
use unisono_telemetry::Telemetry;

/// What every program has to know.
#[derive(Debug, Parser)]
pub struct Arguments {
    /// The address at which the program answers.
    #[arg(long)]
    pub listen: SocketAddr,
    /// The address under which agents reach MCP, such as `https://library.example/mcp`.
    #[arg(long)]
    pub mcp_address: Uri,
    /// Who issues the tokens, as the tokens name it.
    #[arg(long)]
    pub issuer: String,
    /// For whom a token has to be meant.
    #[arg(long)]
    pub audience: String,
    /// Who decides who may do what, by `AuthZEN`, such as `https://rights.example`.
    #[arg(long)]
    pub authz: String,
    /// The file of the journal.
    #[arg(long)]
    pub journal: PathBuf,
    /// The collector of OpenTelemetry that gets the steps of the calls and the log, such as
    /// `http://localhost:4318`. Without it they go nowhere else.
    #[arg(long)]
    pub telemetry: Option<Uri>,
}

/// Why a program ends before it is told to.
#[derive(Debug, thiserror::Error)]
pub enum Failed {
    /// The file of the journal cannot be opened.
    #[error("The journal: {0}")]
    Journal(io::Error),
    /// The folder of the notices, or the file with the secret of the program, cannot be read.
    #[error("The notices: {0}")]
    Notices(io::Error),
    /// The address is taken, or the system gives no connections.
    #[error("The address: {0}")]
    Address(io::Error),
    /// The settings for the sign-in cannot be used.
    #[error(transparent)]
    Auth(#[from] unisono_auth::SettingsError),
    /// The settings for the permissions cannot be used.
    #[error(transparent)]
    Authz(#[from] unisono_authz::SettingsError),
    /// The parts of the program do not fit.
    #[error(transparent)]
    Start(#[from] StartError),
    /// Nothing can be sent to the collector.
    #[error(transparent)]
    Telemetry(#[from] unisono_telemetry::StartError),
}

/// Runs a program from the first line of its log to the last, and gives what it says to the system
/// when it ends.
pub async fn run<Work: Future<Output = Result<(), Failed>>>(
    name: &'static str,
    arguments: &Arguments,
    work: impl FnOnce(Option<Telemetry>) -> Work,
) -> ExitCode {
    let collector = arguments.telemetry.clone();
    let settings =
        collector.map(|at| unisono_telemetry::Settings::new(at, name, env!("CARGO_PKG_VERSION")));
    let telemetry = settings.as_ref().map(Telemetry::start).transpose();
    let how = match telemetry {
        Ok(telemetry) => {
            let log = Log::new(log::Format::Text, log::Level::INFO);
            log.start_with(telemetry.as_ref().map(|telemetry| telemetry.layer(&log)));
            let how = work(telemetry.clone()).await;
            if let Some(telemetry) = telemetry {
                telemetry.finish().await;
            }
            how
        }
        Err(error) => Err(error.into()),
    };
    match how {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{name}: {why}");
            ExitCode::FAILURE
        }
    }
}

/// The program with its extensions, and what else they answer: where to sign in.
///
/// # Errors
///
/// When the parts do not fit.
pub async fn program(
    name: &'static str,
    arguments: &Arguments,
    telemetry: Option<Telemetry>,
) -> Result<(Program, axum::Router), Failed> {
    let journal = Journal::open(&arguments.journal).await;
    let auth = Auth::new(&Settings::new(
        &arguments.issuer,
        &arguments.audience,
        arguments.mcp_address.clone(),
    ))?;
    let where_to_sign_in = auth.metadata();
    let everything = Thing::new("application", "library");
    let authz = Authz::new(&unisono_authz::Settings::new(&arguments.authz, everything))?;
    let mut extensions: Vec<Arc<dyn Extension>> = Vec::new();
    // Before the lines of the calls, so that each belongs to its step.
    if let Some(telemetry) = telemetry {
        extensions.push(Arc::new(telemetry.calls()));
    }
    extensions.push(Arc::new(log::Calls::new()));
    extensions.push(Arc::new(auth));
    extensions.push(Arc::new(journal.map_err(Failed::Journal)?));
    extensions.push(Arc::new(InputCheck));
    // Behind the check, so that nobody is asked about a book whose number is none.
    extensions.push(Arc::new(authz));
    let contracts = [
        books_api::CONTRACT,
        loans_api::CONTRACT,
        notices_api::CONTRACT,
    ];
    let program = Program::new(name, env!("CARGO_PKG_VERSION"), &contracts, extensions)?;
    Ok((program, where_to_sign_in))
}

/// Answers until the program is told to stop.
///
/// # Errors
///
/// When the address cannot be used.
pub async fn serve(
    program: &Program,
    arguments: &Arguments,
    routes: axum::Router,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Failed> {
    let listener = TcpListener::bind(arguments.listen).await;
    let listener = listener.map_err(Failed::Address)?;
    let served = program.serve(listener, routes, stop).await;
    served.map_err(Failed::Address)
}

/// What a program with the notices has to know besides.
#[derive(Debug, clap::Args)]
pub struct WithNotices {
    /// The folder for the wishes and the letters. Several copies of the program may share it.
    #[arg(long)]
    pub state: PathBuf,
    /// Who the program is at the issuer, for what it does in its own name.
    #[arg(long)]
    pub client: String,
    /// The file with the secret of that client: what stands in the command line everybody on the machine
    /// can read.
    #[arg(long)]
    pub secret: PathBuf,
    /// How many milliseconds the notices wait before they ask for news again.
    #[arg(long, default_value = "1000")]
    pub every: u64,
}

impl WithNotices {
    /// The notices, for which the program hears what happens to the books and to the loans.
    ///
    /// # Errors
    ///
    /// When what they need cannot be read, or the parts do not fit.
    pub async fn start(
        &self,
        program: &Program,
        arguments: &Arguments,
        books: &Neighbour,
        loans: &Neighbour,
    ) -> Result<Component, Failed> {
        let secret = tokio::fs::read_to_string(&self.secret).await;
        let secret = secret.map_err(Failed::Notices)?;
        let own = OwnToken::new(&arguments.issuer, &*self.client, secret.trim())?;
        let every = Duration::from_millis(self.every);
        let notices = Notices::open(&self.state, books, every).await;
        let notices = notices.map_err(Failed::Notices)?;
        program.listen::<ListReturnedBooks>(&own, books, Arc::clone(&notices))?;
        program.listen::<ListNewLoans>(&own, loans, Arc::clone(&notices))?;
        Ok(program.component(notices.notices())?)
    }
}

/// The way to the neighbours of a program.
#[derive(Clone, Copy, Debug, clap::Args)]
pub struct Way {
    /// What they are called over. Without it that is Connect over HTTP/1.1.
    #[arg(long)]
    pub over: Option<Over>,
}

impl Way {
    /// The one to the program at this address.
    ///
    /// # Errors
    ///
    /// When it is no address.
    pub fn to(self, program: &Program, address: &Uri) -> Result<Neighbour, StartError> {
        let neighbour = program.at(address.clone())?;
        match self.over {
            None => Ok(neighbour),
            Some(Over::Http1) => neighbour.over_http1(),
            Some(Over::Http2) => neighbour.over_http2(),
            Some(Over::Grpc) => neighbour.over_grpc(),
            Some(Over::Mcp) => neighbour.over_mcp("/mcp"),
        }
    }
}

/// What a program chooses for the way to a neighbour.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Over {
    /// Connect over HTTP/1.1.
    Http1,
    /// Connect over HTTP/2.
    Http2,
    /// gRPC.
    Grpc,
    /// MCP.
    Mcp,
}
