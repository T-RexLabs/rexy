use super::*;

const PAGE: &str = "https://hermes-agent.nousresearch.com/docs/user-guide/tui";

#[test]
fn ordinary_session_searches_and_reads_public_documentation_without_workspace_config(
) -> Result<(), Failure> {
    let mcp = TcpListener::bind(("127.0.0.1", 0))?;
    mcp.set_nonblocking(true)?;
    let endpoint = format!("http://127.0.0.1:{}/mcp", mcp.local_addr()?.port());
    let fixture = thread::spawn(move || serve_web(&mcp));
    compare(Some(&endpoint))?;
    fixture.join().map_err(|_| "Web fixture stopped")??;
    Ok(())
}

#[test]
#[ignore = "contacts the public anonymous Exa service; no model account is used"]
fn live_builtin_web_search_and_fetch() -> Result<(), Failure> {
    compare(None)
}

fn compare(endpoint: Option<&str>) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    let provider = TcpListener::bind(("127.0.0.1", 0))?;
    provider.set_nonblocking(true)?;
    let base = settings("openai", "chat/completions", provider.local_addr()?.port());
    let config = root.path().join("user.lua");
    // First save a session with no web pins, as in the reported session.
    let with_web = |setting: &str| -> Result<String, Failure> {
        let mut source = base.clone();
        if source.pop() != Some('}') {
            return Err("Invalid settings fixture".into());
        }
        write!(source, ", extensions = {{ web = {{ {setting} }} }} }}")?;
        Ok(source)
    };
    fs::write(&config, with_web("enabled = false")?)?;
    let (server, mut call) = connect_configured(root.path(), &workspace, &config, false, |_| {})?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    drop(call);
    drop(server);
    fs::write(
        &config,
        match endpoint {
            Some(endpoint) => with_web(&format!("endpoint = \"{endpoint}\""))?,
            None => base,
        },
    )?;
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |_| {})?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    let catalog = call("extensions.list", Value::Null)?;
    assert!(catalog.as_array().is_some_and(|rows| rows
        .iter()
        .any(|row| row["kind"] == "builtin" && row["name"] == "web")));

    let simulated = endpoint.is_some();
    let model = thread::spawn(move || serve_comparison(&provider, simulated));
    call(
        "session.send",
        json!({
            "session":"shared","message_id":"compare","text":"How does Rexy TUI compare with Hermes? Look up the current Hermes documentation."
        }),
    )?;
    model.join().map_err(|_| "Comparison fixture stopped")??;
    wait_for_reply(
        &mut call,
        "Hermes documentation was opened; comparison sources are available.",
    )?;
    let usage = call("session.usage", json!({"session":"shared"}))?;
    assert_eq!(usage["responses"], 3);
    assert_eq!(usage["input_measurements"], 3);
    assert_eq!(usage["output_measurements"], 3);
    Ok(())
}

fn serve_comparison(listener: &TcpListener, simulated: bool) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let input = model_projection(&body)?;
    for name in ["web.search", "web.fetch"] {
        assert!(
            input["turn_tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name)),
            "{name} missing"
        );
    }
    assert!(body["messages"][0]["content"]
        .as_str()
        .is_some_and(|text| text.contains("Never present an unresearched external comparison")));
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"turn_tools","calls":[{"name":"web.search","arguments":{"query":"Hermes Agent Nous Research terminal TUI official documentation","num_results":3}}]
    }).to_string())?;
    let (connection, _, body) = read_provider_request_within(listener, Duration::from_secs(30))?;
    let input = model_projection(&body)?;
    let results = input["messages"]
        .as_array()
        .ok_or("Missing model messages")?;
    let search = results
        .iter()
        .find(|msg| msg["kind"] == "tool_result")
        .ok_or("Missing search result")?;
    let text = search["text"].as_str().ok_or("Missing search text")?;
    assert!(
        text.contains("Hermes") && text.contains("https://"),
        "web search did not return sources: {text}"
    );
    if simulated {
        assert!(text.contains(PAGE), "wrong search reference: {text}");
    }
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"turn_tools","calls":[{"name":"web.fetch","arguments":{"url":PAGE,"max_characters":if simulated {1000} else {8000}}}]
    }).to_string())?;
    let (connection, _, body) = read_provider_request_within(listener, Duration::from_secs(30))?;
    let input = model_projection(&body)?;
    let pages = input["messages"]
        .as_array()
        .ok_or("Missing model messages")?;
    let page = pages
        .iter()
        .rev()
        .find(|msg| msg["kind"] == "tool_result")
        .ok_or("Missing fetch result")?;
    let text = page["text"].as_str().ok_or("Missing fetch text")?;
    assert!(
        text.contains("Hermes") && text.contains("https://"),
        "web fetch did not return a page: {text}"
    );
    if simulated {
        assert!(text.contains("fixture documented capability"));
        let fetched: Value = serde_json::from_str(text)?;
        assert_eq!(
            fetched["truncated"], true,
            "A clipped upstream page was marked complete"
        );
    }
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"reply","text":"Hermes documentation was opened; comparison sources are available."
    }).to_string())
}

fn serve_web(listener: &TcpListener) -> Result<(), Failure> {
    for tool in ["web_search_exa", "web_fetch_exa"] {
        for method in ["initialize", "notifications/initialized", "tools/call"] {
            let (mut connection, _, body) =
                read_provider_request_within(listener, Duration::from_secs(20))?;
            assert_eq!(body["method"], method);
            if method == "notifications/initialized" {
                write!(
                    connection,
                    "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )?;
                continue;
            }
            let result = if method == "initialize" {
                json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}})
            } else {
                assert_eq!(body["params"]["name"], tool);
                if tool == "web_search_exa" {
                    assert_eq!(body["params"]["arguments"]["numResults"], 3);
                    json!({"content":[{"type":"text","text":format!("Title: Hermes TUI\nURL: {PAGE}\nHighlights: official documentation")}]})
                } else {
                    assert_eq!(body["params"]["arguments"]["urls"], json!([PAGE]));
                    assert_eq!(body["params"]["arguments"]["maxCharacters"], 1000);
                    let page = format!(
                        "# Hermes TUI\nURL: {PAGE}\nfixture documented capability\n{}",
                        "a".repeat(1000)
                    );
                    json!({"content":[{"type":"text","text":page}]})
                }
            };
            let response = json!({"jsonrpc":"2.0","id":body["id"],"result":result}).to_string();
            write!(connection,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len())?;
        }
    }
    Ok(())
}
