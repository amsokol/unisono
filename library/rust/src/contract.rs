//! What the contract of a component says beside its fields: the marks. They are read from its
//! `OpenAPI` document, which is made of the contract, so a new mark needs no change here. The
//! extension that answers for a mark reads it when the program starts.

use std::{
    collections::{BTreeSet, HashMap},
    fmt,
    sync::Arc,
};

use serde_json::{Map, Value};

use crate::extension::Extension;

/// The marks that need no extension: the generated code does what they say, or they only
/// describe.
const OF_THE_FRAMEWORK: [&str; 15] = [
    "x-deprecated",
    "x-enum-values",
    "x-error-code",
    "x-external-documentation",
    "x-idempotent",
    "x-input",
    "x-internal",
    "x-only",
    "x-readonly",
    "x-recommended",
    "x-retryable",
    "x-sensitive",
    "x-since",
    "x-tags",
    "x-unstable",
];

/// Below these keys of `OpenAPI` stand names that somebody has chosen, such as those of fields.
/// They are no marks.
const NAMES: [&str; 18] = [
    "$defs",
    "callbacks",
    "content",
    "dependentSchemas",
    "encoding",
    "headers",
    "links",
    "mapping",
    "parameters",
    "pathItems",
    "paths",
    "patternProperties",
    "properties",
    "requestBodies",
    "responses",
    "schemas",
    "securitySchemes",
    "variables",
];

/// Below these keys stand values, which may hold anything.
const VALUES: [&str; 5] = ["const", "default", "enum", "example", "examples"];

/// Why the contracts keep the program from starting.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Misfit {
    /// The document of the contract is broken.
    #[error("the document of the contract cannot be read: {0}")]
    Unreadable(String),
    /// The document belongs to other code.
    #[error("the operation {0} is not in the document of the contract")]
    NotDescribed(&'static str),
    /// The mark would promise something that nobody does.
    #[error("nobody answers for `{0}`: the program needs an extension for it")]
    NobodyAnswers(String),
    /// An extension does not take the marks of an operation.
    #[error("the operation {0}: {1}")]
    Marks(&'static str, String),
}

/// An operation of the contract, as the generated code names it.
#[derive(Clone, Copy, Debug)]
pub struct Listed {
    /// Its name.
    pub name: &'static str,
    /// Its method of HTTP.
    pub method: &'static str,
    /// Its address.
    pub path: &'static str,
    /// Whether it can be called over HTTP from outside.
    pub over_http: bool,
    /// The name of its tool, when it can be called over MCP.
    pub tool: Option<&'static str>,
}

/// An operation of a component, for an extension.
#[derive(Clone)]
pub struct Operation {
    /// The component.
    pub component: &'static str,
    /// Its name in the contract.
    pub name: &'static str,
    /// Its method of HTTP.
    pub method: &'static str,
    /// Its address, with the names of the parameters in braces.
    pub path: &'static str,
    /// Whether it can be called over HTTP from outside, when the application opens that way.
    pub over_http: bool,
    /// The name of its tool, when it can be called over MCP.
    pub tool: Option<&'static str>,
    /// How a caller may sign in: one of the lists has to be met, and every name in it. An empty
    /// list lets a stranger in, and so it is when there is none.
    pub sign_in: Vec<Vec<String>>,
    marks: Map<String, Value>,
}

impl Operation {
    /// What this mark says, such as `x-journaled`.
    #[must_use]
    pub fn mark(&self, name: &str) -> Option<&Value> {
        self.marks.get(name)
    }
}

impl fmt::Debug for Operation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.component, self.name)
    }
}

/// The contract of a component.
#[derive(Clone, Debug)]
pub struct Contract {
    /// The operations by their names.
    operations: HashMap<&'static str, Arc<Operation>>,
    /// Every mark that is anywhere in it, and every way to sign in.
    used: BTreeSet<String>,
}

impl Contract {
    /// Reads the document, which is that of these operations.
    ///
    /// # Errors
    ///
    /// When it is no document, or that of another contract.
    pub fn read(
        component: &'static str,
        document: &str,
        operations: &[Listed],
    ) -> Result<Self, Misfit> {
        let document: Value = serde_json::from_str(document)
            .map_err(|error| Misfit::Unreadable(error.to_string()))?;
        let mut used = BTreeSet::new();
        collect(&document, &mut used);
        let with_marks = |listed: &Listed| {
            let described = document
                .get("paths")
                .and_then(|paths| {
                    paths
                        .get(listed.path)?
                        .get(listed.method.to_ascii_lowercase())
                })
                .ok_or(Misfit::NotDescribed(listed.name))?;
            let operation = Operation {
                component,
                name: listed.name,
                method: listed.method,
                path: listed.path,
                over_http: listed.over_http,
                tool: listed.tool,
                sign_in: sign_in(described.get("security").or(document.get("security"))),
                marks: marks(described),
            };
            Ok((listed.name, Arc::new(operation)))
        };
        let operations: HashMap<_, _> = operations
            .iter()
            .map(with_marks)
            .collect::<Result<_, _>>()?;
        let ways = operations.values().flat_map(|operation| &operation.sign_in);
        used.extend(ways.flatten().cloned());
        Ok(Self { operations, used })
    }

