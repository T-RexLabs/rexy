use super::*;

fn native_tool_names(request: &Value) -> Result<Vec<&str>, Failure> {
    request["tools"]
        .as_array()
        .ok_or("Missing native tool definitions")?
        .iter()
        .map(|tool| {
            tool["function"]["name"]
                .as_str()
                .ok_or_else(|| "Missing tool name".into())
        })
        .collect()
}

fn classifier_reply(mut connection: TcpStream, body: &Value, text: &str) -> Result<(), Failure> {
    assert_eq!(body["model"], "router-fixture");
    assert!(body.get("tools").is_none());
    assert_eq!(body["max_completion_tokens"], 64);
    let response = json!({
        "id": "classification",
        "model": "router-fixture",
        "choices": [{"finish_reason": "stop", "message": {"content": text}}],
        "usage": {"prompt_tokens": 9, "completion_tokens": 1}
    })
    .to_string();
    write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len())?;
    Ok(())
}

#[test]
fn automatic_routing_pins_tool_followups_and_recovery_then_routes_the_next_request(
) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("simple_irc");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("note.txt"), "fixture note")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("routing.lua");
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    assert_eq!(source.pop(), Some('}'));
    source.push_str(
        r#", routing = { classifier = "router-fixture", fast = "fast-fixture",
        balanced = "balanced-fixture", deep = "gpt-6.2-astra" }}"#,
    );
    fs::write(&config, source)?;
    let (server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session": "shared"}))?;
    let selected = call(
        "model.select",
        json!({"session":"shared","model":rexy_protocol::AUTO_MODEL}),
    )?;
    assert_eq!(selected["changed"], true);
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Inspect note.txt"}),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    classifier_reply(socket, &request, "deep inspect")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "gpt-6.2-astra");
    let names = native_tool_names(&request)?;
    assert!(names.contains(&"workspace_read"));
    assert!(names.contains(&"tool_search"));
    assert!(!names.contains(&"workspace_edit"));
    assert!(!names.contains(&"web_search"));
    let initial_tools = request["tools"].clone();
    let tool = json!({"finish":"turn_tools","calls":[{"name":"workspace.read","arguments":{"path":"note.txt"}}]});
    write_openai_stream(socket, "gpt-6.2-astra", &tool.to_string())?;

    // Kill the server after it has saved the tool-followup request, before its reply.
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "gpt-6.2-astra");
    assert_eq!(request["tools"], initial_tools);
    drop(server);
    drop(call);
    drop(socket);
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    let (socket, _, retry) = read_provider_request(&listener)?;
    assert_eq!(retry["model"], "gpt-6.2-astra");
    assert_eq!(retry["tools"], initial_tools);
    write_openai_stream(socket, "gpt-6.2-astra", "Routed reply")?;
    let page = wait_for_reply(&mut call, "Routed reply")?;
    assert_eq!(page["model"], "Auto · Deep · gpt-6.2-astra · Inspect");
    assert_eq!(page["context_window_tokens"], 1_050_000);
    wait_for_first_run_end(&mut call)?;
    let usage = call("session.usage", json!({"session":"shared"}))?;
    assert_eq!(usage["input_tokens"], 11);
    assert_eq!(usage["responses"], 3);

    // The later request must classify independently; malformed labels cannot select a model.
    call(
        "session.send",
        json!({"session":"shared","message_id":"two","text":"Another question"}),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    classifier_reply(socket, &request, "unapproved-model")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "balanced-fixture");
    assert!(native_tool_names(&request)?.contains(&"workspace_edit"));
    write_openai_stream(socket, "balanced-fixture", "Balanced reply")?;
    let page = wait_for_reply(&mut call, "Balanced reply")?;
    assert_eq!(page["model"], "Auto · Uncertain · balanced-fixture");
    assert_eq!(page["context_window_tokens"], 32_768);
    Ok(())
}

