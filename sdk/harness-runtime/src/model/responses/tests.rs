use super::*;
use crate::model::{Message, TurnProposal, TurnToolDefinition};
use std::{
    fmt::Write as _,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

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

fn request(provider: &Responses, messages: Vec<Message>) -> Request {
    Request {
        schema: SCHEMA,
        session: "fixture".to_owned(),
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
        max_output_tokens: 48,
        images: std::collections::BTreeMap::new(),
        response_cache: provider.response_cache(),
    }
}

fn api_provider() -> Result<Responses, Error> {
    Responses::with_api_key_at(
        "fixture-model",
        "synthetic-access",
        "http://127.0.0.1:9/v1/responses",
        "",
    )
}

fn body_of(provider: &Responses, request: &Request) -> Value {
    provider.body(
        request,
        &Catalog::of(request),
        provider.reasoning_effort.as_deref(),
    )
}

#[test]
fn an_active_task_allows_a_reply_for_review_or_another_tool() -> TestResult {
    let provider = api_provider()?;
    let recovery = message(
        0,
        "work_state",
        r#"{"host":{"workspace_mode":"work"},"continuation":{"task":2}}"#,
    );
    let mut input = request(&provider, vec![recovery]);
    let body = body_of(&provider, &input);
    assert_eq!(body["tool_choice"], "auto");
    let tools = body["tools"].as_array().ok_or("missing tools")?;
    for name in ["update_plan", "request_user_input"] {
        assert!(tools.iter().any(|tool| tool["name"] == name));
    }
    input.messages.push(message(
        0,
        "work_state",
        r#"{"host":{"workspace_mode":"work"}}"#,
    ));
    assert_eq!(body_of(&provider, &input)["tool_choice"], "auto");
    input.messages.push(message(
        0,
        "work_state",
        r#"{"host":{"workspace_mode":"plan"},"continuation":{"task":2}}"#,
    ));
    assert_eq!(body_of(&provider, &input)["tool_choice"], "auto");
    Ok(())
}

#[test]
fn explicit_session_effort_overrides_connection_effort_and_is_saved() -> TestResult {
    let mut provider = api_provider()?.with_reasoning_effort(Some("low"))?;
    provider.set_session_effort("high")?;
    let request = request(&provider, Vec::new());
    let saved: Request = serde_json::from_slice(&serde_json::to_vec(&request)?)?;
    assert_eq!(saved.selection.reasoning_effort.as_deref(), Some("high"));
    let effort = provider.request_effort(None)?;
    let body = provider.body(&saved, &Catalog::of(&saved), effort);
    assert_eq!(body["reasoning"]["effort"], "high");
    Ok(())
}

#[test]
fn official_luna_admits_no_reasoning_without_changing_saved_effort_or_work() -> TestResult {
    use crate::model::routing::Input;

    let provider = Responses::with_api_key_at("gpt-6-luna", "synthetic-access", ENDPOINT, "")?
        .with_reasoning_effort(Some("high"))?;
    let previous = json!({
        "classifier": provider.selection(),
        "version": "model_and_tools",
        "connection": "fixture",
        "policy": {"classifier": "gpt-6-luna", "fast": "fast", "balanced": "balanced", "deep": "deep"},
        "message": message(1, "message", "Compare the two approaches"),
        "max_output_tokens": 64
    });
    let mut input: Input = serde_json::from_value(previous)?;
    assert_eq!(input.effort, ClassifierEffort::ProviderDefault);
    let old_request = input.request();
    let old_effort = provider.request_effort(Some(input.effort))?;
    let old_body = provider.body(&old_request, &Catalog::of(&old_request), old_effort);
    assert_eq!(old_body["max_output_tokens"], 64);
    assert!(old_body.get("reasoning").is_none());

    input.effort = provider.classifier_effort();
    input.max_output_tokens = crate::model::routing::CLASSIFIER_OUTPUT_LIMIT;
    let saved: Input = serde_json::from_slice(&serde_json::to_vec(&input)?)?;
    assert_eq!(saved.effort, ClassifierEffort::NoReasoning);
    let new_request = saved.request();
    let new_effort = provider.request_effort(Some(saved.effort))?;
    let new_body = provider.body(&new_request, &Catalog::of(&new_request), new_effort);
    assert_eq!(new_body["reasoning"]["effort"], "none");
    assert_eq!(new_body["max_output_tokens"], 512);
    assert!(new_body.get("tools").is_none());
    assert_eq!(provider.request_effort(None)?, Some("high"));
    Ok(())
}

#[test]
fn other_models_gateways_and_plan_omit_classifier_effort() -> TestResult {
    let other = Responses::with_api_key_at("gpt-6-sol", "synthetic-access", ENDPOINT, "")?;
    let gateway = Responses::with_api_key_at(
        "gpt-6-luna",
        "synthetic-access",
        "http://127.0.0.1:9/v1/responses",
        "",
    )?;
    let plan = Responses::configured("gpt-6-luna".into(), "registration", "", |_| {
        Ok("synthetic-access".into())
    })?;
    for provider in [other, gateway, plan] {
        let provider = provider.with_reasoning_effort(Some("high"))?;
        assert_eq!(
            provider.classifier_effort(),
            ClassifierEffort::ProviderDefault
        );
        assert_eq!(
            provider.request_effort(Some(provider.classifier_effort()))?,
            None
        );
        assert_eq!(provider.request_effort(None)?, Some("high"));
    }
    Ok(())
}

fn catalog() -> Result<Catalog, Error> {
    let provider = api_provider()?;
    Ok(Catalog::of(&request(&provider, Vec::new())))
}

fn completed(output: &Value, usage: &Value) -> Value {
    json!({"type": "response.completed", "response": {
        "id": "resp_1", "model": "fixture-model", "status": "completed",
        "output": output, "usage": usage,
    }})
}

fn stream_of(events: &[Value]) -> String {
    let mut text = String::new();
    for event in events {
        let _ = writeln!(text, "data: {event}\n");
    }
    text
}

fn usage() -> Value {
    json!({"input_tokens": 4, "output_tokens": 2})
}

fn read_calls() -> Vec<TurnProposal> {
    vec![TurnProposal {
        name: "workspace.read".to_owned(),
        arguments: json!({"path": "README.md"}),
    }]
}

#[test]
fn legacy_sessions_require_the_same_account_and_host_instructions() -> TestResult {
    let plan = |registration: &str, instructions: &str| {
        Responses::configured("fixture-model".into(), registration, instructions, |_| {
            Ok("synthetic-access".into())
        })
    };
    // Golden IDs from each native prompt manifest, newest first. These must
    // keep working even if every current template changes.
    let saved = [
        "chatgpt-responses-v2:c99231fa075085bfbb80250366e724c21ad3383e74c37f3638c177bb46686458",
        "chatgpt-responses-v2:4b461499552b46bdf6406a5e0c3a375a1d3fe0abfb85fd82b7e23340fb0b240c",
        "chatgpt-responses-v2:533d953e6d3c94be15eca47a440bd167c656874ce599cc52af8ebd7856728a20",
        "chatgpt-responses-v2:277314f8c0dde34c312ad18e3cb7671e75dc7cb29cbf00d6feb226249029e433",
        "chatgpt-responses-v2:0fa45df98306a589d88c33f8fc04af3ed72bb3338495b2cd7458226b70442a22",
        "chatgpt-responses-v2:5c8470155e289203fd11f47ecbfacb767128a6eba106d3666eba2a0fdac724ee",
        "chatgpt-responses-v2:b3020e2808b6af26be298ba970d55ddbc92194b5e75bba0c5b14bebd17ffe8cc",
    ];
    let mut same = plan("registration", "fixture rules")?;
    let mut changed_account = plan("other", "fixture rules")?;
    let mut changed_rules = plan("registration", "other")?;
    let stable = same.session_connections()[0].clone();
    assert!(!saved.contains(&stable.as_str()));
    for id in saved.into_iter().chain([stable.as_str()]) {
        assert!(same.bind_session_connection(id), "{id}");
        assert_eq!(same.selection().provider, id);
        assert!(!changed_account.bind_session_connection(id));
        assert!(!changed_rules.bind_session_connection(id));
    }
    Ok(())
}

#[test]
fn session_aliases_keep_the_endpoint_and_credential_source() -> TestResult {
    let api = |endpoint: &str, source: &str, key: &str| {
        Responses::with_api_key_at("fixture", key, endpoint, "")?.with_api_key_scope(source)
    };
    let endpoint = "http://127.0.0.1:8000/v1/responses";
    let original = api(endpoint, "env:ONE", "fixture")?;
    let mut rotated = api(endpoint, "env:ONE", "rotated")?;
    let mut other_source = api(endpoint, "env:TWO", "fixture")?;
    let mut other_endpoint = api("http://127.0.0.1:8010/v1/responses", "env:ONE", "fixture")?;
    for id in original.session_connections() {
        assert!(rotated.bind_session_connection(id));
        assert!(!other_source.bind_session_connection(id));
        assert!(!other_endpoint.bind_session_connection(id));
    }
    Ok(())
}

#[test]
fn the_provider_revisions_name_the_native_wire_format() -> TestResult {
    assert!(api_provider()?
        .selection()
        .provider
        .starts_with("openai-responses-v2"));
    let plan = Responses::configured("fixture-model".into(), "registration", "", |_| {
        Ok("synthetic-access".into())
    })?;
    assert!(plan
        .selection()
        .provider
        .starts_with("chatgpt-responses-v2"));
    Ok(())
}

#[test]
fn plan_windows_use_the_account_capacity_not_the_api_capacity() -> TestResult {
    let plan = Responses::configured("gpt-6.2-astra".into(), "registration", "", |_| {
        Ok("synthetic-access".into())
    })?;
    assert_eq!(plan.context_window(), None);
    let plan = plan.with_account_context_window(Some(272_000));
    assert_eq!(plan.context_window(), Some(272_000));
    assert_eq!(plan.max_output_tokens(), Some(128_000));
    let api = Responses::with_api_key("gpt-6.2-astra", "synthetic-key", "")?;
    assert_eq!(api.context_window(), Some(1_050_000));
    Ok(())
}

#[test]
fn cache_layout_is_pinned_per_request_and_plan_omits_unsupported_controls() -> TestResult {
    let plan = Responses::configured(
        "gpt-6.2-astra".into(),
        "registration",
        "fixture instruction",
        |_| Ok("synthetic-access".into()),
    )?;
    let mut asked = request(&plan, vec![message(1, "message", "a question")]);
    assert_eq!(asked.response_cache, Some(ResponseCache::AppendOnly));
    let body = body_of(&plan, &asked);
    assert_eq!(body["input"][0]["role"], "developer");
    assert!(body["input"][0]["content"][0]["text"]
        .as_str()
        .is_some_and(|text| text.contains("fixture instruction")));
    assert!(body.get("prompt_cache_options").is_none());
    assert!(body["input"][0]["content"][0]
        .get("prompt_cache_breakpoint")
        .is_none());
    asked.response_cache = None;
    let saved = serde_json::to_vec(&asked)?;
    assert_eq!(
        serde_json::from_slice::<Request>(&saved)?.response_cache,
        None
    );
    let legacy = body_of(&plan, &asked);
    assert_eq!(legacy["input"][0]["role"], "user");
    assert!(legacy["instructions"]
        .as_str()
        .is_some_and(|text| text.contains("fixture instruction")));
    Ok(())
}

#[test]
fn explicit_cache_markers_preserve_completed_tool_batches_and_exclude_the_tail() -> TestResult {
    let api = Responses::with_api_key("gpt-6.2-astra", "synthetic-key", "fixture instruction")?;
    let mut messages = vec![
        message(1, "message", "read files"),
        intent(2, "one"),
        intent(3, "two"),
        result(4, "one"),
        result(5, "two"),
    ];
    messages.push(message(
        0,
        "work_state",
        r#"{"goal_proposals_available":false}"#,
    ));
    let mut asked = request(&api, messages.clone());
    asked.response_cache = Some(ResponseCache::ExplicitPrefix);
    let first = body_of(&api, &asked);
    assert_eq!(first["prompt_cache_options"]["mode"], "explicit");
    let input = first["input"].as_array().ok_or("missing input")?;
    assert_eq!(input[0]["role"], "developer");
    assert_eq!(
        input[0]["content"][0]["prompt_cache_breakpoint"]["mode"],
        "explicit"
    );
    let output: Vec<_> = input
        .iter()
        .filter(|item| item["type"] == "function_call_output")
        .collect();
    assert_eq!(output.len(), 2);
    assert!(output[0]["output"][0]
        .get("prompt_cache_breakpoint")
        .is_none());
    assert_eq!(
        output[1]["output"][0]["prompt_cache_breakpoint"]["mode"],
        "explicit"
    );
    assert!(input.last().ok_or("missing tail")?["content"][0]
        .get("prompt_cache_breakpoint")
        .is_none());

    messages.pop();
    messages.extend([
        intent(6, "three"),
        result(7, "three"),
        message(
            0,
            "work_state",
            r#"{"goal_proposals_available":false,"new":true}"#,
        ),
    ]);
    let mut asked = request(&api, messages);
    asked.response_cache = Some(ResponseCache::ExplicitPrefix);
    let later = body_of(&api, &asked);
    let later_input = later["input"].as_array().ok_or("missing input")?;
    // The preceding complete turn is still an exact prefix including markers.
    assert_eq!(&input[..input.len() - 1], &later_input[..input.len() - 1]);
    assert!(later_input.last().ok_or("missing tail")?["content"][0]
        .get("prompt_cache_breakpoint")
        .is_none());
    assert_eq!(first["tools"], later["tools"]);
    assert_eq!(first["prompt_cache_key"], later["prompt_cache_key"]);
    Ok(())
}

#[test]
fn the_body_has_native_function_tools_a_cache_key_and_no_json_mode() -> TestResult {
    let provider = api_provider()?;
    let asked = request(&provider, vec![message(1, "message", "Read the README")]);
    let body = body_of(&provider, &asked);
    assert!(body.get("text").is_none());
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert_eq!(body["tool_choice"], "auto");
    assert_eq!(body["parallel_tool_calls"], true);
    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["name"], "workspace_read");
    assert_eq!(body["tools"][0]["parameters"]["type"], "object");
    let key = body["prompt_cache_key"].as_str().unwrap_or_default();
    assert!(key.starts_with("rexy-") && !key.contains("fixture"));
    assert!(!body["instructions"]
        .as_str()
        .unwrap_or_default()
        .contains("\"finish\""));
    assert!(body.get("reasoning").is_none());
    assert_eq!(body["max_output_tokens"], 48);
    assert_eq!(body["input"][0]["role"], "user");
    assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
    Ok(())
}

