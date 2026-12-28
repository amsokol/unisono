//! The marks of a document, its keys that begin with `x-`, and what is done with each.
//!
//! What a mark means is said only in the settings. One that they do not name is a
//! problem, so that nothing that a contract says is lost in silence.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserializer, Error, MapAccess, Visitor};
use serde_json::{Map, Value, json};

use crate::report::Report;
use crate::walk::{Kind, is_mark, parts};
use crate::{Document, Problem, below, snake};

/// From where an operation can be called.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Called {
    /// Over HTTP and as a tool of MCP.
    #[default]
    Everywhere,
    /// Only over HTTP.
    Http,
    /// Only as a tool of MCP.
    Mcp,
    /// Only by the program itself.
    Inside,
}

impl Called {
    /// Whether the operation is an address of HTTP.
    #[must_use]
    pub const fn over_http(self) -> bool {
        matches!(self, Self::Everywhere | Self::Http)
    }

    /// Whether the operation is a tool.
    #[must_use]
    pub const fn over_mcp(self) -> bool {
        matches!(self, Self::Everywhere | Self::Mcp)
    }
}

/// What is done with a mark.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    /// It is handed to the program that uses the code.
    Pass,
    /// It is left out, and whoever wrote the settings knows it.
    Ignore,
    /// What it stands on is a secret and never shows.
    Secret,
    /// It says whether an operation only reads.
    ReadOnly,
    /// It says whether an operation destroys something. Where it does not stand, only a
    /// `DELETE` does.
    Destructive,
    /// It says whether a second call of an operation changes nothing more.
    Idempotent,
    /// It says whether an operation reaches what is outside of the service. Where it does not
    /// stand, none does.
    OpenWorld,
    /// It is handed to the program, whose host may answer the operation in place of the logic
    /// and with something else than the document says.
    HostAnswers,
    /// It holds words about the values of an enum.
    Values,
    /// It holds the description and the marks of an input that has no body.
    Input,
    /// Its value says from where an operation can be called.
    Called(BTreeMap<String, Called>),
}

const ACTIONS: &str = "expected one of `pass`, `ignore`, `secret`, `read-only`, `destructive`, \
    `idempotent`, `open-world`, `host-answers`, `values`, `input`, or a table that says for each value where the operation can be called";

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reader;

        impl<'de> Visitor<'de> for Reader {
            type Value = Action;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("the name of an action or a table")
            }

            fn visit_str<E: Error>(self, name: &str) -> Result<Action, E> {
                Ok(match name {
                    "pass" => Action::Pass,
                    "ignore" => Action::Ignore,
                    "secret" => Action::Secret,
                    "read-only" => Action::ReadOnly,
                    "destructive" => Action::Destructive,
                    "idempotent" => Action::Idempotent,
                    "open-world" => Action::OpenWorld,
                    "host-answers" => Action::HostAnswers,
                    "values" => Action::Values,
                    "input" => Action::Input,
                    _ => return Err(E::custom(format!("unknown action `{name}`, {ACTIONS}"))),
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Action, A::Error> {
                BTreeMap::deserialize(MapAccessDeserializer::new(map)).map(Action::Called)
            }
        }

        deserializer.deserialize_any(Reader)
    }
}

/// What is done with each mark, by its name.
pub type Actions = BTreeMap<String, Action>;

/// A mark that is handed to the program.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// The place of what it stands on.
    pub place: String,
    /// Its name, with the `x-`.
    pub name: String,
    /// What it says.
    pub value: Value,
}

/// The marks of a document, sorted by what is done with them.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    /// Those that are handed to the program, by place and name.
    pub passed: Vec<Mark>,
    secrets: BTreeSet<String>,
    read_only: BTreeMap<String, bool>,
    destructive: BTreeMap<String, bool>,
    idempotent: BTreeMap<String, bool>,
    open_world: BTreeMap<String, bool>,
    host_answers: BTreeSet<String>,
    /// Whether the settings name a mark for it: then its absence says something too.
    knows_destructive: bool,
    knows_open_world: bool,
    called: BTreeMap<String, Called>,
    values: BTreeMap<String, String>,
    inputs: BTreeMap<String, Words>,
}

/// What a part of a document says of itself.
#[derive(Clone, Debug, Default)]
pub(crate) struct Words {
    /// The title, empty when there is none.
    pub title: String,
    /// The description, empty when there is none.
    pub description: String,
    /// Whether it should not be used any more.
    pub is_deprecated: bool,
}

