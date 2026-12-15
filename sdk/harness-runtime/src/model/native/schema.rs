//! Makes a tool's argument schema acceptable as a provider function definition.
//!
//! Providers require an object schema at the top level and reject `oneOf`, `anyOf`,
//! `allOf`, `enum`, `const` and `not` there. Nested schemas may use them. The
//! adapter's own validation still checks the exact schema on every returned call, so
//! the flattened form only guides the model.

use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

const COMBINATORS: [&str; 3] = ["oneOf", "anyOf", "allOf"];
const FORBIDDEN: [&str; 3] = ["enum", "const", "not"];

/// Returns the schema to send and the description with a note on any flattened alternatives.
pub(super) fn normalize(schema: Value, description: &str) -> (Value, String) {
    let Value::Object(mut top) = schema else {
        return (
            json!({"type": "object", "properties": {}}),
            description.to_owned(),
        );
    };
    top.insert("type".to_owned(), json!("object"));
    let mut notes = Vec::new();
    for keyword in COMBINATORS {
        if let Some(Value::Array(branches)) = top.remove(keyword) {
            flatten(&mut top, &branches, keyword == "allOf", &mut notes);
        }
    }
    for keyword in FORBIDDEN {
        top.remove(keyword);
    }
    top.entry("properties").or_insert_with(|| json!({}));
    let description = if notes.is_empty() {
        description.to_owned()
    } else {
        format!(
            "{description} Argument alternatives: {}.",
            notes.join("; or ")
        )
    };
    (Value::Object(top), description)
}

/// Merges the branches' properties and keeps the `required` keys that every branch
/// needs (all of them for `allOf`, where every branch applies).
fn flatten(top: &mut Map<String, Value>, branches: &[Value], all: bool, notes: &mut Vec<String>) {
    let mut required: Vec<BTreeSet<String>> = Vec::new();
    for branch in branches {
        if let Some(Value::Object(properties)) = branch.get("properties") {
            let merged = top
                .entry("properties")
                .or_insert_with(|| json!({}))
                .as_object_mut();
            if let Some(merged) = merged {
                for (name, schema) in properties {
                    merged.entry(name.clone()).or_insert_with(|| schema.clone());
                }
            }
        }
        let keys: BTreeSet<String> = branch["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|key| key.as_str().map(str::to_owned))
            .collect();
        if !keys.is_empty() {
            notes.push(format!(
                "provide {}",
                keys.iter().cloned().collect::<Vec<_>>().join(" and ")
            ));
        }
        required.push(keys);
    }
    let kept: BTreeSet<String> = if all {
        required.iter().flatten().cloned().collect()
    } else {
        required
            .split_first()
            .map(|(first, rest)| {
                first
                    .iter()
                    .filter(|key| rest.iter().all(|other| other.contains(*key)))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    };
    if all {
        notes.clear();
    }
    let mut merged: BTreeSet<String> = top
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|key| key.as_str().map(str::to_owned))
        .collect();
    merged.extend(kept);
    if !merged.is_empty() {
        top.insert("required".to_owned(), json!(merged));
    }
}

#[cfg(test)]
mod tests {
    use super::normalize;
    use serde_json::json;

    #[test]
    fn a_one_of_is_flattened_with_common_requirements_and_a_note() {
        let schema = json!({
            "type": "object",
            "oneOf": [{"required": ["sequence"]}, {"required": ["tool", "arguments"]}],
            "properties": {"sequence": {"type": "integer"}, "tool": {"type": "string"}}
        });
        let (flat, description) = normalize(schema, "Reads results.");
        assert_eq!(flat.get("oneOf"), None);
        assert_eq!(flat["type"], "object");
        assert_eq!(flat.get("required"), None);
        assert!(description.contains("provide sequence"));
        assert!(description.contains("provide arguments and tool"));
    }

    #[test]
    fn branch_properties_merge_and_shared_requirements_stay_required() {
        let schema = json!({
            "anyOf": [
                {"properties": {"a": {"type": "string"}}, "required": ["id", "a"]},
                {"properties": {"b": {"type": "string"}}, "required": ["id"]}
            ],
            "enum": [1], "not": {}
        });
        let (flat, _) = normalize(schema, "d");
        assert_eq!(flat["required"], json!(["id"]));
        assert!(flat["properties"]["a"].is_object() && flat["properties"]["b"].is_object());
        for keyword in ["anyOf", "enum", "not"] {
            assert!(flat.get(keyword).is_none());
        }
    }

    #[test]
    fn a_missing_or_non_object_schema_becomes_an_empty_object() {
        let (flat, _) = normalize(json!(true), "d");
        assert_eq!(flat, json!({"type": "object", "properties": {}}));
    }
}
