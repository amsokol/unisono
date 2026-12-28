//! Writes the code of components from their contracts. It joins what the other programs of the
//! generator do into one step: Smithy, the marks, the code of the component and the clients of
//! those that it calls.

mod contract;
mod marks;
mod settings;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf, absolute};
use std::{fs, io, thread};

pub use openapi_mcp_rust::Failure;

use openapi_mcp_contract::{Document, Problem, Refusal, Source, read, snake};
use openapi_mcp_rust::{Files, Folder, Plan, Wanted, client, files};

use crate::settings::Settings;

/// The file that makes a folder a component.
const SETTINGS: &str = "component.toml";
/// The contract, as other components and programs read it.
const DOCUMENT: &str = "openapi.json";
/// The module with the code of the contract.
const API: &str = "api";

/// How many contracts are built at the same time: Smithy takes several cores for each.
const AT_ONCE: usize = 4;

/// What was made of a component. Nothing of it is written yet.
#[derive(Debug)]
pub struct Made {
    /// Its document, and what stands there now.
    document: PathBuf,
    old: Option<String>,
    new: String,
    /// The folders with code, and what belongs into each.
    code: Vec<(Folder, Files)>,
}

impl Made {
    /// The files that are not what would be written now, with what is wrong with each.
    #[must_use]
    pub fn stale(&self) -> Vec<String> {
        let document = match &self.old {
            Some(old) if *old == self.new => None,
            Some(_) => Some("is not what would be written now"),
            None => Some("is missing"),
        };
        let document = document.map(|what| format!("{} {what}", self.document.display()));
        let code = self.code.iter();
        let code = code.flat_map(|(folder, files)| folder.stale(files));
        document.into_iter().chain(code).collect()
    }

    /// Writes the files that changed and takes away those that are no longer needed.
    ///
    /// # Errors
    ///
    /// Why a file cannot be changed.
    pub fn write(&self) -> Result<(), Failure> {
        if self.old.as_ref() != Some(&self.new) {
            fs::write(&self.document, &self.new).map_err(|error| {
                let path = self.document.display();
                format!("cannot write {path}: {error}")
            })?;
        }
        for (folder, files) in &self.code {
            folder.write(files)?;
        }
        Ok(())
    }
}

/// A folder with a contract.
struct Component {
    folder: PathBuf,
    /// The path of its settings, for messages.
    name: String,
    settings: Settings,
}

/// Makes the documents and the code of every component in the folder and below it.
///
/// # Errors
///
/// A [`Failure`] with what was found in the first step that cannot be done.
pub fn make(folder: &Path) -> Result<Vec<Made>, Failure> {
    let mut found = Vec::new();
    look(folder, &mut found)
        .map_err(|error| format!("cannot read {}: {error}", folder.display()))?;
    if found.is_empty() {
        let folder = folder.display();
        return Err(format!(
            "There is no {SETTINGS} in {folder} or below it.\n  What to do: name a folder that holds a component."
        )
        .into());
    }
    found.sort();
    let mut components = Vec::new();
    for folder in found {
        let path = folder.join(SETTINGS);
        let (name, text) = (
            path.display().to_string(),
            read(&path, "write the settings into it.")?,
        );
        let settings = Settings::read(Source {
            name: &name,
            text: &text,
        });
        components.push(Component {
            folder,
            name,
            settings: settings.map_err(|problem| Refusal::from(vec![problem]))?,
        });
    }

    let documents = each(&components, Component::document)?;
    let paths = components
        .iter()
        .map(|component| absolute(component.folder.join(DOCUMENT)));
    let paths: Vec<_> = paths
        .collect::<io::Result<_>>()
        .map_err(|error| error.to_string())?;
    let fresh: BTreeMap<_, _> = paths
        .iter()
        .map(|path| plain(path))
        .zip(documents)
        .collect();
    each(&components, |component| component.made(&fresh))
}