#[test]
fn routing_is_opt_in_and_manual_model_selection_bypasses_the_classifier() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("routing.lua");
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    source.pop();
    source.push_str(
        r#", routing = { classifier = "router-fixture", fast = "fast-fixture",
        balanced = "balanced-fixture", deep = "deep-fixture" }, worker = { context_tokens = 500000 }}"#,
    );
    fs::write(&config, source)?;
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "model.select",
        json!({"session":"shared","model":rexy_protocol::AUTO_MODEL}),
    )?;
    assert_eq!(
        call(
            "model.select",
            json!({"session":"shared","model":"gpt-6.2-sol"})
        )?["changed"],
        true
    );
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Simple question"}),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "gpt-6.2-sol");
    write_openai_stream(socket, "gpt-6.2-sol", "Manual reply")?;
    let page = wait_for_reply(&mut call, "Manual reply")?;
    assert_eq!(page["model"], "gpt-6.2-sol");
    assert_eq!(page["context_window_tokens"], 500_000);
    Ok(())
}

#[test]
fn classifier_failure_holds_the_request_and_retry_reuses_its_saved_input() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("routing.lua");
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    source.pop();
    source.push_str(
        r#", routing = { classifier = "router-fixture", fast = "fast-fixture",
        balanced = "balanced-fixture", deep = "deep-fixture" }}"#,
    );
    fs::write(&config, source)?;
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "model.select",
        json!({"session":"shared","model":rexy_protocol::AUTO_MODEL}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"A short question"}),
    )?;
    let (mut socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "router-fixture");
    write!(
        socket,
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    drop(socket);
    let stopped = wait_for_reply(&mut call, "model_routing_unavailable")?;
    assert_eq!(stopped["paused"], true);
    assert_eq!(
        call("session.usage", json!({"session":"shared"}))?["responses"],
        0
    );

    // No work model is called until the owner retries; the classifier sees
    // the exact same input, not a reconstruction from a later projection.
    assert!(read_provider_request_within(&listener, Duration::from_millis(200)).is_err());
    call("session.resume", json!({"session":"shared"}))?;
    let (socket, _, retry) = read_provider_request(&listener)?;
    assert_eq!(request, retry);
    classifier_reply(socket, &retry, "fast")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "fast-fixture");
    write_openai_stream(socket, "fast-fixture", "Recovered route")?;
    wait_for_reply(&mut call, "Recovered route")?;
    Ok(())
}

#[test]
fn next_user_request_arriving_during_a_reply_gets_a_new_route() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("routing.lua");
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    source.pop();
    source.push_str(
        r#", routing = { classifier = "router-fixture", fast = "fast-fixture",
        balanced = "balanced-fixture", deep = "deep-fixture" }}"#,
    );
    fs::write(&config, source)?;
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "model.select",
        json!({"session":"shared","model":rexy_protocol::AUTO_MODEL}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"First request"}),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    classifier_reply(socket, &request, "fast")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "fast-fixture");
    call(
        "session.send",
        json!({"session":"shared","message_id":"two","text":"Second request"}),
    )?;
    write_openai_stream(socket, "fast-fixture", "First reply")?;

    let (socket, _, request) = read_provider_request(&listener)?;
    assert!(request["messages"].to_string().contains("Second request"));
    classifier_reply(socket, &request, "deep")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "deep-fixture");
    write_openai_stream(socket, "deep-fixture", "Second reply")?;
    wait_for_reply(&mut call, "Second reply")?;
    Ok(())
}

