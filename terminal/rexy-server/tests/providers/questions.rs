use super::*;

fn assert_user_answer(body: &Value, text: &str) -> Result<(), Failure> {
    let answer = body["messages"].as_array().and_then(|messages| {
        messages
            .iter()
            .find(|msg| msg["content"].as_str().is_some_and(|s| s.contains(text)))
    });
    let answer = answer.ok_or("answer missing from provider messages")?;
    assert_eq!(answer["role"], "user");
    let content = answer["content"].as_str().unwrap_or_default();
    assert!(content.contains(" user_answer]"), "{content}");
    assert!(!content.contains("<rexy:related_finding"), "{content}");
    Ok(())
}

fn ask_while_working(
    call: &mut Call,
    listener: &TcpListener,
) -> Result<(TcpStream, Value), Failure> {
    call(
        "session.send",
        json!({"session":"shared","message_id":"build","text":"Build an app. Ask before choosing storage."}),
    )?;
    let (socket, _, body) = read_provider_request(listener)?;
    assert!(body["tools"].as_array().is_some_and(|tools| tools
        .iter()
        .any(|tool| tool["function"]["name"] == "ask_user")));
    let response = json!({"finish":"turn_tools","calls":[
        {"name":"ask_user","arguments":{"text":"Choose storage","choices":["SQLite","JSON"]}},
        {"name":"workspace.list","arguments":{"path":"."}}
    ]});
    write_openai_stream(socket, "openai-fixture", &response.to_string())?;
    let (socket, _, _) = read_provider_request(listener)?;
    let page = call("session.events", json!({"session":"shared","after":0}))?;
    let question = &page["question"];
    assert_eq!(question["text"], "Choose storage", "{page}");
    assert_eq!(question["blocking"], false);
    assert_eq!(question["choices"], json!(["SQLite", "JSON"]));
    assert!(
        page["events"].as_array().is_some_and(|events| events
            .iter()
            .any(|event| event["name"] == "workspace.list" && event["outcome"] == "succeeded")),
        "{page}"
    );
    Ok((socket, question.clone()))
}

fn send_question(call: &mut Call, listener: &TcpListener) -> Result<Value, Failure> {
    let (socket, question) = ask_while_working(call, listener)?;
    let wait = json!({"finish":"waiting","text":"Storage needed","prerequisite":"storage"});
    write_openai_stream(socket, "openai-fixture", &wait.to_string())?;
    wait_for_first_run_end(call)?;
    let page = call("session.events", json!({"session":"shared","after":0}))?;
    assert_eq!(page["question"]["sequence"], question["sequence"]);
    assert_eq!(page["question"]["blocking"], true);
    Ok(question["sequence"].clone())
}

#[test]
fn question_survives_restart_and_accepts_one_answer_for_the_original_request() -> Result<(), Failure>
{
    let (root, listener, server, mut call) = session_fixture()?;
    let question = send_question(&mut call, &listener)?;
    drop(call);
    drop(server);
    let (_server, mut call) = connect(
        root.path(),
        &root.path().join("project"),
        &root.path().join("user.lua"),
        false,
    )?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    let page = call("session.events", json!({"session":"shared","after":0}))?;
    assert_eq!(page["question"]["sequence"], question);
    let answer =
        json!({"session":"shared","question":question,"text":"Use SQLite with transactions"});
    assert_eq!(call("session.answer", answer.clone())?["added"], true);
    assert!(call("session.answer", answer).is_err());
    let (socket, _, body) = read_provider_request(&listener)?;
    assert_user_answer(&body, "Use SQLite with transactions")?;
    write_openai_stream(socket, "openai-fixture", "Saved decision")?;
    let page = wait_for_reply(&mut call, "Saved decision")?;
    assert!(page["question"].is_null());
    Ok(())
}

#[test]
fn new_request_supersedes_an_unanswered_question() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    let question = send_question(&mut call, &listener)?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"change","text":"Stop building and explain the code."}),
    )?;
    let (socket, _, _) = read_provider_request(&listener)?;
    assert!(call(
        "session.answer",
        json!({"session":"shared","question":question,"text":"Too late"})
    )
    .is_err());
    write_openai_stream(socket, "openai-fixture", "Changed direction")?;
    wait_for_reply(&mut call, "Changed direction")?;
    Ok(())
}

#[test]
fn an_answer_during_a_model_call_reaches_the_next_boundary() -> Result<(), Failure> {
    let (root, listener, _server, mut call) = session_fixture()?;
    let (socket, question) = ask_while_working(&mut call, &listener)?;
    let answer =
        json!({"session":"shared","question":question["sequence"],"text":"Use local storage only"});
    call("session.answer", answer)?;
    let response =
        json!({"finish":"turn_tools","calls":[{"name":"workspace.list","arguments":{"path":"."}}]});
    write_openai_stream(socket, "openai-fixture", &response.to_string())?;
    let (socket, _, body) = read_provider_request(&listener)?;
    assert_user_answer(&body, "Use local storage only")?;
    let page = call("session.events", json!({"session":"shared","after":0}))?;
    assert!(page["question"].is_null());
    let store = workspace_store(&root.path().join("state"))?;
    let source = store
        .latest_user_message("shared")?
        .ok_or("Missing original request")?;
    assert_eq!(
        store
            .latest_model_turn("shared")?
            .ok_or("Missing answer turn")?
            .owner_source,
        Some(source.0)
    );
    write_openai_stream(socket, "openai-fixture", "Storage confirmed")?;
    wait_for_reply(&mut call, "Storage confirmed")?;
    Ok(())
}
