use super::*;

const WAITING: &str = "Approve the saved check to continue.";
const DONE: &str = "The corrected range check passed.";
const HEADER: &str = "int limit(int value);\n";
const ORIGINAL: &str = "int limit(int value) { return value; }";
const INCOMPLETE: &str = "int limit(int value) { return value > LIMIT_MAX ? LIMIT_MAX : value; }";
const FIXED: &str =
    "int limit(int value) { return value < 0 ? 0 : (value > LIMIT_MAX ? LIMIT_MAX : value); }";

fn session_db(root: &std::path::Path) -> Result<rusqlite::Connection, Failure> {
    let db = fs::read_dir(root.join("state"))?
        .filter_map(Result::ok)
        .find(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.strip_prefix("workspace-")
                    .and_then(|name| name.strip_suffix(".sqlite3"))
                    .is_some_and(|digest| {
                        digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            })
        })
        .ok_or("Missing session database")?;
    let db = rusqlite::Connection::open_with_flags(
        db.path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    Ok(db)
}

#[test]
fn named_check_resumes_after_restart_and_repairs_a_grouped_patch() -> Result<(), Failure> {
    let Some(sandbox) = std::env::var_os("REXY_TEST_TASK_SANDBOX") else {
        return Ok(());
    };
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    setup_project(&project)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let start = || {
        connect_configured(root.path(), &project, &config, true, |command| {
            command.env("REXY_MACOS_SANDBOX_DIR", &sandbox).env(
                "REXY_MACOS_DEV_SANDBOX_DIR",
                root.path().join("no-rust-guest"),
            );
        })
    };
    let (server, mut call) = start()?;
    let info = sandbox_info(&mut call)?;
    assert!(info["commands_unavailable"].is_null(), "{info}");
    call("session.open", json!({"session":"shared"}))?;
    let fixture = thread::spawn(move || drive_provider(&listener));
    call(
        "session.send",
        json!({"session":"shared","message_id":"fix",
        "text":"Clamp the C function to the inclusive range 0–10 and run the project's check."}),
    )?;
    let waiting = wait_for_reply(&mut call, WAITING)?;
    let pending = &waiting["commands"][0];
    assert_eq!(pending["state"], "pending");
    let first_snapshot = pending["snapshot"].clone();
    drop(call);
    drop(server);

    let (_server, mut call) = start()?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "command.decide",
        json!({"session":"shared","id":pending["id"],
        "snapshot":first_snapshot,"decision":"approve"}),
    )?;
    wait_for_command(&mut call, "shared", "succeeded")?;
    let final_page = wait_for_reply(&mut call, DONE)?;
    let records = final_page["commands"]
        .as_array()
        .ok_or("Missing check records")?;
    assert_eq!(records.len(), 2);
    let failure = records
        .iter()
        .find(|row| row["state"] == "failed")
        .ok_or("Missing counterexample")?;
    let success = records
        .iter()
        .find(|row| row["state"] == "succeeded")
        .ok_or("Missing successful check")?;
    assert_eq!(failure["snapshot"], first_snapshot);
    assert_ne!(failure["snapshot"], success["snapshot"]);
    assert_eq!(
        fs::read_to_string(project.join("src/limit.c"))?,
        format!("#include \"limit.h\"\n{FIXED}\n")
    );
    let db = session_db(root.path())?;
    let wake_count: i64 = db.query_row(
        "SELECT count(*) FROM events WHERE session_id='shared' AND kind='related_finding'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(wake_count, 1);
    fixture
        .join()
        .map_err(|_| "Coding check fixture panicked")??;
    Ok(())
}

/// An ordinary host command that needs approval returns its outcome without
/// requiring a second user message, even after the server restarts.
#[test]
fn host_approval_resumes_after_restart() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()).replace(
            "host = false",
            "host = true, network = false, commands = { ask = { \"false\" } }",
        ),
    )?;
    let start = || connect(root.path(), &project, &config, true);
    let (server, mut call) = start()?;
    call("initialize", json!({"version":VERSION}))?;
    let permissions = call("permissions.list", Value::Null)?;
    if permissions["host"] != true {
        if std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_some() {
            return Err("Host confinement is unavailable".into());
        }
        return Ok(());
    }
    call("session.open", json!({"session":"shared"}))?;
    let fixture = thread::spawn(move || host_approval_provider(&listener));
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Run the failing check"}),
    )?;
    wait_for_first_run_end(&mut call)?;
    let waiting = call("session.events", json!({"session":"shared","after":0}))?;
    let pending = &waiting["commands"][0];
    assert_eq!(pending["state"], "pending");
    drop(call);
    drop(server);

    let (_server, mut call) = start()?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "command.decide",
        json!({"session":"shared","id":pending["id"],
        "snapshot":pending["snapshot"],"decision":"approve"}),
    )?;
    let final_page = wait_for_reply(&mut call, "The command failed.")?;
    assert_eq!(final_page["commands"][0]["state"], "failed");
    assert_eq!(final_page["commands"].as_array().map(Vec::len), Some(1));
    fixture
        .join()
        .map_err(|_| "Provider fixture worker failed")??;
    Ok(())
}

/// Complete the command while the provider still holds the reply to its
/// approval request. The completion must win even if the late text is valid.
#[test]
fn command_completion_supersedes_a_late_approval_reply() -> Result<(), Failure> {
    check_late_reply(true)
}

#[test]
fn opting_out_of_resumption_still_hides_a_stale_approval() -> Result<(), Failure> {
    check_late_reply(false)
}

