use super::*;
use crate::model::{Message, TurnProposal, TurnToolDefinition};
use serde_json::json;
use std::fmt::Write as _;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn provider() -> Result<Anthropic, Error> {
    Anthropic::configured("claude-fixture", "fixture-key", None, "")
}

fn message(sequence: i64, kind: &str, text: &str) -> Message {
    Message {
        sequence,
        kind: kind.to_owned(),
        goal_id: None,
        text: text.to_owned(),
        truncated: false,
        action_id: None,
        action_state: None,
    }
}

fn intent(sequence: i64, action: &str) -> Message {
    Message {
        action_id: Some(action.to_owned()),
        ..message(
            sequence,
            "tool_intent",
            &json!({"name": "workspace.read", "arguments": r#"{"path":"README.md"}"#}).to_string(),
        )
    }
}

fn result(sequence: i64, action: &str) -> Message {
    Message {
        action_id: Some(action.to_owned()),
        action_state: Some("succeeded".to_owned()),
        ..message(sequence, "tool_result", "# Rexy")
    }
}

fn request(provider: &Anthropic, messages: Vec<Message>) -> Request {
    Request {
        schema: SCHEMA,
        session: "session".to_owned(),
        selection: provider.selection(),
        messages,
        tools: Vec::new(),
        turn_tools: vec![TurnToolDefinition {
            name: "workspace.read".to_owned(),
            version: "1".to_owned(),
            description: "Read a file.".to_owned(),
            arguments: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            deferred: false,
            program_deferred: false,
        }],
        memory: Vec::new(),
        max_output_tokens: 64,
        images: std::collections::BTreeMap::new(),
        response_cache: None,
    }
}

fn body_of(provider: &Anthropic, request: &Request) -> Value {
    provider.body(request, &Catalog::of(request), false)
}

fn catalog() -> Result<Catalog, Error> {
    let provider = provider()?;
    Ok(Catalog::of(&request(&provider, Vec::new())))
}

fn breakpoints(value: &Value) -> usize {
    match value {
        Value::Object(map) => {
            usize::from(map.contains_key("cache_control"))
                + map.values().map(breakpoints).sum::<usize>()
        }
        Value::Array(items) => items.iter().map(breakpoints).sum(),
        _ => 0,
    }
}

fn without_breakpoints(mut value: Value) -> Value {
    match &mut value {
        Value::Object(map) => {
            map.remove("cache_control");
            for item in map.values_mut() {
                *item = without_breakpoints(item.take());
            }
        }
        Value::Array(items) => {
            for item in items {
                *item = without_breakpoints(item.take());
            }
        }
        _ => {}
    }
    value
}

fn stream_of(events: &[Value]) -> String {
    let mut text = String::new();
    for event in events {
        let _ = writeln!(text, "data: {event}\n");
    }
    text
}

fn start() -> Value {
    json!({"type": "message_start", "message": {
        "id": "msg_1", "model": "claude-fixture", "content": [],
        "usage": {"input_tokens": 10, "output_tokens": 0}
    }})
}

fn finish(reason: &str) -> [Value; 2] {
    [
        json!({"type": "message_delta", "delta": {"stop_reason": reason},
            "usage": {"output_tokens": 7}}),
        json!({"type": "message_stop"}),
    ]
}

#[test]
fn the_provider_revision_names_the_native_wire_format() -> TestResult {
    assert!(provider()?
        .selection()
        .provider
        .starts_with("anthropic-messages-v2"));
    Ok(())
}

#[test]
fn native_tools_carry_input_schemas_and_no_json_envelope() -> TestResult {
    let provider = provider()?;
    let asked = request(&provider, vec![message(1, "message", "Read the README")]);
    let body = body_of(&provider, &asked);
    assert_eq!(body["tools"][0]["name"], "workspace_read");
    assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
    assert_eq!(body["tool_choice"]["type"], "auto");
    assert!(body.get("response_format").is_none());
    let system = body["system"][0]["text"].as_str().unwrap_or_default();
    assert!(!system.contains("\"finish\""));
    assert_eq!(body["messages"][0]["role"], "user");
    assert!(body.get("thinking").is_none());
    Ok(())
}

#[test]
fn tool_use_and_tool_result_pair_by_id_and_roles_alternate() -> TestResult {
    let provider = provider()?;
    let asked = request(
        &provider,
        vec![
            message(1, "message", "Read the README"),
            intent(2, "act-1"),
            result(3, "act-1"),
            message(4, "message", "Thanks"),
            message(5, "request", "And more"),
            message(6, "work_state", "{}"),
        ],
    );
    let body = body_of(&provider, &asked);
    let turns = body["messages"].as_array().ok_or("messages")?;
    let roles: Vec<_> = turns
        .iter()
        .filter_map(|turn| turn["role"].as_str())
        .collect();
    assert_eq!(roles, ["user", "assistant", "user"]);
    let id = &turns[1]["content"][0]["id"];
    assert_eq!(turns[1]["content"][0]["type"], "tool_use");
    assert_eq!(
        turns[1]["content"][0]["input"],
        json!({"path": "README.md"})
    );
    assert_eq!(turns[2]["content"][0]["type"], "tool_result");
    assert_eq!(&turns[2]["content"][0]["tool_use_id"], id);
    let kinds: Vec<_> = turns[2]["content"]
        .as_array()
        .ok_or("blocks")?
        .iter()
        .filter_map(|block| block["type"].as_str())
        .collect();
    assert_eq!(kinds, ["tool_result", "text", "text", "text"]);
    Ok(())
}

#[test]
fn breakpoints_mark_the_tools_the_system_block_and_the_stable_conversation() -> TestResult {
    let provider = provider()?;
    let asked = request(
        &provider,
        vec![
            message(1, "message", "Read the README"),
            intent(2, "act-1"),
            result(3, "act-1"),
            message(4, "work_state", "{}"),
        ],
    );
    let body = body_of(&provider, &asked);
    assert_eq!(breakpoints(&body), 3);
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
    let tools = body["tools"].as_array().ok_or("tools")?;
    let last_tool = tools.last().ok_or("a tool")?;
    assert_eq!(last_tool["cache_control"]["type"], "ephemeral");
    assert_eq!(breakpoints(&body["tools"]), 1);
    let last = &body["messages"][2]["content"];
    assert_eq!(last[0]["type"], "tool_result");
    assert_eq!(last[0]["cache_control"]["type"], "ephemeral");
    assert!(last[1].get("cache_control").is_none());
    assert!(last[1]["text"]
        .as_str()
        .unwrap_or_default()
        .contains("work_state"));
    Ok(())
}

#[test]
fn the_rendered_prefix_is_stable_across_two_turns_of_one_session() -> TestResult {
    let provider = provider()?;
    let first = vec![
        message(1, "message", "Read the README"),
        intent(2, "act-1"),
        result(3, "act-1"),
        message(4, "work_state", r#"{"step":1}"#),
    ];
    let mut second = first.clone();
    second.truncate(3);
    second.extend([
        message(
            4,
            "model_output",
            r#"{"content":{"finish":"reply","text":"Done"}}"#,
        ),
        message(5, "message", "Thanks"),
        message(6, "work_state", r#"{"step":2}"#),
    ]);
    let before = body_of(&provider, &request(&provider, first));
    let after = body_of(&provider, &request(&provider, second));
    assert_eq!(before["system"], after["system"]);
    assert_eq!(before["tools"], after["tools"]);
    let earlier = without_breakpoints(before["messages"].clone());
    let later = without_breakpoints(after["messages"].clone());
    // The tail of the first turn is the only part that does not carry over.
    assert_eq!(earlier[0], later[0]);
    assert_eq!(earlier[1], later[1]);
    assert_eq!(earlier[2]["content"][0], later[2]["content"][0]);
    Ok(())
}

#[test]
fn a_tool_use_response_parses_into_turn_tools_with_cached_usage() -> TestResult {
    let response = json!({
        "id": "msg_1", "model": "claude-fixture", "stop_reason": "tool_use",
        "content": [
            {"type": "text", "text": "Looking."},
            {"type": "tool_use", "id": "toolu_1", "name": "workspace_read",
                "input": {"path": "README.md"}}
        ],
        "usage": {"input_tokens": 12, "output_tokens": 5,
            "cache_read_input_tokens": 800, "cache_creation_input_tokens": 100}
    });
    let parsed = parse_response(response.to_string().as_bytes(), &catalog()?)?;
    assert_eq!(
        parsed.content,
        Content::TurnTools {
            calls: vec![TurnProposal {
                name: "workspace.read".to_owned(),
                arguments: json!({"path": "README.md"}),
            }]
        }
    );
    assert_eq!(
        (parsed.usage.input_tokens, parsed.usage.cached_input_tokens),
        (912, 800)
    );
    Ok(())
}

#[test]
fn text_only_parses_as_a_reply_and_stop_reasons_map_to_limit_and_blocked() -> TestResult {
    let response = |reason: &str| {
        json!({
            "id": "msg_1", "model": "claude-fixture", "stop_reason": reason,
            "content": [{"type": "text", "text": "ready"}],
            "usage": {"input_tokens": 1, "output_tokens": 1}
        })
        .to_string()
    };
    let catalog = catalog()?;
    let content = |reason: &str| {
        parse_response(response(reason).as_bytes(), &catalog)
            .map(|parsed| parsed.content)
            .map_err(|error| error.code)
    };
    assert_eq!(
        content("end_turn"),
        Ok(Content::Reply {
            text: "ready".to_owned()
        })
    );
    assert_eq!(content("max_tokens"), Ok(Content::Limit));
    assert_eq!(content("refusal"), Ok(Content::Blocked));
    assert_eq!(content("surprise"), Err("provider_finish_reason"));
    Ok(())
}

#[test]
fn a_call_to_a_tool_that_was_not_offered_is_rejected() -> TestResult {
    let response = json!({
        "id": "msg_1", "model": "claude-fixture", "stop_reason": "tool_use",
        "content": [{"type": "tool_use", "id": "toolu_1", "name": "fixture_read", "input": {}}],
        "usage": {"input_tokens": 1, "output_tokens": 1}
    });
    let parsed = parse_response(response.to_string().as_bytes(), &catalog()?);
    assert_eq!(
        parsed.map_err(|error| error.code),
        Err("provider_output_shape")
    );
    Ok(())
}

#[test]
fn streamed_input_json_deltas_assemble_into_a_tool_call() -> TestResult {
    let mut events = vec![
        start(),
        json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "tool_use", "id": "toolu_1", "name": "workspace_read",
                "input": {}}}),
        json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "input_json_delta", "partial_json": "{\"path\":"}}),
        json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "input_json_delta", "partial_json": "\"README.md\"}"}}),
        json!({"type": "content_block_stop", "index": 0}),
    ];
    events.extend(finish("tool_use"));
    let mut drafts = Vec::new();
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |draft| {
        drafts.push(draft.to_owned());
    })?;
    assert_eq!(
        response.content,
        Content::TurnTools {
            calls: vec![TurnProposal {
                name: "workspace.read".to_owned(),
                arguments: json!({"path": "README.md"}),
            }]
        }
    );
    assert!(drafts.is_empty());
    assert_eq!(response.usage.output_tokens, 7);
    Ok(())
}

