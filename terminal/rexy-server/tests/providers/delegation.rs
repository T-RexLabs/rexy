use super::*;

pub(super) fn decide(call: &mut Call, approve: bool, count: usize) -> Result<(), Failure> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let page = call("session.events", json!({"session":"shared","after":0}))?;
        let access = &page["access"];
        if let Some(id) = access["id"].as_str() {
            assert_eq!(
                access["assignments"]
                    .as_array()
                    .ok_or("Missing tasks")?
                    .len(),
                count
            );
            assert_eq!(
                call("session.children", json!({"session":"shared"}))?,
                json!([])
            );
            call(
                "access.decide",
                json!({"session":"shared","id":id,"approve":approve}),
            )?;
            return Ok(());
        }
        assert!(Instant::now() < deadline, "No delegation review: {page}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn plan() -> Value {
    json!({"finish":"work","progress":{
    "objective":"Build the application","next_step":"Integrate the results",
    "intent":{"profile":"new_application","steps":["Define the API","Implement storage","Test the app"],
        "acceptance":["The application stores records"]}},
    "calls":[
        {"name":"subagent.spawn","arguments":{"question":"Design an API","benefit":"Independent API review during implementation"}},
        {"name":"subagent.spawn","arguments":{"question":"Check storage constraints","benefit":"Review storage separately"}}
    ]})
}

fn propose(
    call: &mut Call,
    listener: &TcpListener,
    id: &str,
    text: &str,
    proposal: &Value,
) -> Result<(), Failure> {
    call(
        "session.send",
        json!({"session":"shared","message_id":id,"text":text}),
    )?;
    let first = read_provider_request(listener)?;
    let (socket, _, body) = if text.starts_with("Use sub-agents") {
        first
    } else {
        let model = model_projection(&first.2)?;
        assert!(!model["turn_tools"].to_string().contains("subagent.spawn"));
        let policy = &work_state(&model)?["host"]["delegation"];
        if policy["mode"] == "auto" || policy["mode"] == "ask" {
            assert!(
                policy["guidance"]
                    .as_str()
                    .is_some_and(|text| text.contains("update_plan")),
                "{policy}"
            );
        }
        let mut planning = plan();
        planning["calls"] = json!([{"name":"workspace.list","arguments":{"path":"."}}]);
        write_openai_stream(first.0, "openai-fixture", &planning.to_string())?;
        read_provider_request(listener)?
    };
    let tools = model_projection(&body)?["turn_tools"].to_string();
    assert!(
        tools.contains("subagent.spawn") && tools.contains("subagent.implement"),
        "{tools}"
    );
    write_openai_stream(socket, "openai-fixture", &proposal.to_string())
}

#[test]
fn ordinary_session_delegates_automatically_after_planning() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    assert_eq!(
        call("session.delegation", json!({"session":"shared"}))?["mode"],
        "auto"
    );
    propose(
        &mut call,
        &listener,
        "parallel",
        "Build the frontend and backend in parallel",
        &plan(),
    )?;
    let mut requests = Vec::new();
    for _ in 0..3 {
        requests.push(read_provider_request(&listener)?);
    }
    let page = call("session.events", json!({"session":"shared","after":0}))?;
    assert!(page.get("access").is_none_or(Value::is_null));
    let active = page["child_reviews"].as_array().ok_or("Missing activity")?;
    assert_eq!(active.len(), 2);
    assert!(active.iter().all(|row| row["running"] == true));
    assert_eq!(
        call("session.children", json!({"session":"shared"}))?
            .as_array()
            .ok_or("Missing children")?
            .len(),
        2
    );
    Ok(())
}

