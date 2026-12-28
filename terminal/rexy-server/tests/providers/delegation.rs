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

fn fixture() -> Result<(tempfile::TempDir, TcpListener, Server, Call), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let (server, mut call) = connect(root.path(), &project, &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    Ok((root, listener, server, call))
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
        assert!(!model_projection(&first.2)?["turn_tools"]
            .to_string()
            .contains("subagent.spawn"));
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
fn ask_declines_the_group_once_and_rejects_repeated_calls() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = fixture()?;
    assert_eq!(
        call("session.delegation", json!({"session":"shared"}))?["mode"],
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
        let (_root, listener, _server, mut call) = fixture()?;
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
        let (_root, listener, _server, mut call) = fixture()?;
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
fn conflicting_implementation_scopes_cannot_dispatch() -> Result<(), Failure> {
    let (_root, listener, _server, mut call) = fixture()?;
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
    let (_root, listener, _server, mut call) = fixture()?;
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
    let (_root, listener, _server, mut call) = fixture()?;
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
    let (_root, listener, _server, mut call) = fixture()?;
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