fn check_late_reply(resume: bool) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()).replace(
            "host = false",
            r#"host = true, network = false, commands = {ask = {"false"}}"#,
        ),
    )?;
    let (_server, mut call) = connect(root.path(), &project, &config, true)?;
    call("initialize", json!({"version":VERSION}))?;
    if call("permissions.list", Value::Null)?["host"] != true {
        assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
        return Ok(());
    }
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Run the failing check"}),
    )?;
    let (connection, _, _) = read_provider_request(&listener)?;
    send_tools(
        connection,
        &json!([{"name":"workspace.command","arguments":{"argv":["false"],"preview":resume,"resume":resume}}]),
    )?;
    let (late, _, body) = read_provider_request(&listener)?;
    let review = result(&body, "workspace.command")?;
    assert_eq!(review["approval_required"], true);
    assert_eq!(review["resumes"], resume);
    let history = json!({"session":"shared","after":0});
    let pending = &call("session.events", history.clone())?["commands"][0];
    assert_eq!(pending["id"], review["command_id"]);
    call(
        "command.decide",
        json!({"session":"shared","id":pending["id"],"snapshot":pending["snapshot"],"decision":"approve"}),
    )?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while call("session.events", history.clone())?["commands"][0]["state"] != "failed" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    send_reply(late, WAITING)?;
    if resume {
        let (connection, _, body) = read_provider_request(&listener)?;
        let context = model_projection(&body)?.to_string();
        assert!(context.contains("command_completion"));
        assert!(
            !context.contains(WAITING),
            "stale approval in model context"
        );
        send_reply(connection, "The command failed.")?;
        wait_for_reply(&mut call, "The command failed.")?;
    } else {
        wait_for_first_run_end(&mut call)?;
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    }
    let page = call("session.events", history)?;
    assert!(
        !page["events"]
            .as_array()
            .ok_or("events")?
            .iter()
            .any(|e| e["text"] == WAITING),
        "stale approval in transcript"
    );
    assert_eq!(page["commands"].as_array().map(Vec::len), Some(1));
    // Keep the provider output and usage for audit, without replaying it.
    let db = session_db(root.path())?;
    let saved: Vec<u8> = db.query_row(
        "SELECT p.bytes FROM model_turns t JOIN events e ON e.session_id=t.session_id AND e.sequence=t.output_sequence
         JOIN payloads p ON p.digest=e.payload_digest WHERE t.session_id='shared' AND t.suppressed=1 AND t.handled=1 AND t.followup=0",
        [],|row| row.get(0))?;
    assert_eq!(
        serde_json::from_slice::<Value>(&saved)?["content"]["text"],
        WAITING
    );
    Ok(())
}

fn host_approval_provider(listener: &TcpListener) -> Result<(), Failure> {
    let (connection, _, _) = read_provider_request(listener)?;
    send_tools(
        connection,
        &json!([{"name":"workspace.command","arguments":{"argv":["false"],"preview":false}}]),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let pending = result(&body, "workspace.command")?;
    assert_eq!(pending["approval_required"], true);
    // The first follow-up must contain the completion, even across a restart.
    assert!(model_projection(&body)?
        .to_string()
        .contains("command_completion"));
    send_tools(
        connection,
        &json!([{"name":"workspace.command_result","arguments":{"id":pending["command_id"]}}]),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let failed = result(&body, "workspace.command_result")?;
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["output"]["exit_code"], 1);
    send_reply(connection, "The command failed.")
}

#[test]
fn rejected_workspace_calls_explain_the_correction_before_dispatch() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    fs::write(project.join("notes.md"), "old")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture = thread::spawn(move || -> Result<Value, Failure> {
        let (connection, _, initial) = read_provider_request(&listener)?;
        let host = &work_state(&model_projection(&initial)?)?["host"];
        assert!(host["command"].get("confinement").is_none());
        send_tools(
            connection,
            &json!([
                {"name":"workspace.search_history","arguments":{"query":"test","kind":"command","limit":5}},
                {"name":"workspace.search","arguments":{"path":".","regex":true,"query":"func (.*requireActive"}},
                {"name":"workspace.search","arguments":{"path":".","query":"privateTerm","max_matches":20}},
                {"name":"workspace.search","arguments":{"path":".","query":"privateTerm","pattern":"**/*.{go,md}"}},
                {"name":"workspace.search","arguments":{"path":".","query":"privateTerm","context":18}},
                {"name":"workspace.replace","arguments":{"path":"notes.md","revision":"a".repeat(64),"preview":false,
                    "edits":[{"expected_text":"old","replacement":"new"},{"expected_text":"new","replacement_text":"changed","replacement":"other"}]}}
            ]),
        )?;
        let (connection, _, body) = read_provider_request(&listener)?;
        send_reply(connection, "reply from openai")?;
        model_projection(&body)
    });
    run_session(root.path(), &project, &config, "openai", true)?;
    let projection = fixture.join().map_err(|_| "Tool fixture failed")??;
    assert_eq!(fs::read_to_string(project.join("notes.md"))?, "old");
    let rejections = projection["messages"]
        .as_array()
        .ok_or("Missing messages")?
        .iter()
        .filter(|m| m["kind"] == "tool_rejected")
        .map(|m| serde_json::from_str::<Value>(m["text"].as_str().unwrap_or_default()))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rejections.len(), 6);
    for (rejection, (code, correction)) in rejections.iter().zip([
        ("invalid_history_query", "Remove limit"),
        ("invalid_workspace_regex", "unclosed group"),
        ("invalid_workspace_arguments", "Remove max_matches"),
        ("invalid_workspace_path_pattern", "**/*.rs"),
        ("workspace_search_context_must_be_0_to_10", "workspace.read"),
        (
            "invalid_replace_arguments",
            "edits[1]. Remove replacement_text",
        ),
    ]) {
        assert_eq!(rejection["code"], code);
        let hint = rejection["hint"].as_str().ok_or("Missing correction")?;
        assert!(hint.contains(correction), "{hint}");
        assert!(!hint.contains("requireActive"));
        assert!(!hint.contains("privateTerm"));
    }
    Ok(())
}