#[test]
fn a_chatgpt_plan_request_omits_the_output_limit_and_a_configured_effort_is_sent() -> TestResult {
    let plan = Responses::configured("fixture-model".into(), "registration", "", |_| {
        Ok("synthetic-access".into())
    })?
    .with_reasoning_effort(Some("high"))?;
    let body = body_of(&plan, &request(&plan, Vec::new()));
    assert!(body.get("max_output_tokens").is_none());
    assert_eq!(body["reasoning"]["effort"], "high");
    let rejected = api_provider()?
        .with_reasoning_effort(Some("High; drop"))
        .map(|_| ());
    assert_eq!(
        rejected.map_err(|error| error.code),
        Err("provider_configuration")
    );
    Ok(())
}

#[test]
fn function_calls_and_outputs_pair_by_call_id() -> TestResult {
    let provider = api_provider()?;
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
    let input = body["input"].as_array().ok_or("input")?;
    let kinds: Vec<_> = input
        .iter()
        .filter_map(|item| item["type"].as_str())
        .collect();
    assert_eq!(
        kinds,
        [
            "message",
            "function_call",
            "function_call_output",
            "message"
        ]
    );
    assert_eq!(input[1]["name"], "workspace_read");
    assert_eq!(input[1]["arguments"], r#"{"path":"README.md"}"#);
    assert_eq!(input[1]["call_id"], input[2]["call_id"]);
    assert!(input[2]["output"]
        .as_str()
        .unwrap_or_default()
        .contains("# Rexy"));
    assert!(input[3]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .contains("work_state"));
    Ok(())
}

#[test]
fn the_rendered_prefix_is_stable_across_two_turns_of_one_session() -> TestResult {
    let provider = api_provider()?;
    let first = vec![
        message(1, "message", "Read the README"),
        intent(2, "act-1"),
        result(3, "act-1"),
        message(4, "work_state", r#"{"step":1}"#),
    ];
    let mut second = first[..3].to_vec();
    second.extend([
        message(4, "message", "Thanks"),
        message(5, "work_state", r#"{"step":2}"#),
    ]);
    let before = body_of(&provider, &request(&provider, first));
    let after = body_of(&provider, &request(&provider, second));
    assert_eq!(before["instructions"], after["instructions"]);
    assert_eq!(before["tools"], after["tools"]);
    assert_eq!(before["prompt_cache_key"], after["prompt_cache_key"]);
    for index in 0..3 {
        assert_eq!(before["input"][index], after["input"][index]);
    }
    Ok(())
}

#[test]
fn chatgpt_plan_keeps_completed_tool_turns_as_an_exact_input_prefix() -> TestResult {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let endpoint = format!("http://{}/v1/responses", listener.local_addr()?);
    let fixture = thread::spawn(move || -> std::io::Result<Vec<Value>> {
        let mut requests = Vec::new();
        for _ in 0..2 {
            let deadline = Instant::now() + Duration::from_secs(4);
            let mut connection = loop {
                match listener.accept() {
                    Ok((connection, _)) => {
                        connection.set_nonblocking(false)?;
                        break connection;
                    }
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => return Err(error),
                }
            };
            let (headers, body) = read_responses_request(&connection)?;
            assert!(headers.starts_with("post /v1/responses "));
            assert!(headers.contains("authorization: bearer synthetic-access"));
            requests.push(body);
            let event = completed(
                &json!([{"type":"message","role":"assistant",
                    "content":[{"type":"output_text","text":"ready"}]}]),
                &usage(),
            );
            let body = format!("data: {event}\n\n");
            write!(
                connection,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )?;
        }
        Ok(requests)
    });
    let mut provider = Responses::configured("fixture-model".into(), "registration", "", |_| {
        Ok("synthetic-access".into())
    })?;
    provider.endpoint = endpoint;
    let first = vec![
        message(1, "message", "Read the README"),
        intent(3, "act-1"),
        result(4, "act-1"),
        message(5, "work_state", r#"{"step":1}"#),
    ];
    let mut second = first[..3].to_vec();
    second.extend([
        intent(7, "act-2"),
        result(8, "act-2"),
        message(9, "work_state", r#"{"step":2}"#),
    ]);
    for messages in [first, second] {
        let asked = request(&provider, messages);
        let response = provider.complete(&asked, Duration::from_secs(3))?;
        assert_eq!(
            response.content,
            Content::Reply {
                text: "ready".into()
            }
        );
    }
    let requests = fixture
        .join()
        .map_err(|_| "Responses prefix fixture panicked")??;
    let before = &requests[0];
    let after = &requests[1];
    let earlier = before["input"].as_array().ok_or("Missing input")?;
    let later = after["input"].as_array().ok_or("Missing input")?;
    assert_eq!(&later[..3], &earlier[..3]);
    assert_eq!(later[3]["type"], "function_call");
    assert_eq!(later[4]["type"], "function_call_output");
    assert_eq!(before["tools"], after["tools"]);
    assert_eq!(before["instructions"], after["instructions"]);
    assert_eq!(before["prompt_cache_key"], after["prompt_cache_key"]);
    Ok(())
}

#[test]
fn a_streamed_function_call_assembles_from_argument_deltas() -> TestResult {
    let events = [
        json!({"type": "response.output_item.added", "output_index": 0,
            "item": {"type": "function_call", "id": "fc_1", "call_id": "call_1",
                "name": "workspace_read", "arguments": ""}}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 0,
            "item_id": "fc_1", "delta": "{\"path\":"}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 0,
            "item_id": "fc_1", "delta": "\"README.md\"}"}),
        // The plan endpoint can finish with an empty output list.
        completed(&json!([]), &usage()),
    ];
    let mut drafts = Vec::new();
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |draft| {
        drafts.push(draft.to_owned());
    })?;
    assert_eq!(
        response.content,
        Content::TurnTools {
            calls: read_calls()
        }
    );
    assert!(drafts.is_empty());
    Ok(())
}

#[test]
fn a_finished_call_item_replaces_its_fragments() -> TestResult {
    let events = [
        json!({"type": "response.output_item.added", "output_index": 0,
            "item": {"type": "function_call", "call_id": "call_1",
                "name": "workspace_read", "arguments": ""}}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 0,
            "delta": "{\"path\":"}),
        json!({"type": "response.output_item.done", "output_index": 0,
            "item": {"type": "function_call", "call_id": "call_1",
                "name": "workspace_read", "arguments": "{\"path\":\"README.md\"}"}}),
        completed(&json!([]), &usage()),
    ];
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |_| {})?;
    assert_eq!(
        response.content,
        Content::TurnTools {
            calls: read_calls()
        }
    );
    Ok(())
}

