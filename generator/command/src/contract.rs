//! From a contract in Smithy to its `OpenAPI` document.

use std::io;
use std::path::{Path, PathBuf, absolute};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fs, str::FromStr as _};

use openapi_mcp_contract::{Problem, Refusal, Source, read};
use openapi_mcp_rust::{Failure, Temporary};
use serde_json::{Value, json};
use smithy_openapi_marks::{Constant, complete};

/// The files in Smithy of the framework.
const OF_THE_FRAMEWORK: [(&str, &str); 2] = [
    (
        "calls.v1.smithy",
        include_str!("../../../library/calls.v1.smithy"),
    ),
    (
        "sign-in.v1.smithy",
        include_str!("../../../extensions/sign-in/sign-in.v1.smithy"),
    ),
];

/// What `smithy build` is told, without the files and the service, and the checksums of its
/// plugins.
const BUILD: &str = include_str!("../smithy/smithy-build.json");
const LOCK: &str = include_str!("../smithy/smithy-lock.json");

/// The trait that says the code of an error.
const ERROR_CODE: &str = "unisono.calls.v1#errorCode=code";

const PROGRAM: &str = "smithy";

/// The files in Smithy that lie in the folder, and these too.
pub(crate) fn files(folder: &Path, more: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().is_some_and(|kind| kind == "smithy") {
            files.push(path);
        }
    }
    files.sort();
    files.extend(more.iter().map(|path| folder.join(path)));
    Ok(files)
}

/// Has the document of the service written from these files.
pub(crate) fn document(name: &str, service: &str, files: &[PathBuf]) -> Result<String, Failure> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let broken = |error: io::Error| format!("The folder for {PROGRAM} cannot be used: {error}.");
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let folder = Temporary::new(&format!("smithy-{count}")).map_err(broken)?;
    let folder = folder.path();
    let mut sources = Vec::new();
    for path in files {
        sources.push(absolute(path).map_err(broken)?);
    }
    for (name, text) in OF_THE_FRAMEWORK {
        let path = folder.join(name);
        fs::write(&path, text).map_err(broken)?;
        sources.push(path);
    }
    let told = build(service, &sources).map_err(|error| error.to_string())?;
    fs::write(folder.join("smithy-build.json"), told).map_err(broken)?;
    fs::write(folder.join("smithy-lock.json"), LOCK).map_err(broken)?;

    let output = Command::new(PROGRAM)
        .args(["build", "--quiet", "--no-color", "--output", "build"])
        .current_dir(folder)
        .output();
    let output = output.map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => format!(
            "{PROGRAM} is not found: install the command line of Smithy, \
             https://smithy.io/2.0/guides/smithy-cli."
        ),
        _ => format!("{PROGRAM} cannot be started: {error}."),
    })?;
    if !output.status.success() {
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8_lossy(&said);
        let lines = said.lines().map(str::trim_end);
        let lines: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
        let what = format!(
            "{PROGRAM} does not take the contract:\n{}",
            lines.join("\n")
        );
        let remedy = "correct what it speaks of.";
        return Err(Refusal::from(vec![Problem::new(name, what, remedy)]).into());
    }

    let built = folder.join("build/server");
    let model = built.join("model/model.json");
    let id = service.split_once('#').map_or(service, |(_, name)| name);
    let openapi = built.join(format!("openapi/{id}.openapi.json"));
    let there = "open an issue at https://github.com/amsokol/unisono/issues.";
    let (model_text, openapi_text) = (read(&model, there)?, read(&openapi, there)?);
    let (model, openapi) = (model.display().to_string(), openapi.display().to_string());
    let code = Constant::from_str(ERROR_CODE)?;
    let whole = complete(
        Source {
            name: &model,
            text: &model_text,
        },
        Source {
            name: &openapi,
            text: &openapi_text,
        },
        service,
        &[code],
    );
    Ok(whole?)
}

/// What `smithy build` is told.
fn build(service: &str, sources: &[PathBuf]) -> serde_json::Result<String> {
    let mut build: Value = serde_json::from_str(BUILD)?;
    let plugin = "/projections/server/plugins/openapi/service";
    if let Some(place) = build.pointer_mut(plugin) {
        *place = json!(service);
    }
    if let Some(place) = build.pointer_mut("/sources") {
        *place = json!(sources);
    }
    serde_json::to_string(&build)
}