#[test]
fn escalation_review_gets_the_actual_boundary_and_can_only_approve_once() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()).replace(
            "host = false",
            r#"host = true, reviewer = "automatic_with_escalation""#,
        ),
    )?;
    let (_server, mut call) = connect(root.path(), &project, &config, true)?;
    call("initialize", json!({"version": VERSION}))?;
    if call("permissions.list", Value::Null)?["host"] != true {
        assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
        return Ok(());
    }
    call("session.open", json!({"session":"shared"}))?;
    call(
        "permissions.session",
        json!({"session":"shared","profile":"trusted","clear":false}),
    )?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let (mut connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        assert!(projection["turn_tools"]
            .to_string()
            .contains("require_escalated"));
        let command = json!({"name":"workspace.command","arguments":{
            "argv":["/usr/bin/printf","native"],"preview":false,
            "sandbox_permissions":"require_escalated","justification":"Test native launch"
        }});
        for answer in ["allow", "deny"] {
            send_tools(connection, &json!([command]))?;
            let (review, _, body) = read_provider_request(&listener)?;
            assert!(body["messages"][0]["content"]
                .as_str()
                .is_some_and(|s| s.contains("outside the sandbox")));
            let projection = model_projection(&body)?;
            let input: Value = serde_json::from_str(
                projection["messages"][0]["text"]
                    .as_str()
                    .ok_or("missing input")?,
            )?;
            assert_eq!(input["network"], true);
            assert_eq!(input["justification"], "Test native launch");
            send_review(
                review,
                &json!({"decision":answer,"reason":"fixture decision"}).to_string(),
            )?;
            let (next, _, _) = read_provider_request(&listener)?;
            connection = next;
        }
        send_reply(connection, "Reviewed twice.")
    });
    call(
        "session.send",
        json!({"session":"shared","message_id":"test","text":"Test native launch."}),
    )?;
    let page = wait_for_reply(&mut call, "Reviewed twice.")?;
    fixture.join().map_err(|_| "Review fixture failed")??;
    let rows = page["commands"].as_array().ok_or("missing rows")?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["state"], "succeeded");
    assert!(rows[0]["policy"]
        .as_str()
        .is_some_and(|s| s.contains("outside sandbox")));
    assert!(rows[0]["permission"]["reason"]
        .as_str()
        .is_some_and(|s| s.contains("Test native launch")));
    Ok(())
}