impl Words {
    /// A line of a list that says this of a value, when there is something to say.
    fn line(&self, value: &str) -> Option<String> {
        let (title, mut said) = match (self.title.as_str(), self.description.as_str()) {
            (title, "") => (String::new(), title.to_owned()),
            ("", description) => (String::new(), description.to_owned()),
            (title, description) => (format!(" ({title})"), description.to_owned()),
        };
        if self.is_deprecated {
            if !said.is_empty() {
                said.push_str(if said.ends_with('.') { " " } else { ". " });
            }
            said.push_str("Deprecated.");
        }
        (!said.is_empty()).then(|| format!("- `{value}`{title}: {said}"))
    }

    /// Takes these where nothing is said yet.
    pub fn or(&mut self, title: &str, description: &str) {
        for (own, other) in [
            (&mut self.title, title),
            (&mut self.description, description),
        ] {
            if own.is_empty() {
                other.clone_into(own);
            }
        }
    }
}

/// What a mark stands on, as far as the actions tell it apart.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Holder {
    Operation,
    /// What has a value that can be secret.
    Valued,
    Schema,
    Other,
}

impl From<Kind> for Holder {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Operation => Self::Operation,
            Kind::Schema => Self::Schema,
            Kind::Parameter | Kind::Header => Self::Valued,
            _ => Self::Other,
        }
    }
}

/// The name of a mark in the code.
#[must_use]
pub fn mark_name(mark: &str) -> String {
    snake(mark.strip_prefix("x-").unwrap_or(mark))
}

impl Marks {
    /// Reads the marks of a document. The first name is that of the document, the
    /// second that of the settings.
    ///
    /// # Errors
    ///
    /// The marks that the settings do not name, and those with a wrong place or value.
    pub fn read(
        (name, document): (&str, &Document),
        (settings, actions): (&str, &Actions),
    ) -> Result<Self, Vec<Problem>> {
        let mut problems = names(settings, actions);
        let mut reader = Reader {
            actions,
            settings,
            report: Report::new(name),
            unnamed: BTreeMap::new(),
            marks: Self {
                knows_destructive: actions.values().any(|say| *say == Action::Destructive),
                knows_open_world: actions.values().any(|say| *say == Action::OpenWorld),
                ..Self::default()
            },
        };
        for (place, kind) in parts(document) {
            if let Some(Value::Object(object)) = document.at(&place) {
                reader.object(&place, kind.into(), object);
            }
        }
        reader.unnamed();
        problems.extend(reader.report.problems);
        if problems.is_empty() {
            Ok(reader.marks)
        } else {
            Err(problems)
        }
    }

    /// From where the operation at the place can be called.
    #[must_use]
    pub fn called(&self, operation: &str) -> Called {
        self.called.get(operation).copied().unwrap_or_default()
    }

    /// The same marks when no operation can be called from outside, whatever they say: then none
    /// is a tool.
    #[must_use]
    pub fn inside(mut self, document: &Document) -> Self {
        let all = parts(document).into_iter();
        let operations = all.filter(|(_, kind)| *kind == Kind::Operation);
        self.called = operations
            .map(|(place, _)| (place, Called::Inside))
            .collect();
        self
    }

    /// Whether a mark says that the operation at the place only reads.
    #[must_use]
    pub fn read_only(&self, operation: &str) -> Option<bool> {
        self.read_only.get(operation).copied()
    }

    /// Whether a mark says that the operation at the place destroys something, or else what
    /// is so without one. Nothing is known when the settings name no such mark.
    #[must_use]
    pub fn destructive(&self, operation: &str, without: bool) -> Option<bool> {
        let said = self.destructive.get(operation).copied();
        said.or_else(|| self.knows_destructive.then_some(without))
    }

    /// The same, of what is outside of the service.
    #[must_use]
    pub fn open_world(&self, operation: &str) -> Option<bool> {
        let said = self.open_world.get(operation).copied();
        said.or_else(|| self.knows_open_world.then_some(false))
    }

    /// Whether a mark says that the host may answer the operation at the place itself.
    #[must_use]
    pub fn host_answers(&self, operation: &str) -> bool {
        self.host_answers.contains(operation)
    }

    /// Whether a mark says that the operation at the place can be repeated.
    #[must_use]
    pub fn idempotent(&self, operation: &str) -> Option<bool> {
        self.idempotent.get(operation).copied()
    }

    /// Whether what stands at the place itself is a secret. A reference is not followed.
    #[must_use]
    pub fn is_secret(&self, place: &str) -> bool {
        self.secrets.contains(place)
    }

    /// The places of everything that is a secret.
    pub fn secrets(&self) -> impl Iterator<Item = &str> {
        self.secrets.iter().map(String::as_str)
    }

