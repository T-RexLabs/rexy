use super::*;

fn program(code: &str) -> Value {
    json!({"name":"tools.execute","arguments":{"code":code}})
}

fn send_programs(connection: TcpStream, calls: &[Value]) -> Result<(), Failure> {
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({
            "finish":"turn_tools","calls":calls
        })
        .to_string(),
    )
}

fn results(body: &Value) -> Result<Vec<Value>, Failure> {
    let input = model_projection(body)?;
    input["messages"]
        .as_array()
        .ok_or("missing history")?
        .iter()
        .filter(|item| item["kind"] == "tool_result")
        .map(|item| {
            Ok(serde_json::from_str(
                item["text"].as_str().ok_or("missing output")?,
            )?)
        })
        .collect()
}

fn run_session_with_programs(
    extras: &str,
    mode: &str,
    exercise: impl FnOnce(&TcpListener, TcpStream, &Value) -> Result<TcpStream, Failure>,
) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("entry"), "alpha")?;
    fs::write(workspace.join("alpha"), "selected\nnever-inline-this")?;
    fs::write(workspace.join("beta"), "second")?;
    fs::write(workspace.join("long"), "x".repeat(2400))?;
    fs::write(workspace.join("blocked"), "never-read-this")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    assert_eq!(source.pop(), Some('}'));
    write!(source, ", {extras} }}")?;
    fs::write(&config, source)?;
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call("session.mode", json!({"session":"shared","mode":mode}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"inspect project"}),
    )?;
    let (connection, _, body) = read_provider_request(&listener)?;
    let input = model_projection(&body)?;
    let offered = input["turn_tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|t| t["name"] == "tools.execute"));
    if !offered {
        assert!(
            !cfg!(target_os = "macos") && std::env::var_os("REXY_TEST_LUA_CONFINEMENT").is_none()
        );
        assert!(!rexy_server::lua_runner::Runner::confined(
            env!("CARGO_BIN_EXE_rexy-lua-runner").into()
        )
        .sandboxed());
        return Ok(());
    }
    let connection = exercise(&listener, connection, &input)?;
    write_openai_stream(connection, "openai-fixture", "complete")?;
    wait_for_reply(&mut call, "complete")?;
    assert_eq!(
        fs::read_to_string(workspace.join("alpha"))?,
        "selected\nnever-inline-this"
    );
    Ok(())
}

#[test]
fn dependent_reads_keep_only_the_selected_output_and_retrieve_originals() -> Result<(), Failure> {
    run_session_with_programs("extensions={}", "read_only", |listener, connection, _| {
        send_programs(
            connection,
            &[program(
                r"
            local name = rexy.lines('entry')[1]
            local r = rexy.batch({
                {name='workspace.read', arguments={path=name,format='items'}},
                {name='workspace.read', arguments={path='beta',format='items'}}
            })
            return {r[1].items[1].text,r[2].items[1].text}
        ",
            )],
        )?;
        let (connection, _, body) = read_provider_request(listener)?;
        assert!(!body.to_string().contains("never-inline-this"));
        let selected = results(&body)?;
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0]["result"], json!(["selected", "second"]));
        let reads = selected[0]["reads"]
            .as_array()
            .ok_or("missing read references")?;
        assert_eq!(reads.len(), 3);
        send_programs(
            connection,
            &[json!({"name":"session.tool_result","arguments":{"sequence":reads[1]}})],
        )?;
        let (connection, _, body) = read_provider_request(listener)?;
        let history = results(&body)?;
        assert_eq!(history.len(), 2);
        assert!(history[1]["text"]
            .as_str()
            .is_some_and(|s| s.contains("never-inline-this")));
        Ok(connection)
    })
}