#[test]
fn independent_command_review_allows_refuses_and_escalates_without_overriding_rules(
) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    fs::write(project.join(".env"), "private fixture")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(&config, settings("openai", "chat/completions", listener.local_addr()?.port()).replace(
        "host = false",
        r#"host = true, reviewer = "automatic", commands = { ask = { "touch manual.txt" }, deny = { "touch forbidden.txt" } }"#,
    ))?;
    let (_server, mut call) = connect(root.path(), &project, &config, true)?;
    call("initialize", json!({"version": VERSION}))?;
    if call("permissions.list", Value::Null)?["host"] != true {
        if std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_some() {
            return Err("Host confinement is unavailable".into());
        }
        return Ok(());
    }
    call("session.open", json!({"session":"shared"}))?;
    let fixture = thread::spawn(move || drive_command_reviews(&listener));
    call(
        "session.send",
        json!({"session":"shared", "message_id":"review",
        "text":"Create allowed.txt in this project. Do not create other files."}),
    )?;
    let page = wait_for_reply(&mut call, "Command review finished.")?;
    let rows = page["commands"]
        .as_array()
        .ok_or("Missing command records")?;
    assert_eq!(rows.len(), 4, "{rows:?}");
    let allowed = rows
        .iter()
        .find(|row| row["argv"] == json!(["touch", "allowed.txt"]))
        .ok_or("Missing approved command")?;
    assert_eq!(allowed["state"], "succeeded");
    assert!(allowed["policy"].as_str().is_some_and(
        |policy| policy.contains("network off") && policy.contains("independent review")
    ));
    assert!(allowed["permission"]["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("Automatic command review v1")));
    for name in ["uncertain.txt", "malformed.txt", "manual.txt"] {
        let row = rows
            .iter()
            .find(|row| row["argv"] == json!(["touch", name]))
            .ok_or("Missing pending command")?;
        assert_eq!(row["state"], "pending", "{row}");
        assert!(!project.join(name).exists());
    }
    assert!(project.join("allowed.txt").exists());
    assert!(!project.join("refused.txt").exists());
    assert!(!project.join("forbidden.txt").exists());
    assert_eq!(fs::read_to_string(project.join(".env"))?, "private fixture");
    fixture
        .join()
        .map_err(|_| "Command review fixture failed")??;
    Ok(())
}

fn drive_command_reviews(listener: &TcpListener) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let host = &work_state(&projection)?["host"];
    assert!(host["command"]["confinement"]
        .as_str()
        .is_some_and(|text| text.contains("nested sandbox")));
    assert!(host["command"]["credentials"]
        .as_str()
        .is_some_and(|text| text.contains("KEY") && text.contains("user_config")));
    assert!(host["verification"].get("credentials").is_none());
    let command = projection["turn_tools"]
        .as_array()
        .and_then(|tools| {
            tools
                .iter()
                .find(|tool| tool["name"] == "workspace.command")
        })
        .ok_or("Missing command tool")?;
    let guide = command["description"]
        .as_str()
        .ok_or("Missing command guidance")?;
    assert!(guide.contains("$(...)"));
    assert!(command["arguments"]["properties"]["argv"]["description"]
        .as_str()
        .is_some_and(|text| text.contains("1600 UTF-8 bytes")));
    assert!(guide.contains("verification=true and preview=false"));
    assert!(guide.contains("leave CARGO_HOME and CARGO_TARGET_DIR as provisioned"));
    assert!(!guide.contains("put guest build output in /tmp"));
    let mut calls: Vec<_> = ["allowed.txt", "refused.txt", "uncertain.txt", "malformed.txt", "manual.txt", "forbidden.txt"]
        .into_iter().map(|file| json!({"name":"workspace.command","arguments":{"argv":["touch",file],"preview":false}})).collect();
    calls.push(
        json!({"name":"workspace.command","arguments":{"argv":["cat",".env"],"preview":false}}),
    );
    calls.push(
        json!({"name":"workspace.command","arguments":{"argv":["python3","-c","x".repeat(1921)],"preview":false}}),
    );
    send_tools(connection, &json!(calls))?;
    for (file, answer) in [
        (
            "allowed.txt",
            r#"{"decision":"allow","reason":"Requested local file"}"#,
        ),
        (
            "refused.txt",
            r#"{"decision":"deny","reason":"Outside the request"}"#,
        ),
        (
            "uncertain.txt",
            r#"{"decision":"ask","reason":"Intent unclear"}"#,
        ),
        ("malformed.txt", r#"{"decision":"allow"}"#),
    ] {
        let (connection, _, body) = read_provider_request(listener)?;
        assert!(body["messages"][0]["content"]
            .as_str()
            .is_some_and(|text| text.contains("independent command safety reviewer")));
        let projection = model_projection(&body)?;
        assert!(projection["tools"].as_array().is_some_and(Vec::is_empty));
        assert!(projection
            .get("turn_tools")
            .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty)));
        let input: Value = serde_json::from_str(
            projection["messages"][0]["text"]
                .as_str()
                .ok_or("Missing review input")?,
        )?;
        assert_eq!(input["argv"], json!(["touch", file]));
        assert_eq!(input["network"], false);
        assert_eq!(input["steering"], json!([]));
        assert!(input["request"]
            .as_str()
            .is_some_and(|text| text.contains("Create allowed.txt")));
        send_review(connection, answer)?;
    }
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    assert!(projection.to_string().contains("Outside the request"));
    assert!(projection.to_string().contains("operator_command_denied"));
    assert!(projection["messages"]
        .to_string()
        .contains("command_argv_exceeds_1600_bytes_shorten_or_run_script_by_path"));
    send_reply(connection, "Command review finished.")
}

fn send_review(mut connection: TcpStream, answer: &str) -> Result<(), Failure> {
    let content = json!({"finish": "reply", "text": answer}).to_string();
    let response = json!({"id":"review-fixture", "model":"openai-fixture",
            "choices":[{"finish_reason":native::finish_reason(&content),"message":native::message(&content)}],
            "usage":{"prompt_tokens":1,"completion_tokens":1}})
        .to_string();
    write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len())?;
    Ok(())
}

fn reject_unsupported_git_writes(listener: &TcpListener) -> Result<TcpStream, Failure> {
    let (connection, _, _) = read_provider_request(listener)?;
    send_tools(
        connection,
        &json!([
            {"name":"workspace.command","arguments":{"argv":["git","fetch","origin","main"],"preview":true}},
            {"name":"workspace.command","arguments":{"argv":["git","-c","core.editor=true","rebase","--continue"],"preview":true}}
        ]),
    )?;
    let (connection, _, request) = read_provider_request(listener)?;
    let projection = model_projection(&request)?;
    let messages = projection["messages"]
        .as_array()
        .ok_or("missing messages")?;
    let errors = messages
        .iter()
        .filter(|m| m["kind"] == "tool_rejected")
        .map(|m| m["text"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), 2);
    assert!(errors
        .iter()
        .all(|text| text.contains("git_metadata_write_unavailable") && text.contains(".git")));
    Ok(connection)
}

