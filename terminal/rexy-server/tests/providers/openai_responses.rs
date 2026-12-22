use super::*;

#[test]
fn api_key_gateway_defaults_gpt_models_to_responses_after_model_switch() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("README.md"), "fixture response source")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let dotenv = workspace.join(".env");
    fs::write(
        &dotenv,
        format!(
            "OPENAI_API_KEY=fixture-responses-key\nOPENAI_BASE_URL=http://127.0.0.1:{port}/v1\n"
        ),
    )?;
    let config = root.path().join("user.lua");
    fs::write(&config, format!("return {{ conversation = {{ provider = 'openai', model = 'shared-model', env_file = '{}' }}, permissions = {{ host = false }} }}", dotenv.display()))?;
    let provider = thread::spawn(move || serve_responses(&listener));
    let session = json!({"session":"responses"});
    {
        let (_server, mut call) =
            connect_configured(root.path(), &workspace, &config, false, |_| {})?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", session.clone())?;
        let catalog = call("model.catalog", session.clone())?;
        assert!(catalog["models"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["id"] == "shared-model")));
        call(
            "model.select",
            json!({"session":"responses","model":"openai/gpt-6.2-sol","connection":catalog["current_connection"]}),
        )?;
    }
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |_| {})?;
    call("initialize", json!({"version":VERSION}))?;
    assert_eq!(
        call("session.open", session)?["model"],
        "openai/gpt-6.2-sol"
    );
    call(
        "session.send",
        json!({"session":"responses","message_id":"read","text":"Read README.md and report what it says."}),
    )?;
    provider.join().map_err(|_| "Responses fixture stopped")??;
    let page = wait_for_session_message(&mut call, "responses", "fixture response source")?;
    let updates = page["updates"]
        .as_array()
        .ok_or("Missing public progress")?;
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["commentary"], "Checking the readme.");
    assert_eq!(updates[0]["summary"], "Located the file.");
    assert!(!page.to_string().contains("opaque fixture"));
    assert_eq!(
        page["events"]
            .as_array()
            .ok_or("Missing events")?
            .iter()
            .filter(|event| event["kind"] == "assistant")
            .count(),
        1
    );
    let earlier = call(
        "session.earlier",
        json!({"session":"responses","through":page["through"]}),
    )?;
    assert_eq!(earlier["updates"], page["updates"]);
    let restored = call("session.open", json!({"session":"responses","recent":true}))?;
    assert_eq!(restored["recent"]["page"]["updates"], page["updates"]);
    assert_eq!(
        call("session.usage", json!({"session":"responses"}))?["responses"],
        2
    );
    Ok(())
}

fn serve_responses(listener: &TcpListener) -> Result<(), Failure> {
    let (connection, headers, body) = read_provider_request_with_catalog(
        listener,
        Duration::from_secs(10),
        Some("fixture-responses-key"),
    )?;
    assert!(headers.starts_with("post /v1/responses "));
    assert!(headers.contains("authorization: bearer fixture-responses-key"));
    assert_eq!(body["model"], "openai/gpt-6.2-sol");
    assert!(body["input"].is_array());
    assert!(body["max_output_tokens"].is_number());
    assert!(body.get("messages").is_none());
    assert!(body["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "workspace_read")));
    send_response(
        connection,
        "gpt-6.2-sol",
        &json!([
            {"type":"reasoning","encrypted_content":"opaque fixture","summary":[{"type":"summary_text","text":"Located the file."}]},
            {"type":"message","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Checking the readme."}]},
            {"type":"function_call","call_id":"call_fixture","name":"workspace_read","arguments":"{\"path\":\"README.md\"}"}]),
    )?;
    let (connection, headers, body) = read_provider_request(listener)?;
    assert!(headers.starts_with("post /v1/responses "));
    assert!(body["input"].as_array().is_some_and(|items| items
        .iter()
        .any(|item| item["type"] == "function_call_output"
            && item.to_string().contains("fixture response source"))));
    send_response(
        connection,
        "gpt-6.2-sol",
        &json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"fixture response source"}]}]),
    )
}

