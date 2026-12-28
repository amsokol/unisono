//! The programs of the library. Each takes the components that it is given; the rest is the same
//! for all of them, and nothing here knows what a component does.

use std::{io, net::SocketAddr, path::PathBuf, process::ExitCode};

use clap::{Parser, ValueEnum};
use journal::Journal;
use unisono::{App, Component, Open, Settings, StartError, Unfinished, log, told_to_stop};
use unisono_sign_in::{SettingsError, SignIn};
use url::Url;

#[derive(Parser)]
enum Command {
    /// Answers calls until it is told to stop.
    Serve(Serve),
}

#[derive(clap::Args)]
struct Serve {
    /// The address for everybody.
    #[arg(long)]
    listen: Option<SocketAddr>,
    /// The address for components in other programs. No stranger may reach it.
    #[arg(long)]
    listen_to_neighbours: Option<SocketAddr>,
    /// A component in another program and its address for neighbours, such as
    /// `books=http://127.0.0.1:9001`.
    #[arg(long, value_parser = place)]
    at: Vec<(String, Url)>,
    /// What is open at the address for everybody.
    #[arg(long, value_delimiter = ',', default_value = "mcp,http")]
    open: Vec<Way>,
    /// The address under which callers reach the program.
    #[arg(long)]
    public_address: String,
    /// Who issues the tokens, as the tokens name it.
    #[arg(long)]
    issuer: String,
    /// For whom a token has to be meant.
    #[arg(long)]
    audience: String,
    /// The file of the journal.
    #[arg(long)]
    journal: PathBuf,
}

#[derive(Clone, Copy, Eq, PartialEq, ValueEnum)]
enum Way {
    Mcp,
    Http,
}

fn place(text: &str) -> Result<(String, Url), String> {
    let (name, address) = text.split_once('=').ok_or("it has no `=`")?;
    let address = Url::parse(address).map_err(|error| error.to_string())?;
    Ok((name.to_owned(), address))
}

#[derive(Debug, thiserror::Error)]
enum Failed {
    #[error("the journal: {0}")]
    Journal(io::Error),
    #[error(transparent)]
    SignIn(#[from] SettingsError),
    #[error(transparent)]
    Start(#[from] StartError),
    #[error(transparent)]
    Stop(#[from] Unfinished),
}

/// Runs a program of these components, as its command line says.
pub async fn run(name: &'static str, components: Vec<Component>) -> ExitCode {
    let Command::Serve(serve) = Command::parse();
    log::start(log::Format::Text, log::Level::INFO);
    match serve.run(name, components).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(failed) => {
            eprintln!("{name}: {failed}");
            ExitCode::FAILURE
        }
    }
}

impl Serve {
    async fn run(self, name: &'static str, components: Vec<Component>) -> Result<(), Failed> {
        let journal = Journal::open(&self.journal)
            .await
            .map_err(Failed::Journal)?;
        let sign_in = SignIn::new(&unisono_sign_in::Settings {
            issuer: self.issuer,
            audience: self.audience,
            public_address: self.public_address,
            keys: None,
        })?;
        let app = App::new(name)
            .version(env!("CARGO_PKG_VERSION"))
            .open(Open {
                mcp: self.open.contains(&Way::Mcp),
                http: self.open.contains(&Way::Http),
            })
            // The first one stands outside: the journal sees also who was refused.
            .extension(journal)
            .extension(sign_in);
        let app = components.into_iter().fold(app, App::component);
        let settings = Settings {
            listen: self.listen,
            listen_to_neighbours: self.listen_to_neighbours,
            at: self.at,
            pages: Vec::new(),
        };
        let running = app.start(&settings).await?;
        Ok(running.until(told_to_stop()).await?)
    }
}