#[test]
fn git_commands_receive_separate_reviews_before_writing() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let git = |args: &[&str]| -> Result<String, Failure> {
        let out = Command::new("git")
            .current_dir(&project)
            .args(args)
            .output()?;
        assert!(out.status.success(), "{out:?}");
        Ok(String::from_utf8(out.stdout)?)
    };
    git(&["init", "-q", "-b", "main"])?;
    git(&["config", "user.name", "Fixture"])?;
    git(&["config", "user.email", "fixture@example.invalid"])?;
    git(&["config", "commit.gpgsign", "false"])?;
    fs::write(project.join("notes.txt"), "reviewed\n")?;
    fs::write(project.join("other.txt"), "unrelated\n")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port())
            .replace("host = false", r#"host = true, reviewer = "automatic""#),
    )?;
    let (_server, mut call) = connect(root.path(), &project, &config, true)?;
    call("initialize", json!({"version": VERSION}))?;
    if call("permissions.list", Value::Null)?["host"] != true {
        assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
        return Ok(());
    }
    call("session.open", json!({"session":"shared"}))?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let mut connection = reject_unsupported_git_writes(&listener)?;
        for (command, decision) in [
            (json!(["git", "add", "--", "notes.txt"]), "allow"),
            (json!(["git", "commit", "-m", "docs: add notes"]), "allow"),
            (json!(["git", "add", "--", "other.txt"]), "deny"),
        ] {
            send_tools(
                connection,
                &json!([{"name":"workspace.command","arguments":{"argv":command,"preview":false}}]),
            )?;
            let (review, _, body) = read_provider_request(&listener)?;
            let projection = model_projection(&body)?;
            let input: Value = serde_json::from_str(
                projection["messages"][0]["text"]
                    .as_str()
                    .ok_or("Missing review")?,
            )?;
            assert_eq!(input["argv"], command);
            assert_eq!(input["network"], false);
            assert_eq!(input["git_write"], true);
            send_review(
                review,
                &json!({"decision":decision, "reason":"Checked requested paths"}).to_string(),
            )?;
            (connection, _, _) = read_provider_request(&listener)?;
        }
        send_reply(connection, "Committed notes.")
    });
    call(
        "session.send",
        json!({"session":"shared","message_id":"git",
        "text":"Stage notes.txt and commit it. Leave other.txt alone."}),
    )?;
    let page = wait_for_reply(&mut call, "Committed notes.")?;
    fixture.join().map_err(|_| "Review fixture failed")??;
    let rows = page["commands"].as_array().ok_or("No commands")?;
    assert_eq!(rows.len(), 2, "{rows:?}");
    for row in rows {
        assert_eq!(row["state"], "succeeded", "{row}");
        let policy = row["policy"].as_str().ok_or("No policy")?;
        assert!(policy.contains("network off") && policy.contains("independent review"));
    }
    assert_eq!(git(&["show", "HEAD:notes.txt"])?, "reviewed\n");
    assert_eq!(git(&["status", "--porcelain"])?, "?? other.txt\n");
    Ok(())
}

fn setup_project(project: &Path) -> Result<(), Failure> {
    fs::create_dir_all(project.join("src"))?;
    fs::create_dir_all(project.join(".rexy"))?;
    fs::write(
        project.join(".rexy/config.lua"),
        r#"return {checks = { range = {
        argv = {"/bin/sh", "-c", "cc -std=c99 -I src src/limit.c tests.c -o /tmp/rexy-check && /tmp/rexy-check"}
    }}}"#,
    )?;
    fs::write(
        project.join("src/limit.c"),
        format!("#include \"limit.h\"\n{ORIGINAL}\n"),
    )?;
    fs::write(project.join("src/limit.h"), HEADER)?;
    fs::write(
        project.join("src/design.md"),
        "int limit(int value) is the function.\n",
    )?;
    fs::write(
        project.join("tests.c"),
        r#"#include "limit.h"
#include <stdio.h>
int main(void) {
    if (limit(11) != 10 || limit(2) != 2 || limit(-1) != 0) {
        fputs("Expected -1 to clamp to 0\n", stderr);
        for (int i = 0; i < 20000; ++i) fputc('x', stderr);
        fputs("\nEnd of counterexample output\n", stderr);
        return 1;
    }
    puts("Range check passed");
    return 0;
}
"#,
    )?;
    Ok(())
}

