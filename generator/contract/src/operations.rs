//! The operations of a document, and what of them the programs do not take yet.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::marks::{Called, Marks};
use crate::report::Report;
use crate::tools::{self, Tool};
use crate::walk::{Kind, METHODS, is_mark, parts};
use crate::{Document, Problem, below, key, snake};

/// What helps when an operation cannot be a tool.
pub const ONLY_HTTP: &str = "let the operation be called only over HTTP, by a mark with the action \"http\" in the settings.";
const ONE_ARGUMENT: &str = "rename one of them.";

/// An operation of the document.
#[derive(Clone, Debug)]
pub struct Operation {
    /// Its place in the document.
    pub place: String,
    /// Its `operationId`.
    pub id: String,
    /// The same in small letters with `_` between the words: the name of the tool.
    pub name: String,
    /// The method of HTTP, in capitals.
    pub method: String,
    /// The address, with the names of its parameters in braces.
    pub path: String,
    /// From where it can be called.
    pub called: Called,
    /// The parameters: those of the address first, then those of the operation.
    pub parameters: Vec<Parameter>,
    /// The body, when it has one.
    pub body: Option<Body>,
    /// Who may call: one of the lists has to be met, and every requirement in it.
    pub security: Vec<Vec<Requirement>>,
    /// The tool, when the operation is one.
    pub tool: Option<Tool>,
}

/// A parameter of an operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Parameter {
    /// The place of its description, behind any reference.
    pub place: String,
    /// The name, as a caller writes it.
    pub name: String,
    /// Where of a request it stands: `path`, `query`, `header` or `cookie`.
    pub within: String,
    /// The place of its schema.
    pub schema: String,
    /// Whether a call without it is refused.
    pub required: bool,
}

/// The body of a request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Body {
    /// The place of its description, behind any reference.
    pub place: String,
    /// The place of the schema of its JSON, when it is JSON.
    pub schema: Option<String>,
    /// Whether a call without it is refused.
    pub required: bool,
}

/// A way in that a caller has to show, by its name in `securitySchemes`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Requirement {
    /// The name of the way in.
    pub scheme: String,
    /// The scopes or roles that are asked for.
    pub scopes: Vec<String>,
}

/// Reads the operations of a document, in the order of their addresses.
///
/// # Errors
///
/// What cannot be followed in the document, and what the programs do not take yet.
pub fn operations(
    (name, document): (&str, &Document),
    marks: &Marks,
) -> Result<Vec<Operation>, Vec<Problem>> {
    let mut report = Report::new(name);
    followed(document, &mut report);
    left_out(document, &mut report);
    let mut operations = Vec::new();
    if report.problems.is_empty() {
        let mut reader = Reader {
            document,
            marks,
            report: &mut report,
        };
        operations = reader.operations();
    }
    if report.problems.is_empty() {
        Ok(operations)
    } else {
        Err(report.problems)
    }
}

/// Tells of references that cannot be followed, and of keys of schemas that change how
/// references are read.
fn followed(document: &Document, report: &mut Report) {
    for (place, kind) in parts(document) {
        let Some(Value::Object(object)) = document.at(&place) else {
            continue;
        };
        if kind == Kind::Schema {
            let keys = ["$anchor", "$dynamicAnchor", "$dynamicRef", "$id", "$schema"];
            for key in keys.iter().filter(|key| object.contains_key(**key)) {
                report.add(
                    &place,
                    format!("The key `{key}` is not taken yet."),
                    "take it out, and refer to a schema by its place in the document.",
                );
            }
        }
        let Some(Value::String(reference)) = object.get("$ref") else {
            continue;
        };
        let target = reference.strip_prefix('#');
        if kind == Kind::Address {
            report.add(
                &place,
                "The operations stand behind a reference, which is not taken yet.",
                "write them here.",
            );
        } else if target.is_none() {
            report.add(
                &place,
                format!("The reference `{reference}` leads out of the document."),
                "write what it leads to into the document.",
            );
        } else if !target.is_some_and(|target| document.at(target).is_some_and(Value::is_object)) {
            report.add(
                &place,
                format!("The reference `{reference}` leads to nothing."),
                "correct it.",
            );
        } else if document.resolve(&document.end(&place)) == place {
            report.add(
                &place,
                format!("The reference `{reference}` leads back to itself."),
                "say here what the value is.",
            );
        } else if kind == Kind::Schema
            && target
                .and_then(|target| target.strip_prefix("/components/schemas/"))
                .is_none_or(|name| name.contains('/'))
        {
            report.add(
                &place,
                format!("The reference `{reference}` leads into another schema."),
                "give what it leads to a name in `components/schemas` and refer to that.",
            );
        }
    }
}