#[test]
fn the_completed_output_list_wins_over_streamed_fragments() -> TestResult {
    let output = json!([{"type": "function_call", "call_id": "call_1",
        "name": "workspace_read", "arguments": "{\"path\":\"README.md\"}"}]);
    let response = read_stream(
        stream_of(&[completed(&output, &usage())]).as_bytes(),
        &catalog()?,
        &mut |_| {},
    )?;
    assert_eq!(
        response.content,
        Content::TurnTools {
            calls: read_calls()
        }
    );
    Ok(())
}

#[test]
fn streamed_text_reaches_the_draft_from_the_first_delta() -> TestResult {
    let events = [
        json!({"type": "response.output_text.delta", "delta": "rea"}),
        json!({"type": "response.output_text.delta", "delta": "dy"}),
        completed(
            &json!([{"type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": "ready"}]}]),
            &usage(),
        ),
    ];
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
    assert_eq!(response.usage.input_tokens, 4);
    Ok(())
}

#[test]
fn public_summary_and_commentary_are_distinct_from_the_final_answer() -> TestResult {
    let events = [
        json!({"type":"response.reasoning_summary_text.delta","delta":"Partial"}),
        completed(
            &json!([
                {"type":"reasoning","encrypted_content":"opaque","content":[{"type":"reasoning_text","text":"hidden"}],
                 "summary":[{"type":"summary_text","text":"Checked the limit."}]},
                {"type":"message","phase":"commentary","role":"assistant","content":[{"type":"output_text","text":"I found the cause."}]},
                {"type":"message","phase":"final_answer","role":"assistant","content":[{"type":"output_text","text":"Done."}]}
            ]),
            &usage(),
        ),
    ];
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |_| {})?;
    assert_eq!(response.update.commentary, "I found the cause.");
    assert_eq!(response.update.summary, "Checked the limit.");
    assert_eq!(
        response.content,
        Content::Reply {
            text: "Done.".into()
        }
    );
    let saved = serde_json::to_vec(&response)?;
    assert_eq!(serde_json::from_slice::<Response>(&saved)?, response);
    Ok(())
}

