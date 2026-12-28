//! The list of the crates that the code needs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// What the files of this program need beside what those of openapi-to-rust do: the name,
/// the version, whether the default features are left out, and the features. The versions are
/// those of the `Cargo.toml` at the root, with which the examples are built: a test compares
/// them. Without `idna` two formats would not be checked.
const OWN: [(&str, &str, bool, &[&str]); 8] = [
    ("async-trait", "0.1", false, &[]),
    ("axum", "0.8", true, &["json"]),
    ("futures-util", "0.3", true, &["std"]),
    ("jsonschema", "0.67", true, &["idna"]),
    ("rmcp", "3.17", true, &["server"]),
    ("serde_json", "1", false, &[]),
    ("serde_path_to_error", "0.1", false, &[]),
    ("tokio", "1", false, &["rt", "sync"]),
];

/// Takes the place of chrono: see the module `times`.
const JIFF: (&str, &str, bool, &[&str]) = ("jiff", "1", true, &["serde", "std"]);

struct Need {
    version: String,
    bare: bool,
    features: BTreeSet<String>,
}

/// What the files of a client need beside what the types do.
const OF_CLIENT: [(&str, &str, bool, &[&str]); 1] = [("unisono", "0.0.0", false, &[])];

/// Joins the list of openapi-to-rust with ours.
///
/// # Errors
///
/// What of theirs cannot be read.
pub fn needs(theirs: &str) -> Result<String, String> {
    let mut needs = read(theirs)?;
    let jiff = needs.remove("chrono").map(|_| JIFF);
    // openapi-to-rust asks for an older one. Its code works with ours too, and a program
    // should not need both.
    needs.remove("jsonschema");
    add(&mut needs, OWN.into_iter().chain(jiff));
    Ok(written(needs))
}

/// The list for a client, of which these types are a part.
///
/// # Errors
///
/// What of theirs cannot be read.
pub fn needs_of_client(theirs: &str, types: &str) -> Result<String, String> {
    let mut needs = read(theirs)?;
    let jiff = needs.remove("chrono").map(|_| JIFF);
    add(&mut needs, jiff.into_iter());
    needs.retain(|name, _| types.contains(&format!("{}::", name.replace('-', "_"))));
    add(&mut needs, OF_CLIENT.into_iter());
    Ok(written(needs))
}

/// Reads the list of openapi-to-rust.
fn read(theirs: &str) -> Result<BTreeMap<String, Need>, String> {
    let unknown = |what: &str| format!("REQUIRED_DEPS.toml cannot be read: {what}");
    let table: toml::Table = toml::from_str(theirs).map_err(|error| unknown(error.message()))?;
    let crates = table.get("dependencies").and_then(toml::Value::as_table);
    let mut needs: BTreeMap<String, Need> = BTreeMap::new();
    for (name, said) in crates.into_iter().flatten() {
        let own = said.as_table();
        let version = own.map_or(Some(said), |own| own.get("version"));
        let Some(version) = version.and_then(toml::Value::as_str) else {
            return Err(unknown(&format!("`{name}` has no version")));
        };
        let bare = own.and_then(|own| own.get("default-features"));
        let features = own.and_then(|own| own.get("features")?.as_array());
        let features = features
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str);
        let need = Need {
            version: version.to_owned(),
            bare: bare.and_then(toml::Value::as_bool) == Some(false),
            features: features.map(ToOwned::to_owned).collect(),
        };
        needs.insert(name.clone(), need);
    }
    Ok(needs)
}

/// Adds crates of ours to the list.
fn add<'a>(
    needs: &mut BTreeMap<String, Need>,
    more: impl Iterator<Item = (&'a str, &'a str, bool, &'a [&'a str])>,
) {
    for (name, version, bare, features) in more {
        let need = needs.entry(name.to_owned()).or_insert_with(|| Need {
            version: version.to_owned(),
            bare,
            features: BTreeSet::new(),
        });
        need.bare &= bare;
        need.features
            .extend(features.iter().map(ToString::to_string));
    }
}

fn written(needs: BTreeMap<String, Need>) -> String {
    let mut text = String::from(
        "# Written by openapi-mcp-rust: what the code beside it needs. Add it to your Cargo.toml.\n\n[dependencies]\n",
    );
    for (name, need) in needs {
        let mut rest = String::new();
        if need.bare {
            rest.push_str(", default-features = false");
        }
        if !need.features.is_empty() {
            let features: Vec<_> = need
                .features
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect();
            let _ = write!(rest, ", features = [{}]", features.join(", "));
        }
        let version = need.version;
        let _ = if rest.is_empty() {
            writeln!(text, "{name} = \"{version}\"")
        } else {
            writeln!(text, "{name} = {{ version = \"{version}\"{rest} }}")
        };
    }
    text
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{JIFF, OWN, needs};

    fn version(said: &toml::Value) -> Option<&str> {
        said.get("version").unwrap_or(said).as_str()
    }

    /// The code is tried with the versions at the root alone, so no other may be asked for.
    #[test]
    fn every_version_is_one_that_the_examples_are_built_with() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let read = |path: &str| -> toml::Table {
            toml::from_str(&fs::read_to_string(root.join(path)).unwrap()).unwrap()
        };
        let workspace = read("Cargo.toml");
        let tried = workspace["workspace"]["dependencies"].as_table().unwrap();
        let mut asked: Vec<(String, String)> = Vec::new();
        for (name, version, ..) in OWN.into_iter().chain([JIFF]) {
            asked.push((name.to_owned(), version.to_owned()));
            if name == "jsonschema" {
                // By this one the generator looks at the patterns that `jsonschema` will read.
                asked.push(("jsonschema-regex".to_owned(), version.to_owned()));
            }
        }
        // What openapi-to-rust asks for stands only in what is written.
        for example in ["by-hand", "library"] {
            let list = read(&format!(
                "generator/examples/{example}/rust/src/api/REQUIRED_DEPS.toml"
            ));
            for (name, said) in list["dependencies"].as_table().unwrap() {
                asked.push((name.clone(), version(said).unwrap().to_owned()));
            }
        }
        let wrong: Vec<_> = asked
            .iter()
            .filter_map(|(name, asked)| {
                let tried = tried.get(name).and_then(version);
                let agrees = tried
                    .is_some_and(|tried| tried == asked || tried.starts_with(&format!("{asked}.")));
                (!agrees).then(|| format!("{name}: asked for {asked}, tried with {tried:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn the_two_lists_become_one() {
        let theirs = r#"
            [dependencies]
            axum = { version = "0.8", features = ["macros"] }
            chrono = { version = "0.4", features = ["serde"] }
            jsonschema = { version = "0.49", default-features = false }
            url = "2"
        "#;
        let expected = r#"
axum = { version = "0.8", features = ["json", "macros"] }
futures-util = { version = "0.3", default-features = false, features = ["std"] }
jiff = { version = "1", default-features = false, features = ["serde", "std"] }
jsonschema = { version = "0.67", default-features = false, features = ["idna"] }
rmcp = { version = "3.17", default-features = false, features = ["server"] }
serde_json = "1"
serde_path_to_error = "0.1"
tokio = { version = "1", features = ["rt", "sync"] }
url = "2"
"#;
        let list = needs(theirs).unwrap();
        assert!(list.ends_with(expected), "{list}");
    }
}
