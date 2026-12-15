//! Local validation for the supported MCP input schema subset. No reference
//! resolution. An unknown constraint anywhere excludes the tool from programs.
use serde_json::Value;

pub(super) fn supported(schema: &Value) -> bool {
    schema["type"] == "object" && recognized(schema)
}

fn recognized(schema: &Value) -> bool {
    schema.as_object().is_some_and(|fields| {
        fields.iter().all(|(key, value)| match key.as_str() {
            "description" | "title" | "$comment" => value.is_string(),
            "default" | "examples" | "const" => true,
            "type" => {
                known_type(value)
                    || value
                        .as_array()
                        .is_some_and(|types| !types.is_empty() && types.iter().all(known_type))
            }
            "enum" => value.as_array().is_some_and(|items| !items.is_empty()),
            "properties" => value
                .as_object()
                .is_some_and(|props| props.values().all(recognized)),
            "required" => value
                .as_array()
                .is_some_and(|names| names.iter().all(Value::is_string)),
            "additionalProperties" => value.is_boolean() || recognized(value),
            "items" => recognized(value),
            "minLength" | "maxLength" | "minItems" | "maxItems" => value.is_u64(),
            _ => false,
        })
    })
}

fn known_type(value: &Value) -> bool {
    matches!(
        value.as_str(),
        Some("object" | "array" | "string" | "number" | "integer" | "boolean" | "null")
    )
}

fn matches_type(kind: &Value, value: &Value) -> bool {
    match kind.as_str() {
        Some("object") => value.is_object(),
        Some("array") => value.is_array(),
        Some("string") => value.is_string(),
        Some("number") => value.is_number(),
        Some("integer") => {
            value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|n| n.fract() == 0.0)
        }
        Some("boolean") => value.is_boolean(),
        Some("null") => value.is_null(),
        _ => kind
            .as_array()
            .is_some_and(|types| types.iter().any(|t| matches_type(t, value))),
    }
}

pub(super) fn accepts(schema: &Value, value: &Value) -> bool {
    if schema.get("type").is_some_and(|t| !matches_type(t, value))
        || schema.get("const").is_some_and(|c| c != value)
        || schema["enum"]
            .as_array()
            .is_some_and(|items| !items.contains(value))
    {
        return false;
    }
    match value {
        Value::Object(map) => {
            if schema["required"].as_array().is_some_and(|names| {
                names
                    .iter()
                    .any(|key| !key.as_str().is_some_and(|k| map.contains_key(k)))
            }) {
                return false;
            }
            map.iter().all(|(key, item)| {
                let rule = schema["properties"]
                    .get(key)
                    .unwrap_or(&schema["additionalProperties"]);
                rule != false && (!rule.is_object() || accepts(rule, item))
            })
        }
        Value::Array(items) => {
            within(items.len(), &schema["minItems"], &schema["maxItems"])
                && schema
                    .get("items")
                    .is_none_or(|rule| items.iter().all(|item| accepts(rule, item)))
        }
        Value::String(text) => within(
            text.chars().count(),
            &schema["minLength"],
            &schema["maxLength"],
        ),
        _ => true,
    }
}

fn within(len: usize, min: &Value, max: &Value) -> bool {
    (min.as_u64().unwrap_or(0)..=max.as_u64().unwrap_or(u64::MAX)).contains(&(len as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_unknown_constraints_and_invalid_nested_arguments() {
        let mut rule = json!({"type":"object","properties":{
            "project":{"type":"string","minLength":1},
            "ids":{"type":"array","items":{"type":["integer","null"]},"maxItems":2}
        },"required":["project"],"additionalProperties":false});
        assert!(supported(&rule));
        assert!(accepts(&rule, &json!({"project":"a","ids":[1,null]})));
        for invalid in [
            json!({}),
            json!({"project":17}),
            json!({"project":""}),
            json!({"project":"a","extra":0}),
            json!({"project":"a","ids":[1.5]}),
            json!({"project":"a","ids":[1,2,3]}),
        ] {
            assert!(!accepts(&rule, &invalid));
        }
        rule["properties"]["ids"]["items"]["$ref"] = json!("elsewhere");
        assert!(!supported(&rule));
    }
}
