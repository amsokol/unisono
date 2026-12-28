//! What is to be written: all that the document and the settings say, before the code
//! of the ready generator is known.

use openapi_mcp_contract::{
    Actions, Document, Marks, Operation, Problem, Refusal, Report, Source, below, operations,
};
use syn::Ident;

use crate::Settings;
use crate::same::{Joined, joined};

const WHOLE: &str = "give a whole document in JSON, YAML is not taken yet.";
const NEWER: &str = "write it in version 3.1, others are not taken yet.";

/// All that is known of the code before it is written.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The name of the document, as messages speak of it.
    pub name: String,
    /// The document.
    pub document: Document,
    /// The document that the code is written for.
    pub(crate) joined: Joined,
    /// Its marks.
    pub marks: Marks,
    /// Its operations.
    pub operations: Vec<Operation>,
    /// Whether neighbours have routes of their own.
    pub neighbours: bool,
}

impl Plan {
    /// Reads the settings and the document.
    ///
    /// # Errors
    ///
    /// A [`Refusal`] with everything that was found, not only the first of it.
    pub fn read(settings: Source<'_>, document: Source<'_>) -> Result<Self, Refusal> {
        let read = (
            Settings::read(settings),
            Document::read(document, WHOLE, NEWER),
        );
        let (said, whole) = match read {
            (Ok(said), Ok(whole)) => (said, whole),
            (said, whole) => {
                let problems: Vec<_> = said.err().into_iter().chain(whole.err()).collect();
                return Err(problems.into());
            }
        };
        Self::of(
            (document.name, whole),
            (settings.name, &said.marks),
            said.neighbours,
        )
    }

    /// The same when the document is read already, for these marks. The name that stands with
    /// them is that of the file where they are said.
    ///
    /// # Errors
    ///
    /// As those of [`Plan::read`].
    pub fn of(
        (name, whole): (&str, Document),
        (settings, actions): (&str, &Actions),
        neighbours: bool,
    ) -> Result<Self, Refusal> {
        let read = || {
            let marks = Marks::read((name, &whole), (settings, actions))?;
            let operations = operations((name, &whole), &marks)?;
            nameless(name, &operations)?;
            Ok((marks, operations))
        };
        let mut problems = unsaid(name, &whole);
        let (marks, operations) = match read() {
            Ok(read) if problems.is_empty() => read,
            read => {
                let refusal: Option<Refusal> = read.err();
                problems.extend(refusal.iter().flat_map(Refusal::problems).cloned());
                return Err(problems.into());
            }
        };
        Ok(Self {
            name: name.to_owned(),
            joined: joined(&whole),
            document: whole,
            marks,
            operations,
            neighbours,
        })
    }
}

/// Tells of what a server has to say of itself and the document does not.
fn unsaid(document: &str, whole: &Document) -> Vec<Problem> {
    let mut report = Report::new(document);
    let words = [
        (
            "title",
            "is the name of the server for a client of MCP",
            "it is the name of the server for a client of MCP",
        ),
        (
            "version",
            "a client of MCP gets as that of the server",
            "a client of MCP gets it as that of the server",
        ),
    ];
    for (key, what, other) in words {
        let said = whole.at(&below("/info", key));
        if said.is_some_and(|said| !said.is_string() && !said.is_null()) {
            report.add(
                "/info",
                format!("The {key} of the document is no text, and {other}."),
                format!("write `{key}` in quotation marks."),
            );
        } else if whole.text("/info", key).trim().is_empty() {
            report.add(
                "/info",
                format!("The document has no {key}, which {what}."),
                format!("write it under `{key}`."),
            );
        }
    }
    report.problems
}

/// The methods that each value has in the code. A call of an interface could mean them.
const BROUGHT: [&str; 5] = ["clone", "clone_into", "into", "to_owned", "try_into"];

/// Tells of operations whose method would have a name that Rust does not take.
pub fn nameless(document: &str, operations: &[Operation]) -> Result<(), Refusal> {
    let mut report = Report::new(document);
    for operation in operations {
        let name = &operation.name;
        // Since the edition of 2024 `gen` is a word of Rust too.
        let why = if name == "gen" || syn::parse_str::<Ident>(name).is_err() {
            "which Rust does not take"
        } else if BROUGHT.contains(&name.as_str()) {
            "as one that Rust itself brings"
        } else {
            continue;
        };
        report.add(
            &operation.place,
            format!("The method of the interface would be named `{name}`, {why}."),
            "give the operation another `operationId`.",
        );
    }
    if report.problems.is_empty() {
        Ok(())
    } else {
        Err(report.problems.into())
    }
}