/// Tells of what no code is written for: requests that the service sends, and all types of a
/// body but one.
fn left_out(document: &Document, report: &mut Report) {
    for (place, kind) in parts(document) {
        let sent = match kind {
            Kind::Document => document.find(&place, "webhooks"),
            Kind::Operation => document.find(&place, "callbacks"),
            _ => None,
        };
        if let Some(sent) = sent.filter(|sent| !document.keys(sent).is_empty()) {
            report.add(
                &sent,
                "These are requests that the service itself sends, and no code is written for them yet.",
                "take them out of the document.",
            );
        }
        let content = document.keys(&below(&place, "content"));
        if matches!(kind, Kind::Body | Kind::Answer) && content.len() > 1 {
            let content = tools::kinds(&content);
            report.add(
                &place,
                format!("It can be {content}, and code is written only for one type yet."),
                "leave one of them in the document.",
            );
        }
    }
}

/// The place of what `content` says of JSON.
fn json(document: &Document, content: &str) -> Option<String> {
    let bare = |kind: &String| {
        let kind = kind.split(';').next().unwrap_or_default();
        kind.trim().to_ascii_lowercase()
    };
    let kinds = document.keys(content);
    let plain = kinds.iter().find(|kind| bare(kind) == "application/json");
    let kind = plain.or_else(|| kinds.iter().find(|kind| bare(kind).ends_with("+json")))?;
    Some(below(content, kind))
}

struct Reader<'a> {
    document: &'a Document,
    marks: &'a Marks,
    report: &'a mut Report,
}