fn send_response(mut connection: TcpStream, model: &str, output: &Value) -> Result<(), Failure> {
    let event = json!({"type":"response.completed","response":{"id":"resp_fixture","model":model,"status":"completed","output":output,"usage":{"input_tokens":40,"output_tokens":3}}});
    let events = format!("data: {event}\n\n");
    write!(connection,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{events}",events.len())?;
    Ok(())
}

#[test]
fn same_endpoint_api_keys_remain_separate_after_reopen() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        format!(
            r#"return {{
        conversation = {{ provider = "openai", model = "shared-model",
            endpoint = "http://127.0.0.1:{port}/v1/responses",
            credential_env = "REXY_TEST_PROVIDER_KEY" }},
        connections = {{ {{ provider = "openai", model = "shared-model",
            endpoint = "http://127.0.0.1:{port}/v1/responses",
            credential_env = "REXY_SECOND_PROVIDER_KEY" }} }},
        permissions = {{ host = false }}
    }}"#
        ),
    )?;
    let provider = thread::spawn(move || serve_distinct_keys(&listener));
    let connect = || {
        connect_configured(root.path(), root.path(), &config, false, |command| {
            command.env("REXY_SECOND_PROVIDER_KEY", "second-key");
        })
    };
    let session = json!({"session":"shared"});
    let selected;
    {
        let (_server, mut call) = connect()?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", session.clone())?;
        let catalog = call("model.catalog", session.clone())?;
        let rows: Vec<_> = catalog["models"]
            .as_array()
            .ok_or("Missing models")?
            .iter()
            .filter(|row| row["id"] == "shared-model")
            .collect();
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0]["connection"], rows[1]["connection"]);
        assert_ne!(rows[0]["provider"], rows[1]["provider"]);
        assert!(!catalog.to_string().contains("second-key"));
        selected = rows[1]["connection"].clone();
        call(
            "session.send",
            json!({"session":"shared","message_id":"one","text":"First"}),
        )?;
        wait_for_reply(&mut call, "first key")?;
        wait_for_first_run_end(&mut call)?;
        call(
            "model.select",
            json!({"session":"shared","model":"shared-model","connection":selected}),
        )?;
    }
    {
        let (_server, mut call) = connect()?;
        call("initialize", json!({"version":VERSION}))?;
        let opened = call("session.open", session)?;
        assert_eq!(opened["model"], "shared-model");
        call(
            "session.send",
            json!({"session":"shared","message_id":"two","text":"Second"}),
        )?;
        wait_for_reply(&mut call, "second key")?;
    }
    provider.join().map_err(|_| "Fixture stopped")??;
    Ok(())
}

fn serve_distinct_keys(listener: &TcpListener) -> Result<(), Failure> {
    for (key, reply) in [("fixture-key", "first key"), ("second-key", "second key")] {
        let (connection, headers, body) = read_provider_request(listener)?;
        assert!(headers.starts_with("post /v1/responses "));
        assert!(headers.contains(&format!("authorization: bearer {key}")));
        assert_eq!(body["model"], "shared-model");
        send_response(
            connection,
            "shared-model",
            &json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":reply}]}]),
        )?;
    }
    Ok(())
}

#[test]
fn auto_routes_an_alternate_responses_connection_without_using_the_default_key(
) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        format!(
            r#"return {{
        conversation = {{ provider = "openai", model = "shared-model",
            endpoint = "http://127.0.0.1:{port}/v1/responses",
            credential_env = "REXY_TEST_PROVIDER_KEY" }},
        connections = {{ {{ provider = "openai", model = "shared-model",
            endpoint = "http://127.0.0.1:{port}/v1/responses",
            credential_env = "REXY_SECOND_PROVIDER_KEY",
            routing = {{ classifier = "router-fixture", fast = "fast-fixture",
                balanced = "balanced-fixture", deep = "deep-fixture" }} }} }},
        permissions = {{ host = false }}
    }}"#
        ),
    )?;
    let provider = thread::spawn(move || serve_alternate_route(&listener));
    let (_server, mut call) =
        connect_configured(root.path(), root.path(), &config, false, |command| {
            command.env("REXY_SECOND_PROVIDER_KEY", "second-key");
        })?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    let catalog = call("model.catalog", json!({"session":"shared"}))?;
    let routes: Vec<_> = catalog["models"]
        .as_array()
        .ok_or("Missing models")?
        .iter()
        .filter(|row| row["id"] == rexy_protocol::AUTO_MODEL)
        .collect();
    assert_eq!(routes.len(), 1);
    assert!(routes[0]["provider"]
        .as_str()
        .is_some_and(|label| label.contains("REXY_SECOND_PROVIDER_KEY")));
    let selected = call(
        "model.select",
        json!({"session":"shared","model":rexy_protocol::AUTO_MODEL,"connection":routes[0]["connection"]}),
    )?;
    assert_eq!(selected["changed"], true);
    call(
        "session.send",
        json!({"session":"shared","message_id":"route","text":"Read the source."}),
    )?;
    provider.join().map_err(|_| "Route fixture stopped")??;
    let page = wait_for_reply(&mut call, "alternate routed reply")?;
    assert_eq!(
        page["model"],
        "Auto · Balanced · balanced-fixture · Inspect"
    );
    Ok(())
}