#[test]
fn commentary_only_is_nonterminal_even_with_an_empty_completed_list() -> TestResult {
    let events = [
        json!({"type":"response.reasoning_summary_text.delta","delta":"Checking"}),
        json!({"type":"response.output_item.done","output_index":1,"item":{
            "type":"message","phase":"commentary","role":"assistant",
            "content":[{"type":"output_text","text":"Checking the input."}]}}),
        completed(&json!([]), &usage()),
    ];
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |_| {})?;
    assert_eq!(response.update.commentary, "Checking the input.");
    assert_eq!(response.update.summary, "Checking");
    assert_eq!(response.content, Content::Commentary);
    Ok(())
}

#[test]
fn summaries_require_support_and_preserve_effort() -> TestResult {
    let plan = Responses::configured("model".into(), "registration", "", |_| {
        Ok("synthetic".into())
    })?;
    let request = request(&plan, Vec::new());
    assert!(body_of(&plan, &request).get("reasoning").is_none());
    let plan = plan.with_reasoning_summaries(true);
    assert_eq!(body_of(&plan, &request)["reasoning"]["summary"], "auto");
    let plan = plan.with_reasoning_effort(Some("high"))?;
    assert_eq!(
        body_of(&plan, &request)["reasoning"],
        json!({"effort":"high","summary":"auto"})
    );
    let gateway = api_provider()?.with_reasoning_summaries(true);
    assert!(body_of(&gateway, &request).get("reasoning").is_none());
    Ok(())
}