#[test]
fn streamed_text_reaches_the_draft_from_the_first_delta() -> TestResult {
    let mut events = vec![
        start(),
        json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": "rea"}}),
        json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": "dy"}}),
        json!({"type": "content_block_stop", "index": 0}),
    ];
    events.extend(finish("end_turn"));
    let mut drafts = Vec::new();
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |draft| {
        drafts.push(draft.to_owned());
    })?;
    assert_eq!(drafts, ["rea", "ready"]);
    assert_eq!(
        response.content,
        Content::Reply {
            text: "ready".to_owned()
        }
    );
    Ok(())
}

#[test]
fn text_before_a_tool_call_becomes_saved_commentary() -> TestResult {
    let mut events = vec![
        start(),
        json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": "Let me look."}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "content_block_start", "index": 1,
            "content_block": {"type": "tool_use", "id": "toolu_1", "name": "workspace_read",
                "input": {}}}),
        json!({"type": "content_block_delta", "index": 1,
            "delta": {"type": "input_json_delta", "partial_json": "{\"path\":\"a\"}"}}),
        json!({"type": "content_block_stop", "index": 1}),
    ];
    events.extend(finish("tool_use"));
    let mut drafts = Vec::new();
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |draft| {
        drafts.push(draft.to_owned());
    })?;
    assert_eq!(drafts, ["Let me look."]);
    assert_eq!(response.update.commentary, "Let me look.");
    Ok(())
}

#[test]
fn a_tool_call_without_arguments_reads_as_an_empty_object() -> TestResult {
    let mut events = vec![
        start(),
        json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "tool_use", "id": "toolu_1", "name": "workspace_read",
                "input": {}}}),
        json!({"type": "content_block_stop", "index": 0}),
    ];
    events.extend(finish("tool_use"));
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |_| {});
    // The fixture schema does not require arguments, so an empty object is a valid call.
    assert!(matches!(response?.content, Content::TurnTools { .. }));
    Ok(())
}

#[test]
fn an_incomplete_stream_is_rejected() -> TestResult {
    let events = [
        start(),
        json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "text", "text": ""}}),
    ];
    let cut = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |_| {});
    assert!(cut.is_err());
    Ok(())
}
