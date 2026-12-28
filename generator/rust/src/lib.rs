//! Writes in Rust the tools of MCP for a service that is described in `OpenAPI`.

use std::path::Path;

use openapi_mcp_contract::{Refusal, Source, read};

mod calls;
mod client;
mod code;
mod defaults;
mod folder;
mod kinds;
mod limits;
mod names;
mod needs;
mod plan;
mod routes;
mod same;
mod secrets;
mod service;
mod settings;
#[cfg(test)]
mod tests;
mod times;
mod unread;
#[path = "../parts/whole.rs"]
mod whole;
mod words;
mod write;

pub use client::{Wanted, client};
pub use code::Files;
pub use folder::Folder;
pub use plan::Plan;
pub use service::Temporary;
pub use settings::Settings;
pub use write::files;

/// Why the code cannot be written.
#[derive(Clone, Debug)]
pub enum Failure {
    /// Something of the document or of the settings is wrong or is not taken yet.
    Refused(Refusal),
    /// The program cannot do its work.
    Broken(String),
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<String> for Failure {
    fn from(what: String) -> Self {
        Self::Broken(what)
    }
}

/// Makes the code that the settings in the file ask for, and reads the folder that it is
/// for. Nothing is written yet.
///
/// # Errors
///
/// A [`Failure`] with everything that was found.
pub fn make(path: &Path) -> Result<(Folder, Files), Failure> {
    let text = read(path, "name the file with the settings with --settings.")?;
    let name = path.display().to_string();
    let settings = Source {
        name: &name,
        text: &text,
    };
    let said = Settings::read(settings).map_err(|problem| Refusal::from(vec![problem]))?;
    let folder = path.parent().unwrap_or(Path::new(""));
    let document = folder.join(&said.document);
    let whole = read(&document, "name with `document` a file that is there.")?;
    let document = document.display().to_string();
    let plan = Plan::read(
        settings,
        Source {
            name: &document,
            text: &whole,
        },
    )?;
    let old = Folder::read(folder.join(&said.output))?;
    let files = write::files(&plan)?;
    Ok((old, files))
}