#[test]
fn text_before_a_function_call_is_retained_as_commentary() -> TestResult {
    let events = [
        json!({"type": "response.output_text.delta", "delta": "Looking."}),
        json!({"type": "response.output_item.added", "output_index": 1,
            "item": {"type": "function_call", "call_id": "call_1",
                "name": "workspace_read", "arguments": "{\"path\":\"README.md\"}"}}),
        completed(&json!([]), &usage()),
    ];
    let mut drafts = Vec::new();
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |draft| {
        drafts.push(draft.to_owned());
    })?;
    assert_eq!(drafts, ["Looking."]);
    assert_eq!(response.update.commentary, "Looking.");
    assert_eq!(
        response.content,
        Content::TurnTools {
            calls: read_calls()
        }
    );
    Ok(())
}

#[test]
fn cached_input_tokens_are_reported() -> TestResult {
    let events = [completed(
        &json!([{"type": "message", "role": "assistant",
            "content": [{"type": "output_text", "text": "ready"}]}]),
        &json!({"input_tokens": 900, "output_tokens": 5,
            "input_tokens_details": {"cached_tokens": 640, "cache_write_tokens": 180}}),
    )];
    let response = read_stream(stream_of(&events).as_bytes(), &catalog()?, &mut |_| {})?;
    assert_eq!(
        (
            response.usage.input_tokens,
            response.usage.cached_input_tokens
        ),
        (900, 640)
    );
    assert_eq!(response.usage.cache_write_tokens, Some(180));
    Ok(())
}