fn serve_alternate_route(listener: &TcpListener) -> Result<(), Failure> {
    let (connection, headers, body) = read_provider_request(listener)?;
    assert!(headers.starts_with("post /v1/responses "));
    assert!(headers.contains("authorization: bearer second-key"));
    assert_eq!(body["model"], "router-fixture");
    assert!(body.get("tools").is_none());
    assert_eq!(body["max_output_tokens"], 512);
    send_response(
        connection,
        "router-fixture",
        &json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"balanced inspect"}]}]),
    )?;
    let (connection, headers, body) = read_provider_request(listener)?;
    assert!(headers.starts_with("post /v1/responses "));
    assert!(headers.contains("authorization: bearer second-key"));
    assert_eq!(body["model"], "balanced-fixture");
    let tools = body["tools"].as_array().ok_or("Missing routed tools")?;
    assert!(tools.iter().any(|tool| tool["name"] == "workspace_read"));
    assert!(!tools.iter().any(|tool| tool["name"] == "workspace_edit"));
    send_response(
        connection,
        "balanced-fixture",
        &json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"alternate routed reply"}]}]),
    )
}

#[test]
fn responses_classifier_token_exhaustion_holds_until_explicit_retry() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("routing.lua");
    let mut source = settings("openai", "responses", listener.local_addr()?.port()).replace(
        "credential_env =",
        "reasoning_effort = \"high\", credential_env =",
    );
    assert_eq!(source.pop(), Some('}'));
    source.push_str(
        r#", routing = { classifier = "gpt-6-luna", fast = "fast-fixture",
        balanced = "balanced-fixture", deep = "gpt-6-astra" }}"#,
    );
    fs::write(&config, source)?;
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "model.select",
        json!({"session":"shared","model":rexy_protocol::AUTO_MODEL}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Compare the consistency and recovery tradeoffs of replication strategies."}),
    )?;

    let (connection, headers, request) = read_provider_request(&listener)?;
    assert!(headers.starts_with("post /v1/responses "));
    assert_eq!(request["model"], "gpt-6-luna");
    assert_eq!(request["max_output_tokens"], 512);
    assert!(request.get("tools").is_none());
    assert!(request.get("reasoning").is_none());
    send_token_exhaustion(connection)?;

    let stopped = wait_for_reply(&mut call, "model_routing_unavailable")?;
    assert_eq!(stopped["paused"], true);
    assert!(stopped["events"]
        .as_array()
        .is_some_and(|events| events.iter().any(|event| {
            event["kind"] == "suspended"
                && event["detail"] == "Auto classifier reached its output limit."
        })));
    assert!(!stopped.to_string().contains("private reasoning fixture"));
    assert_eq!(
        call("session.usage", json!({"session":"shared"}))?["responses"],
        0
    );
    assert!(read_provider_request_within(&listener, Duration::from_millis(200)).is_err());

    call("session.resume", json!({"session":"shared"}))?;
    let (connection, retry_headers, retry) = read_provider_request(&listener)?;
    assert_eq!(retry, request);
    assert!(retry_headers.starts_with("post /v1/responses "));
    send_response(
        connection,
        "gpt-6-luna",
        &json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"deep answer"}]}]),
    )?;

    let (connection, _, work) = read_provider_request(&listener)?;
    assert_eq!(work["model"], "gpt-6-astra");
    assert_eq!(work["reasoning"]["effort"], "high");
    send_response(
        connection,
        "gpt-6-astra",
        &json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Recovered after classifier exhaustion"}]}]),
    )?;
    wait_for_reply(&mut call, "Recovered after classifier exhaustion")?;
    Ok(())
}