#[test]
fn off_hides_delegation_even_after_a_direct_request_and_plan() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    call(
        "session.delegation",
        json!({"session":"shared","mode":"off"}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"disabled","text":"Use sub-agents to build a record manager"}),
    )?;
    let mut planning = plan();
    planning["calls"] = json!([{"name":"workspace.list","arguments":{"path":"."}}]);
    for reply in [planning.to_string(), "Working alone.".to_owned()] {
        let (socket, _, body) = read_provider_request(&listener)?;
        let model = model_projection(&body)?;
        assert!(!model["turn_tools"].to_string().contains("subagent."));
        assert_eq!(work_state(&model)?["host"]["delegation"]["mode"], "off");
        write_openai_stream(socket, "openai-fixture", &reply)?;
    }
    wait_for_reply(&mut call, "Working alone.")?;
    assert_eq!(
        call("session.children", json!({"session":"shared"}))?,
        json!([])
    );
    Ok(())
}

#[test]
fn changing_delegation_during_an_active_turn_explains_how_to_retry() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"late","text":"Use sub-agents to design a record manager"}),
    )?;
    let (socket, _, body) = read_provider_request(&listener)?;
    assert!(model_projection(&body)?["turn_tools"]
        .to_string()
        .contains("subagent.spawn"));
    let error = call(
        "session.delegation",
        json!({"session":"shared","mode":"off"}),
    )
    .err()
    .ok_or("Unexpected change during an active turn")?;
    assert!(
        error.to_string().contains("Finish or pause this turn"),
        "{error}"
    );
    assert_eq!(
        call("session.delegation", json!({"session":"shared"}))?["mode"],
        "auto"
    );
    write_openai_stream(socket, "openai-fixture", "Working alone.")?;
    wait_for_reply(&mut call, "Working alone.")?;
    assert_eq!(
        call("session.children", json!({"session":"shared"}))?,
        json!([])
    );
    Ok(())
}

#[test]
fn ask_declines_the_group_once_and_rejects_repeated_calls() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    assert_eq!(
        call(
            "session.delegation",
            json!({"session":"shared","mode":"ask"})
        )?["mode"],
        "ask"
    );
    propose(
        &mut call,
        &listener,
        "build",
        "Build a record manager",
        &plan(),
    )?;
    decide(&mut call, false, 2)?;
    let (socket, _, body) = read_provider_request(&listener)?;
    assert!(
        body.to_string()
            .contains("delegation_declined_continue_alone"),
        "{body}"
    );
    write_openai_stream(socket, "openai-fixture", &plan().to_string())?;
    let (socket, _, body) = read_provider_request(&listener)?;
    assert!(body.to_string().contains("delegation_limit_continue_alone"));
    write_openai_stream(socket, "openai-fixture", "I will continue alone.")?;
    wait_for_reply(&mut call, "I will continue alone.")?;
    assert_eq!(
        call("session.children", json!({"session":"shared"}))?,
        json!([])
    );
    Ok(())
}

#[test]
fn automatic_and_manual_modes_reject_unrequested_trivial_delegation() -> Result<(), Failure> {
    for mode in ["ask", "manual", "auto"] {
        let (_root, listener, _server, mut call) = session_fixture()?;
        call(
            "session.delegation",
            json!({"session":"shared","mode":mode}),
        )?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"small","text":"How do I use sub-agents?"}),
        )?;
        let (socket, _, body) = read_provider_request(&listener)?;
        assert!(
            !model_projection(&body)?["turn_tools"]
                .to_string()
                .contains("subagent."),
            "{mode}"
        );
        write_openai_stream(socket, "openai-fixture", "Use a direct request.")?;
        wait_for_reply(&mut call, "Use a direct request.")?;
        assert_eq!(
            call("session.children", json!({"session":"shared"}))?,
            json!([])
        );
    }
    Ok(())
}

