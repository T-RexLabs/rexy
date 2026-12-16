//! Native chat-completions fixtures.
//!
//! Scripts keep describing a model turn as the harness's own finish
//! (`reply`, `turn_tools`, `work`, `waiting`, ...). This module turns that script into the
//! native `tool_calls` the adapter receives, and turns the adapter's native request back
//! into the saved-context shape the assertions read.

use serde_json::{json, Map, Value};

/// A model turn expressed as the message a native chat provider returns.
pub struct Turn {
    /// Reply text, when the turn answers in text.
    pub text: Option<String>,
    /// Native tool calls as `(name, arguments)`.
    pub calls: Vec<(String, Value)>,
}

/// Maps a harness tool name to the name an adapter offers a provider.
pub fn native_name(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// Converts the scripted finish to a native turn. Text that is not a finish is a reply.
pub fn turn(script: &str) -> Turn {
    let Ok(content) = serde_json::from_str::<Value>(script) else {
        return Turn {
            text: Some(script.to_owned()),
            calls: Vec::new(),
        };
    };
    let calls = |key: &str| -> Vec<(String, Value)> {
        content[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(|call| {
                let name = native_name(call["name"].as_str().unwrap_or_default());
                let name = match call["goal_id"].as_i64() {
                    Some(goal) => format!("g{goal}__{name}"),
                    None => name,
                };
                (name, call["arguments"].clone())
            })
            .collect()
    };
    let control = |name: &str, keys: &[&str]| -> Turn {
        let mut arguments = Map::new();
        for key in keys {
            if let Some(value) = content.get(*key) {
                arguments.insert((*key).to_owned(), value.clone());
            }
        }
        Turn {
            text: None,
            calls: vec![(name.to_owned(), Value::Object(arguments))],
        }
    };
    match content["finish"].as_str() {
        Some("reply") => Turn {
            text: content["text"].as_str().map(str::to_owned),
            calls: Vec::new(),
        },
        Some("turn_tools" | "tools") => Turn {
            text: None,
            calls: calls("calls"),
        },
        Some("work") => {
            let mut all = vec![("update_plan".to_owned(), content["progress"].clone())];
            all.extend(calls("calls"));
            Turn {
                text: None,
                calls: all,
            }
        }
        Some("waiting") => control(
            "request_user_input",
            &["choices", "text", "prerequisite", "missing_tool"],
        ),
        Some("goal_request") => control("propose_goal", &["source_sequence"]),
        Some("task_profile") => control("select_task_profile", &["source_sequence", "profile"]),
        Some("task_request") => control("propose_task", &["source_sequence", "rules", "coverage"]),
        _ => Turn {
            text: Some(script.to_owned()),
            calls: Vec::new(),
        },
    }
}

/// The native `message` object of a non-streaming completion.
pub fn message(script: &str) -> Value {
    let turn = turn(script);
    let calls: Vec<Value> = turn
        .calls
        .iter()
        .enumerate()
        .map(|(index, (name, arguments))| {
            json!({
                "id": format!("call_{index}"), "type": "function",
                "function": {"name": name, "arguments": arguments.to_string()}
            })
        })
        .collect();
    if calls.is_empty() {
        json!({"content": turn.text})
    } else {
        json!({"content": null, "tool_calls": calls})
    }
}

/// The finish reason that accompanies [`message`].
pub fn finish_reason(script: &str) -> &'static str {
    if turn(script).calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    }
}

/// Streaming chunks (without usage) for a scripted turn: text in two pieces and each
/// tool call in an opening piece and an argument piece.
pub fn stream_deltas(script: &str) -> Vec<Value> {
    let turn = turn(script);
    let mut deltas = Vec::new();
    if let Some(text) = &turn.text {
        deltas.push(json!({"content": text}));
    }
    for (index, (name, arguments)) in turn.calls.iter().enumerate() {
        let arguments = arguments.to_string();
        let split = arguments
            .char_indices()
            .map(|(position, _)| position)
            .nth(arguments.chars().count() / 2)
            .unwrap_or(0);
        deltas.push(json!({"tool_calls": [{
            "index": index, "id": format!("call_{index}"), "type": "function",
            "function": {"name": name, "arguments": &arguments[..split]}
        }]}));
        deltas.push(json!({"tool_calls": [{
            "index": index, "function": {"arguments": &arguments[split..]}
        }]}));
    }
    deltas
}

