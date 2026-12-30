use super::*;

#[test]
fn desktop_checkbox_is_one_shot_and_scoped_to_the_current_message() -> Result<(), Failure> {
    for mode in ["chat", "review", "edit_files"] {
        scenario(mode, false)?;
    }
    scenario("chat", true)
}

fn scenario(mode: &str, cancel: bool) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    let provider = TcpListener::bind(("127.0.0.1", 0))?;
    provider.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", provider.local_addr()?.port()),
    )?;
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |cmd| {
        cmd.env("REXY_DESKTOP", "1")
            .env("REXY_DESKTOP_CONTROL", "1")
            .env("REXY_CHAT_ONLY", if mode == "chat" { "1" } else { "0" });
    })?;
    call("initialize", json!({"version":VERSION}))?;
    for session in ["other", "shared"] {
        call("session.open", json!({"session":session}))?;
        call("session.mode", json!({"session":session,"mode":"plan"}))?;
    }
    if mode != "chat" {
        call("session.mode", json!({"session":"shared","mode":mode}))?;
    }
    let has_tool = |projection: &Value| {
        projection["turn_tools"].as_array().is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool["name"] == "desktop.set_checkbox")
        })
    };
    call(
        "desktop.send_checkbox_v1",
        json!({"session":"shared","message_id":"first","text":"Turn the selected checkbox on."}),
    )?;
    let (stream, _, body) = read_provider_request(&provider)?;
    let first = model_projection(&body)?;
    assert!(has_tool(&first));
    assert!(first.to_string().contains("one checkbox"));
    assert!(first.to_string().contains("No mode switch is needed"));
    write_openai_stream(
        stream,
        "openai-fixture",
        &json!({"finish":"turn_tools","calls":[
            {"name":"desktop.set_checkbox","arguments":{"checked":true}}
        ]})
        .to_string(),
    )?;
    verify_approval(&mut call, cancel)?;
    let (stream, _, body) = read_provider_request(&provider)?;
    let projection = model_projection(&body)?;
    assert!(!has_tool(&projection));
    assert!(!projection.to_string().contains("one checkbox"));
    assert!(
        projection.to_string().contains(if cancel {
            "checkbox_cancelled"
        } else {
            "verified"
        }),
        "{projection}"
    );
    write_openai_stream(
        stream,
        "openai-fixture",
        &json!({"finish":"reply","text":"Done."}).to_string(),
    )?;
    wait_for_reply(&mut call, "Done.")?;
    Ok(())
}

fn verify_approval(call: &mut Call, cancel: bool) -> Result<(), Failure> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let proposal = loop {
        let page = call("session.events", json!({"session":"shared","after":0}))?;
        if !page["checkbox"].is_null() {
            break page["checkbox"].clone();
        }
        assert!(Instant::now() < deadline, "no proposal: {page}");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(proposal["message"], "first");
    assert_eq!(proposal["checked"], true);
    assert!(call("session.events", json!({"session":"other","after":0}))?["checkbox"].is_null());
    let action = &proposal["action"];
    let mut step = |session: &str, message: &str, id: &Value, op: &str| {
        call(
            "desktop.checkbox_v1",
            json!({"session":session,"message_id":message,"action":id,"step":op}),
        )
    };
    for (session, message, id, op) in [
        ("other", "first", action, "claim"),
        ("shared", "wrong", action, "claim"),
        ("shared", "first", &Value::Null, "claim"),
        ("shared", "first", action, "on"),
    ] {
        assert_eq!(step(session, message, id, op)?["active"], false);
    }
    if cancel {
        step("shared", "first", action, "cancel")?;
    } else {
        assert_eq!(step("shared", "first", action, "claim")?["active"], true);
        assert_eq!(step("shared", "first", action, "claim")?["active"], false);
        assert_eq!(step("shared", "first", action, "off")?["active"], false);
        assert_eq!(step("shared", "first", action, "on")?["active"], true);
    }
    assert_eq!(step("shared", "first", action, "on")?["active"], false);
    Ok(())
}

#[test]
fn desktop_steps_require_ordered_single_use_claims() -> Result<(), Failure> {
    for end in ["verified", "stale", "cancel"] {
        ordered_plan(end)?;
    }
    Ok(())
}

fn ordered_plan(end: &str) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    let provider = TcpListener::bind(("127.0.0.1", 0))?;
    provider.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", provider.local_addr()?.port()),
    )?;
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |cmd| {
        cmd.env("REXY_DESKTOP", "1")
            .env("REXY_DESKTOP_CONTROL", "1")
            .env("REXY_CHAT_ONLY", "1");
    })?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call("session.mode", json!({"session":"shared","mode":"plan"}))?;
    call(
        "desktop.send_controls_v1",
        json!({"session":"shared","message_id":"batch","text":"Filter then scroll","roles":["text","scroll"]}),
    )?;
    let (stream, _, body) = read_provider_request(&provider)?;
    let first = model_projection(&body)?.to_string();
    assert!(first.contains("desktop.window_steps") && !first.contains("desktop.set_checkbox"));
    let steps = json!([{"target":1,"value":"Oak"},{"target":2,"value":"100"}]);
    write_openai_stream(
        stream,
        "openai-fixture",
        &json!({"finish":"turn_tools","calls":[
            {"name":"desktop.window_steps","arguments":{"steps":steps}}
        ]})
        .to_string(),
    )?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let plan = loop {
        let page = call("session.events", json!({"session":"shared","after":0}))?;
        if !page["window_plan"].is_null() {
            break page["window_plan"].clone();
        }
        assert!(Instant::now() < deadline, "no plan: {page}");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(plan["steps"], steps);
    for (index, step, accepted) in [
        (1, "claim", false),
        (0, "verified", false),
        (0, "claim", true),
        (0, "claim", false),
        (1, "verified", false),
        (0, "verified", true),
        (0, "claim", false),
        (
            1,
            if end == "cancel" { "cancel" } else { "claim" },
            end != "cancel",
        ),
        (1, end, end != "cancel"),
        (1, "verified", false),
    ] {
        let result = call(
            "desktop.control_v1",
            json!({"session":"shared","message_id":"batch","action":plan["action"],"index":index,"step":step}),
        )?;
        assert_eq!(result["active"], accepted);
    }
    let (stream, _, body) = read_provider_request(&provider)?;
    let next = model_projection(&body)?;
    assert!(!next["turn_tools"]
        .to_string()
        .contains("desktop.window_steps"));
    let expected = match end {
        "cancel" => "stopped_after_1_verified_step",
        "stale" => "target_changed_after_1_verified_step",
        _ => "verified",
    };
    assert!(next.to_string().contains(expected));
    write_openai_stream(
        stream,
        "openai-fixture",
        &json!({"finish":"reply","text":"Done."}).to_string(),
    )?;
    wait_for_reply(&mut call, "Done.")?;
    Ok(())
}