#[test]
fn a_refusal_is_blocked_and_an_unknown_tool_is_rejected() -> TestResult {
    let refusal = completed(
        &json!([{"type": "message", "role": "assistant",
            "content": [{"type": "refusal", "refusal": "no"}]}]),
        &usage(),
    );
    let blocked = read_stream(stream_of(&[refusal]).as_bytes(), &catalog()?, &mut |_| {})?;
    assert_eq!(blocked.content, Content::Blocked);
    let unknown = completed(
        &json!([{"type": "function_call", "call_id": "call_1", "name": "fixture_read",
            "arguments": "{}"}]),
        &usage(),
    );
    let rejected = read_stream(stream_of(&[unknown]).as_bytes(), &catalog()?, &mut |_| {});
    assert_eq!(
        rejected.map_err(|error| error.code),
        Err("provider_output_shape")
    );
    Ok(())
}

#[test]
fn incomplete_and_failed_streams_are_errors() -> TestResult {
    let text = json!({"type": "response.output_text.delta", "delta": "partial"});
    assert!(read_stream(stream_of(&[text]).as_bytes(), &catalog()?, &mut |_| {}).is_err());
    let failed =
        json!({"type": "response.failed", "response": {"error": {"code": "server_error"}}});
    let result = read_stream(stream_of(&[failed]).as_bytes(), &catalog()?, &mut |_| {});
    assert_eq!(
        result.map_err(|error| error.code),
        Err("provider_response_failed")
    );
    Ok(())
}

#[test]
fn chatgpt_plan_returns_a_deadline_when_the_provider_does_not_start_streaming() -> TestResult {
    use std::sync::mpsc;

    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let endpoint = format!("http://{}/v1/responses", listener.local_addr()?);
    let (release, hold) = mpsc::channel();
    let fixture = thread::spawn(move || {
        let _connection = listener.accept()?;
        hold.recv_timeout(Duration::from_secs(3))
            .map_err(std::io::Error::other)
    });
    let mut provider = Responses::configured("fixture-model".into(), "registration", "", |_| {
        Ok("synthetic-access".into())
    })?;
    provider.endpoint = endpoint;
    let asked = request(&provider, Vec::new());
    let response = provider.complete(&asked, Duration::from_millis(200));
    release.send(())?;
    fixture
        .join()
        .map_err(|_| "Response deadline fixture panicked")??;
    assert!(response.is_err_and(|error| error.code == "provider_deadline"));
    Ok(())
}

#[test]
fn response_header_and_idle_limits_stop_before_the_overall_deadline() -> TestResult {
    use std::sync::mpsc;

    for started in [false, true] {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let endpoint = format!("http://{}/v1/responses", listener.local_addr()?);
        let (release, hold) = mpsc::channel();
        let server = thread::spawn(move || -> std::io::Result<()> {
            let (mut socket, _) = listener.accept()?;
            read_responses_request(&socket)?;
            if started {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"type\":\"response.created\"}\n\n")?;
            }
            hold.recv_timeout(Duration::from_secs(4))
                .map_err(std::io::Error::other)
        });
        let mut provider = Responses::with_api_key_at("fixture", "private-key", &endpoint, "")?;
        provider.agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_recv_response(Some(Duration::from_millis(200)))
            .timeout_per_read(Some(Duration::from_millis(400)))
            .build()
            .into();
        let asked = request(&provider, Vec::new());
        let result = provider.complete(&asked, Duration::from_secs(3));
        release.send(())?;
        server.join().map_err(|_| "timeout fixture panicked")??;
        let error = result.err().ok_or("missing timeout")?;
        assert_eq!(error.code, "provider_deadline");
        let detail = error.detail.ok_or("missing phase")?;
        assert!(!detail.contains("private-key"));
        if started {
            assert!(
                detail.contains("stream data") && detail.contains("Events received 1"),
                "{detail}"
            );
        } else {
            assert!(detail.contains("response headers"), "{detail}");
        }
    }
    Ok(())
}

#[test]
fn chatgpt_plan_completes_without_api_key_or_response_content_type() -> TestResult {
    responses_fixture(false)
}

#[test]
fn api_key_responses_sends_max_output_tokens() -> TestResult {
    responses_fixture(true)
}

