//! The command line of `unisono`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, ValueEnum};
use openapi_mcp_contract::tell;
use unisono_generator::{Failure, Made, make};

/// Writes the code of components from their contracts in Smithy: the types, the interface for
/// the logic, the ways in over HTTP and MCP, and the clients of the components that it calls.
///
/// Every folder with a `component.toml` is a component. It runs `smithy` and openapi-to-rust,
/// which have to be installed, and brings the files in Smithy of the framework itself.
///
/// The exit status is 1 when a contract or the settings are refused, or when the files are not
/// up to date, and 2 when the program cannot do its work.
#[derive(Parser)]
#[command(version)]
struct Arguments {
    /// What to do.
    #[arg(value_enum)]
    task: Task,
    /// Where the components are: this folder and all below it.
    #[arg(default_value = ".")]
    folder: PathBuf,
}

#[derive(Clone, Copy, ValueEnum)]
enum Task {
    /// Write the files, and take away those that are no longer needed.
    Generate,
    /// Write nothing, and tell which files are not what would be written now.
    Check,
}

fn main() -> ExitCode {
    let Arguments { task, folder } = Arguments::parse();
    let done = make(&folder).and_then(|made| match task {
        Task::Generate => {
            made.iter().try_for_each(Made::write)?;
            Ok(Vec::new())
        }
        Task::Check => Ok(made.iter().flat_map(Made::stale).collect()),
    });
    match done {
        Ok(stale) if stale.is_empty() => ExitCode::SUCCESS,
        Ok(stale) => {
            let stale: String = stale.join("\n");
            tell(&format!("{stale}\n  What to do: run `unisono generate`."));
            ExitCode::FAILURE
        }
        Err(Failure::Refused(refusal)) => {
            tell(&refusal);
            ExitCode::FAILURE
        }
        Err(Failure::Broken(what)) => {
            tell(&what);
            ExitCode::from(2)
        }
    }
}