#[test]
fn independent_tasks_start_together_only_after_authorization() -> Result<(), Failure> {
    for mode in ["ask", "manual", "auto"] {
        let (_root, listener, _server, mut call) = session_fixture()?;
        call(
            "session.delegation",
            json!({"session":"shared","mode":mode}),
        )?;
        let prompt = if mode == "manual" {
            "Use sub-agents to build a record manager"
        } else {
            "Build a record manager"
        };
        propose(&mut call, &listener, "build", prompt, &plan())?;
        if mode == "ask" {
            decide(&mut call, true, 2)?;
        }
        let mut requests = Vec::new();
        for _ in 0..3 {
            requests.push(read_provider_request(&listener)?);
        }
        let children = call("session.children", json!({"session":"shared"}))?;
        assert_eq!(children.as_array().ok_or("Missing children")?.len(), 2);
        for child in children.as_array().ok_or("Missing children")? {
            assert_eq!(child["status"], "running");
        }
        assert_eq!(
            requests
                .iter()
                .filter(|(_, _, body)| body.to_string().contains("child_goal_id"))
                .count(),
            1
        );
    }
    Ok(())
}

#[test]
fn one_turn_waits_for_both_delegated_reports() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    propose(
        &mut call,
        &listener,
        "pair",
        "Use sub-agents to build a record manager",
        &plan(),
    )?;
    let mut children = Vec::new();
    let mut parent = None;
    for _ in 0..3 {
        let (socket, _, body) = read_provider_request(&listener)?;
        if body.to_string().contains("child_goal_id") {
            parent = Some((socket, body));
        } else {
            children.push((socket, body));
        }
    }
    let (socket, body) = parent.ok_or("Missing parent request")?;
    let tasks = call("session.children", json!({"session":"shared"}))?;
    let waits: Vec<_> = tasks.as_array().ok_or("Missing tasks")?.iter().map(|task| {
        json!({"name":"subagent.wait","arguments":{"sub_agent_goal_id":task["goal_id"]}})
    }).collect();
    assert_eq!(waits.len(), 2);
    assert_eq!(children.len(), 2);
    write_fixture_reply(socket, &body, &json!({"finish":"turn_tools","calls":waits}))?;

    let reports = ["First independent report.", "Second independent report."];
    for (index, (worker, request)) in children.into_iter().enumerate() {
        wait_for_suspensions(&mut call, "subagent_wait", index + 1)?;
        write_fixture_reply(
            worker,
            &request,
            &json!({"finish":"reply","text":reports[index]}),
        )?;
    }
    let (parent, _, body) = read_provider_request(&listener)?;
    let input = model_projection(&body)?.to_string();
    assert!(!input.contains("sub_agent_wait_unavailable"), "{input}");
    for report in reports {
        assert!(input.contains(report), "{input}");
    }
    write_openai_stream(parent, "openai-fixture", "Both reports received.")?;
    wait_for_reply(&mut call, "Both reports received.")?;
    Ok(())
}

#[test]
fn conflicting_implementation_scopes_cannot_dispatch() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    let mut proposal = plan();
    for call in proposal["calls"].as_array_mut().ok_or("Missing calls")? {
        call["name"] = json!("subagent.implement");
        call["arguments"]["files"] = json!(["src/main.rs"]);
    }
    propose(
        &mut call,
        &listener,
        "conflict",
        "Build a record manager",
        &proposal,
    )?;
    let (socket, _, body) = read_provider_request(&listener)?;
    assert!(body.to_string().contains("delegation_overlapping_files"));
    write_openai_stream(socket, "openai-fixture", "I will implement this myself.")?;
    wait_for_reply(&mut call, "I will implement this myself.")?;
    assert_eq!(
        call("session.children", json!({"session":"shared"}))?,
        json!([])
    );
    Ok(())
}

#[test]
fn manual_requires_an_instruction_even_with_a_plan() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    call(
        "session.delegation",
        json!({"session":"shared","mode":"manual"}),
    )?;
    propose(
        &mut call,
        &listener,
        "build",
        "Build a record manager",
        &plan(),
    )?;
    let (socket, _, body) = read_provider_request(&listener)?;
    assert!(body
        .to_string()
        .contains("delegation_manual_continue_alone"));
    write_openai_stream(socket, "openai-fixture", "I will work alone.")?;
    wait_for_reply(&mut call, "I will work alone.")?;
    assert_eq!(
        call("session.children", json!({"session":"shared"}))?,
        json!([])
    );
    Ok(())
}

