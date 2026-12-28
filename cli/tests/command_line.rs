//! What the command answers when there is nothing for it to do, and when something is wrong
//! before any other program is needed. What it writes is the example, which is compared with
//! what the contracts give now.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, io};

/// An empty folder of the test's own.
fn folder(name: &str) -> io::Result<PathBuf> {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    if folder.exists() {
        fs::remove_dir_all(&folder)?;
    }
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// The exit status and what is said, with bare names for the files in the folder. No other
/// program is found.
fn check(folder: &Path) -> io::Result<(Option<i32>, String)> {
    let output = Command::new(env!("CARGO_BIN_EXE_unisono"))
        .args(["check", "."])
        .current_dir(folder)
        .env("PATH", "")
        .output()?;
    let said = String::from_utf8_lossy(&output.stderr);
    Ok((output.status.code(), said.replace(['\r', '\\'], "")))
}

#[test]
fn a_folder_without_a_component_is_told_so() {
    let folder = folder("nothing").unwrap();
    // It is that of a tool, and not looked into.
    fs::create_dir(folder.join(".git")).unwrap();
    fs::write(folder.join(".git/component.toml"), "").unwrap();
    let expected = "There is no component.toml in . or below it.\n  \
         What to do: name a folder that holds a component.\n";
    assert_eq!(check(&folder).unwrap(), (Some(2), expected.to_owned()));
}

#[test]
fn a_setting_that_is_none_is_refused() {
    let folder = folder("setting").unwrap();
    let settings = "service = \"a.b#C\"\noutput = \"src\"\n";
    fs::write(folder.join("component.toml"), settings).unwrap();
    let (code, said) = check(&folder).unwrap();
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("component.toml:2\n"), "{said}");
    assert!(said.contains("unknown field `output`"), "{said}");
}

#[test]
fn without_smithy_it_says_what_to_install() {
    let folder = folder("no-smithy").unwrap();
    let settings = "service = \"a.b#C\"\n";
    fs::write(folder.join("component.toml"), settings).unwrap();
    let (code, said) = check(&folder).unwrap();
    assert_eq!(code, Some(2), "{said}");
    assert!(said.starts_with("smithy is not found: install"), "{said}");
}