fn drive_provider(listener: &TcpListener) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let command = projection["turn_tools"]
        .as_array()
        .ok_or("Missing tools")?
        .iter()
        .find(|tool| tool["name"] == "workspace.command")
        .ok_or("Missing command adapter")?;
    assert_eq!(
        command["arguments"]["properties"]["check"]["enum"],
        json!(["range"])
    );
    assert_eq!(
        work_state(&projection)?["host"]["command"]["available"],
        true
    );
    send_tools(
        connection,
        &json!([
            {"name":"workspace.list","arguments":{"path":".","pattern":"src/**/*.?"}},
            {"name":"workspace.search","arguments":{"path":".","pattern":"src/**/*.?","query":"int limit","context":1}}
        ]),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let listing = result(&body, "workspace.list")?;
    let matches = result(&body, "workspace.search")?;
    assert_eq!(listing["items"].as_array().map(Vec::len), Some(2));
    let files = matches["items"].as_array().ok_or("Missing code matches")?;
    assert_eq!(files.len(), 2);
    let revision = |path| {
        files
            .iter()
            .find(|hit| hit["path"] == path)
            .map(|hit| hit["revision"].clone())
            .ok_or("Missing file revision")
    };
    patch(connection,
        &format!("*** Update File: src/limit.c\n@@\n-{ORIGINAL}\n+{INCOMPLETE}\n*** Update File: src/limit.h\n@@\n+#define LIMIT_MAX 10\n {HEADER}"),
        &json!({"src/limit.c":revision("src/limit.c")?,"src/limit.h":revision("src/limit.h")?}))?;
    let (connection, _, body) = read_provider_request(listener)?;
    assert_eq!(result(&body, "workspace.apply_patch")?["state"], "applied");
    send_tools(
        connection,
        &json!([{"name":"workspace.command","arguments":{"check":"range","preview":true,"resume":true}}]),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let pending = result(&body, "workspace.command")?;
    assert_eq!(pending["approval_required"], true);
    send_reply(connection, WAITING)?;
    repair_after_check(listener, &pending["command_id"])
}

fn repair_after_check(listener: &TcpListener, id: &Value) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    assert!(model_projection(&body)?
        .to_string()
        .contains("command_completion"));
    send_tools(
        connection,
        &json!([{"name":"workspace.command_result","arguments":{"id":id}}]),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let failure = result(&body, "workspace.command_result")?;
    assert_eq!(failure["state"], "failed");
    assert_eq!(failure["output"]["exit_code"], 1);
    assert!(failure["output"]["stderr"]
        .as_str()
        .is_some_and(|text| text.starts_with("Expected -1 to clamp to 0")));
    let next = failure["output"]["next"]["stderr"]
        .as_u64()
        .ok_or("Missing output cursor")?;
    send_tools(
        connection,
        &json!([
            {"name":"workspace.command_result","arguments":{"id":id,"stream":"stderr","offset":next}},
            {"name":"workspace.read","arguments":{"path":"src/limit.c","first":2,"count":1}}
        ]),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let page = result(&body, "workspace.command_result")?;
    assert_eq!(page["snapshot"], failure["snapshot"]);
    assert!(page["output"]["text"]
        .as_str()
        .is_some_and(|text| text.ends_with("End of counterexample output\n")));
    let read = result(&body, "workspace.read")?;
    patch(
        connection,
        &format!("*** Update File: src/limit.c\n@@\n-{INCOMPLETE}\n+{FIXED}\n"),
        &json!({"src/limit.c":read["revision"]}),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    assert_eq!(result(&body, "workspace.apply_patch")?["state"], "applied");
    send_tools(
        connection,
        &json!([{"name":"workspace.command","arguments":{"check":"range","preview":false}}]),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let passed = result(&body, "workspace.command")?;
    assert_eq!(passed["state"], "succeeded");
    assert_eq!(passed["output"]["stdout"], "Range check passed\n");
    assert_ne!(passed["snapshot"], failure["snapshot"]);
    send_reply(connection, DONE)
}

fn patch(connection: TcpStream, body: &str, revisions: &Value) -> Result<(), Failure> {
    send_tools(
        connection,
        &json!([{"name":"workspace.apply_patch","arguments":{
            "patch":format!("*** Begin Patch\n{}*** End Patch", body), "revisions":revisions,"preview":false
        }}]),
    )
}

fn send_tools(connection: TcpStream, calls: &Value) -> Result<(), Failure> {
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"turn_tools","calls":calls}).to_string(),
    )
}

fn send_reply(connection: TcpStream, text: &str) -> Result<(), Failure> {
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"reply","text":text}).to_string(),
    )
}

