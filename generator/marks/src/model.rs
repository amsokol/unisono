//! Reads the model that `smithy build` writes and refuses one that is not whole.
//!
//! The Smithy CLI has checked the contract already, and its checks are not made
//! again here. What is looked for is what a file loses or gains on its way: a
//! part cut off, shapes left out, mixins not flattened, and whatever this program
//! does not know and would otherwise leave out in silence.

use openapi_mcp_contract::{Problem, Source, object};
use serde_json::{Map, Value};

const WRITE_ANEW: &str = "run `smithy build` again and give the model.json that it writes.";
const FLATTEN: &str = "name the transform \"flattenAndRemoveMixins\" in smithy-build.json, for the projection that writes the model.";
const NEWER: &str =
    "if a newer Smithy has it, open an issue at https://github.com/amsokol/unisono/issues.";

/// The shapes that every model may name and none holds: the simple types of
/// the namespace `smithy.api`.
const PRELUDE: [&str; 21] = [
    "BigDecimal",
    "BigInteger",
    "Blob",
    "Boolean",
    "Byte",
    "Document",
    "Double",
    "Float",
    "Integer",
    "Long",
    "PrimitiveBoolean",
    "PrimitiveByte",
    "PrimitiveDouble",
    "PrimitiveFloat",
    "PrimitiveInteger",
    "PrimitiveLong",
    "PrimitiveShort",
    "Short",
    "String",
    "Timestamp",
    "Unit",
];

/// The shapes of a contract by their IDs. It may be not whole: then its problems
/// were told when it was read.
#[derive(Debug)]
pub struct Model {
    shapes: Map<String, Value>,
}

/// A name of a member, and the member.
pub type Member<'a> = (&'a str, &'a Value);

impl Model {
    /// The shape, `None` when the contract has none of this ID, as for the simple
    /// types of Smithy itself.
    pub fn shape(&self, id: &str) -> Option<&Value> {
        self.shapes.get(id)
    }

    /// The type of the shape. A simple type of Smithy itself has the type of its name.
    pub fn type_of(&self, id: &str) -> &str {
        match self.shape(id) {
            Some(shape) => text(shape, "type"),
            None => match id.strip_prefix("smithy.api#").unwrap_or(id) {
                "BigDecimal" => "bigDecimal",
                "BigInteger" => "bigInteger",
                "Blob" => "blob",
                "Boolean" | "PrimitiveBoolean" => "boolean",
                "Byte" | "PrimitiveByte" => "byte",
                "Document" => "document",
                "Double" | "PrimitiveDouble" => "double",
                "Float" | "PrimitiveFloat" => "float",
                "Integer" | "PrimitiveInteger" => "integer",
                "Long" | "PrimitiveLong" => "long",
                "Short" | "PrimitiveShort" => "short",
                "String" => "string",
                "Timestamp" => "timestamp",
                _ => "unit",
            },
        }
    }

    /// The members of a shape: those of a structure, a union or an enum by their names,
    /// and those that a list and a map have by their keys.
    pub fn members(&self, id: &str) -> Vec<Member<'_>> {
        let Some(shape) = self.shape(id) else {
            return Vec::new();
        };
        let named = shape.get("members").and_then(Value::as_object);
        let own = ["key", "member", "value"]
            .into_iter()
            .filter_map(|key| Some((key, shape.get(key)?)));
        named
            .into_iter()
            .flatten()
            .map(|(name, member)| (name.as_str(), member))
            .chain(own)
            .collect()
    }

    /// The IDs of the shapes of one type, by the alphabet.
    pub fn of_type(&self, wanted: &str) -> Vec<&str> {
        self.shapes
            .iter()
            .filter(|(_, shape)| text(shape, "type") == wanted)
            .map(|(id, _)| id.as_str())
            .collect()
    }
}

/// The text under a key of a shape or of a member, empty when there is none.
pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The shapes that a key of a shape names, one or a list of them.
pub fn targets<'a>(shape: &'a Value, key: &str) -> Vec<&'a str> {
    match shape.get(key) {
        Some(Value::Array(references)) => references.iter().map(|r| text(r, "target")).collect(),
        Some(reference) => vec![text(reference, "target")],
        None => Vec::new(),
    }
}

/// Reads the model.
///
/// # Errors
///
/// Everything that keeps it from being whole.
pub fn read(source: Source<'_>) -> Result<Model, Vec<Problem>> {
    let (shapes, unknown) = shapes(source).map_err(|problem| vec![problem])?;
    let mut problems = Vec::new();
    let mut reader = Reader {
        file: source.name,
        shapes: &shapes,
        problems: &mut problems,
    };
    for key in unknown {
        reader.unknown_key(None, &key);
    }
    for (id, shape) in &shapes {
        reader.shape(id, shape);
    }
    if problems.is_empty() {
        Ok(Model { shapes })
    } else {
        Err(problems)
    }
}

