// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! What is said of an argument that is not taken, the same over HTTP and over MCP.

use std::collections::BTreeSet;

use jsonschema::{
    JsonType, ValidationError,
    error::{TypeKind, ValidationErrorKind},
};
use serde_json::Value;

use super::service::InvalidParameter;

/// Adds an error to the others. A value of a wrong type is none of an enum either, and that is
/// not told as well.
pub(super) fn add(errors: &mut Vec<InvalidParameter>, error: InvalidParameter) {
    let is_here = |other: &InvalidParameter| other.location == error.location;
    let is_of_a_list = |error: &InvalidParameter| ["const", "enum"].contains(&&*error.code);
    let mut others = errors.iter().filter(|other| is_here(other));
    let is_told =
        others.any(|other| *other == error || (other.code == "type" && is_of_a_list(&error)));
    if is_told {
        return;
    }
    if error.code == "type" {
        errors.retain(|other| !(is_here(other) && is_of_a_list(other)));
    }
    errors.push(error);
}

/// Names every value that is right, where the contract lists them. They stand in it and are no
/// secret.
pub(super) fn right(error: &ValidationError<'_>) -> Option<String> {
    let mut right = listed(error)?;
    let last = right.pop()?;
    if right.is_empty() {
        return Some(format!("value is not {last}"));
    }
    Some(format!(
        "value is not one of {} or {last}",
        right.join(", ")
    ))
}

/// The values of an enum, or those of a choice between enums, constants and `null`.
fn listed(error: &ValidationError<'_>) -> Option<Vec<String>> {
    let values = match error.kind() {
        ValidationErrorKind::Enum { options } => {
            let options = options.as_array()?.iter();
            options.map(ToString::to_string).collect()
        }
        ValidationErrorKind::Constant { expected_value } => vec![expected_value.to_string()],
        ValidationErrorKind::Type {
            kind: TypeKind::Single(JsonType::Null),
        } => vec![Value::Null.to_string()],
        ValidationErrorKind::AnyOf { context } | ValidationErrorKind::OneOfNotValid { context } => {
            let mut all: Vec<String> = Vec::new();
            for errors in context {
                // One that lies deeper speaks of another value.
                let place = error.instance_path();
                let mut errors = errors.iter().filter(|one| one.instance_path() == place);
                let values = errors.find_map(listed)?;
                all.extend(values);
            }
            let mut seen = BTreeSet::new();
            all.retain(|value| seen.insert(value.clone()));
            all
        }
        _ => return None,
    };
    Some(values)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{InvalidParameter, add, right};

    /// The codes that are left of errors that come in this order, each with its place.
    fn left(errors: &[(&str, &str)]) -> Vec<String> {
        let mut all = Vec::new();
        for (code, location) in errors {
            let error = InvalidParameter {
                code: (*code).to_owned(),
                location: (*location).to_owned(),
                message: String::new(),
            };
            add(&mut all, error);
        }
        let all = all
            .iter()
            .map(|error| format!("{} {}", error.code, error.location));
        all.collect()
    }

    #[test]
    fn a_wrong_type_is_the_only_error_of_its_place() {
        for list in ["enum", "const"] {
            assert_eq!(left(&[("type", "/a"), (list, "/a")]), ["type /a"]);
            assert_eq!(left(&[(list, "/a"), ("type", "/a")]), ["type /a"]);
            let others = [(list, "/b"), ("type", "/a"), ("minimum", "/a")];
            assert_eq!(left(&others).len(), 3);
        }
        assert_eq!(left(&[("minimum", "/a"), ("minimum", "/a")]).len(), 1);
    }

    #[test]
    fn only_values_of_the_same_place_are_named() -> Result<(), String> {
        let said = |schema: &Value, value: &Value| {
            let check = jsonschema::validator_for(schema).map_err(|error| error.to_string())?;
            let error = check.iter_errors(value).next().ok_or("nothing is wrong")?;
            Ok::<_, String>(right(&error))
        };
        let colour = json!({ "enum": ["blue", null] });
        let choice = json!({ "anyOf": [colour, { "type": "null" }, { "const": 5 }] });
        let expected = "value is not one of \"blue\", null or 5".to_owned();
        assert_eq!(said(&choice, &json!("Zed"))?, Some(expected));
        let card = json!({ "type": "object", "properties": { "colour": colour } });
        let choice = json!({ "anyOf": [card, { "type": "null" }] });
        assert_eq!(said(&choice, &json!({ "colour": "Zed" }))?, None);
        Ok(())
    }
}