#[test]
fn repeated_steps_do_not_offer_automatic_delegation() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    call(
        "session.delegation",
        json!({"session":"shared","mode":"auto"}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"repeat","text":"Rename a record"}),
    )?;
    let (socket, _, _) = read_provider_request(&listener)?;
    let mut planning = plan();
    planning["progress"]["intent"]["steps"] = json!(["Rename a record", "rename a record"]);
    planning["calls"] = json!([{"name":"workspace.list","arguments":{"path":"."}}]);
    write_openai_stream(socket, "openai-fixture", &planning.to_string())?;
    let (socket, _, body) = read_provider_request(&listener)?;
    assert!(!model_projection(&body)?["turn_tools"]
        .to_string()
        .contains("subagent."));
    write_openai_stream(socket, "openai-fixture", "I will work alone.")?;
    wait_for_reply(&mut call, "I will work alone.")?;
    Ok(())
}

#[test]
fn auto_rejects_the_whole_group_if_one_assignment_has_no_benefit() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = session_fixture()?;
    call(
        "session.delegation",
        json!({"session":"shared","mode":"auto"}),
    )?;
    let mut proposal = plan();
    proposal["calls"][1]["arguments"]["benefit"] = json!(" ");
    propose(
        &mut call,
        &listener,
        "benefit",
        "Build a record manager",
        &proposal,
    )?;
    let (socket, _, body) = read_provider_request(&listener)?;
    assert!(body
        .to_string()
        .contains("delegation_needs_benefit_continue_alone"));
    write_openai_stream(socket, "openai-fixture", "I will work alone.")?;
    wait_for_reply(&mut call, "I will work alone.")?;
    assert_eq!(
        call("session.children", json!({"session":"shared"}))?,
        json!([])
    );
    Ok(())
}

fn add_file(tool: &str, file: &str, content: &str) -> Value {
    json!({"finish":"turn_tools","calls":[{"name":tool,"arguments":{
        "patch":format!("*** Begin Patch\n*** Add File: {file}\n+{content}\n*** End Patch"),
        "revisions":{}, "preview":false
    }}]})
}

fn check_child_history(root: &std::path::Path) -> Result<(), Failure> {
    let store = workspace_store(&root.join("state"))?;
    let children = store.recent_children("shared", "rexy-user")?;
    let session = &children[0].session;
    let input = store
        .latest_model_turn(session)?
        .ok_or("Missing child call")?
        .input_sequence;
    let after_patch: Value = serde_json::from_slice(&store.event_payload(session, input)?)?;
    let records = after_patch["messages"]
        .as_array()
        .ok_or("Missing child history")?;
    for kind in ["tool_intent", "tool_result"] {
        assert!(records.iter().any(|m| m["kind"] == kind
            && m["text"]
                .as_str()
                .is_some_and(|text| text.contains("const todos"))));
    }
    assert!(!records.iter().any(|m| m["kind"] == "model_output"
        && m["text"]
            .as_str()
            .is_some_and(|text| text.contains("const todos"))));
    Ok(())
}

