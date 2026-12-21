use super::*;

const PAGE: &str = "https://hermes-agent.nousresearch.com/docs/user-guide/tui";

#[test]
fn ordinary_session_offers_native_web_tools_without_workspace_config() -> Result<(), Failure> {
    compare(false)
}

#[test]
#[ignore = "contacts public search and documentation sites; no model account is used"]
fn live_builtin_web_search_and_fetch() -> Result<(), Failure> {
    compare(true)
}

fn compare(live: bool) -> Result<(), Failure> {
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
    fs::write(&config, base)?;
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |_| {})?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    let catalog = call("extensions.list", Value::Null)?;
    assert!(catalog.as_array().is_some_and(|rows| rows
        .iter()
        .any(|row| row["kind"] == "builtin" && row["name"] == "web")));

    let model = thread::spawn(move || serve_comparison(&provider, live));
    call(
        "session.send",
        json!({
            "session":"shared","message_id":"compare","text":"How does Rexy TUI compare with Hermes? Look up the current Hermes documentation."
        }),
    )?;
    model.join().map_err(|_| "Comparison fixture stopped")??;
    wait_for_reply(
        &mut call,
        if live {
            "Hermes documentation was opened; comparison sources are available."
        } else {
            "Rejected a private URL and an empty query."
        },
    )?;
    let usage = call("session.usage", json!({"session":"shared"}))?;
    let expected = if live { 3 } else { 2 };
    assert_eq!(usage["responses"], expected);
    assert_eq!(usage["input_measurements"], expected);
    assert_eq!(usage["output_measurements"], expected);
    Ok(())
}

fn serve_comparison(listener: &TcpListener, live: bool) -> Result<(), Failure> {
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
    if !live {
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"turn_tools","calls":[
                {"name":"web.fetch","arguments":{"url":"http://127.0.0.1/"}},
                {"name":"web.search","arguments":{"query":" "}}
            ]})
            .to_string(),
        )?;
        let (connection, _, body) = read_provider_request(listener)?;
        let projection = model_projection(&body)?.to_string();
        assert!(projection.contains("invalid_web_url"));
        assert!(projection.contains("invalid_web_arguments"));
        return write_openai_stream(
            connection,
            "openai-fixture",
            &json!({
                "finish":"reply","text":"Rejected a private URL and an empty query."
            })
            .to_string(),
        );
    }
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
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"turn_tools","calls":[{"name":"web.fetch","arguments":{"url":PAGE,"max_characters":8000}}]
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
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"reply","text":"Hermes documentation was opened; comparison sources are available."
    }).to_string())
}