#[test]
fn programs_respect_hooks_and_refuse_mutation_recursion_and_excess_work() -> Result<(), Failure> {
    let hooks = r"hooks={tool_call=function(c)
        if c.tool=='workspace.read' and c.arguments.path=='blocked' then return 'deny' end
    end}";
    run_session_with_programs(hooks, "work", |listener, connection, _| {
        let cases = [
            ("return rexy.lines('blocked')", "program_read_failed"),
            (
                "return rexy.call('tools.execute',{code='return 1'})",
                "program_tool_denied",
            ),
            (
                "return rexy.call('workspace.command',{argv={'echo','no'}})",
                "program_tool_not_offered",
            ),
            (
                "return rexy.call('workspace.apply_patch',{patch='refused'})",
                "program_tool_denied",
            ),
            (
                "local t={} for i=1,9 do t[i]='alpha' end return rexy.lines(t)",
                "program_call_limit",
            ),
            ("return string.rep('x',17000)", "program_output_limit"),
            ("return io.open('alpha')", "lua_script_failed"),
            ("return rexy.lines('long')", "program_use_paged_read"),
        ];
        let calls = cases.map(|(code, _)| program(code));
        send_programs(connection, &calls)?;
        let (connection, _, body) = read_provider_request(listener)?;
        assert!(!body.to_string().contains("never-read-this"));
        let observed = results(&body)?;
        assert_eq!(observed, cases.map(|(_, code)| json!({"code":code})));
        Ok(connection)
    })
}

#[test]
fn mcp_reads_can_follow_a_cursor_but_cannot_receive_local_files() -> Result<(), Failure> {
    let runner =
        rexy_server::lua_runner::Runner::confined(env!("CARGO_BIN_EXE_rexy-lua-runner").into());
    if !runner.sandboxed() {
        return Ok(());
    }
    let mcp = TcpListener::bind(("127.0.0.1", 0))?;
    mcp.set_nonblocking(true)?;
    let address = mcp.local_addr()?;
    let fixture = thread::spawn(move || serve_pages(&mcp));
    let extensions =
        format!(r#"extensions={{mcp={{docs={{url="http://{address}/mcp",tools={{"lookup"}}}}}}}}"#);
    run_session_with_programs(&extensions, "work", |listener, connection, input| {
        let lookup = input["turn_tools"]
            .as_array()
            .ok_or("missing tools")?
            .iter()
            .find_map(|tool| {
                tool["name"]
                    .as_str()
                    .filter(|s| s.starts_with("mcp.docs.lookup."))
            })
            .ok_or("missing MCP tool")?;
        let read = format!(
            r"
            local page = rexy.call('{lookup}',{{cursor='first'}})
            return rexy.call('{lookup}',{{cursor=page.content[1].text}}).content[1].text
        "
        );
        let mixed = format!(
            "local line=rexy.lines('entry')[1] return rexy.call('{lookup}',{{cursor=line}})"
        );
        send_programs(connection, &[program(&read), program(&mixed)])?;
        let (connection, _, body) = read_provider_request(listener)?;
        let observed = results(&body)?;
        assert_eq!(observed.len(), 2);
        assert_eq!(observed[0]["result"], "done");
        assert_eq!(observed[0]["reads"].as_array().map(Vec::len), Some(2));
        assert_eq!(observed[1]["code"], "program_source_changed");
        Ok(connection)
    })?;
    fixture.join().map_err(|_| "MCP fixture stopped")?
}

fn serve_pages(listener: &TcpListener) -> Result<(), Failure> {
    let mut ids = Vec::new();
    for method in [
        "initialize",
        "notifications/initialized",
        "tools/list",
        "tools/call",
        "tools/call",
    ] {
        let (mut connection, _, body) = read_provider_request(listener)?;
        assert_eq!(body["method"], method);
        let result = match method {
            "initialize" => json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}}}),
            "notifications/initialized" => {
                write!(
                    connection,
                    "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )?;
                continue;
            }
            "tools/list" => json!({"tools":[{"name":"lookup","description":"Read one page",
                "inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}}]}),
            _ => {
                let cursor = &body["params"]["arguments"]["cursor"];
                let next = if ids.is_empty() {
                    assert_eq!(cursor, "first");
                    "second"
                } else {
                    assert_eq!(cursor, "second");
                    "done"
                };
                ids.push(body["params"]["_meta"]["rexy/action-id"].clone());
                json!({"content":[{"type":"text","text":next}]})
            }
        };
        let response = json!({"jsonrpc":"2.0","id":body["id"],"result":result}).to_string();
        write!(connection,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len())?;
    }
    assert_ne!(ids[0], ids[1]);
    Ok(())
}