fn responses_fixture(api_key: bool) -> TestResult {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let endpoint = format!("http://{}/v1/responses", listener.local_addr()?);
    let worker = thread::spawn(move || -> std::io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut connection = loop {
            match listener.accept() {
                Ok((connection, _)) => {
                    // macOS hands out accepted sockets in the listener's non-blocking mode.
                    connection.set_nonblocking(false)?;
                    break connection;
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => return Err(error),
            }
        };
        let (headers, body) = read_responses_request(&connection)?;
        assert!(headers.starts_with("post /v1/responses "));
        assert!(headers.contains("authorization: bearer synthetic-access"));
        assert_eq!(body["model"], "fixture-model");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert!(body.get("text").is_none());
        assert_eq!(body["tools"][0]["name"], "workspace_read");
        assert!(body["instructions"].is_string());
        if api_key {
            assert_eq!(body["max_output_tokens"], 48);
        } else {
            assert!(body.get("max_output_tokens").is_none());
        }
        let mut usage = json!({"input_tokens":4, "output_tokens":2, "output_tokens_details":{"reasoning_tokens":1}});
        if api_key {
            usage["input_tokens_details"] = json!({"cached_tokens":0});
        }
        let event = completed(
            &json!([{"type": "function_call", "call_id": "call_1", "name": "workspace_read",
                "arguments": "{\"path\":\"README.md\"}"}]),
            &usage,
        );
        let body = format!("data: {event}\n\n");
        write!(
            connection,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    });
    let mut provider = if api_key {
        Responses::with_api_key_at("fixture-model", "synthetic-access", &endpoint, "")?
    } else {
        let mut provider =
            Responses::configured("fixture-model".into(), "registration", "", |_| {
                Ok("synthetic-access".into())
            })?;
        provider.endpoint = endpoint;
        provider
    };
    assert_eq!(provider.enforces_output_limit(), api_key);
    let asked = request(&provider, vec![message(1, "message", "Read the README")]);
    let result = provider.complete_with_progress(&asked, Duration::from_secs(3), &mut |_| {})?;
    worker.join().map_err(|_| "Response fixture panicked")??;
    let trace = result.cache_trace.as_ref().ok_or("missing stream trace")?;
    assert_eq!(trace.stream_events, 1);
    assert!(trace.first_event_ms.is_some());
    assert_eq!(trace.first_delta_ms, None);
    assert_eq!(trace.reasoning_tokens, Some(1));
    assert_eq!(trace.cache_read_reported, api_key);
    assert!(!serde_json::to_string(trace)?.contains("cache_read_reported"));
    let mut sample =
        crate::gateway::Timing::new(1, crate::gateway::Operation::Model, Instant::now(), false);
    sample.model(&asked, Some(&result), 1000);
    assert_eq!(sample.counts["cache_read_reports"], u64::from(api_key));
    assert_eq!(sample.counts.get("cached_tokens"), api_key.then_some(&0));
    assert!(!serde_json::to_string(trace)?.contains("reasoning_tokens"));
    assert_eq!(
        result.content,
        Content::TurnTools {
            calls: read_calls()
        }
    );
    Ok(())
}

#[test]
fn api_key_gateway_has_a_distinct_provider_identity() -> Result<(), Error> {
    let direct = Responses::with_api_key("fixture-model", "synthetic-access", "")?;
    let gateway =
        |endpoint| Responses::with_api_key_at("fixture-model", "synthetic-access", endpoint, "");
    assert_eq!(direct.selection(), gateway(ENDPOINT)?.selection());
    assert_ne!(
        direct.selection(),
        gateway("https://gateway.example/v1/responses")?.selection()
    );
    assert!(gateway("http://gateway.example/v1/responses").is_err());
    assert!(gateway("https://gateway.example/v1/responses?key=synthetic").is_err());
    Ok(())
}

fn read_responses_request(connection: &TcpStream) -> std::io::Result<(String, Value)> {
    connection.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(connection);
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(std::io::Error::other("Incomplete HTTP request"));
        }
        if line == "\r\n" {
            break;
        }
        headers.push_str(&line.to_ascii_lowercase());
    }
    let size: usize = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .ok_or_else(|| std::io::Error::other("Missing request body"))?
        .parse()
        .map_err(std::io::Error::other)?;
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes)?;
    let body: Value = serde_json::from_slice(&bytes)?;
    Ok((headers, body))
}

#[test]
fn append_only_replay_retains_opaque_reasoning_and_original_call_id() -> TestResult {
    let provider = Responses::configured("gpt-6.2-astra".into(), "registration", "", |_| {
        Ok("synthetic-access".into())
    })?;
    let raw = json!([
        {"type":"reasoning","id":"rs_1","encrypted_content":"opaque","summary":[]},
        {"type":"function_call","id":"fc_1","call_id":"original_call","name":"workspace_read","arguments":"{\"path\":\"README.md\"}","status":"completed"}
    ]);
    let first = request(&provider, vec![message(1, "message", "Read README")]);
    let tool_name = Catalog::of(&first).native_name(None, "workspace.read");
    let mut raw = raw;
    raw[1]["name"] = json!(tool_name);
    let events = [completed(&raw, &usage())];
    let mut response = read_stream(
        stream_of(&events).as_bytes(),
        &Catalog::of(&first),
        &mut |_| {},
    )?;
    let native = response
        .native_output
        .as_mut()
        .ok_or("missing native items")?;
    native.selection = Some(provider.selection());
    assert_eq!(json!(native.items), raw);
    let output = message(2, "model_output", &serde_json::to_string(&response)?);
    let call = intent(3, "model:fixture:2:0");
    let result = result(4, "model:fixture:2:0");
    let mut next = first.clone();
    next.messages.extend([output, call, result]);
    let body = body_of(&provider, &next);
    let items = body["input"].as_array().ok_or("missing input")?;
    assert_eq!(&items[2..4], raw.as_array().ok_or("raw must be array")?);
    assert_eq!(items[4]["call_id"], "original_call");
    // Change provider identity and confirm opaque response data is not reused.
    next.selection.provider = "other-account".into();
    let other = body_of(&provider, &next);
    assert!(!other.to_string().contains("opaque"));
    assert!(!other.to_string().contains("original_call"));
    Ok(())
}