#[test]
fn parent_builds_backend_while_child_prepares_frontend() -> Result<(), Failure> {
    let (root, listener, _server, mut call) = session_fixture()?;
    let frontend = root.path().join("project/static/app.js");
    let backend = root.path().join("project/app.py");
    let proposal = json!({"finish":"turn_tools","calls":[{"name":"subagent.implement",
        "arguments":{"files":["static/app.js"],"question":"Build the frontend",
                     "benefit":"Work independently while I build the API"}}]});
    propose(
        &mut call,
        &listener,
        "parallel",
        "Build the frontend and backend",
        &proposal,
    )?;
    assert_eq!(
        call("session.delegation", json!({"session":"shared"}))?["mode"],
        "auto"
    );
    let first = read_provider_request(&listener).map_err(|e| format!("first {e}"))?;
    let second = read_provider_request(&listener).map_err(|e| format!("second {e}"))?;
    let (parent, child) = if first.2.to_string().contains("child_goal_id") {
        (first, second)
    } else {
        (second, first)
    };
    write_openai_stream(
        parent.0,
        "openai-fixture",
        &add_file("workspace.apply_patch", "static/app.js", "duplicate").to_string(),
    )?;
    let (parent, _, response) = read_provider_request(&listener)?;
    assert!(response.to_string().contains("subagent_files_assigned"));
    assert!(!frontend.try_exists()?);
    write_openai_stream(
        parent,
        "openai-fixture",
        &add_file("workspace.apply_patch", "app.py", "todos = []").to_string(),
    )?;
    let (parent, _, _) =
        read_provider_request(&listener).map_err(|e| format!("parent backend {e}"))?;
    assert_eq!(fs::read_to_string(&backend)?, "todos = []\n");
    write_openai_stream(parent, "openai-fixture", "The API is ready.")?;
    wait_for_reply(&mut call, "The API is ready.")?;

    let list = |path| json!({"finish":"turn_tools","calls":[{"name":"subagent.list","arguments":{"path":path}}]});
    write_fixture_reply(child.0, &child.2, &list("static"))?;
    let (worker, _, body) = read_provider_request(&listener)?;
    assert!(
        body.to_string().contains("workspace_path_unavailable"),
        "{body}"
    );
    write_fixture_reply(worker, &body, &list("."))?;
    let (worker, _, body) =
        read_provider_request(&listener).map_err(|e| format!("child listing {e}"))?;
    let projection = model_projection(&body)?;
    let listing = projection["messages"]
        .as_array()
        .ok_or("Missing messages")?
        .iter()
        .rev()
        .find(|msg| msg["kind"] == "tool_result")
        .ok_or("Missing list result")?;
    let text = listing["text"].as_str().ok_or("Missing listing")?;
    assert!(text.contains("items") && !text.contains("app.py"), "{text}");
    assert!(!projection["turn_tools"]
        .to_string()
        .contains("subagent.test"));
    let source = format!("const todos = []; // {}", "x".repeat(14_600));
    write_fixture_reply(
        worker,
        &body,
        &add_file("subagent.patch", "static/app.js", &source),
    )?;
    let (worker, _, body) =
        read_provider_request(&listener).map_err(|e| format!("child patch {e}"))?;
    check_child_history(root.path())?;
    assert!(!body.to_string().contains("implementation_patch_failed"));
    write_fixture_reply(
        worker,
        &body,
        &json!({"finish":"reply","text":"Ready for review."}),
    )?;
    let (parent, _, request) =
        read_provider_request(&listener).map_err(|e| format!("parent delivery {e}"))?;
    assert!(frontend.is_file(), "Parent received an unapplied patch");
    let status = &work_state(&model_projection(&request)?)?["host"]["delegation"]["patches"][0];
    assert_eq!(status["state"], "applied");
    assert_eq!(status["files"], json!(["static/app.js"]));
    write_openai_stream(parent, "openai-fixture", "Integrated the frontend.")?;
    let reply = wait_for_reply(&mut call, "Integrated the frontend.")?;
    check_applied_patch(&mut call, &reply)?;
    assert_eq!(fs::read_to_string(frontend)?, format!("{source}\n"));
    assert_eq!(fs::read_to_string(backend)?, "todos = []\n");
    Ok(())
}

