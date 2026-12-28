//! Runs openapi-to-rust, which writes the types, the interface and the routes.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs, process};

use openapi_mcp_contract::{Document, Kind, Problem, Refusal, below, is_mark, parts};
use serde_json::{Map, Value};

use crate::code::{Code, Files, Form, Numbered, Shape, TYPES, VALIDATION};
use crate::folder::collect;
use crate::names::names;
use crate::times::times;
use crate::words::{alike, described};
use crate::{Failure, Plan};

const PROGRAM: &str = "openapi-to-rust";
/// The versions whose code this program knows.
const KNOWN: &str = "0.26.";
/// The folder that it writes.
const FOLDER: &str = "service";

/// What openapi-to-rust wrote.
#[derive(Clone)]
pub struct Service {
    /// The files.
    pub files: Files,
    /// What stands in them, as far as our code speaks of it.
    pub code: Code,
}

impl Service {
    /// Has the service written for these operations of the document.
    ///
    /// # Errors
    ///
    /// Why that cannot be done.
    pub fn write(plan: &Plan) -> Result<Self, Failure> {
        let version = run(Command::new(PROGRAM).arg("--version"))?;
        let version = version.map_err(|said| format!("{PROGRAM} does not work: {said}."))?;
        let version = version.split_whitespace().last().unwrap_or_default();
        if !version.starts_with(KNOWN) {
            return Err(format!(
                "{PROGRAM} is of version {version}, and this program knows the code of \
                 {KNOWN}x only: install that one."
            )
            .into());
        }
        let document = prepared(&plan.joined.document);
        let numbered = Numbered::new(&document);
        let mut files = generate(plan, &numbered.document)?;
        let mut code = Code::read(&files, &numbered).map_err(|what| unknown(&what))?;
        if !plan.joined.is_same() {
            name(plan, &mut files, &mut code)?;
        }
        // The check of a request holds the schemas as they are.
        let mut checked = generate(plan, &document)?;
        let check = checked.remove_entry(VALIDATION);
        files.extend(check);
        let mut files = numbered.told(files).map_err(|what| unknown(&what))?;
        described(&mut files, &plan.document, &plan.operations).map_err(|what| unknown(&what))?;
        alike(&mut files).map_err(|what| unknown(&what))?;
        Ok(Self { files, code })
    }
}

/// Writes the names that types inside of a joined schema would have if it were not.
fn name(plan: &Plan, files: &mut Files, code: &mut Code) -> Result<(), Failure> {
    let apart = Numbered::new(&prepared(&plan.document));
    let written = generate(plan, &apart.document)?;
    let written = Code::read(&written, &apart).map_err(|what| unknown(&what))?;
    let types = files.entry(TYPES.to_owned()).or_default();
    for (name, first) in names(&plan.joined, &written, code) {
        let kind = syn::parse_str(&first).map_err(|error| error.to_string())?;
        let _ = writeln!(types, "pub type {name} = {first};");
        let shape = Shape {
            file: TYPES,
            place: None,
            form: Form::Alias(Box::new(kind)),
        };
        code.types.insert(name, shape);
    }
    Ok(())
}

/// The marks that only name things in the code.
const NAMES: [&str; 2] = ["x-enum-descriptions", "x-enum-varnames"];

/// The document as openapi-to-rust reads it right. It gives some marks a meaning of its own,
/// such as that of `pattern` to `x-pattern`, and here only the settings do that: so it gets
/// none. It takes a parameter whose schema is a reference to a number or a boolean for a
/// text, and then refuses every value of it: so what the reference leads to is written in
/// its place. The summary of an operation is written later, with its description.
fn prepared(document: &Document) -> Document {
    let mut prepared = document.clone();
    for (place, kind) in parts(document) {
        if kind == Kind::Operation {
            prepared.remove(&place, "summary");
        }
        let mut keys = document.keys(&place);
        keys.retain(|key| is_mark(key) && !NAMES.contains(&key.as_str()));
        for key in &keys {
            prepared.remove(&place, key);
        }
    }
    let document = &prepared.clone();
    for (place, _) in parts(document)
        .iter()
        .filter(|(_, kind)| *kind == Kind::Parameter)
    {
        let chain = document.chain(&below(place, "schema"));
        let end = chain.last().and_then(|end| document.at(end));
        let Some(Value::Object(end)) = end.filter(|_| chain.len() > 1) else {
            continue;
        };
        if !is_scalar(end) || end.contains_key("enum") {
            continue;
        }
        let mut whole = Map::new();
        for place in chain.iter().rev() {
            // What stands beside a reference goes before what it leads to.
            let own = document.at(place).and_then(Value::as_object);
            let own = own
                .into_iter()
                .flatten()
                .filter(|(name, _)| *name != "$ref");
            whole.extend(own.map(|(name, value)| (name.clone(), value.clone())));
        }
        prepared.set(place, "schema", Value::Object(whole));
    }
    prepared
}

