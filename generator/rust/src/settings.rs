//! The settings, `openapi-mcp-rust.toml`.

use openapi_mcp_contract::{Actions, Problem, Source};
use serde::Deserialize;

const TOML: &str = "correct them, https://toml.io says how the file is written.";
const SETTINGS: &str = "correct them, generator/ARCHITECTURE.md of https://github.com/amsokol/unisono names every setting.";

/// What the user says of the code that is to be written.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The `OpenAPI` document. A path is read from the folder of the settings.
    pub document: String,
    /// The folder for the code, which is a module of its own.
    pub output: String,
    /// Whether the code also has the routes for neighbours, which are programs of one's own:
    /// they lead to every operation, also to one that is not open over HTTP.
    #[serde(default)]
    pub neighbours: bool,
    /// What is done with each mark of the document.
    #[serde(default)]
    pub marks: Actions,
}

impl Settings {
    /// Reads the settings.
    ///
    /// # Errors
    ///
    /// The [`Problem`] that the text is no TOML, or says what no setting is.
    pub fn read(source: Source<'_>) -> Result<Self, Problem> {
        let table: Result<toml::Table, _> = toml::from_str(source.text);
        let (error, remedy) = match table {
            Err(error) => (error, TOML),
            Ok(_) => match toml::from_str(source.text) {
                Ok(settings) => return Ok(settings),
                Err(error) => (error, SETTINGS),
            },
        };
        let start = error.span().map_or(0, |span| span.start);
        let before = source.text.get(..start).unwrap_or_default();
        let line = before.matches('\n').count() + 1;
        let column = before
            .chars()
            .rev()
            .take_while(|letter| *letter != '\n')
            .count()
            + 1;
        let said = error.message().trim().replace('\n', ", ");
        Err(Problem::new(
            format!("{}:{line}:{column}", source.name),
            format!("The settings cannot be read: {said}."),
            remedy,
        ))
    }
}