    /// Lets every extension read its marks. One that nobody answers for would say something that
    /// is not so.
    pub(crate) fn understood(&self, extensions: &[Arc<dyn Extension>]) -> Result<(), Misfit> {
        let answers = |mark: &str| {
            OF_THE_FRAMEWORK.contains(&mark)
                || extensions
                    .iter()
                    .any(|extension| extension.marks().contains(&mark))
        };
        if let Some(mark) = self.used.iter().find(|mark| !answers(mark)) {
            return Err(Misfit::NobodyAnswers(mark.clone()));
        }
        for operation in self.in_order() {
            for extension in extensions {
                let read = extension.read(operation);
                read.map_err(|why| Misfit::Marks(operation.name, why))?;
            }
        }
        Ok(())
    }

    /// The operations by the alphabet, so that the same mistake is always told in the same words.
    pub(crate) fn in_order(&self) -> Vec<&Arc<Operation>> {
        let mut operations: Vec<_> = self.operations.values().collect();
        operations.sort_unstable_by_key(|operation| operation.name);
        operations
    }

    pub(crate) fn operation(&self, name: &str) -> Option<&Arc<Operation>> {
        self.operations.get(name)
    }
}

/// The names of the ways to sign in, from `security`.
fn sign_in(security: Option<&Value>) -> Vec<Vec<String>> {
    let lists = security.and_then(Value::as_array).into_iter().flatten();
    let names = |list: &Value| {
        let names = list.as_object().into_iter().flatten();
        names.map(|(name, _)| name.clone()).collect()
    };
    lists.map(names).collect()
}

/// The marks of this part of the document.
fn marks(part: &Value) -> Map<String, Value> {
    let members = part
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.starts_with("x-"));
    members
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// Notes the names of all marks below this part.
fn collect(part: &Value, used: &mut BTreeSet<String>) {
    match part {
        Value::Object(members) => {
            for (name, value) in members {
                if name.starts_with("x-") {
                    used.insert(name.clone());
                } else if let (true, Value::Object(chosen)) = (NAMES.contains(&&**name), value) {
                    chosen.values().for_each(|value| collect(value, used));
                } else if !VALUES.contains(&&**name) {
                    collect(value, used);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect(item, used)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCUMENT: &str = r#"{
        "security": [{ "token": [] }],
        "x-of-the-service": { "x-inside-of-a-mark": 1 },
        "paths": { "/a": {
            "get": {
                "x-of-the-operation": ["b"],
                "parameters": [{ "name": "c", "schema": { "x-in-a-list": 1 } }],
                "responses": { "200": { "headers": {
                    "x-name-of-a-header": { "schema": { "x-of-a-header": 1 } }
                } } }
            },
            "put": { "security": [{ "token": [] }, {}] }
        } },
        "components": { "schemas": {
            "x-name-of-a-type": { "properties": {
                "x-name-of-a-field": { "x-of-a-field": 1, "properties": {} }
            } },
            "Example": { "default": { "x-in-a-value": 1 }, "enum": [{ "x-in-a-value": 1 }] }
        } }
    }"#;

    const A: Listed = Listed {
        name: "A",
        method: "GET",
        path: "/a",
        over_http: false,
        tool: Some("a"),
    };
    const B: Listed = Listed {
        name: "B",
        method: "PUT",
        ..A
    };

    #[test]
    fn marks_are_found_wherever_they_stand_and_names_are_no_marks() {
        let contract = Contract::read("letters", DOCUMENT, &[A, B]).unwrap();
        let expected = [
            "token",
            "x-in-a-list",
            "x-of-a-field",
            "x-of-a-header",
            "x-of-the-operation",
            "x-of-the-service",
        ];
        assert_eq!(contract.used.iter().collect::<Vec<_>>(), expected);
        let mark = contract
            .operation("A")
            .and_then(|a| a.mark("x-of-the-operation"));
        assert_eq!(mark, Some(&serde_json::json!(["b"])));
    }

    #[test]
    fn an_operation_that_says_nothing_of_the_sign_in_has_that_of_the_service() {
        let contract = Contract::read("letters", DOCUMENT, &[A, B]).unwrap();
        let sign_in = |name| contract.operation(name).unwrap().sign_in.clone();
        assert_eq!(sign_in("A"), [["token"]]);
        assert_eq!(sign_in("B"), [vec!["token".to_owned()], vec![]]);
    }

    #[test]
    fn a_document_that_does_not_describe_the_operations_is_refused() {
        let wrong = Listed {
            method: "POST",
            ..A
        };
        let read = Contract::read("letters", DOCUMENT, &[wrong]);
        assert!(matches!(read, Err(Misfit::NotDescribed("A"))));
        let read = Contract::read("letters", "{", &[]);
        assert!(matches!(read, Err(Misfit::Unreadable(_))));
    }
}