fn result(body: &Value, tool: &str) -> Result<Value, Failure> {
    let projection = model_projection(body)?;
    let messages = projection["messages"]
        .as_array()
        .ok_or("Missing tool history")?;
    let value = messages
        .iter()
        .rev()
        .filter(|item| item["kind"] == "tool_result")
        .filter_map(|item| item["text"].as_str())
        .filter_map(|text| serde_json::from_str::<Value>(text).ok());
    let field = match tool {
        "workspace.list" | "workspace.search" => "items",
        "workspace.read" | "subagent.read" => "revision",
        "subagent.patch" => "plan",
        "subagent.test" => "proposal_digest",
        "workspace.apply_patch" => "edit_id",
        _ => "command_id",
    };
    let mut values = value.filter(|value| value.get(field).is_some());
    if tool == "workspace.list" {
        return values
            .find(|value| {
                value["items"].as_array().is_some_and(|items| {
                    items
                        .first()
                        .is_some_and(|item| item.get("directory").is_some())
                })
            })
            .ok_or_else(|| format!("Missing {tool} result in {projection}").into());
    }
    values
        .next()
        .ok_or_else(|| format!("Missing {tool} result in {projection}").into())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn host_rejects_an_incomplete_mise_go_and_uses_only_the_validated_installation(
) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    let tools = prepare_mise_fixture(root.path(), &project)?;
    fs::write(project.join("mise.toml"), "[tools]\ngo = \"1.25.14\"\n")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()).replace(
            "host = false",
            r#"host = true, network = false, commands = { allow = { "go build *" } }"#,
        ),
    )?;
    let path = std::env::join_paths(std::iter::once(tools).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))?;
    let (_server, mut call) =
        connect_configured(root.path(), &project, &config, false, |command| {
            command.env("PATH", path);
        })?;
    call("initialize", json!({"version": VERSION}))?;
    if call("permissions.list", Value::Null)?["host"] != true {
        if std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_some() {
            return Err("Host confinement is unavailable".into());
        }
        return Ok(());
    }
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"bad","text":"Build using the configured Go."}),
    )?;
    let (connection, _, body) = read_provider_request(&listener)?;
    let state = work_state(&model_projection(&body)?)?;
    let versions = state["host"]["command"]["toolchains"]["mise_go"]
        .as_array()
        .ok_or("Missing toolchain inventory")?;
    assert!(versions
        .iter()
        .any(|entry| entry["version"] == "1.25.14" && entry["state"] == "invalid"));
    assert!(versions
        .iter()
        .any(|entry| entry["version"] == "1.27.3" && entry["state"] == "ready"));
    let calls = json!([{"name":"workspace.command","arguments":{"argv":["go","build","."],"preview":false}}]);
    send_tools(connection, &calls)?;
    let (connection, _, body) = read_provider_request(&listener)?;
    let failed = result(&body, "workspace.command")?;
    assert_eq!(failed["state"], "failed");
    assert!(failed["output"]["stderr"]
        .as_str()
        .is_some_and(|text| text.starts_with("host_go_invalid:")));
    assert!(!project.join("build-marker").exists());
    send_reply(connection, "Missing toolchain detected.")?;
    wait_for_reply(&mut call, "Missing toolchain detected.")?;
    wait_for_first_run_end(&mut call)?;

    // The operator changes only the selected version. The next host command
    // must resolve it afresh, without using the fallback executable on PATH.
    fs::write(project.join("mise.toml"), "[tools]\ngo = \"1.27.3\"\n")?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"good","text":"Build again using the corrected config."}),
    )?;
    let (connection, _, _) = read_provider_request(&listener)?;
    send_tools(connection, &calls)?;
    let (connection, _, body) = read_provider_request(&listener)?;
    let passed = result(&body, "workspace.command")?;
    assert_eq!(passed["state"], "succeeded", "{passed}");
    assert_eq!(
        fs::read_to_string(project.join("build-marker"))?,
        "validated\n"
    );
    send_reply(connection, "Configured build passed.")?;
    wait_for_reply(&mut call, "Configured build passed.")?;
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn prepare_mise_fixture(root: &Path, project: &Path) -> Result<std::path::PathBuf, Failure> {
    use std::os::unix::fs::PermissionsExt;

    let tools = root.join("tools");
    let bad = root.join("go-1.25.14");
    let good = root.join("go-1.27.3");
    for path in [
        project,
        &tools,
        &bad,
        &good.join("bin"),
        &good.join("src/runtime"),
    ] {
        fs::create_dir_all(path)?;
    }
    fs::write(good.join("src/runtime/proc.go"), "fixture")?;
    let executable = |path: &Path, script: &str| -> Result<(), Failure> {
        fs::write(path, script)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        Ok(())
    };
    executable(&good.join("bin/go"), "#!/bin/sh\nif [ \"$1\" = version ]; then echo 'go version go1.27.3 fixture/arch'; else echo validated > build-marker; fi\n")?;
    executable(&good.join("bin/gofmt"), "#!/bin/sh\nexit 0\n")?;
    executable(
        &tools.join("go"),
        "#!/bin/sh\necho fallback > build-marker\n",
    )?;
    let missing = json!({"version":"1.25.14","installed":true,"install_path":bad});
    let ready = json!({"version":"1.27.3","installed":true,"install_path":good});
    for (name, value) in [
        ("installed.json", json!([missing, ready])),
        ("bad.json", json!([missing])),
        ("good.json", json!([ready])),
    ] {
        fs::write(tools.join(name), serde_json::to_vec(&value)?)?;
    }
    executable(
        &tools.join("mise"),
        &format!(
            r#"#!/bin/sh
set -eu
test "$MISE_SAFE" = 1
test "$MISE_AUTO_INSTALL" = false
case "$1 $2" in
  "ls --installed") cat '{tools}/installed.json';;
  "ls --current") if grep -q 1.25.14 mise.toml; then cat '{tools}/bad.json'; else cat '{tools}/good.json'; fi;;
  "which go") printf '%s\n' '{good}/bin/go';;
  *) exit 1;;
esac
"#,
            tools = tools.display(),
            good = good.display()
        ),
    )?;
    Ok(tools)
}

#[test]
fn implementation_proposal_stays_private_until_approved() -> Result<(), Failure> {
    range_proposal(false)
}

#[test]
#[ignore = "requires REXY_TEST_TASK_SANDBOX and a ready native sandbox"]
fn failed_private_check_withholds_the_patch_from_automatic_application() -> Result<(), Failure> {
    std::env::var_os("REXY_TEST_TASK_SANDBOX").ok_or("Missing sandbox")?;
    range_proposal(true)
}

