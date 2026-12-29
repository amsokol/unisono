//! What an agent sends, held against the schema of its tool.

use std::borrow::Cow;

use serde_json::{Map, Value};

/// What is wrong with a field that the schema does not have. JSON of proto passes such a field over,
/// because whoever sent it may be a newer program. An agent has just read the schema, so for it the
/// field is a mistake, and the answer would be one to another question.
///
/// It understands what `protoc-gen-unisono` writes. All other limits are checked for every protocol
/// alike, and not here.
pub(crate) fn unknown_field(
    schema: &Map<String, Value>,
    input: &Map<String, Value>,
) -> Option<String> {
    let Unknown { place, known } = in_object(schema, schema, input)?;
    let place: Vec<_> = place.into_iter().rev().map(shorten).collect();
    let place = place.join(".");
    if known.is_empty() {
        return Some(format!("There is no field \"{place}\", nor any other."));
    }
    let known: Vec<_> = known.iter().map(|name| format!("\"{name}\"")).collect();
    let known = known.join(", ");
    Some(format!(
        "There is no field \"{place}\". There are: {known}."
    ))
}

/// So many characters of a name are told again: it comes from whoever calls, and can be as long as
/// they like.
const LONGEST: usize = 100;

fn shorten(name: &str) -> Cow<'_, str> {
    match name.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &name[..end]).into(),
        None => name.into(),
    }
}

/// A field that is not there.
struct Unknown<'a> {
    /// Its name, and after it those of the fields that it lies in.
    place: Vec<&'a str>,
    /// The names that could stand in its place.
    known: Vec<&'a str>,
}

fn in_object<'a>(
    tool: &'a Map<String, Value>,
    schema: &'a Map<String, Value>,
    fields: &'a Map<String, Value>,
) -> Option<Unknown<'a>> {
    let known = schema.get("properties").and_then(Value::as_object);
    let others = schema.get("additionalProperties");
    fields.iter().find_map(|(name, value)| {
        let field = known.and_then(|known| {
            // The title is the name in the contract, `book_id` for `bookId`, and JSON of proto takes both.
            let mut fields = known.values();
            let title = |field: &&Value| field.get("title").and_then(Value::as_str) == Some(name);
            known.get(name).or_else(|| fields.find(title))
        });
        if field.is_none() && others == Some(&Value::Bool(false)) {
            let known = known.into_iter().flat_map(Map::keys);
            return Some(Unknown {
                place: vec![name],
                known: known.map(String::as_str).collect(),
            });
        }
        // Of a map each value is described by the same.
        let mut unknown = in_value(tool, field.or(others)?, value)?;
        unknown.place.push(name);
        Some(unknown)
    })
}

fn in_value<'a>(
    tool: &'a Map<String, Value>,
    schema: &'a Value,
    value: &'a Value,
) -> Option<Unknown<'a>> {
    let mut schema = schema.as_object()?;
    if let Some(name) = schema.get("$ref").and_then(Value::as_str) {
        let name = name.strip_prefix("#/$defs/")?;
        schema = tool.get("$defs")?.get(name)?.as_object()?;
    }
    match value {
        Value::Object(fields) => in_object(tool, schema, fields),
        Value::Array(all) => {
            let items = schema.get("items")?;
            all.iter().find_map(|one| in_value(tool, items, one))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// As `protoc-gen-unisono` writes it.
    fn schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "bookId": { "type": "string", "title": "book_id" },
                "place": { "title": "place", "$ref": "#/$defs/library.v1.Place" },
                "places": { "type": "array", "items": { "$ref": "#/$defs/library.v1.Place" } },
                "byName": {
                    "type": "object",
                    "additionalProperties": { "$ref": "#/$defs/library.v1.Place" },
                },
                "notes": { "title": "notes", "$ref": "#/$defs/google.protobuf.Struct" },
            },
            "additionalProperties": false,
            "$defs": {
                "library.v1.Place": {
                    "type": "object",
                    "properties": {
                        "shelf": { "type": "string", "title": "shelf" },
                        "beside": { "title": "beside", "$ref": "#/$defs/library.v1.Place" },
                    },
                    "additionalProperties": false,
                },
                "google.protobuf.Struct": {
                    "type": "object",
                    "additionalProperties": { "$ref": "#/$defs/google.protobuf.Value" },
                },
                "google.protobuf.Value": { "oneOf": [{ "type": "object", "additionalProperties": true }] },
            },
        })
    }

    fn said_of(input: &Value) -> Option<String> {
        unknown_field(schema().as_object().unwrap(), input.as_object().unwrap())
    }

    #[test]
    fn a_field_that_the_schema_has_is_let_through() {
        for input in [
            json!({}),
            json!({ "bookId": "a", "place": { "beside": { "shelf": "b" } } }),
            json!({ "book_id": "a" }),
            json!({ "places": [{ "shelf": "a" }], "byName": { "whatever": { "shelf": "a" } } }),
            json!({ "notes": { "whatever": { "is": ["there"] } } }),
            // Of another type than it should be: that is for whoever reads it.
            json!({ "place": "a", "places": { "shelf": "a" }, "bookId": { "a": 1 } }),
        ] {
            assert_eq!(said_of(&input), None, "{input}");
        }
    }

    #[test]
    fn a_field_that_is_not_there_is_named_with_its_place() {
        for (input, place, known) in [
            (
                json!({ "book": "a" }),
                "book",
                r#""bookId", "byName", "notes", "place", "places""#,
            ),
            (
                json!({ "place": { "beside": { "row": 1 } } }),
                "place.beside.row",
                r#""beside", "shelf""#,
            ),
            (
                json!({ "places": [{ "shelf": "a" }, { "row": 1 }] }),
                "places.row",
                r#""beside", "shelf""#,
            ),
            (
                json!({ "byName": { "a": { "row": 1 } } }),
                "byName.a.row",
                r#""beside", "shelf""#,
            ),
        ] {
            let expected = format!("There is no field \"{place}\". There are: {known}.");
            assert_eq!(said_of(&input), Some(expected), "{input}");
        }
    }

    #[test]
    fn of_a_message_without_fields_none_are_named() {
        let schema = json!({ "type": "object", "additionalProperties": false });
        let (schema, input) = (schema.as_object().unwrap(), json!({ "day": 1 }));
        let said = unknown_field(schema, input.as_object().unwrap());
        assert_eq!(said.unwrap(), "There is no field \"day\", nor any other.");
    }

    #[test]
    fn a_long_name_is_cut() {
        let long = "ä".repeat(200_000);
        for input in [
            json!({ &long: 1 }),
            json!({ "byName": { &long: { &long: 1 } } }),
        ] {
            let said = said_of(&input).unwrap();
            assert!(said.len() < 1000, "{} bytes", said.len());
            assert!(said.contains("ää…\". There are: "), "{said}");
        }
    }
}
