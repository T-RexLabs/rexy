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
    let expected = if simulated { 6 } else { 3 };
    assert_eq!(usage["responses"], expected);
    assert_eq!(usage["input_measurements"], expected);
    assert_eq!(usage["output_measurements"], expected);
    Ok(())
}

fn serve_comparison(listener: &TcpListener, simulated: bool) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let input = model_projection(&body)?;
    for name in ["web.search", "web.fetch", "session.search_context"] {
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
    let connection = if simulated {
        assert!(text.contains(PAGE), "wrong search reference: {text}");
        let card: Value = serde_json::from_str(text)?;
        assert_eq!(card["projection"], "saved_context");
        assert_eq!(card["results"][1]["url"], "https://example.com/second");
        assert!(!text.contains("late search detail"));
        verify_search_citation(
            listener,
            connection,
            card["sequence"].as_i64().ok_or("Missing source sequence")?,
        )?
    } else {
        connection
    };
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"turn_tools","calls":[{"name":"web.fetch","arguments":{"url":PAGE,"max_characters":if simulated {16000} else {8000}}}]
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
    let connection = if simulated {
        verify_saved_context(listener, connection, page)?
    } else {
        connection
    };
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"reply","text":"Hermes documentation was opened; comparison sources are available."
    }).to_string())
}

fn verify_search_citation(
    listener: &TcpListener,
    connection: TcpStream,
    sequence: i64,
) -> Result<TcpStream, Failure> {
    let call = json!({"name":"session.search_context","arguments":{"sequence":sequence,"query":"boundaryneedle"}});
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"turn_tools","calls":[call,call]}).to_string(),
    )?;
    let (connection, _, body) = read_provider_request_within(listener, Duration::from_secs(30))?;
    let projection = model_projection(&body)?;
    let messages = projection["messages"]
        .as_array()
        .ok_or("Missing model messages")?;
    let mut results = messages
        .iter()
        .rev()
        .filter(|message| message["kind"] == "tool_result");
    let duplicate = results.next().ok_or("Missing duplicate result")?;
    let first = results.next().ok_or("Missing initial result")?;
    for message in [first, duplicate] {
        let result: Value =
            serde_json::from_str(message["text"].as_str().ok_or("Missing search output")?)?;
        let found = &result["matches"][0];
        assert_eq!(found["title"], "Second");
        assert_eq!(found["url"], "https://example.com/second");
        assert_eq!(found["sequence"], sequence);
        if message["sequence"] == first["sequence"] {
            assert!(found["text"]
                .as_str()
                .is_some_and(|text| text.contains("boundaryneedle")));
        } else {
            assert!(found["text"].is_null());
            assert_eq!(found["already_delivered_result"], first["sequence"]);
        }
    }
    Ok(connection)
}

fn verify_saved_context(
    listener: &TcpListener,
    connection: TcpStream,
    page: &Value,
) -> Result<TcpStream, Failure> {
    let text = page["text"].as_str().ok_or("Missing fetch text")?;
    assert!(text.contains("fixture documented capability"));
    let fetched: Value = serde_json::from_str(text)?;
    assert_eq!(
        fetched["truncated"], true,
        "A clipped upstream page was marked complete"
    );
    assert_eq!(fetched["projection"], "saved_context");
    assert!(!text.contains("frobnicator"));
    let sequence = page["sequence"].as_i64().ok_or("Missing saved sequence")?;
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"turn_tools","calls":[
            {"name":"session.search_context","arguments":{"query":"frobnicator","sequence":sequence}},
            {"name":"session.search_context","arguments":{"query":"frobnicator","sequence":sequence}}
        ]
    }).to_string())?;
    let (connection, _, body) = read_provider_request_within(listener, Duration::from_secs(30))?;
    let next = model_projection(&body)?;
    let messages = next["messages"].as_array().ok_or("Missing messages")?;
    assert!(
        messages.iter().any(|message| message == page),
        "The initial source card changed"
    );
    let results: Vec<_> = messages
        .iter()
        .rev()
        .filter(|message| message["kind"] == "tool_result")
        .take(2)
        .collect();
    let first = results.get(1).ok_or("Missing query result")?;
    let duplicate = results.first().ok_or("Missing duplicate result")?;
    let found: Value = serde_json::from_str(first["text"].as_str().ok_or("Missing result text")?)?;
    let duplicate: Value =
        serde_json::from_str(duplicate["text"].as_str().ok_or("Missing duplicate text")?)?;
    assert_eq!(
        duplicate["matches"][0]["already_delivered_result"],
        first["sequence"]
    );
    assert!(duplicate["matches"][0]["text"].is_null());
    assert_eq!(found["partial"], true);
    assert_eq!(found["matches"][0]["sequence"], sequence);
    assert!(found["matches"][0]["text"]
        .as_str()
        .is_some_and(|text| text.contains("The frobnicator is enabled.")));
    // The original result remains accessible through the existing history tool.
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"turn_tools","calls":[
            {"name":"session.search_context","arguments":{"query":"frobnicator","sequence":sequence}},
            {"name":"session.search_context","arguments":{"query":"frobnicator","sequence":sequence,"include_repeats":true}},
            {"name":"session.tool_result","arguments":{"sequence":sequence}}
        ]
    }).to_string())?;
    let (connection, _, body) = read_provider_request_within(listener, Duration::from_secs(30))?;
    let raw = model_projection(&body)?;
    let results: Vec<_> = raw["messages"]
        .as_array()
        .ok_or("Missing messages")?
        .iter()
        .rev()
        .filter(|message| message["kind"] == "tool_result")
        .take(3)
        .collect();
    let last = results.first().ok_or("Missing raw result")?;
    let forced: Value = serde_json::from_str(
        results.get(1).ok_or("Missing forced result")?["text"]
            .as_str()
            .ok_or("Missing forced text")?,
    )?;
    assert!(forced["matches"][0]["text"]
        .as_str()
        .is_some_and(|text| text.contains("frobnicator")));
    let already_seen: Value = serde_json::from_str(
        results.get(2).ok_or("Missing repeat result")?["text"]
            .as_str()
            .ok_or("Missing repeat text")?,
    )?;
    assert_eq!(
        already_seen["matches"][0]["already_delivered_result"],
        first["sequence"]
    );
    assert!(already_seen["matches"][0]["text"].is_null());
    assert!(last["text"]
        .as_str()
        .is_some_and(|text| text.contains("The frobnicator is enabled.")));
    Ok(connection)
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
                    let header =
                        "Title: Second\nURL: https://example.com/second\nHighlights: ordinary ";
                    let padding = " ".repeat(2_995 - header.len());
                    let page = format!("Title: Hermes TUI\nURL: {PAGE}\nHighlights: official documentation\n{header}{padding}boundaryneedle late search detail {}", "tail ".repeat(800));
                    json!({"content":[{"type":"text","text":page}]})
                } else {
                    assert_eq!(body["params"]["arguments"]["urls"], json!([PAGE]));
                    assert_eq!(body["params"]["arguments"]["maxCharacters"], 16000);
                    let page = format!(
                        "# Hermes TUI\nURL: {PAGE}\nfixture documented capability\n{}\n# Advanced controls\nThe frobnicator is enabled.",
                        "a".repeat(16000)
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