impl Reader<'_> {
    fn operations(&mut self) -> Vec<Operation> {
        let mut operations: Vec<Operation> = Vec::new();
        for path in self.document.keys("/paths") {
            if is_mark(&path) {
                continue;
            }
            let address = below("/paths", &path);
            self.segments(&address, &path);
            for method in METHODS {
                if let Some(place) = self.document.find(&address, method)
                    && let Some(operation) = self.operation(&address, &place)
                {
                    self.names(&operations, &operation);
                    operations.push(operation);
                }
            }
        }
        if operations.is_empty() && self.report.problems.is_empty() {
            let what = "The document has no operations.";
            self.report.add("/paths", what, "describe at least one.");
        }
        operations
    }

    /// Tells of a parameter such as `{path+}`, by which some contracts mean the rest of an
    /// address. Over HTTP it would hold one part of it.
    fn segments(&mut self, address: &str, path: &str) {
        let names = path.split('/').filter(|part| part.ends_with("+}"));
        for name in names {
            self.report.add(
                address,
                format!(
                    "The parameter `{name}` holds several parts of the address, and OpenAPI knows only one."
                ),
                "give each part a parameter of its own, or move the value into the query.",
            );
        }
    }

    /// Tells when an operation has the name of another.
    fn names(&mut self, others: &[Operation], operation: &Operation) {
        let place = &operation.place;
        if let Some(other) = others.iter().find(|other| other.id == operation.id) {
            let (id, other) = (&operation.id, &other.place);
            self.report.add(
                place,
                format!("The `operationId` {id} is that of #{other} too."),
                "give each operation one of its own.",
            );
        } else if let Some(other) = others.iter().find(|other| other.name == operation.name) {
            let (name, other) = (&operation.name, &other.place);
            self.report.add(
                place,
                format!("The tool would be named `{name}`, as that of #{other}."),
                "change one `operationId`, so that they differ in more than capitals and dashes.",
            );
        }
    }

    fn operation(&mut self, address: &str, place: &str) -> Option<Operation> {
        let id = self.document.text(place, "operationId").to_owned();
        if id.is_empty() {
            self.report.add(
                place,
                "The operation has no `operationId`.",
                "give it one, since the tool and the method of the interface are named after it.",
            );
            return None;
        }
        let name = snake(&id);
        if !(1..=128).contains(&name.len()) {
            self.report.add(
                place,
                format!("The `operationId` {id} gives no name of a tool."),
                "write it with letters and digits of ASCII, 128 at most.",
            );
            return None;
        }
        let mut operation = Operation {
            place: place.to_owned(),
            id,
            name,
            method: key(place).to_ascii_uppercase(),
            path: key(address),
            called: self.marks.called(place),
            parameters: self.parameters(address, place),
            body: self.body(place),
            security: self.security(place),
            tool: None,
        };
        if operation.called.over_mcp() {
            self.arguments(&operation);
            operation.tool = tools::tool(self.document, self.marks, self.report, &operation);
        }
        Some(operation)
    }

    /// The parameters of the address, then those of the operation, which may take the
    /// place of one of the address.
    fn parameters(&mut self, address: &str, operation: &str) -> Vec<Parameter> {
        let mut found: BTreeMap<(String, String), usize> = BTreeMap::new();
        let mut parameters: Vec<Parameter> = Vec::new();
        for holder in [address, operation] {
            for place in self.document.items(&below(holder, "parameters")) {
                let place = self.document.end(&place);
                let name = self.document.text(&place, "name").to_owned();
                let within = self.document.text(&place, "in").to_owned();
                if within == "header" && passed_over(&name) {
                    self.report.add(
                        &place,
                        format!("OpenAPI passes over a header parameter with the name `{name}`."),
                        "take it out. Who may call stands in `security`, the type of a body in `content`.",
                    );
                    continue;
                }
                let Some(schema) = self.document.find(&place, "schema") else {
                    self.report.add(
                        &place,
                        "The parameter has no `schema`.",
                        "describe it with `schema`, `content` is not taken yet.",
                    );
                    continue;
                };
                let parameter = Parameter {
                    required: self.document.says(&place, "required"),
                    place,
                    name: name.clone(),
                    within: within.clone(),
                    schema,
                };
                let index = *found.entry((within, name)).or_insert(parameters.len());
                match parameters.get_mut(index) {
                    Some(slot) => *slot = parameter,
                    None => parameters.push(parameter),
                }
            }
        }
        parameters
    }

    fn body(&self, operation: &str) -> Option<Body> {
        let place = self.document.find(operation, "requestBody")?;
        let place = self.document.end(&place);
        let content = below(&place, "content");
        if self.document.keys(&content).is_empty() {
            return None;
        }
        let media = json(self.document, &content);
        Some(Body {
            schema: media.map(|media| below(&media, "schema")),
            required: self.document.says(&place, "required"),
            place,
        })
    }

    fn security(&self, operation: &str) -> Vec<Vec<Requirement>> {
        let own = self.document.find(operation, "security");
        let place = own.unwrap_or_else(|| "/security".to_owned());
        let lists = self.document.at(&place).and_then(Value::as_array);
        let requirement = |(scheme, scopes): (&String, &Value)| {
            let scopes = scopes.as_array().into_iter().flatten();
            let scopes = scopes.filter_map(Value::as_str).map(ToOwned::to_owned);
            Requirement {
                scheme: scheme.clone(),
                scopes: scopes.collect(),
            }
        };
        let lists = lists.into_iter().flatten().filter_map(Value::as_object);
        lists
            .map(|list: &Map<String, Value>| list.iter().map(requirement).collect())
            .collect()
    }

    /// Tells when two arguments of a tool would have one name.
    fn arguments(&mut self, operation: &Operation) {
        let mut seen: Vec<&str> = Vec::new();
        for parameter in &operation.parameters {
            if seen.contains(&parameter.name.as_str()) {
                let name = &parameter.name;
                let what = format!("The tool would have two arguments with the name `{name}`.");
                self.report.add(&parameter.place, what, ONE_ARGUMENT);
            }
            seen.push(&parameter.name);
        }
        if let Some(body) = &operation.body
            && tools::is_body_apart(self.document, operation)
            && seen.contains(&"body")
        {
            let what = "The tool would have two arguments with the name `body`.";
            self.report.add(&body.place, what, ONE_ARGUMENT);
        }
    }
}

/// Whether `OpenAPI` passes over a header parameter with this name.
fn passed_over(name: &str) -> bool {
    ["accept", "authorization", "content-type"].contains(&name.to_ascii_lowercase().as_str())
}

/// The place of the schema of an answer or a body, when that is JSON.
#[must_use]
pub fn json_schema(document: &Document, holder: &str) -> Option<String> {
    let media = json(document, &below(holder, "content"))?;
    Some(below(&media, "schema"))
}