/// Rebuilds the saved-context shape from a native chat request body.
///
/// The result has `messages` (each with `kind`, `sequence`, `text`), `turn_tools`,
/// `tools` and `system`. Native names turn back into harness names by restoring the
/// namespace dot, which is enough for the fixtures' lookups.
pub fn projection(body: &Value) -> Value {
    let mut messages = Vec::new();
    for message in body["messages"].as_array().into_iter().flatten() {
        match message["role"].as_str() {
            Some("user") => {
                parse_user(
                    message["content"].as_str().unwrap_or_default(),
                    &mut messages,
                );
            }
            Some("assistant") => parse_assistant(message, &mut messages),
            Some("tool") => {
                let text = message["content"].as_str().unwrap_or_default();
                let (sequence, text) = header(text).unwrap_or((0, text));
                messages.push(record(
                    sequence,
                    "tool_result",
                    text,
                    message["tool_call_id"].as_str(),
                ));
            }
            _ => {}
        }
    }
    let tools: Vec<Value> = body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|tool| !is_control(tool["function"]["name"].as_str().unwrap_or_default()))
        .map(|tool| {
            json!({
                "name": harness_name(tool["function"]["name"].as_str().unwrap_or_default()),
                "description": tool["function"]["description"],
                "arguments": tool["function"]["parameters"],
            })
        })
        .collect();
    json!({
        "session": session_name(body["prompt_cache_key"].as_str().unwrap_or_default()),
        "messages": messages,
        "turn_tools": tools,
        "tools": [],
        "system": body["messages"][0]["content"],
        "control_tools": body["tools"].as_array().into_iter().flatten()
            .filter_map(|tool| tool["function"]["name"].as_str())
            .filter(|name| is_control(name)).collect::<Vec<_>>(),
    })
}

/// Session ids the fixtures use. The adapter sends only a hash of the session as its
/// cache key, so the fixtures recover the id by hashing each known one.
const SESSIONS: [&str; 11] = [
    "trial",
    "shared",
    "separate",
    "new",
    "old",
    "other",
    "restored",
    "task-rule-review",
    "guidance-draft",
    "improvement",
    "review",
];

fn session_name(cache_key: &str) -> String {
    use sha2::{Digest, Sha256};
    let observed = (0..64).map(|number| format!("observed-{number}"));
    SESSIONS
        .iter()
        .map(|session| (*session).to_owned())
        .chain(observed)
        .find(|session| {
            let hash = format!("{:x}", Sha256::digest(session.as_bytes()));
            cache_key == format!("rexy-{}", &hash[..32])
        })
        .unwrap_or_else(|| cache_key.to_owned())
}

fn is_control(name: &str) -> bool {
    matches!(
        name,
        "update_plan"
            | "request_user_input"
            | "propose_goal"
            | "select_task_profile"
            | "propose_task"
    )
}

/// Restores the dots of a harness name: `workspace.read`, `skill.<name>.<tool>` and
/// `mcp.<server>.<tool>.<digest>`. Fixture servers and skills have no underscore in
/// their own names.
fn harness_name(native: &str) -> String {
    if let Some(rest) = native.strip_prefix("mcp_") {
        if let Some((server, rest)) = rest.split_once('_') {
            if let Some((tool, digest)) = rest.rsplit_once('_') {
                return format!("mcp.{server}.{tool}.{digest}");
            }
        }
    }
    if let Some(rest) = native.strip_prefix("skill_") {
        return format!("skill.{}", rest.replacen('_', ".", 1));
    }
    native.replacen('_', ".", 1)
}

fn record(sequence: i64, kind: &str, text: &str, action: Option<&str>) -> Value {
    json!({
        "sequence": sequence, "kind": kind, "text": text, "goal_id": null,
        "truncated": false, "action_id": action, "action_state": null,
    })
}

/// Splits `[#n kind]\n` off the front of a user or result text.
fn header(text: &str) -> Option<(i64, &str)> {
    let rest = text.strip_prefix("[#")?;
    let (sequence, rest) = rest.split_once(' ')?;
    let (_, body) = rest.split_once("]\n")?;
    Some((sequence.parse().ok()?, body))
}

fn parse_user(text: &str, messages: &mut Vec<Value>) {
    if text.starts_with("[#") {
        let kind = text
            .strip_prefix("[#")
            .and_then(|rest| rest.split_once(' '))
            .and_then(|(_, rest)| rest.split_once(']'))
            .map_or("message", |(kind, _)| kind);
        if let Some((sequence, body)) = header(text) {
            messages.push(record(sequence, kind, body, None));
            return;
        }
    }
    let mut rest = text;
    while let Some(start) = rest.find("<rexy:") {
        let after = &rest[start + "<rexy:".len()..];
        let Some((tag, remainder)) = after.split_once('>') else {
            break;
        };
        let kind = tag.split_whitespace().next().unwrap_or_default();
        let sequence = tag
            .split("sequence=\"")
            .nth(1)
            .and_then(|value| value.split('"').next())
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let close = format!("\n</rexy:{kind}>");
        let (body, next) = remainder.split_once(&close).unwrap_or((remainder, ""));
        messages.push(record(
            sequence,
            kind,
            body.strip_prefix('\n').unwrap_or(body),
            None,
        ));
        rest = next;
    }
}

fn parse_assistant(message: &Value, messages: &mut Vec<Value>) {
    if let Some(text) = message["content"].as_str() {
        let saved = json!({"content": {"finish": "reply", "text": text}}).to_string();
        messages.push(record(0, "model_output", &saved, None));
    }
    for call in message["tool_calls"].as_array().into_iter().flatten() {
        let saved = json!({
            "name": harness_name(call["function"]["name"].as_str().unwrap_or_default()),
            "arguments": call["function"]["arguments"],
        })
        .to_string();
        messages.push(record(0, "tool_intent", &saved, call["id"].as_str()));
    }
}