/// The shapes of the model as they stand there, and the keys beside them that are
/// not known.
fn shapes(source: Source<'_>) -> Result<(Map<String, Value>, Vec<String>), Problem> {
    let problem = |what: String, remedy: &str| Problem::new(source.name, what, remedy);

    let mut root = object(source, "model", WRITE_ANEW)?;
    match root.get("smithy") {
        None => {
            return Err(problem(
                "The model does not say which version of Smithy it is written in: it has no key \"smithy\".".to_owned(),
                WRITE_ANEW,
            ));
        }
        // 2.1 differs from 2.0 in the language alone, and 2 stands for both.
        Some(Value::String(version)) if matches!(version.as_str(), "2" | "2.0" | "2.1") => {}
        Some(Value::String(version)) => {
            return Err(problem(
                format!(
                    "The model is written in version \"{version}\" of Smithy, and only 2.0 and 2.1 are known."
                ),
                "run `smithy build` of a Smithy CLI that writes 2.0.",
            ));
        }
        Some(_) => {
            return Err(problem(
                "The value of \"smithy\" is not a string.".to_owned(),
                WRITE_ANEW,
            ));
        }
    }
    let shapes = match root.remove("shapes") {
        Some(Value::Object(shapes)) if !shapes.is_empty() => shapes,
        _ => {
            return Err(problem(
                "The model has no shapes.".to_owned(),
                "name the files of the contract in \"sources\" of smithy-build.json.",
            ));
        }
    };
    // The metadata speaks to the tools of Smithy, such as its validators, and says
    // nothing of the server.
    let unknown = root
        .into_iter()
        .map(|(key, _)| key)
        .filter(|key| !matches!(key.as_str(), "smithy" | "metadata"))
        .collect();
    Ok((shapes, unknown))
}

/// What the key of a shape holds.
#[derive(Clone, Copy)]
enum Holds {
    /// A value that names no shape.
    Text,
    /// One member, which the shape cannot be without.
    Member,
    /// Members by their names, which the shape cannot be without either.
    Members,
    /// The name of a shape.
    Reference,
    /// A list of names of shapes.
    References,
    /// Names of shapes, each under a name of its own.
    NamedReferences,
    /// New names for shapes, under the IDs of the shapes.
    Renames,
}

/// The keys that a shape of the type may have, besides `type`, `traits` and
/// `mixins`, which any shape may have; `None` for a type that Smithy 2.0 has not.
fn keys_of(kind: &str) -> Option<&'static [(&'static str, Holds)]> {
    Some(match kind {
        "bigDecimal" | "bigInteger" | "blob" | "boolean" | "byte" | "document" | "double"
        | "float" | "integer" | "long" | "short" | "string" | "timestamp" => &[],
        "enum" | "intEnum" | "structure" | "union" => &[("members", Holds::Members)],
        "list" => &[("member", Holds::Member)],
        "map" => &[("key", Holds::Member), ("value", Holds::Member)],
        "operation" => &[
            ("errors", Holds::References),
            ("input", Holds::Reference),
            ("output", Holds::Reference),
        ],
        "resource" => &[
            ("collectionOperations", Holds::References),
            ("create", Holds::Reference),
            ("delete", Holds::Reference),
            ("identifiers", Holds::NamedReferences),
            ("list", Holds::Reference),
            ("operations", Holds::References),
            ("properties", Holds::NamedReferences),
            ("put", Holds::Reference),
            ("read", Holds::Reference),
            ("resources", Holds::References),
            ("update", Holds::Reference),
        ],
        "service" => &[
            ("errors", Holds::References),
            ("operations", Holds::References),
            ("rename", Holds::Renames),
            ("resources", Holds::References),
            ("version", Holds::Text),
        ],
        _ => return None,
    })
}

/// Goes through the shapes and gathers what is wrong with them.
struct Reader<'a> {
    file: &'a str,
    shapes: &'a Map<String, Value>,
    problems: &'a mut Vec<Problem>,
}

