use super::*;

#[test]
fn desktop_library_scopes_grants_and_claims_to_one_message() -> Result<(), Failure> {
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
        cmd.env("REXY_DESKTOP", "1").env("REXY_CHAT_ONLY", "1");
    })?;
    call("initialize", json!({"version":VERSION}))?;
    for session in ["other", "shared"] {
        call("session.open", json!({"session":session}))?;
        call("session.mode", json!({"session":session,"mode":"plan"}))?;
    }
    for (message, access) in [
        ("search", Some(false)),
        ("change", Some(true)),
        ("ordinary", None),
    ] {
        let mut input = json!({"session":"shared","message_id":message,"text":message});
        if let Some(write) = access {
            input["write"] = json!(write);
            call("desktop.send_library_v1", input)?;
        } else {
            call("session.send", input)?;
        }
        let (mut stream, _, body) = read_provider_request(&provider)?;
        let projection = model_projection(&body)?;
        let has = |name: &str| {
            projection["turn_tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name))
        };
        assert_eq!(has("library.query"), access.is_some());
        assert_eq!(has("library.write"), access == Some(true));
        assert!(!has("workspace.read"));
        let prompt = body["messages"][0]["content"]
            .as_str()
            .ok_or("missing prompt")?;
        assert_eq!(
            prompt.contains("For library.query"),
            access.is_some() && has("tools.execute")
        );
        assert!(!prompt.contains("rexy.each_line"));
        if cfg!(target_os = "macos") || std::env::var_os("REXY_TEST_LUA_CONFINEMENT").is_some() {
            assert!(has("tools.execute"));
        }
        if access == Some(true) && has("tools.execute") {
            let code = "
                local a = rexy.call('library.query', {version=1, operation='discover'})
                local b = rexy.call('library.query', {version=1, operation='list', base=a.items[1].id})
                return b.items[1].name
            ";
            write_openai_stream(stream, "openai-fixture", &json!({
                "finish":"turn_tools","calls":[
                    {"name":"tools.execute","arguments":{"code":code}},
                    {"name":"tools.execute","arguments":{"code":"return rexy.call('library.write',{version=1,operation='save'})"}},
                    {"name":"tools.execute","arguments":{"code":"return rexy.lines('private')"}}
                ]
            }).to_string())?;
            verify_claim(&mut call, message)?;
            verify_claim(&mut call, message)?;
            let (next, _, body) = read_provider_request(&provider)?;
            let context = model_projection(&body)?.to_string();
            assert!(context.contains("Pine") && !context.contains("unselected-detail"));
            assert!(context.contains("program_tool_denied"));
            assert!(context.contains("program_tool_not_offered"));
            stream = next;
        }
        if access == Some(false) {
            write_openai_stream(
                stream,
                "openai-fixture",
                &json!({"finish":"turn_tools","calls":[
                    {"name":"library.query","arguments":{"version":1,"operation":"discover"}}
                ]})
                .to_string(),
            )?;
            verify_claim(&mut call, message)?;
            let (next, _, body) = read_provider_request(&provider)?;
            assert!(model_projection(&body)?.to_string().contains("Juniper"));
            stream = next;
        }
        write_openai_stream(
            stream,
            "openai-fixture",
            &json!({"finish":"reply","text":message}).to_string(),
        )?;
        wait_for_reply(&mut call, message)?;
    }
    Ok(())
}

fn verify_claim(call: &mut Call, owner: &str) -> Result<(), Failure> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let request = loop {
        let page = call("session.events", json!({"session":"shared","after":0}))?;
        if !page["library"].is_null() {
            break page["library"].clone();
        }
        assert!(Instant::now() < deadline, "no Library request");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(request["write"], false);
    assert_eq!(request["message"], owner);
    let mut reply = |session: &str, message: &str, result: Option<&str>| {
        call(
            "desktop.library_v1",
            json!({"session":session,"message_id":message,"action":request["action"],"result":result}),
        )
    };
    let result = Some(if owner == "search" {
        r#"{"items":[{"name":"Juniper"}]}"#
    } else if request["arguments"]
        .as_str()
        .is_some_and(|args| args.contains("discover"))
    {
        r#"{"items":[{"id":"base","hidden":"unselected-detail"}]}"#
    } else {
        r#"{"items":[{"name":"Pine","hidden":"unselected-detail"}]}"#
    });
    assert_eq!(reply("other", "search", None)?["accepted"], false);
    assert_eq!(reply("shared", "wrong", None)?["accepted"], false);
    assert_eq!(reply("shared", owner, result)?["accepted"], false);
    assert_eq!(reply("shared", owner, None)?["accepted"], true);
    assert_eq!(reply("shared", owner, None)?["accepted"], false);
    assert_eq!(reply("shared", owner, result)?["accepted"], true);
    assert_eq!(reply("shared", owner, result)?["accepted"], false);
    Ok(())
}