mod full_prefix;

#[test]
fn websocket_requires_the_official_api_key_connection() -> TestResult {
    let official =
        Responses::with_api_key("gpt-6.2-astra", "synthetic-key", "")?.with_websocket()?;
    assert_eq!(official.response_cache(), Some(ResponseCache::AppendOnly));
    assert!(api_provider()?.with_websocket().is_err());
    let plan = Responses::configured("gpt-6.2-astra".into(), "registration", "", |_| {
        Ok("synthetic-access".into())
    })?;
    assert!(plan.with_websocket().is_err());
    Ok(())
}

#[test]
fn modern_official_api_keeps_reasoning_and_gateway_omits_vendor_cache_controls() -> TestResult {
    let official = Responses::with_api_key("gpt-6.2-sol", "synthetic-key", "")?;
    assert_eq!(
        official.response_cache(),
        Some(ResponseCache::ExplicitAppendOnly)
    );
    let body = body_of(
        &official,
        &request(&official, vec![message(1, "message", "Question")]),
    );
    assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
    assert_eq!(body["prompt_cache_options"]["mode"], "explicit");
    let gateway = Responses::with_api_key_at(
        "gpt-6.2-sol",
        "synthetic-key",
        "https://gateway.example/v1/responses",
        "",
    )?;
    assert_eq!(gateway.response_cache(), None);
    let body = body_of(
        &gateway,
        &request(&gateway, vec![message(1, "message", "Question")]),
    );
    assert!(body.get("prompt_cache_options").is_none());
    assert!(body.get("include").is_none());
    Ok(())
}

#[test]
fn active_plan_stream_finishes_in_one_call_beyond_the_initial_window() -> TestResult {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let endpoint = format!("http://{}/v1/responses", listener.local_addr()?);
    let server = thread::spawn(move || -> std::io::Result<()> {
        let (mut socket, _) = listener.accept()?;
        read_responses_request(&socket)?;
        socket.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )?;
        for part in ["a", "b", "c", "d", "e", "f"] {
            let event = json!({"type":"response.output_text.delta","delta":part});
            writeln!(socket, "data: {event}\n")?;
            thread::sleep(Duration::from_millis(120));
        }
        let done = completed(&json!([]), &usage());
        writeln!(socket, "data: {done}\n")
    });
    let mut provider = Responses::configured("fixture-model".into(), "registration", "", |_| {
        Ok("synthetic-access".into())
    })?;
    provider.endpoint = endpoint;
    let asked = request(&provider, Vec::new());
    let reply = provider.complete_streaming(
        &asked,
        Duration::from_millis(500),
        Duration::from_secs(5),
        &mut |_| {},
        &mut || Ok(()),
    );
    server.join().map_err(|_| "stream fixture panicked")??;
    let response = reply?;
    assert_eq!(
        response.cache_trace.map(|trace| trace.stream_events),
        Some(7)
    );
    assert_eq!(
        response.content,
        Content::Reply {
            text: "abcdef".into()
        }
    );
    Ok(())
}

#[test]
fn interrupted_stream_reports_kinds_of_progress_without_partial_content() -> TestResult {
    let mut budget = StreamDeadline::fixed(Duration::from_secs(5));
    let mut events = [
        Event::Other,
        Event::Delta {
            delta: "private".into(),
        },
        Event::SummaryDelta {
            delta: "private".into(),
        },
    ]
    .into_iter();
    let result = measured_stream(
        |_| {
            events
                .next()
                .ok_or_else(|| wire::deadline("at the overall deadline"))
        },
        &mut budget,
        &catalog()?,
        &mut |_| {},
        Instant::now(),
        &mut continuation::Snapshot::trace(None, &json!({})),
    );
    let error = result.err().ok_or("expected timeout")?;
    let detail = error.detail.ok_or("missing timeout detail")?;
    assert!(detail.contains("Events received 3"));
    assert!(detail.contains("1 text, 1 summary, 0 tool arguments"));
    assert!(!detail.contains("private"));
    Ok(())
}

#[test]
fn images_stay_with_their_user_event_on_plan_and_api() -> TestResult {
    let plan = Responses::configured("gpt-6.2-sol".into(), "fixture", "", |_| {
        Ok("synthetic".into())
    })?;
    for provider in [api_provider()?, plan] {
        let mut input = request(
            &provider,
            vec![
                message(1, "message", "First"),
                message(2, "message", "Compare [Image #1] [Image #2]"),
            ],
        );
        assert!(input.selection.supports_images());
        let images = vec![
            "data:image/png;base64,AAAA".to_owned(),
            "data:image/jpeg;base64,BBBB".to_owned(),
        ];
        input.images.insert(2, images.clone());
        let body = body_of(&provider, &input);
        let users: Vec<_> = body["input"]
            .as_array()
            .ok_or("no input")?
            .iter()
            .filter(|v| v["role"] == "user")
            .collect();
        assert_eq!(users[0]["content"].as_array().ok_or("no text")?.len(), 1);
        for (index, image) in images.iter().enumerate() {
            assert_eq!(
                users[1]["content"][index + 1],
                json!({"type":"input_image", "image_url":image})
            );
        }
        assert!(!serde_json::to_string(&input)?.contains("base64"));
    }
    Ok(())
}
