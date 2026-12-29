//! What the programs of the library have in common: the command line and the extensions.

use std::{io, net::SocketAddr, path::PathBuf, process::ExitCode, sync::Arc};

use clap::Parser;
use http::Uri;
use journal::Journal;
use tokio::net::TcpListener;
use unisono::{Extension, InputCheck, Program, StartError, log};
use unisono_sign_in::{Settings, SettingsError, SignIn};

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
    /// The file of the journal.
    #[arg(long)]
    pub journal: PathBuf,
}

/// Why a program ends before it is told to.
#[derive(Debug, thiserror::Error)]
pub enum Failed {
    /// The file of the journal cannot be opened.
    #[error("The journal: {0}")]
    Journal(io::Error),
    /// The address is taken, or the system gives no connections.
    #[error("The address: {0}")]
    Address(io::Error),
    /// The settings for the sign-in cannot be used.
    #[error(transparent)]
    SignIn(#[from] SettingsError),
    /// The parts of the program do not fit.
    #[error(transparent)]
    Start(#[from] StartError),
}

/// The program with its extensions, and what else they answer: where to sign in.
///
/// # Errors
///
/// When the parts do not fit.
pub async fn program(
    name: &'static str,
    arguments: &Arguments,
) -> Result<(Program, axum::Router), Failed> {
    let journal = Journal::open(&arguments.journal).await;
    let sign_in = SignIn::new(&Settings::new(
        &arguments.issuer,
        &arguments.audience,
        arguments.mcp_address.clone(),
    ))?;
    let where_to_sign_in = sign_in.metadata();
    let extensions: Vec<Arc<dyn Extension>> = vec![
        Arc::new(log::Calls::new()),
        Arc::new(sign_in),
        Arc::new(journal.map_err(Failed::Journal)?),
        Arc::new(InputCheck),
    ];
    let contracts = [books_api::CONTRACT, loans_api::CONTRACT];
    let program = Program::new(name, env!("CARGO_PKG_VERSION"), &contracts, extensions)?;
    Ok((program, where_to_sign_in))
}

/// Answers until the program is told to stop.
///
/// # Errors
///
/// When the address cannot be used.
pub async fn run(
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

/// What a program says to the system when it ends.
pub fn ended(name: &str, how: Result<(), Failed>) -> ExitCode {
    match how {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{name}: {why}");
            ExitCode::FAILURE
        }
    }
}

/// The address of a neighbour and the protocol for it.
#[derive(Debug, clap::Args)]
pub struct Books {
    /// The program with the books, such as `http://127.0.0.1:9001`.
    #[arg(long)]
    pub books: Uri,
    /// Calls the books over MCP instead of Connect.
    #[arg(long)]
    pub over_mcp: bool,
}