fn send_token_exhaustion(mut connection: TcpStream) -> Result<(), Failure> {
    let event = json!({
        "type": "response.incomplete",
        "response": {
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"},
            "output": [{"type": "reasoning", "summary": [{"text": "private reasoning fixture"}]}],
            "usage": {"output_tokens": 512, "output_tokens_details": {"reasoning_tokens": 512}}
        }
    });
    let events = format!("data: {event}\n\n");
    write!(
        connection,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{events}",
        events.len()
    )?;
    Ok(())
}

#[test]
fn pausing_an_active_stream_discards_the_draft_and_preserves_the_request() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "responses", listener.local_addr()?.port()),
    )?;
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    let session = json!({"session":"shared"});
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", session.clone())?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Reply."}),
    )?;
    let (mut socket, _, original) = read_provider_request(&listener)?;
    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"unfinished\"}\n\n")?;
    assert_eq!(
        call("session.interrupt", session.clone())?["accepted"],
        true
    );
    // Keep the connection open. No completed event is needed to honor pause.
    thread::sleep(Duration::from_millis(350));
    let _ = socket.write_all(b": heartbeat\n\n");
    let page = wait_for_suspensions(&mut call, "user_paused", 1)?;
    assert!(!page.to_string().contains("unfinished"));
    drop(socket);
    assert_eq!(call("session.resume", session)?["accepted"], true);
    let (retry, _, body) = read_provider_request(&listener)?;
    assert_eq!(original, body);
    send_response(
        retry,
        "openai-fixture",
        &json!([{"type":"message","role":"assistant",
        "content":[{"type":"output_text","text":"Finished once."}]}]),
    )?;
    wait_for_reply(&mut call, "Finished once.")?;
    Ok(())
}

#[test]
fn image_prompt_is_replayed_after_restart_without_exposing_bytes_in_history() -> Result<(), Failure>
{
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        format!(
            r#"return {{
        conversation = {{ provider = "openai", model = "vision-fixture",
            endpoint = "http://127.0.0.1:{port}/v1/responses", credential_env = "REXY_TEST_PROVIDER_KEY" }},
        permissions = {{ host = false }}
    }}"#
        ),
    )?;
    let url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let provider = thread::spawn(move || -> Result<(), Failure> {
        for answer in ["First image reply", "Second image reply"] {
            let (connection, _, body) = read_provider_request(&listener)?;
            let images = body["input"]
                .as_array()
                .ok_or("missing input")?
                .iter()
                .flat_map(|item| item["content"].as_array().into_iter().flatten())
                .filter(|part| part["type"] == "input_image")
                .collect::<Vec<_>>();
            assert_eq!(images.len(), 1);
            assert_eq!(images[0]["image_url"], url);
            send_response(
                connection,
                "vision-fixture",
                &json!([
                    {"type":"message","role":"assistant","content":[{"type":"output_text","text":answer}]}
                ]),
            )?;
        }
        Ok(())
    });
    let prompt = json!({"session":"pictures","message_id":"one","text":"Describe [Image #1]","images":[url],"after_current":false});
    for (number, answer) in ["First image reply", "Second image reply"]
        .into_iter()
        .enumerate()
    {
        let (_server, mut call) =
            connect_configured(root.path(), root.path(), &config, false, |_| {})?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", json!({"session":"pictures"}))?;
        let mut invalid = prompt.clone();
        invalid["images"] = json!(["https://example.com/image.png"]);
        assert!(call("session.send_images", invalid).is_err());
        let reply = call("session.send_images", prompt.clone())?;
        assert_eq!(reply["added"], number == 0);
        if number == 1 {
            call(
                "session.send",
                json!({"session":"pictures","message_id":"two","text":"Check the image again."}),
            )?;
        }
        let page = wait_for_session_message(&mut call, "pictures", answer)?;
        assert!(!page.to_string().contains("base64"));
    }
    provider.join().map_err(|_| "image provider stopped")??;
    Ok(())
}
