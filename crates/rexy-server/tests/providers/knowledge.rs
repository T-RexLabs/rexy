use super::*;

const PATH: &str = "docs/adr/recovery.md";
const TEXT: &str = "# Recovery\r\n\r\nRestore snapshots locally.\r\nCheck the violet checksum.\r\n";

fn tool_call(connection: TcpStream, name: &str, arguments: &Value) -> Result<(), Failure> {
    let action = json!({"finish":"turn_tools","calls":[{"name":name,"arguments":arguments}]});
    write_openai_stream(connection, "openai-fixture", &action.to_string())
}

fn latest_result(request: &Value) -> Result<Value, Failure> {
    let projection = model_projection(request)?;
    let latest = projection["messages"]
        .as_array()
        .ok_or("Missing messages")?
        .iter()
        .rev()
        .find(|msg| msg["kind"] == "tool_result")
        .ok_or("Missing tool result")?;
    Ok(serde_json::from_str(
        latest["text"].as_str().ok_or("Missing result text")?,
    )?)
}

fn exercise_open(
    change: impl FnOnce(&Path) -> Result<(), Failure> + Send + 'static,
    expected_error: Option<&'static str>,
) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir_all(project.join("docs/adr"))?;
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&project)
        .status()?
        .success());
    fs::write(project.join(PATH), TEXT)?;
    for excluded in [
        "docs/SKILL.md",
        "docs/CLAUDE.md",
        "docs/.private.md",
        "outside.md",
    ] {
        fs::write(project.join(excluded), TEXT)?;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture_project = project.clone();
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let (connection, _, initial) = read_provider_request(&listener)?;
        assert!(!initial.to_string().contains("violet checksum"));
        tool_call(
            connection,
            "knowledge.search",
            &json!({"query":"checksum RESTORE"}),
        )?;
        let (connection, _, searched) = read_provider_request(&listener)?;
        let result = latest_result(&searched)?;
        let citations = result["citations"]
            .as_array()
            .ok_or_else(|| format!("Expected citations: {result}"))?;
        assert_eq!(citations.len(), 1);
        let citation = &citations[0];
        assert_eq!(citation["path"], PATH);
        assert_eq!(citation["first"], 3);
        assert_eq!(citation["last"], 4);
        assert_eq!(citation["revision"].as_str().map(str::len), Some(64));
        change(&fixture_project)?;
        tool_call(connection, "knowledge.open", citation)?;
        let (connection, _, opened) = read_provider_request(&listener)?;
        if let Some(error) = expected_error {
            let projection = model_projection(&opened)?.to_string();
            assert!(projection.contains(error), "Expected {error}: {projection}");
            assert!(!projection.contains("violet checksum"));
        } else {
            let passage = latest_result(&opened)?;
            assert_eq!(passage["citation"], *citation);
            assert_eq!(
                passage["text"],
                "Restore snapshots locally.\r\nCheck the violet checksum.\r\n"
            );
        }
        write_openai_stream(
            connection,
            "openai-fixture",
            r#"{"finish":"reply","text":"retrieval checked"}"#,
        )
    });
    let (_server, mut call) = connect(root.path(), &project, &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Search the project docs for the restore procedure."}),
    )?;
    let reply = wait_for_reply(&mut call, "retrieval checked");
    fixture.join().map_err(|_| "Knowledge fixture panicked")??;
    reply?;
    Ok(())
}

#[test]
fn opens_current_citation_only_on_demand() -> Result<(), Failure> {
    exercise_open(|_| Ok(()), None)
}

#[test]
fn rejects_changed_source() -> Result<(), Failure> {
    exercise_open(
        |project| Ok(fs::write(project.join(PATH), "replacement")?),
        Some("knowledge_revision_changed"),
    )
}

#[test]
fn rejects_deleted_source() -> Result<(), Failure> {
    exercise_open(
        |project| Ok(fs::remove_file(project.join(PATH))?),
        Some("workspace_path_unavailable"),
    )
}

#[test]
fn rejects_newly_ignored_source() -> Result<(), Failure> {
    exercise_open(
        |project| Ok(fs::write(project.join(".gitignore"), "docs/adr/\n")?),
        Some("knowledge_source_unavailable"),
    )
}

#[test]
fn rejects_newly_disallowed_subtree() -> Result<(), Failure> {
    exercise_open(
        |project| Ok(fs::create_dir(project.join("docs/adr/.git"))?),
        Some("knowledge_source_unavailable"),
    )
}
