use super::*;

#[test]
fn api_key_responses_gateway_executes_native_tools_and_replies() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("README.md"), "fixture response source")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let dotenv = workspace.join(".env");
    fs::write(&dotenv, format!("OPENAI_API_KEY=fixture-responses-key\nOPENAI_BASE_URL=http://127.0.0.1:{port}/v1\nOPENAI_API_PROTOCOL=responses\n"))?;
    let config = root.path().join("user.lua");
    fs::write(&config, format!("return {{ conversation = {{ provider = 'openai', model = 'gpt-6.2-sol', env_file = '{}' }}, permissions = {{ host = false }} }}", dotenv.display()))?;
    let provider = thread::spawn(move || serve_responses(&listener));
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |_| {})?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"responses"}))?;
    let catalog = call("model.catalog", json!({"session":"responses"}))?;
    assert!(catalog["models"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| row["id"] == "shared-model")));
    call(
        "session.send",
        json!({"session":"responses","message_id":"read","text":"Read README.md and report what it says."}),
    )?;
    provider.join().map_err(|_| "Responses fixture stopped")??;
    wait_for_session_message(&mut call, "responses", "fixture response source")?;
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
    assert_eq!(body["model"], "gpt-6.2-sol");
    assert!(body["input"].is_array());
    assert!(body["max_output_tokens"].is_number());
    assert!(body.get("messages").is_none());
    assert!(body["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "workspace_read")));
    send_response(
        connection,
        &json!([{"type":"function_call","call_id":"call_fixture","name":"workspace_read","arguments":"{\"path\":\"README.md\"}"}]),
    )?;
    let (connection, headers, body) = read_provider_request(listener)?;
    assert!(headers.starts_with("post /v1/responses "));
    assert!(body["input"].as_array().is_some_and(|items| items
        .iter()
        .any(|item| item["type"] == "function_call_output"
            && item.to_string().contains("fixture response source"))));
    send_response(
        connection,
        &json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"fixture response source"}]}]),
    )
}

fn send_response(mut connection: TcpStream, output: &Value) -> Result<(), Failure> {
    let event = json!({"type":"response.completed","response":{"id":"resp_fixture","model":"gpt-6.2-sol","status":"completed","output":output,"usage":{"input_tokens":40,"output_tokens":3}}});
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
            &json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":reply}]}]),
        )?;
    }
    Ok(())
}