    /// The words about the values of the enum at the place.
    #[must_use]
    pub fn values(&self, schema: &str) -> Option<&str> {
        self.values.get(schema).map(String::as_str)
    }

    /// What a mark says of the input of the operation at the place.
    pub(crate) fn input(&self, operation: &str) -> Option<&Words> {
        self.inputs.get(operation)
    }

    /// The marks at the place that are handed to the program.
    pub fn passed_at(&self, place: &str) -> impl Iterator<Item = &Mark> {
        self.passed.iter().filter(move |mark| mark.place == place)
    }
}

/// What is wrong with the names of the marks in the settings.
fn names(settings: &str, actions: &Actions) -> Vec<Problem> {
    let table = format!("{settings}: [marks]");
    let mut problems = Vec::new();
    let mut named: BTreeMap<String, &str> = BTreeMap::new();
    for (mark, action) in actions {
        if !is_mark(mark) {
            problems.push(Problem::new(
                table.clone(),
                format!("`{mark}` is no mark."),
                "name here only keys of the document that begin with `x-`.",
            ));
            continue;
        }
        if !matches!(action, Action::Pass | Action::HostAnswers) {
            continue;
        }
        let name = mark_name(mark);
        if let Some(other) = named.insert(name.clone(), mark) {
            problems.push(Problem::new(
                table.clone(),
                format!(
                    "The marks `{other}` and `{mark}` would get one name in the code, `{name}`."
                ),
                "rename one of them in the document.",
            ));
        }
    }
    problems
}

/// From where an operation with this value of a mark can be called. In a table of TOML each
/// name is a text, so a number or a boolean is looked for by its own.
fn way(ways: &BTreeMap<String, Called>, value: &Value) -> Option<Called> {
    let name = match value {
        Value::String(text) => text.clone(),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
        _ => return None,
    };
    ways.get(&name).copied()
}

struct Reader<'a> {
    actions: &'a Actions,
    settings: &'a str,
    report: Report,
    /// The marks that the settings do not name, each with its places.
    unnamed: BTreeMap<String, Vec<String>>,
    marks: Marks,
}