/// Does the same with each component, some at the same time.
fn each<Done: Send>(
    components: &[Component],
    work: impl Fn(&Component) -> Result<Done, Failure> + Sync,
) -> Result<Vec<Done>, Failure> {
    let mut all = Vec::new();
    for some in components.chunks(AT_ONCE) {
        let done: Vec<_> = thread::scope(|scope| {
            let begun = some.iter().map(|one| scope.spawn(|| work(one)));
            let begun: Vec<_> = begun.collect();
            let done = begun.into_iter().map(thread::ScopedJoinHandle::join);
            done.collect()
        });
        for done in done {
            all.push(done.map_err(|_| "The program broke, which is a mistake in it.".to_owned())??);
        }
    }
    Ok(all)
}

/// Finds the folders with settings. Those with a dot are of tools, and `target` is of Cargo.
fn look(folder: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type()?.is_dir() {
            if !name.starts_with('.') && !["node_modules", "target"].contains(&&*name) {
                look(&entry.path(), found)?;
            }
        } else if name == SETTINGS {
            found.push(folder.to_owned());
        }
    }
    Ok(())
}

/// The path without `.` and `..`, so that two ways to one file are the same.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                plain.pop();
            }
            std::path::Component::CurDir => {}
            part => plain.push(part),
        }
    }
    plain
}

impl Component {
    fn document(&self) -> Result<String, Failure> {
        let files = contract::files(&self.folder, &self.settings.smithy);
        let files =
            files.map_err(|error| format!("cannot read {}: {error}", self.folder.display()))?;
        contract::document(&self.name, &self.settings.service, &files)
    }

    /// The documents that were made now stand here by their paths.
    fn made(&self, fresh: &BTreeMap<PathBuf, String>) -> Result<Made, Failure> {
        let document = self.folder.join(DOCUMENT);
        let new = self.text(&document, fresh)?;
        let mut code = Vec::new();
        if let Some(rust) = &self.settings.rust {
            let output = self.folder.join(&rust.output);
            let (name, whole) = parsed(&document, &new)?;
            let actions = marks::of(&whole);
            let plan = Plan::of((&name, whole), (&self.name, &actions), true)?;
            code.push((Folder::read(output.join(API))?, files(&plan)?));
            for (called, calls) in &self.settings.calls {
                let module = snake(called);
                if module == API || module.is_empty() {
                    let what = format!(
                        "The component `{called}` cannot be called: its module would have the name `{module}`."
                    );
                    let problem = Problem::new(&self.name, what, "give it another name.");
                    return Err(Refusal::from(vec![problem]).into());
                }
                let document = self.folder.join(&calls.contract);
                let text = self.text(&document, fresh)?;
                let (name, whole) = parsed(&document, &text)?;
                let actions = marks::of(&whole);
                let wanted = Wanted {
                    component: called,
                    operations: &calls.operations,
                    said_in: &self.name,
                };
                let files = client((&name, whole), &actions, wanted)?;
                code.push((Folder::read(output.join(module))?, files));
            }
        }
        Ok(Made {
            old: fs::read_to_string(&document).ok(),
            document,
            new,
            code,
        })
    }

    /// The text of a document: that which was made now, or else that of the file.
    fn text(&self, path: &Path, fresh: &BTreeMap<PathBuf, String>) -> Result<String, Failure> {
        let place = absolute(path).map_err(|error| error.to_string())?;
        if let Some(text) = fresh.get(&plain(&place)) {
            return Ok(text.clone());
        }
        let remedy = format!(
            "name in {} the {DOCUMENT} of the component that is called.",
            self.name
        );
        Ok(read(path, &remedy)?)
    }
}

fn parsed(path: &Path, text: &str) -> Result<(String, Document), Failure> {
    let name = path.display().to_string();
    let source = Source { name: &name, text };
    let whole = Document::read(source, "give a whole document.", "write it in version 3.1.");
    let whole = whole.map_err(|problem| Refusal::from(vec![problem]))?;
    Ok((name, whole))
}