/// Whether the values of a schema are texts, numbers or booleans.
fn is_scalar(schema: &Map<String, Value>) -> bool {
    let kinds = match schema.get("type") {
        Some(Value::Array(kinds)) => kinds.iter().collect(),
        kind => Vec::from_iter(kind),
    };
    let scalars = ["string", "number", "integer", "boolean", "null"];
    let is_scalar = |kind: &&Value| kind.as_str().is_some_and(|kind| scalars.contains(&kind));
    !kinds.is_empty() && kinds.iter().all(is_scalar)
}

/// What to tell the user when openapi-to-rust wrote something else than it should.
pub fn unknown(what: &str) -> String {
    format!("The code of {PROGRAM} is not what this program knows: {what}.")
}

/// A folder that is gone when it is no longer needed.
#[derive(Debug)]
pub struct Temporary(PathBuf);

impl Temporary {
    /// Makes a folder that only this user can read, with nothing in it.
    ///
    /// # Errors
    ///
    /// When it cannot be made.
    pub fn new(name: &str) -> io::Result<Self> {
        let path = env::temp_dir().join(format!("openapi-mcp-rust-{}-{name}", process::id()));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };
        // Not that of somebody else: a folder that is there already is an error.
        builder.create(&path)?;
        Ok(Self(path))
    }

    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        // Nothing is lost when it stays: the system clears the folder it lies in.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn generate(plan: &Plan, document: &Document) -> Result<Files, Failure> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let operations = plan.operations.iter().map(|operation| &*operation.id);
    let operations: Vec<&str> = operations.collect();
    let name = plan.name.rsplit(['/', '\\']).next().unwrap_or_default();
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let broken = |error: io::Error| format!("The folder for {PROGRAM} cannot be used: {error}.");
    let folder = Temporary::new(&count.to_string()).map_err(broken)?;
    let place = &folder.0;

    let text = document.write().map_err(|error| error.to_string())?;
    fs::write(place.join(name), text).map_err(broken)?;
    let settings = place.join("settings.toml");
    fs::write(&settings, said(name, &operations)).map_err(broken)?;
    let mut command = Command::new(PROGRAM);
    command
        .args(["generate", "--quiet", "--config"])
        .arg(&settings);
    run(command.current_dir(place))?.map_err(|said| {
        let path = format!("{}/", place.display());
        let what = format!("{PROGRAM} does not take it: {}", said.replace(&path, ""));
        let remedy = "change in the document what it speaks of.";
        Refusal::from(vec![Problem::new(&plan.name, what, remedy)])
    })?;

    let mut files = Files::new();
    let written = place.join(FOLDER);
    collect(&written, &written, &mut files).map_err(broken)?;
    times(&mut files).map_err(|what| unknown(&what))?;
    Ok(files)
}

/// The settings of openapi-to-rust. A string of JSON is one of TOML too.
fn said(name: &str, operations: &[&str]) -> String {
    let name = serde_json::json!(name);
    let operations = serde_json::json!(operations);
    format!(
        "[generator]\n\
         spec_path = {name}\n\
         output_dir = \"{FOLDER}\"\n\
         module_name = \"{FOLDER}\"\n\
         [features]\n\
         enable_async_client = false\n\
         [server]\n\
         framework = \"axum\"\n\
         operations = {operations}\n\
         [server.validation]\n\
         enabled = true\n"
    )
}

/// What the program writes when it does its work, or else what it says of the reason.
fn run(command: &mut Command) -> Result<Result<String, String>, String> {
    let output = command.env("RUST_BACKTRACE", "0").output();
    let output = output.map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => format!(
            "{PROGRAM} is not found: install version {KNOWN}x of it, this program \
             has it write the types, the interface and the routes."
        ),
        _ => format!("{PROGRAM} cannot be started: {error}."),
    })?;
    if output.status.success() {
        return Ok(Ok(String::from_utf8_lossy(&output.stdout).into_owned()));
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let lines = said.lines().map(str::trim).filter(|line| !line.is_empty());
    let said = lines.collect::<Vec<_>>().join("\n  ");
    Ok(Err(said.trim_start_matches("Error: ").to_owned()))
}