fn check_applied_patch(call: &mut Call, reply: &Value) -> Result<(), Failure> {
    let page = call(
        "session.events",
        json!({"session":"shared","after":reply["through"]}),
    )?;
    assert!(page.get("child_reviews").is_none());
    let children = call("session.children", json!({"session":"shared"}))?;
    assert_eq!(children[0]["patch_state"], "applied");
    let mut after = 0;
    loop {
        let page = call("session.events", json!({"session":"shared","after":after}))?;
        if let Some(result) = page["sub_agent_results"]
            .as_array()
            .and_then(|events| events.iter().find(|e| e["status"] == "patch_applied"))
        {
            assert_eq!(result["preview"], "static/app.js");
            let id = result["edit_diff_id"].as_i64().ok_or("missing edit id")?;
            let edit = json!({"session":"shared","id":id});
            let diff = call("edit.diff", edit)?;
            assert!(diff
                .as_str()
                .is_some_and(|text| text.contains("+const todos")));
            break;
        }
        assert_eq!(
            page["more"], true,
            "missing patch outcome: {}",
            page["sub_agent_results"]
        );
        after = page["through"].as_i64().ok_or("Missing cursor")?;
    }
    Ok(())
}

fn prepare_frontend(
    call: &mut Call,
    listener: &TcpListener,
) -> Result<(TcpStream, Value), Failure> {
    let proposal = json!({"finish":"turn_tools","calls":[{"name":"subagent.implement",
        "arguments":{"files":["static/app.js"],"question":"Build the frontend",
                     "benefit":"Work independently while I build the API"}}]});
    propose(
        call,
        listener,
        "review",
        "Use sub-agents to build the app",
        &proposal,
    )?;
    let first = read_provider_request(listener)?;
    let second = read_provider_request(listener)?;
    let (parent, child) = if first.2.to_string().contains("child_goal_id") {
        (first, second)
    } else {
        (second, first)
    };
    write_openai_stream(parent.0, "openai-fixture", "Waiting for the frontend.")?;
    wait_for_reply(call, "Waiting for the frontend.")?;
    write_fixture_reply(
        child.0,
        &child.2,
        &add_file("subagent.patch", "static/app.js", "const todos = [];"),
    )?;
    let (worker, _, body) = read_provider_request(listener)?;
    Ok((worker, body))
}

fn submit_frontend(
    listener: &TcpListener,
    prepared: (TcpStream, Value),
) -> Result<(TcpStream, Value), Failure> {
    let (worker, body) = prepared;
    write_fixture_reply(
        worker,
        &body,
        &json!({"finish":"reply","text":"Ready for review."}),
    )?;
    let (parent, _, body) = read_provider_request(listener)?;
    Ok((parent, body))
}

#[test]
fn failed_replacement_never_publishes_the_previous_draft() -> Result<(), Failure> {
    for repair in [false, true] {
        let (root, listener, _server, mut call) = session_fixture()?;
        let frontend = root.path().join("project/static/app.js");
        let (worker, body) = prepare_frontend(&mut call, &listener)?;
        write_fixture_reply(
            worker,
            &body,
            &add_file("subagent.patch", "unassigned.js", "bad"),
        )?;
        let (worker, _, body) = read_provider_request(&listener)?;
        assert!(body.to_string().contains("implementation_patch_failed"));
        let prepared = if repair {
            write_fixture_reply(
                worker,
                &body,
                &add_file("subagent.patch", "static/app.js", "fixed"),
            )?;
            let (worker, _, body) = read_provider_request(&listener)?;
            (worker, body)
        } else {
            (worker, body)
        };
        let (parent, body) = submit_frontend(&listener, prepared)?;
        let projection = model_projection(&body)?;
        let patch = &work_state(&projection)?["host"]["delegation"]["patches"][0];
        if repair {
            assert_eq!(patch["state"], "applied");
            assert_eq!(fs::read_to_string(frontend)?, "fixed\n");
        } else {
            assert!(!frontend.try_exists()?, "published obsolete first draft");
            assert_eq!(patch["state"], "patch_failed");
            let children = call("session.children", json!({"session":"shared"}))?;
            assert!(children[0]["proposal_attempt"].is_null());
            assert_eq!(children[0]["patch_issue"], "patch_failed");
        }
        write_openai_stream(parent, "openai-fixture", "Checked the frontend.")?;
        wait_for_reply(&mut call, "Checked the frontend.")?;
    }
    Ok(())
}