#[test]
fn a_misrouted_request_can_discover_a_core_tool_without_leaking_it_to_the_next_request(
) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("note.txt"), "fixture note")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("routing.lua");
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    source.pop();
    source.push_str(
        r#", routing = { classifier = "router-fixture", fast = "fast-fixture",
        balanced = "balanced-fixture", deep = "deep-fixture" }}"#,
    );
    fs::write(&config, source)?;
    let (server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "model.select",
        json!({"session":"shared","model":rexy_protocol::AUTO_MODEL}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Read note.txt"}),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    classifier_reply(socket, &request, "fast answer")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "fast-fixture");
    let names = native_tool_names(&request)?;
    assert!(names.contains(&"tool_search"));
    assert!(!names.contains(&"workspace_read"));
    assert!(!names.contains(&"workspace_edit"));
    let initial = request["tools"].as_array().ok_or("Missing tools")?.clone();

    // A call to a deferred tool is refused even when the model guesses its native name.
    let read = json!({"finish":"turn_tools","calls":[{"name":"workspace.read","arguments":{"path":"note.txt"}}]});
    write_openai_stream(socket, "fast-fixture", &read.to_string())?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["tools"].as_array(), Some(&initial));
    assert!(model_projection(&request)?
        .to_string()
        .contains("tool_not_loaded"));
    let search = json!({"finish":"turn_tools","calls":[{"name":"tool_search","arguments":{"query":"workspace.read","limit":1}}]});
    write_openai_stream(socket, "fast-fixture", &search.to_string())?;
    let (socket, _, request) = read_provider_request(&listener)?;
    let expanded = request["tools"]
        .as_array()
        .ok_or("Missing expanded catalog")?;
    assert_eq!(&expanded[..initial.len()], initial.as_slice());
    assert_eq!(expanded.len(), initial.len() + 1);
    assert_eq!(
        expanded[initial.len()]["function"]["name"],
        "workspace_read"
    );
    assert!(!native_tool_names(&request)?.contains(&"workspace_edit"));

    // Restart after discovery but before the next model response. The exact
    // saved request and discovered version must survive; no second classification.
    drop(server);
    drop(call);
    drop(socket);
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    let (socket, _, retry) = read_provider_request(&listener)?;
    assert_eq!(retry["tools"], request["tools"]);
    write_openai_stream(socket, "fast-fixture", &read.to_string())?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["tools"], retry["tools"]);
    assert!(model_projection(&request)?
        .to_string()
        .contains("fixture note"));
    write_openai_stream(socket, "fast-fixture", "Discovered read")?;
    let page = wait_for_reply(&mut call, "Discovered read")?;
    assert_eq!(page["model"], "Auto · Fast · fast-fixture · Answer");
    wait_for_idle(&mut call, page["through"].as_i64().ok_or("Missing cursor")?)?;

    call(
        "session.send",
        json!({"session":"shared","message_id":"two","text":"Say hello"}),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    classifier_reply(socket, &request, "fast answer")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert!(!native_tool_names(&request)?.contains(&"workspace_read"));
    assert_eq!(request["tools"].as_array(), Some(&initial));
    write_openai_stream(socket, "fast-fixture", "Hello")?;
    wait_for_reply(&mut call, "Hello")?;
    Ok(())
}