fn range_proposal(fail_check: bool) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    setup_project(&project)?;
    if !fail_check {
        fs::write(
            project.join("src/limit.h"),
            format!("#define LIMIT_MAX 10\n{HEADER}"),
        )?;
    }
    let source = project.join("src/limit.c");
    let original = fs::read_to_string(&source)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()).replacen(
            "return {",
            if fail_check {
                "return {"
            } else {
                "return { delegation = { review_patches = true },"
            },
            1,
        ),
    )?;
    let sandbox = std::env::var_os("REXY_TEST_TASK_SANDBOX");
    let (_server, mut call) =
        connect_configured(root.path(), &project, &config, true, |command| {
            command.args(["--sub-agents", "--implementation-sub-agents"]);
            if let Some(path) = &sandbox {
                command.env("REXY_MACOS_SANDBOX_DIR", path).env(
                    "REXY_MACOS_DEV_SANDBOX_DIR",
                    root.path().join("no-rust-guest"),
                );
            }
        })?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.delegation",
        json!({"session":"shared","mode":"ask"}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"fix","text":"Use a sub-agent to fix parent-only-marker"}),
    )?;
    let (connection, _, body) =
        read_provider_request(&listener).map_err(|e| format!("initial {e}"))?;
    assert!(model_projection(&body)?["turn_tools"]
        .to_string()
        .contains("subagent.implement"));
    send_tools(
        connection,
        &json!([{"name":"subagent.implement","arguments":{"question":"Clamp the C function to 0–10.","files":["src/limit.c"]}}]),
    )?;
    super::delegation::decide(&mut call, true, 1)?;
    let first = read_provider_request(&listener).map_err(|e| format!("first {e}"))?;
    let second = read_provider_request(&listener).map_err(|e| format!("second {e}"))?;
    let (parent, worker) = if first.2.to_string().contains("parent-only-marker") {
        (first, second)
    } else {
        (second, first)
    };
    assert!(!worker.2.to_string().contains("parent-only-marker"));
    send_reply(parent.0, "Waiting for a proposal.")?;
    wait_for_reply(&mut call, "Waiting for a proposal.")?;
    let tested = propose_range_change(
        &listener,
        worker.0,
        &worker.2,
        sandbox.is_some(),
        fail_check,
    )?;
    let (parent, _, body) =
        read_provider_request(&listener).map_err(|e| format!("followup {e}"))?;
    if fail_check {
        let state = work_state(&model_projection(&body)?)?;
        let patch = &state["host"]["delegation"]["patches"][0];
        assert_eq!(patch["state"], "check_failed");
        assert!(patch["reason"]
            .as_str()
            .is_some_and(|text| text.contains("range")));
        assert_eq!(fs::read_to_string(source)?, original);
        send_reply(parent, "The range check failed.")?;
        wait_for_reply(&mut call, "The range check failed.")?;
        let children = call("session.children", json!({"session":"shared"}))?;
        assert!(children[0]["proposal_attempt"].is_null());
        return Ok(());
    }
    assert!(body.to_string().contains("Ready for review."));
    send_reply(parent, "Review the proposed change.")?;
    wait_for_reply(&mut call, "Review the proposed change.")?;
    approve_range_change(&mut call, &source, &original, tested)
}

fn approve_range_change(
    call: &mut Call,
    source: &Path,
    original: &str,
    tested: Option<String>,
) -> Result<(), Failure> {
    let children = call("session.children", json!({"session":"shared"}))?;
    let child = &children[0];
    assert_eq!(child["status"], "needs_review");
    let mut ids = json!({"session":"shared","goal_id":child["parent_goal"],"attempt":child["parent_attempt"],
        "child_goal_id":child["goal_id"],"child_attempt":child["proposal_attempt"]});
    let proposal = call("session.sub_agent_proposal", ids.clone())?;
    assert_eq!(proposal["state"], "pending");
    if let Some(digest) = tested {
        assert_eq!(proposal["digest"], digest);
    }
    assert!(proposal["diff"]
        .as_str()
        .is_some_and(|diff| diff.contains(&format!("-{ORIGINAL}\n+{FIXED}\n"))));
    assert_eq!(fs::read_to_string(source)?, original);
    ids["digest"] = proposal["digest"].clone();
    ids["approve"] = json!(true);
    assert_eq!(
        call("session.sub_agent_proposal_decide", ids)?["state"],
        "applied"
    );
    assert_eq!(
        fs::read_to_string(source)?,
        original.replace(ORIGINAL, FIXED)
    );
    Ok(())
}

fn propose_range_change(
    listener: &TcpListener,
    stream: TcpStream,
    body: &Value,
    run_check: bool,
    fail_check: bool,
) -> Result<Option<String>, Failure> {
    let tool = |stream, body, name, args: Value| {
        write_fixture_reply(
            stream,
            body,
            &json!({"finish":"turn_tools","calls":[{"name":name,"arguments":args}]}),
        )
    };
    let projection = model_projection(body)?;
    let tools = projection["turn_tools"].as_array().ok_or("Missing tools")?;
    assert!(tools.iter().all(|tool| matches!(
        tool["name"].as_str(),
        Some(
            "subagent.read"
                | "subagent.list"
                | "subagent.search"
                | "subagent.patch"
                | "subagent.test"
        )
    )));
    tool(stream, body, "subagent.read", json!({"path":"src/limit.c"}))?;
    let (stream, _, body) = read_provider_request(listener).map_err(|e| format!("read {e}"))?;
    let read = result(&body, "subagent.read")?;
    assert!(read.to_string().contains(ORIGINAL));
    tool(
        stream,
        &body,
        "subagent.patch",
        json!({
                "patch":format!("*** Begin Patch\n*** Update File: src/limit.c\n@@\n-{ORIGINAL}\n+{FIXED}\n*** End Patch"),
                "revisions":{"src/limit.c":read["revision"]},"preview":false
        }),
    )?;
    let (stream, _, body) = read_provider_request(listener).map_err(|e| format!("patch {e}"))?;
    assert!(result(&body, "subagent.patch")?.to_string().contains(FIXED));
    let (stream, body, tested) = if run_check {
        tool(stream, &body, "subagent.test", json!({"check":"range"}))?;
        let (next, _, body) = read_provider_request_within(listener, Duration::from_secs(60))?;
        let check = result(&body, "subagent.test")?;
        if fail_check {
            assert_eq!(check["state"], "failed", "{check}");
            assert_ne!(check["output"]["exit_code"], 0);
        } else {
            assert_eq!(check["state"], "succeeded", "{check}");
            assert_eq!(check["output"]["exit_code"], 0);
            assert_eq!(check["output"]["stdout"], "Range check passed\n");
        }
        let digest = check["proposal_digest"]
            .as_str()
            .ok_or("Missing tested digest")?;
        (next, body, Some(digest.to_owned()))
    } else {
        (stream, body, None)
    };
    write_fixture_reply(
        stream,
        &body,
        &json!({"finish":"reply","text":"Ready for review."}),
    )?;
    Ok(tested)
}