#[test]
fn automatic_patch_preserves_a_file_created_during_the_assignment() -> Result<(), Failure> {
    let (root, listener, _server, mut call) = session_fixture()?;
    let frontend = root.path().join("project/static/app.js");
    let prepared = prepare_frontend(&mut call, &listener)?;
    fs::create_dir_all(root.path().join("project/static"))?;
    fs::write(&frontend, "external change")?;
    let (parent, body) = submit_frontend(&listener, prepared)?;
    assert_eq!(
        work_state(&model_projection(&body)?)?["host"]["delegation"]["patches"][0]["state"],
        "stale"
    );
    write_openai_stream(parent, "openai-fixture", "The frontend changed.")?;
    let reply = wait_for_reply(&mut call, "The frontend changed.")?;
    let page = call(
        "session.events",
        json!({"session":"shared","after":reply["through"]}),
    )?;
    assert!(page.get("child_reviews").is_none());
    let children = call("session.children", json!({"session":"shared"}))?;
    let child = &children[0];
    assert_eq!(child["patch_state"], "stale");
    let review = call(
        "session.sub_agent_proposal",
        json!({
            "session":"shared","goal_id":child["parent_goal"],"attempt":child["parent_attempt"],
            "child_goal_id":child["goal_id"],"child_attempt":child["proposal_attempt"]
        }),
    )?;
    assert_eq!(review["state"], "stale");
    assert_eq!(fs::read_to_string(frontend)?, "external change");
    Ok(())
}

#[test]
fn explicit_patch_review_keeps_files_private() -> Result<(), Failure> {
    let (root, listener, _server, mut call) =
        session_with_settings("delegation = { review_patches = true },")?;
    let frontend = root.path().join("project/static/app.js");
    let prepared = prepare_frontend(&mut call, &listener)?;
    let (parent, body) = submit_frontend(&listener, prepared)?;
    assert_eq!(
        work_state(&model_projection(&body)?)?["host"]["delegation"]["patches"][0]["state"],
        "pending"
    );
    write_openai_stream(
        parent,
        "openai-fixture",
        &add_file("workspace.apply_patch", "static/app.js", "duplicate").to_string(),
    )?;
    let (parent, _, response) = read_provider_request(&listener)?;
    assert!(response.to_string().contains("subagent_patch_pending"));
    assert!(!frontend.try_exists()?);
    write_openai_stream(parent, "openai-fixture", "Review the frontend.")?;
    let reply = wait_for_reply(&mut call, "Review the frontend.")?;
    let through = &reply["through"];
    let children = call("session.children", json!({"session":"shared"}))?;
    let child = &children[0];
    let mut ids = json!({"session":"shared","goal_id":child["parent_goal"],"attempt":child["parent_attempt"],
        "child_goal_id":child["goal_id"],"child_attempt":child["proposal_attempt"]});
    let page = call(
        "session.events",
        json!({"session":"shared","after":through}),
    )?;
    assert_eq!(
        page["child_reviews"][0]["child_goal"], child["goal_id"],
        "{page}"
    );
    assert_eq!(page["child_reviews"][0]["proposal_attempt"], 1);
    assert!(page["child_reviews"][0].get("diff").is_none());
    assert!(child.get("proposal_payload").is_none());
    let review = call("session.sub_agent_proposal", ids.clone())?;
    assert_eq!(review["state"], "pending");
    assert!(!frontend.try_exists()?);
    ids["digest"] = review["digest"].clone();
    ids["approve"] = json!(true);
    assert_eq!(
        call("session.sub_agent_proposal_decide", ids)?["state"],
        "applied"
    );
    let settled = call(
        "session.events",
        json!({"session":"shared","after":through}),
    )?;
    assert!(settled.get("child_reviews").is_none());
    Ok(())
}