#[test]
fn tool_profiles_and_discovery_do_not_override_read_only_mode() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("routing.lua");
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    source.pop();
    source.push_str(
        r#", routing = { classifier = "router-fixture", fast = "fast-fixture",
        balanced = "balanced-fixture", deep = "deep-fixture" }}"#,
    );
    fs::write(&config, source)?;
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.mode",
        json!({"session":"shared","mode":"read_only"}),
    )?;
    call(
        "model.select",
        json!({"session":"shared","model":rexy_protocol::AUTO_MODEL}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Inspect possible changes"}),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    classifier_reply(socket, &request, "deep change")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    let names = native_tool_names(&request)?;
    assert!(names.contains(&"workspace_read"));
    assert!(!names.contains(&"workspace_edit"));
    assert!(!names.contains(&"workspace_apply_patch"));
    assert!(!names.contains(&"workspace_command"));
    let search = json!({"finish":"turn_tools","calls":[{"name":"tool_search","arguments":{"query":"workspace.edit","limit":1}}]});
    write_openai_stream(socket, "deep-fixture", &search.to_string())?;
    let (socket, _, request) = read_provider_request(&listener)?;
    let names = native_tool_names(&request)?;
    assert!(!names.contains(&"workspace_edit"));
    assert!(!names.contains(&"workspace_apply_patch"));
    assert!(!names.contains(&"workspace_command"));
    assert!(fs::read_dir(&workspace)?.next().is_none());
    write_openai_stream(socket, "deep-fixture", "Read-only inspection")?;
    wait_for_reply(&mut call, "Read-only inspection")?;
    Ok(())
}

#[test]
fn deep_change_requires_a_plan_in_plain_work_before_the_first_edit() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("routing.lua");
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    source.pop();
    source.push_str(
        r#", routing = { classifier = "router-fixture", fast = "fast-fixture",
        balanced = "balanced-fixture", deep = "deep-fixture" }}"#,
    );
    fs::write(&config, source)?;
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "model.select",
        json!({"session":"shared","model":rexy_protocol::AUTO_MODEL}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Build a substantial new application"}),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    classifier_reply(socket, &request, "deep change")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(
        work_state(&model_projection(&request)?)?["planning_required"],
        true
    );
    let edit = json!({"name":"workspace.edit","arguments":{"path":"planned.txt","content":"planned","preview":false}});
    write_openai_stream(
        socket,
        "deep-fixture",
        &json!({"finish":"turn_tools","calls":[edit.clone()]}).to_string(),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert!(request.to_string().contains("work_plan_required"));
    assert!(!workspace.join("planned.txt").exists());
    let planned = json!({"finish":"work","progress":{
        "objective":"Build the application","findings":[],"next_step":"Write initial file",
        "intent":{"profile":"new_application","constraints":[],"steps":["Write the foundation","Check the artifact"],"acceptance":["The file contains planned"]}},
        "calls":[edit]});
    write_openai_stream(socket, "deep-fixture", &planned.to_string())?;
    let (socket, _, request) = read_provider_request(&listener)?;
    let state = work_state(&model_projection(&request)?)?;
    assert_eq!(state["task_intent"]["profile"], "new_application");
    assert_eq!(state["task_intent"]["steps"][1], "Check the artifact");
    assert!(state.get("host_owned_verification").is_none());
    assert_eq!(
        fs::read_to_string(workspace.join("planned.txt"))?,
        "planned"
    );
    let projection = model_projection(&request)?;
    let evidence = projection["messages"]
        .as_array()
        .ok_or("missing messages")?
        .iter()
        .find(|item| item["kind"] == "tool_result")
        .and_then(|item| item["sequence"].as_i64())
        .ok_or("missing edit evidence")?;
    let stale_review = json!({"finish":"work","progress":{
        "objective":"Build the application","findings":[],"next_step":"Report the result",
        "intent":{"profile":"new_application","constraints":[],
        "steps":["Write the foundation","Check the artifact"],"acceptance":["The file contains planned"],
        "review":{"structure":["One responsibility: fixture file"],"source_reads":[evidence],
        "coverage":[{"requirement":0,"checked":true,"evidence":[evidence],"note":"Recorded edit result"}]}}},
        "calls":[]});
    write_openai_stream(socket, "deep-fixture", &stale_review.to_string())?;
    let (socket, _, _) = read_provider_request(&listener)?;
    write_openai_stream(socket, "deep-fixture", "Premature completion")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert!(request.to_string().contains("work_review_required"));
    // A fresh source read is required; the prior edit result is not a review.
    write_openai_stream(
        socket,
        "deep-fixture",
        &json!({"finish":"turn_tools","calls":[
            {"name":"workspace.read","arguments":{"path":"planned.txt"}}
        ]})
        .to_string(),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    let projection = model_projection(&request)?;
    let read = projection["messages"]
        .as_array()
        .ok_or("missing messages")?
        .iter()
        .filter(|item| item["kind"] == "tool_result")
        .filter_map(|item| item["sequence"].as_i64())
        .max()
        .ok_or("missing read evidence")?;
    assert!(read > evidence);
    let reviewed = json!({"finish":"work","progress":{
        "objective":"Build the application","findings":[],"next_step":"Report the actual result",
        "intent":{"profile":"new_application","constraints":[],
        "steps":["Write the foundation","Check the artifact"],
        "acceptance":["The file contains planned"],
        "review":{"structure":["One responsibility: fixture file"],"source_reads":[read],"coverage":[{"requirement":0,"checked":true,"evidence":[evidence],"note":"Recorded edit result"}]}}},
        "calls":[]});
    write_openai_stream(socket, "deep-fixture", &reviewed.to_string())?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert!(request.to_string().contains("Recorded edit result"));
    write_openai_stream(socket, "deep-fixture", "Planned implementation")?;
    wait_for_reply(&mut call, "Planned implementation")?;
    Ok(())
}
