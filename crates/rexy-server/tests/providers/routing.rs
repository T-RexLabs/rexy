use super::*;

fn classifier_reply(mut connection: TcpStream, body: &Value, text: &str) -> Result<(), Failure> {
    assert_eq!(body["model"], "router-fixture");
    assert!(body.get("tools").is_none());
    assert_eq!(body["max_completion_tokens"], 32);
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
        balanced = "balanced-fixture", deep = "deep-fixture" }}"#,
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
    classifier_reply(socket, &request, "deep")?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "deep-fixture");
    let tool = json!({"finish":"turn_tools","calls":[{"name":"workspace.read","arguments":{"path":"note.txt"}}]});
    write_openai_stream(socket, "deep-fixture", &tool.to_string())?;

    // Kill the server after it has saved the tool-followup request, before its reply.
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "deep-fixture");
    drop(server);
    drop(call);
    drop(socket);
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    let (socket, _, retry) = read_provider_request(&listener)?;
    assert_eq!(retry["model"], "deep-fixture");
    write_openai_stream(socket, "deep-fixture", "Routed reply")?;
    let page = wait_for_reply(&mut call, "Routed reply")?;
    assert_eq!(page["model"], "Auto · Deep · deep-fixture");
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
    write_openai_stream(socket, "balanced-fixture", "Balanced reply")?;
    let page = wait_for_reply(&mut call, "Balanced reply")?;
    assert_eq!(page["model"], "Auto · Uncertain · balanced-fixture");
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
    assert_eq!(
        call(
            "model.select",
            json!({"session":"shared","model":"manual-fixture"})
        )?["changed"],
        true
    );
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Simple question"}),
    )?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert_eq!(request["model"], "manual-fixture");
    write_openai_stream(socket, "manual-fixture", "Manual reply")?;
    let page = wait_for_reply(&mut call, "Manual reply")?;
    assert_eq!(page["model"], "manual-fixture");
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
