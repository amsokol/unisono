//! What `component.toml` says of a component.

use std::collections::BTreeMap;
use std::path::PathBuf;

use openapi_mcp_contract::{Problem, Source};
use serde::Deserialize;

/// The settings of a component. All paths are read from the folder that they stand in.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    /// The service of the contract, such as `library.loans.v1#Loans`. Every file in Smithy
    /// that lies in the folder belongs to the contract.
    pub(crate) service: String,
    /// More files in Smithy, such as the marks of an extension of one's own. Those of the
    /// framework are there without it.
    #[serde(default)]
    pub(crate) smithy: Vec<PathBuf>,
    /// The code in Rust.
    pub(crate) rust: Option<Rust>,
    /// The components that this one calls, by their names.
    #[serde(default)]
    pub(crate) calls: BTreeMap<String, Calls>,
}

/// Where the code in Rust goes.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rust {
    /// The folder for the modules: `api`, and one with the name of each component that is
    /// called.
    pub(crate) output: PathBuf,
}

/// What is called of another component.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Calls {
    /// Its contract as an `OpenAPI` document, the `openapi.json` that this program writes.
    pub(crate) contract: PathBuf,
    /// The operations, by their names in the contract.
    pub(crate) operations: Vec<String>,
}

impl Settings {
    pub(crate) fn read(source: Source<'_>) -> Result<Self, Problem> {
        toml::from_str(source.text).map_err(|error| {
            let start = error.span().map_or(0, |span| span.start);
            let before = source.text.get(..start).unwrap_or_default();
            let line = before.matches('\n').count() + 1;
            let said = error.message().trim().replace('\n', ", ");
            Problem::new(
                format!("{}:{line}", source.name),
                format!("The settings cannot be read: {said}."),
                "correct them, ARCHITECTURE.md of unisono names every setting.",
            )
        })
    }
}