impl Reader<'_> {
    fn object(&mut self, place: &str, holder: Holder, object: &Map<String, Value>) {
        self.disagreeing(place, object);
        for (name, value) in object.iter().filter(|(name, _)| is_mark(name)) {
            self.mark(place, holder, (name, value), object);
        }
    }

    /// Tells of two marks that would answer one question, each in its way.
    fn disagreeing(&mut self, place: &str, object: &Map<String, Value>) {
        let mut said: Vec<(&String, &Action, Value)> = Vec::new();
        for (name, value) in object {
            let Some(action) = self.actions.get(name) else {
                continue;
            };
            let says = match action {
                Action::Pass | Action::HostAnswers | Action::Ignore | Action::Secret => continue,
                Action::Called(ways) => match way(ways, value) {
                    Some(called) => json!(format!("{called:?}")),
                    None => continue,
                },
                _ => value.clone(),
            };
            let kind = std::mem::discriminant(action);
            let same = |(_, other, _): &&(_, &Action, _)| std::mem::discriminant(*other) == kind;
            if let Some((other, _, before)) = said.iter().find(same) {
                if *before != says {
                    self.report.add(
                        place,
                        format!("The marks `{other}` and `{name}` have the same action and say different things."),
                        "leave one of them here.",
                    );
                }
            } else {
                said.push((name, action, says));
            }
        }
    }

    /// Reads a mark of the object `of`.
    fn mark(
        &mut self,
        place: &str,
        holder: Holder,
        (name, value): (&str, &Value),
        of: &Map<String, Value>,
    ) {
        let Some(action) = self.actions.get(name) else {
            let places = self.unnamed.entry(name.to_owned()).or_default();
            places.push(place.to_owned());
            return;
        };
        let (stands, where_it_can) = match action {
            Action::Pass | Action::Ignore => (true, ""),
            Action::Secret => (
                matches!(holder, Holder::Schema | Holder::Valued),
                "a schema, a parameter or a header",
            ),
            Action::Values => (holder == Holder::Schema, "a schema"),
            _ => (holder == Holder::Operation, "an operation"),
        };
        if !stands {
            let settings = self.settings;
            self.report.add(
                place,
                format!("The mark `{name}` can stand only on {where_it_can}."),
                format!("take it out of here, or give it another action in [marks] of {settings}."),
            );
            return;
        }
        let place = place.to_owned();
        match (action, value) {
            (Action::Ignore, _) => {}
            (Action::Pass | Action::HostAnswers, _) => {
                if *action == Action::HostAnswers && *value != Value::Bool(false) {
                    self.marks.host_answers.insert(place.clone());
                }
                self.marks.passed.push(Mark {
                    place,
                    name: name.to_owned(),
                    value: value.clone(),
                });
            }
            (Action::Secret, Value::Bool(secret)) => {
                if *secret {
                    self.marks.secrets.insert(place);
                }
            }
            (Action::ReadOnly, Value::Bool(says)) => {
                self.marks.read_only.insert(place, *says);
            }
            (Action::Destructive, Value::Bool(says)) => {
                self.marks.destructive.insert(place, *says);
            }
            (Action::OpenWorld, Value::Bool(says)) => {
                self.marks.open_world.insert(place, *says);
            }
            (Action::Idempotent, Value::Bool(says)) => {
                self.marks.idempotent.insert(place, *says);
            }
            (Action::Values, Value::Object(values)) => {
                self.values(&place, name, values, of.get("enum"));
            }
            (Action::Input, Value::Object(input)) => {
                let inner = below(&place, name);
                let words = self.words(&inner, input);
                self.marks.inputs.insert(place, words);
                self.object(&inner, Holder::Other, input);
            }
            (Action::Called(ways), value) if let Some(called) = way(ways, value) => {
                self.marks.called.insert(place, called);
            }
            (Action::Called(_), _) => {
                let settings = self.settings;
                self.report.add(
                    &place,
                    format!(
                        "The mark `{name}` has the value {value}, which the settings do not name."
                    ),
                    format!("add it to `{name}` in [marks] of {settings}, or correct it here."),
                );
            }
            (Action::Values, _) => {
                self.wrong(
                    &place,
                    name,
                    value,
                    "an object with words for the values of the enum",
                );
            }
            (Action::Input, _) => {
                let form = "an object with the description and the marks of the input";
                self.wrong(&place, name, value, form);
            }
            _ => self.wrong(&place, name, value, "true or false"),
        }
    }

    fn wrong(&mut self, place: &str, name: &str, value: &Value, form: &str) {
        let what = format!("The mark `{name}` has the value {value} and has to be {form}.");
        self.report.add(place, what, "correct it.");
    }

    /// What an object inside of a mark says. Only the keys that have a meaning there can
    /// stand in it.
    fn words(&mut self, place: &str, object: &Map<String, Value>) -> Words {
        let mut words = Words::default();
        for (key, value) in object.iter().filter(|(key, _)| !is_mark(key)) {
            match (key.as_str(), value) {
                ("title", Value::String(text)) => text.clone_into(&mut words.title),
                ("description", Value::String(text)) => text.clone_into(&mut words.description),
                ("deprecated", Value::Bool(says)) => words.is_deprecated = *says,
                _ => self.report.add(
                    place,
                    format!("The key `{key}` is not known here."),
                    "use `description`, `title` and `deprecated`, or a mark.",
                ),
            }
        }
        words
    }

    /// The words about the values of an enum, a line for each.
    fn values(
        &mut self,
        place: &str,
        name: &str,
        values: &Map<String, Value>,
        known: Option<&Value>,
    ) {
        let known = known.and_then(Value::as_array).into_iter().flatten();
        let known: Vec<String> = known
            .map(|value| {
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), ToOwned::to_owned)
            })
            .collect();
        let holder = below(place, name);
        let mut lines = Vec::new();
        for (value, words) in values {
            let Value::Object(object) = words else {
                let form = "an object with words for the values of the enum";
                self.wrong(place, name, &Value::Object(values.clone()), form);
                return;
            };
            if !known.contains(value) {
                self.report.add(
                    place,
                    format!("The mark `{name}` speaks of the value `{value}`, which the enum does not have."),
                    "correct it.",
                );
            }
            let inner = below(&holder, value);
            self.object(&inner, Holder::Other, object);
            lines.extend(self.words(&inner, object).line(value));
        }
        if !lines.is_empty() {
            self.marks.values.insert(place.to_owned(), lines.join("\n"));
        }
    }

    /// Tells of each mark that the settings do not name once, at its first place.
    fn unnamed(&mut self) {
        let settings = self.settings;
        for (name, places) in &self.unnamed {
            let more = match places.len() {
                0 | 1 => String::new(),
                2 => " It stands in 1 more place.".to_owned(),
                count => format!(" It stands in {} more places.", count - 1),
            };
            self.report.add(
                places.first().map_or("", String::as_str),
                format!("The mark `{name}` is not named in the settings.{more}"),
                format!(
                    "name it in [marks] of {settings} with what is done with it, such as \"pass\" or \"ignore\"."
                ),
            );
        }
    }
}
