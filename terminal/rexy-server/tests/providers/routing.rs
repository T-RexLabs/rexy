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
    assert_eq!(body["max_completion_tokens"], 512);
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

fn saved_request_provider(root: &Path) -> Result<String, Failure> {
    let database = fs::read_dir(root.join("state"))?
        .filter_map(Result::ok)
        .find(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.strip_prefix("workspace-")
                    .and_then(|name| name.strip_suffix(".sqlite3"))
                    .is_some_and(|digest| digest.len() == 64)
            })
        })
        .ok_or("Missing session database")?;
    let store = harness_store::Store::open_read_only(database.path())?;
    let turn = store
        .latest_model_turn("shared")?
        .ok_or("Missing request")?;
    let request: harness_runtime::model::Request =
        serde_json::from_slice(&store.event_payload("shared", turn.input_sequence)?)?;
    Ok(request.selection.provider)
}

#[test]
fn an_older_auto_session_recovers_its_route_without_the_picker() -> Result<(), Failure> {
    use harness_runtime::model::{OpenAi, Provider};

    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let config = root.path().join("routing.lua");
    let mut source = settings("openai", "chat/completions", port);
    assert_eq!(source.pop(), Some('}'));
    source.push_str(
        r#", routing = { classifier = "router-fixture", fast = "fast-fixture",
        balanced = "balanced-fixture", deep = "gpt-6.3-astra" }}"#,
    );
    fs::write(&config, &source)?;
    let session = json!({"session":"shared"});
    let endpoint = format!("http://127.0.0.1:{port}/v1/chat/completions");
    let adapter = OpenAi::configured("openai-fixture", "fixture-key", Some(&endpoint), "")?
        .with_connection_scope("env:REXY_TEST_PROVIDER_KEY");
    // Simulate the connection ID written before the Code Mode prompt changed.
    let old = &adapter.session_connections()[2];
    let original = {
        let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version": VERSION}))?;
        call("session.open", session.clone())?;
        let catalog = call(
            "model.catalog.snapshot",
            json!({"session":"shared","generation":1}),
        )?;
        assert_eq!(
            catalog["choices"]["current_connection"],
            adapter.session_connections()[0]
        );
        assert_ne!(catalog["choices"]["current_connection"], *old);
        let selected = call(
            "model.select",
            json!({"session":"shared","connection":old,"model":rexy_protocol::AUTO_MODEL}),
        )?;
        assert_eq!(selected["changed"], true, "{selected}");
        call(
            "session.send",
            json!({"session":"shared","message_id":"one","text":"Inspect note.txt"}),
        )?;
        let (socket, _, request) = read_provider_request(&listener)?;
        classifier_reply(socket, &request, "deep inspect")?;
        let (mut socket, _, request) = read_provider_request(&listener)?;
        assert_eq!(request["model"], "gpt-6.3-astra");
        write!(
            socket,
            "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        drop(socket);
        wait_for_reply(&mut call, "provider_http_status")?;
        assert_eq!(saved_request_provider(root.path())?, *old);
        request
    };

    // An actual policy change must still hold the request without dispatch.
    fs::write(
        &config,
        source.replacen("return {", "return { instructions='Different rules',", 1),
    )?;
    {
        let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version":VERSION}))?;
        let opened = call("session.open", session.clone())?;
        assert_eq!(opened["model_provider"], "Unavailable connection");
        call("session.resume", session.clone())?;
        let held = wait_for_reply(&mut call, "provider_connection_unavailable")?;
        assert_eq!(held["paused"], true);
        assert!(read_provider_request_within(&listener, Duration::from_millis(100)).is_err());
    }
    fs::write(&config, source)?;
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    let opened = call("session.open", session.clone())?;
    assert_eq!(opened["model"], "Auto · Deep · gpt-6.3-astra · Inspect");
    assert!(opened["model_provider"]
        .as_str()
        .is_some_and(|p| p.starts_with("OpenAI API")));
    assert!(read_provider_request_within(&listener, Duration::from_millis(100)).is_err());
    call("session.resume", session.clone())?;
    let (socket, _, retry) = read_provider_request(&listener)?;
    assert_eq!(retry, original);
    write_openai_stream(socket, "gpt-6.3-astra", "Recovered")?;
    let page = wait_for_reply(&mut call, "Recovered")?;
    assert_eq!(page["model"], opened["model"]);
    let catalog = call(
        "model.catalog.snapshot",
        json!({"session":"shared","generation":2}),
    )?;
    assert_eq!(catalog["choices"]["current_connection"], *old);
    assert_eq!(catalog["choices"]["current"], rexy_protocol::AUTO_MODEL);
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
    let response = json!({"error": {"message": "private provider diagnostic fixture"}}).to_string();
    write!(
        socket,
        "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
        response.len()
    )?;
    drop(socket);
    let stopped = wait_for_reply(&mut call, "model_routing_unavailable")?;
    assert_eq!(stopped["paused"], true);
    assert!(stopped["events"]
        .as_array()
        .is_some_and(|events| events.iter().any(|event| {
            event["kind"] == "suspended"
                && event["detail"] == "Auto classifier provider had a server error."
        })));
    assert!(!stopped
        .to_string()
        .contains("private provider diagnostic fixture"));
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

fn review_response(evidence: i64) -> Value {
    json!({"finish":"work","progress":{
        "objective":"Build the application","findings":[],"next_step":"Report the actual result",
        "intent":{"profile":"new_application","constraints":[],
        "steps":["Write the foundation","Check the artifact"],"acceptance":["The file contains planned"],
        "review":{
        "coverage":[{"requirement":0,"status":"done","checked":true,"evidence":[evidence],"note":"Recorded edit result"}]}}},
        "calls":[]})
}

fn latest_result_sequence(request: &Value) -> Result<i64, Failure> {
    let projection = model_projection(request)?;
    Ok(projection["messages"]
        .as_array()
        .ok_or("missing messages")?
        .iter()
        .filter(|item| item["kind"] == "tool_result")
        .filter_map(|item| item["sequence"].as_i64())
        .max()
        .ok_or("missing tool evidence")?)
}

#[test]
fn deep_change_requires_a_plan_in_plain_work_before_the_first_edit() -> Result<(), Failure> {
    planned_change(false)
}

#[test]
fn retry_after_a_stopped_review_delivers_one_request_and_hides_rejected_replies(
) -> Result<(), Failure> {
    planned_change(true)
}

fn planned_change(stop: bool) -> Result<(), Failure> {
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
    let evidence = latest_result_sequence(&request)?;
    write_openai_stream(socket, "deep-fixture", "Premature completion")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert!(request.to_string().contains("work_review_required"));
    let socket = if stop {
        write_openai_stream(socket, "deep-fixture", "Second premature reply")?;
        wait_for_suspensions(&mut call, "work_review_required", 1)?;
        assert!(visible_replies(&mut call)?.is_empty());
        call("session.resume", json!({"session":"shared"}))?;
        let (resumed, _, request) = read_provider_request(&listener)?;
        assert!(request.to_string().contains("work_review_required"));
        resumed
    } else {
        socket
    };
    // Reuse the edit observation; no extra workspace.read or quality checklist.
    write_openai_stream(
        socket,
        "deep-fixture",
        &review_response(evidence).to_string(),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert!(request.to_string().contains("Recorded edit result"));
    write_openai_stream(socket, "deep-fixture", "Planned implementation")?;
    wait_for_reply(&mut call, "Planned implementation")?;
    assert_eq!(visible_replies(&mut call)?, ["Planned implementation"]);
    let saved = call("session.roadmap", json!({"session":"shared"}))?;
    let task = &saved["roadmap"]["tasks"][0];
    assert_eq!(task["status"], "done");
    assert_eq!(task["evidence"], json!([evidence]));
    assert_eq!(saved["roadmap"]["source"], state["roadmap"]["source"]);
    Ok(())
}

fn visible_replies(call: &mut Call) -> Result<Vec<String>, Failure> {
    let mut replies = Vec::new();
    let mut after = 0;
    loop {
        let page = call("session.events", json!({"session":"shared","after":after}))?;
        for event in page["events"].as_array().ok_or("missing events")? {
            if event["kind"] == "assistant" {
                replies.push(event["text"].as_str().ok_or("missing text")?.into());
            }
        }
        if page["more"] != true {
            return Ok(replies);
        }
        after = page["through"].as_i64().ok_or("no cursor")?;
    }
}