impl Reader<'_> {
    /// Checks one shape.
    fn shape(&mut self, id: &str, shape: &Value) {
        let Value::Object(shape) = shape else {
            self.tell(id, "The shape is not an object.", WRITE_ANEW);
            return;
        };
        let Some(kind) = self.text_at(id, shape, "type") else {
            return;
        };
        if kind == "apply" {
            self.tell(
                id,
                "The model applies traits apart from their shape, so it is not flattened.",
                WRITE_ANEW,
            );
            return;
        }
        let Some(keys) = keys_of(kind) else {
            self.tell(
                id,
                format!("Smithy 2.0 has no type of shape \"{kind}\"."),
                NEWER,
            );
            return;
        };

        for (key, holds) in keys {
            match (shape.get(*key), holds) {
                (Some(value), holds) => self.value(id, key, value, *holds),
                (None, Holds::Member | Holds::Members) => self.missing_key(id, key),
                (None, _) => {}
            }
        }
        for (key, value) in shape {
            match key.as_str() {
                "type" => {}
                "traits" => self.traits(id, value),
                "mixins" => self.tell(
                    id,
                    "The shape takes members or traits from mixins, so the model is not flattened.",
                    FLATTEN,
                ),
                key if keys.iter().any(|(known, _)| *known == key) => {}
                key => self.unknown_key(Some(id), key),
            }
        }
    }

    /// Checks the value of a key of the shape `id`.
    fn value(&mut self, id: &str, key: &str, value: &Value, holds: Holds) {
        match holds {
            Holds::Text => {
                if !value.is_string() {
                    self.wrong_form(id, key, "a string");
                }
            }
            Holds::Member => self.member(&format!("{id}${key}"), value),
            Holds::Members => {
                if let Some(members) = self.object(id, key, value) {
                    for (name, member) in members {
                        self.member(&format!("{id}${name}"), member);
                    }
                }
            }
            Holds::Reference => self.reference(id, key, value),
            Holds::References => {
                let Value::Array(references) = value else {
                    self.wrong_form(id, key, "an array");
                    return;
                };
                for reference in references {
                    self.reference(id, key, reference);
                }
            }
            Holds::NamedReferences => {
                if let Some(references) = self.object(id, key, value) {
                    for reference in references.values() {
                        self.reference(id, key, reference);
                    }
                }
            }
            Holds::Renames => {
                if let Some(renames) = self.object(id, key, value) {
                    for target in renames.keys() {
                        self.target(id, key, target);
                    }
                }
            }
        }
    }

    /// Checks a member: the shape it targets, and that it has nothing unknown.
    fn member(&mut self, id: &str, member: &Value) {
        let Value::Object(member) = member else {
            self.tell(id, "The member is not an object.", WRITE_ANEW);
            return;
        };
        if let Some(target) = self.text_at(id, member, "target") {
            self.target(id, "target", target);
        }
        for (key, value) in member {
            match key.as_str() {
                "target" => {}
                "traits" => self.traits(id, value),
                key => self.unknown_key(Some(id), key),
            }
        }
    }

    /// Checks the object `{ "target": … }` that stands under a key of the shape.
    fn reference(&mut self, id: &str, key: &str, reference: &Value) {
        let Some(reference) = self.object(id, key, reference) else {
            return;
        };
        if let Some(target) = self.text_at(id, reference, "target") {
            self.target(id, key, target);
        }
        for key in reference.keys().filter(|key| *key != "target") {
            self.unknown_key(Some(id), key);
        }
    }

    /// Checks that the model, or Smithy itself, has the shape that is named.
    fn target(&mut self, id: &str, key: &str, target: &str) {
        let of_smithy = target
            .strip_prefix("smithy.api#")
            .is_some_and(|name| PRELUDE.contains(&name));
        if !of_smithy && !self.shapes.contains_key(target) {
            self.tell(
                id,
                format!("The model has no shape {target}, which \"{key}\" names."),
                WRITE_ANEW,
            );
        }
    }

    /// Checks that each trait is defined, by Smithy itself or by the model, which
    /// holds the definition as a shape. Its value is not looked at.
    fn traits(&mut self, id: &str, traits: &Value) {
        let Some(traits) = self.object(id, "traits", traits) else {
            return;
        };
        for name in traits.keys() {
            if !name.starts_with("smithy.api#") {
                self.target(id, "traits", name);
            }
        }
    }

    /// The value as an object, or a problem.
    fn object<'v>(
        &mut self,
        id: &str,
        key: &str,
        value: &'v Value,
    ) -> Option<&'v Map<String, Value>> {
        let object = value.as_object();
        if object.is_none() {
            self.wrong_form(id, key, "an object");
        }
        object
    }

    /// The text under a key that has to be there, or a problem.
    fn text_at<'v>(
        &mut self,
        id: &str,
        object: &'v Map<String, Value>,
        key: &str,
    ) -> Option<&'v str> {
        let Some(value) = object.get(key) else {
            self.missing_key(id, key);
            return None;
        };
        let text = value.as_str();
        if text.is_none() {
            self.wrong_form(id, key, "a string");
        }
        text
    }

    fn missing_key(&mut self, id: &str, key: &str) {
        self.tell(id, format!("The key \"{key}\" is missing."), WRITE_ANEW);
    }

    fn wrong_form(&mut self, id: &str, key: &str, form: &str) {
        self.tell(
            id,
            format!("The value of \"{key}\" is not {form}."),
            WRITE_ANEW,
        );
    }

    fn unknown_key(&mut self, id: Option<&str>, key: &str) {
        let problem = Problem::new(
            self.file,
            format!("The key \"{key}\" is not one that Smithy 2.0 writes here."),
            NEWER,
        );
        self.problems.push(match id {
            Some(id) => problem.of(id),
            None => problem,
        });
    }

    fn tell(&mut self, id: &str, what: impl Into<String>, remedy: &str) {
        self.problems
            .push(Problem::new(self.file, what, remedy).of(id));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use openapi_mcp_contract::Source;

    use super::read;

    #[test]
    fn each_whole_model_is_accepted() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/accepted");
        let mut count = 0;
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let text = fs::read_to_string(&path).unwrap();
            let name = &path.display().to_string();
            let problems = read(Source { name, text: &text }).err().unwrap_or_default();
            assert_eq!(problems, [], "{name}");
            count += 1;
        }
        assert_eq!(count, 3);
    }
}
