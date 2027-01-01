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
    run_program_host(extras, mode, false, |listener, connection, input, _, _| {
        exercise(listener, connection, input)
    })
}

fn run_program_host(
    extras: &str,
    mode: &str,
    desktop: bool,
    exercise: impl FnOnce(
        &TcpListener,
        TcpStream,
        &Value,
        &str,
        &std::path::Path,
    ) -> Result<TcpStream, Failure>,
) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("entry"), "alpha")?;
    if desktop {
        fs::write(workspace.join("first.ref"), "alpha\n")?;
        fs::write(workspace.join("second.ref"), "many\n")?;
    }
    fs::write(workspace.join("alpha"), "selected\nnever-inline-this")?;
    fs::write(workspace.join("beta"), "second")?;
    fs::write(workspace.join("long"), format!("{}éTAIL", "x".repeat(1999)))?;
    let mut many = String::new();
    for i in 1..=1357 {
        writeln!(many, "row-{i}")?;
    }
    fs::write(workspace.join("many"), many)?;
    fs::write(workspace.join("huge"), "x".repeat(66000))?;
    fs::write(workspace.join("blocked"), "never-read-this")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    assert_eq!(source.pop(), Some('}'));
    write!(source, ", {extras} }}")?;
    fs::write(&config, source)?;
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |cmd| {
        if desktop {
            cmd.env("REXY_DESKTOP", "1").env_remove("REXY_CHAT_ONLY");
        }
    })?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    if desktop {
        call("session.mode", json!({"session":"shared","mode":"plan"}))?;
    }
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
    let prompt = body["messages"][0]["content"]
        .as_str()
        .ok_or("missing prompt")?;
    let connection = exercise(&listener, connection, &input, prompt, &workspace)?;
    write_openai_stream(connection, "openai-fixture", "complete")?;
    wait_for_reply(&mut call, "complete")?;
    assert_eq!(
        fs::read_to_string(workspace.join("alpha"))?,
        "selected\nnever-inline-this"
    );
    Ok(())
}

#[test]
fn desktop_follows_references_and_counts_paged_lines_in_one_program() -> Result<(), Failure> {
    run_program_host(
        "extensions={}",
        "plan",
        true,
        |listener, connection, _, prompt, _| {
            assert!(prompt.contains("return that number from Lua"));
            let code = prompt
                .split_once("```lua\n")
                .and_then(|(_, rest)| rest.split_once("\n```"))
                .map(|(example, _)| example)
                .ok_or("missing dependent read example")?;
            send_programs(connection, &[program(code)])?;
            let (next, _, body) = read_provider_request(listener)?;
            let outputs = results(&body)?;
            assert_eq!(outputs.len(), 1);
            assert_eq!(outputs[0]["result"], 1359);
            assert!(outputs[0]["reads"]
                .as_array()
                .is_some_and(|reads| reads.len() > 4));
            let state = work_state(&model_projection(&body)?)?;
            let verified = state["host"]["workspace_changes"]["unchanged_reads"]
                .as_array()
                .ok_or("missing verified reads")?;
            let reads = outputs[0]["reads"].as_array().ok_or("missing reads")?;
            assert_eq!(verified.len(), reads.len());
            assert!(reads.iter().all(|sequence| verified.contains(sequence)));
            for raw in ["never-inline-this", "row-1357", "alpha"] {
                assert!(!body.to_string().contains(raw));
            }
            Ok(next)
        },
    )
}

#[test]
fn desktop_programs_filter_files_and_isolate_public_reads() -> Result<(), Failure> {
    for mode in ["plan", "review", "edit_files"] {
        run_program_host(
            "extensions={}",
            mode,
            true,
            |listener, connection, _, _, _| {
                send_programs(connection, &[
                program("local path=rexy.lines('entry')[1] return rexy.lines(path)[1]"),
                program("local p=rexy.lines('entry')[1] return rexy.call('web.fetch',{url='http://127.0.0.1/'..p})"),
                program("return rexy.call('workspace.edit',{})"),
                program("return rexy.tools.describe('web.fetch') ~= nil and rexy.tools.describe('web.search') ~= nil"),
            ])?;
                let (next, _, body) = read_provider_request(listener)?;
                assert!(!body.to_string().contains("never-inline-this"));
                let outputs = results(&body)?;
                assert_eq!(outputs.len(), 4);
                assert_eq!(outputs[0]["result"], "selected");
                assert_eq!(outputs[0]["reads"].as_array().map(Vec::len), Some(2));
                assert_eq!(outputs[1]["code"], "program_source_changed");
                assert_eq!(
                    outputs[2]["code"],
                    if mode == "plan" {
                        "program_tool_not_offered"
                    } else {
                        "program_tool_denied"
                    }
                );
                assert_eq!(outputs[3]["result"], true);
                Ok(next)
            },
        )?;
    }
    Ok(())
}

#[test]
fn program_guidance_matches_parallel_lines_and_capture_indices() -> Result<(), Failure> {
    run_session_with_programs(
        "extensions={}",
        "read_only",
        |listener, connection, input| {
            let guidance = input["turn_tools"]
                .as_array()
                .and_then(|tools| tools.iter().find(|t| t["name"] == "tools.execute"))
                .and_then(|tool| tool["description"].as_str())
                .ok_or("missing program guidance")?;
            assert!(guidance.contains("files[1]") && guidance.contains("files[2]"));
            assert!(guidance.contains("m[1]") && guidance.contains("m[2]"));

            let code = r"
                local files = rexy.lines({'alpha','beta'})
                local m = rexy.regex.captures('^(sel)ected$', files[1][1])
                return {m[1], m[2], files[2][1]}
            ";
            send_programs(connection, &[program(code)])?;
            let (connection, _, body) = read_provider_request(listener)?;
            let observed = results(&body)?;
            assert_eq!(observed.len(), 1);
            assert_eq!(observed[0]["result"], json!(["selected", "sel", "second"]));
            assert!(!body.to_string().contains("never-inline-this"));
            Ok(connection)
        },
    )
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
        assert_eq!(observed.len(), cases.len());
        for (result, (_, code)) in observed.iter().zip(cases) {
            assert_eq!(result["code"], code, "{result}");
        }
        assert_eq!(observed[0]["read_index"], 1);
        assert!(observed[0]["sequence"].is_number());
        assert_eq!(observed[7]["pending_pages"][0]["offset"], 1999);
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
    let fixture = thread::spawn(move || serve_pages(&mcp, 1));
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

fn serve_pages(listener: &TcpListener, connections: usize) -> Result<(), Failure> {
    let mut ids = Vec::new();
    let mut methods = ["initialize", "notifications/initialized", "tools/list"].repeat(connections);
    methods.extend(["tools/call", "tools/call"]);
    if connections > 1 {
        methods.extend(["tools/call", "tools/call"]);
    }
    for method in methods {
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
            "tools/list" => {
                let tools = ["lookup","follow","other","unsupported"].map(|name| {
                    let mut rule = json!({"type":"object","properties":{"cursor":{"type":"string"}},"required":["cursor"],"additionalProperties":false});
                    if name == "unsupported" {rule["properties"]["cursor"]["pattern"]=json!(".*");}
                    json!({"name":name,"inputSchema":rule,"annotations":{"readOnlyHint":true}})
                });
                json!({"tools":tools})
            }
            _ => {
                let second = ids.len() == 1;
                let follow = second && connections > 1;
                assert_eq!(
                    body["params"]["name"],
                    if follow { "follow" } else { "lookup" }
                );
                assert_eq!(
                    body["params"]["arguments"]["cursor"],
                    if second { "second" } else { "first" }
                );
                let next = if second { "done" } else { "second" };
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

#[test]
fn json_round_trips_without_losing_rows_or_nulls() -> Result<(), Failure> {
    run_session_with_programs("extensions={}", "read_only", |listener, connection, _| {
        let cases = [
            r#"local j=rexy.json
            local t=j.decode('{"list":[1,null,3],"empty":[],"nested":{},"owner":null}')
            assert(t.owner==j.null and t.missing==nil and #t.list==3)
            return j.decode(j.encode({row=t, ids={}, obj=j.object(), arr=j.array()}))"#,
            "return {1,complete=false}",
            "return {[1]=1,[3]=3}",
            "return {n=0/0}",
            "return 1,2",
            "local t={} t.self=t return t",
            "return rexy.json.decode('{')",
            "return rexy.json.decode('18446744073709551615')",
        ];
        send_programs(connection, &cases.map(program))?;
        let (connection, _, body) = read_provider_request(listener)?;
        let observed = results(&body)?;
        assert_eq!(observed.len(), cases.len());
        assert_eq!(
            observed[0]["result"],
            json!({"row":{"list":[1,null,3],"empty":[],"nested":{},"owner":null},"ids":[],"obj":{},"arr":[]})
        );
        for result in &observed[1..6] {
            assert_eq!(result["code"], "program_invalid_value");
        }
        for result in &observed[6..] {
            assert_eq!(result["code"], "program_invalid_json");
        }
        Ok(connection)
    })
}

#[test]
fn iterator_preserves_positions_and_reports_unread_pages() -> Result<(), Failure> {
    run_session_with_programs("extensions={}", "read_only", |listener, connection, _| {
        let cases = [
            "local i=0 for line,n in rexy.each_line('many') do i=i+1 assert(i==n and line=='row-'..n) end return i",
            "for line,n in rexy.each_line('long') do return {n,#line,line:sub(1999)} end",
            "local p=rexy.call('workspace.read',{path='many',count=1}) return {complete=true}",
            "for line in rexy.each_line('huge') do return #line end",
        ];
        send_programs(connection, &cases.map(program))?;
        let (connection, _, body) = read_provider_request(listener)?;
        let observed = results(&body)?;
        assert_eq!(observed.len(), cases.len());
        assert_eq!(observed[0]["result"], 1357);
        assert!(observed[0]["reads"].as_array().is_some_and(|r| r.len() > 1));
        assert!(observed[0].get("pending_pages").is_none());
        assert_eq!(observed[1]["result"], json!([1, 2005, "xéTAIL"]));
        assert!(observed[1].get("pending_pages").is_none());
        assert_eq!(observed[2]["pending_pages"][0]["first"], 2);
        assert_eq!(
            observed[2]["pending_pages"][0]["sequence"],
            observed[2]["reads"][0]
        );
        assert_eq!(observed[3]["code"], "lua_call_limit");
        assert_eq!(observed[3]["pending_pages"][0]["offset"], 64000);
        Ok(connection)
    })
}

#[test]
fn program_diagnostics_exclude_script_text_and_identify_failed_reads() -> Result<(), Failure> {
    run_session_with_programs("extensions={}", "read_only", |listener, connection, _| {
        let cases = [
            "local a=1\nreturn pcall(function() end)",
            "while true do end",
            "error('incomplete file size')",
            "return rexy.lines({'alpha','missing'})",
            "return rexy.call('workspace.read',{path='alpha',revision='stale'})",
            "return {bad",
            r"return 'a\.b'",
        ];
        send_programs(connection, &cases.map(program))?;
        let (connection, _, body) = read_provider_request(listener)?;
        let observed = results(&body)?;
        assert_eq!(observed.len(), cases.len());
        assert_eq!(
            observed[0],
            json!({"code":"program_function_unavailable","line":2})
        );
        assert_eq!(observed[1]["code"], "program_instruction_limit");
        assert_eq!(observed[2]["code"], "lua_script_failed");
        assert_eq!(observed[2]["line"], 1);
        assert!(observed[2]["hint"]
            .as_str()
            .is_some_and(|text| text.contains(".items")));
        assert!(!observed[2].to_string().contains("incomplete file size"));
        assert_eq!(observed[6]["code"], "program_invalid_escape");
        assert!(observed[6]["hint"]
            .as_str()
            .is_some_and(|text| text.contains("long strings")));
        assert_eq!(observed[3]["reads"].as_array().map(Vec::len), Some(1));
        assert_eq!(observed[3]["cause"], "workspace_path_unavailable");
        assert_eq!(observed[3]["read_index"], 2);
        assert!(observed[3]["sequence"].is_number());
        assert_eq!(observed[4]["cause"], "workspace_read_changed");
        assert_eq!(observed[5]["code"], "program_lua_syntax");
        Ok(connection)
    })
}

#[test]
fn different_programs_report_repeated_reads_without_inlining_them() -> Result<(), Failure> {
    run_session_with_programs("extensions={}", "plan", |listener, connection, _| {
        send_programs(connection, &[program("return rexy.lines('alpha')[1]")])?;
        let (connection, _, first) = read_provider_request(listener)?;
        let prior = results(&first)?[0]["reads"][0].clone();
        assert!(prior.is_number());
        send_programs(connection, &[program("return #rexy.lines('alpha')")])?;
        let (connection, _, body) = read_provider_request(listener)?;
        let state = work_state(&model_projection(&body)?)?;
        assert_eq!(state["repeated_results"][0]["tool"], "workspace.read");
        assert_eq!(state["repeated_results"][0]["prior_result_sequence"], prior);
        assert!(!body.to_string().contains("never-inline-this"));
        Ok(connection)
    })
}

#[test]
fn disabling_programs_keeps_existing_sessions_usable() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    let config = root.path().join("user.lua");
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let mut source = settings("openai", "chat/completions", listener.local_addr()?.port());
    fs::write(&config, &source)?;
    {
        let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", json!({"session":"shared"}))?;
    }
    assert_eq!(source.pop(), Some('}'));
    source.push_str(",extensions={code_mode=false}}");
    fs::write(&config, source)?;
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"read project"}),
    )?;
    let (connection, _, body) = read_provider_request(&listener)?;
    let input = model_projection(&body)?;
    let tools = input["turn_tools"].as_array().ok_or("missing tools")?;
    assert!(!tools.iter().any(|t| t["name"] == "tools.execute"));
    assert!(tools.iter().any(|t| t["name"] == "workspace.read"));
    write_openai_stream(connection, "openai-fixture", "complete")?;
    wait_for_reply(&mut call, "complete")?;
    Ok(())
}

#[test]
fn nested_lookup_warning_preserves_missing_fields_without_disclosing_keys() -> Result<(), Failure> {
    run_session_with_programs("extensions={}", "read_only", |listener, connection, _| {
        let cases = [
            r#"local r=rexy.json.decode('{"section":{"private_key":null}}') return r.private_key==nil"#,
            r#"local r=rexy.json.decode('{"section":{"private_key":null}}') return r.section.private_key==rexy.json.null"#,
        ];
        send_programs(connection, &cases.map(program))?;
        let (connection, _, body) = read_provider_request(listener)?;
        let observed = results(&body)?;
        assert_eq!(observed[0]["result"], true);
        assert!(observed[0]["warning"].is_string());
        assert!(!observed[0].to_string().contains("private_key"));
        assert_eq!(observed[1], json!({"result":true,"reads":[]}));
        Ok(connection)
    })
}

#[test]
fn only_granted_reads_on_one_connection_can_share_results() -> Result<(), Failure> {
    if !rexy_server::lua_runner::Runner::confined(env!("CARGO_BIN_EXE_rexy-lua-runner").into())
        .sandboxed()
    {
        return Ok(());
    }
    let mcp = TcpListener::bind(("127.0.0.1", 0))?;
    mcp.set_nonblocking(true)?;
    let address = mcp.local_addr()?;
    let fixture = thread::spawn(move || serve_pages(&mcp, 2));
    let grant = format!(
        r#"{{url="http://{address}/mcp",tools={{"lookup","follow","other","unsupported"}},program_tools={{"lookup","follow","unsupported"}}}}"#
    );
    let extensions = format!("extensions={{mcp={{docs={grant},separate={grant}}}}}");
    run_session_with_programs(&extensions, "work", |listener, connection, input| {
        let tools = input["turn_tools"].as_array().ok_or("missing tools")?;
        let name = |prefix: &str| {
            tools
                .iter()
                .filter_map(|t| t["name"].as_str())
                .find(|s| s.starts_with(prefix))
                .ok_or("missing remote")
        };
        let lookup = name("mcp.docs.lookup.")?;
        let chain = |next: &str| {
            program(&format!("local p=rexy.call('{lookup}',{{cursor='first'}}) return rexy.call('{next}',{{cursor=p.content[1].text}}).content[1].text"))
        };
        let unsupported = name("mcp.docs.unsupported.")?;
        send_programs(
            connection,
            &[
                program(&format!("return rexy.call('{lookup}',{{cursor=1}})")),
                program(&format!(
                    "return rexy.call('{lookup}',{{cursor='first',extra=true}})"
                )),
                program(&format!(
                    "return rexy.call('{unsupported}',{{cursor='first'}})"
                )),
                chain(name("mcp.docs.follow.")?),
                chain(name("mcp.docs.other.")?),
                chain(name("mcp.separate.follow.")?),
            ],
        )?;
        let (connection, _, body) = read_provider_request(listener)?;
        let observed = results(&body)?;
        assert_eq!(observed.len(), 6);
        assert_eq!(observed[0]["code"], "invalid_mcp_arguments");
        assert_eq!(observed[1]["code"], "invalid_mcp_arguments");
        assert_eq!(observed[2]["code"], "program_tool_denied");
        assert_eq!(observed[3]["result"], "done");
        assert_eq!(observed[4]["code"], "program_source_changed");
        assert_eq!(observed[5]["code"], "program_source_changed");
        Ok(connection)
    })?;
    fixture.join().map_err(|_| "MCP fixture stopped")?
}

#[test]
fn configured_program_budgets_reach_the_worker_and_child() -> Result<(), Failure> {
    let settings = "extensions={code_mode_limits={duration_ms=15000,cpu_seconds=3,
        memory_bytes=1048576,instructions=10000,max_reads=1,max_source_bytes=512,max_result_bytes=32}}";
    run_session_with_programs(settings, "work", |listener, connection, input| {
        let tool = input["turn_tools"]
            .as_array()
            .and_then(|tools| tools.iter().find(|t| t["name"] == "tools.execute"))
            .ok_or("missing program")?;
        assert_eq!(tool["arguments"]["properties"]["code"]["maxLength"], 512);
        assert!(tool["description"]
            .as_str()
            .is_some_and(|s| s.contains("15000 ms")));
        send_programs(
            connection,
            &[
                program("local n=0 for i=1,20000 do n=n+i end return n"),
                program("return #string.rep('x',1310720)"),
                program("rexy.lines('entry') return rexy.lines('alpha')"),
                program("return string.rep('a',32)"),
                program("return rexy.regex.find_all('[0-9]+','build 123')"),
            ],
        )?;
        let (connection, _, body) = read_provider_request(listener)?;
        let observed = results(&body)?;
        assert_eq!(observed.len(), 5);
        assert_eq!(observed[0]["code"], "program_instruction_limit");
        assert_eq!(observed[1]["code"], "program_memory_limit");
        assert_eq!(observed[2]["code"], "program_call_limit");
        assert_eq!(observed[3]["code"], "program_output_limit");
        assert_eq!(observed[3]["max_result_bytes"], 32);
        assert!(observed[3]["hint"]
            .as_str()
            .is_some_and(|s| s.contains("rexy.json.encode")));
        assert_eq!(observed[4]["result"], json!(["123"]));
        Ok(connection)
    })
}

#[test]
fn desktop_rows_preserve_quoted_fields_and_json_types() -> Result<(), Failure> {
    run_program_host(
        "extensions={}",
        "plan",
        true,
        |listener, connection, _, prompt, root| {
            assert!(prompt.contains("rexy.rows") && prompt.contains("rexy.previous"));
            fs::write(root.join("a.csv"), format!("\u{feff}id,name,units,note\r\n01,\"a,\"\"b\"\"\",10,\"{}\r\nsecret\"\r\n02,z,7,\r\n", "雪".repeat(900)))?;
            fs::write(root.join("b.tsv"), "x\ty\n\"a\tb\"\t19\n")?;
            fs::write(
                root.join("j.jsonl"),
                "{\"v\":null}\n{}\n{\"v\":false}\n{\"v\":\"null\"}\n",
            )?;
            let code = r#"
          local sum = 0
          local rows, headers = rexy.rows('a.csv')
          assert(headers[1]=='id' and headers[4]=='note')
          for row,n in rows do
            if n==2 then assert(row.id=='01' and row.name=='a,"b"' and row.note:sub(-7)=='\nsecret')
            else assert(n==4 and row.note=='') end
            sum=sum+tonumber(row.units)
          end
          for row in rexy.rows('b.tsv') do assert(row.x=='a\tb') sum=sum+tonumber(row.y) end
          for row,n in rexy.rows('j.jsonl') do
            assert(row.v==({[1]=rexy.json.null,[3]=false,[4]='null'})[n])
          end
          return sum
        "#;
            send_programs(connection, &[program(code)])?;
            let (next, _, body) = read_provider_request(listener)?;
            assert_eq!(results(&body)?[0]["result"], 36);
            assert!(!body.to_string().contains("雪"));
            Ok(next)
        },
    )
}

#[test]
fn desktop_malformed_tables_never_return_partial_totals() -> Result<(), Failure> {
    run_program_host(
        "extensions={}",
        "plan",
        true,
        |listener, connection, _, _, root| {
            let cases = [
                "x,x\n1,2",
                "x,\n1,2",
                "x,y\n1,2\n3",
                "x,y\n1,\"never-inline-this",
                "x,y\n1,\"a\"z",
            ];
            let mut calls = Vec::new();
            for (i, data) in cases.iter().enumerate() {
                fs::write(root.join(format!("{i}.csv")), data)?;
                calls.push(program(&format!(
                    "local n=0 for r in rexy.rows('{i}.csv') do n=n+1 end return n"
                )));
            }
            send_programs(connection, &calls)?;
            let (next, _, body) = read_provider_request(listener)?;
            let outputs = results(&body)?;
            assert_eq!(outputs.len(), cases.len());
            assert!(outputs.iter().all(|v| v["code"] == "program_invalid_row"));
            assert!(!body.to_string().contains("never-inline-this"));
            Ok(next)
        },
    )
}

#[test]
fn desktop_previous_checks_all_files_before_returning_a_selection() -> Result<(), Failure> {
    for changed in [false, true] {
        run_program_host(
            "extensions={}",
            "plan",
            true,
            |listener, connection, _, _, root| {
                let code = "assert(rexy.previous()==nil) local n=0 for l in rexy.each_line('many') do n=n+1 end return {n=n+#rexy.lines('beta')[1]}";
                send_programs(connection, &[program(code)])?;
                let (next, _, body) = read_provider_request(listener)?;
                assert_eq!(results(&body)?[0]["result"]["n"], 1363);
                if changed {
                    fs::write(
                        root.join("many"),
                        fs::read_to_string(root.join("many"))?.replace("row-999", "new-999"),
                    )?;
                }
                send_programs(
                    next,
                    &[program(
                        "local v=rexy.previous() return v and v.n or 'changed'",
                    )],
                )?;
                let (next, _, body) = read_provider_request(listener)?;
                let outputs = results(&body)?;
                let last = outputs.last().ok_or("missing output")?;
                assert_eq!(
                    last["result"],
                    if changed {
                        json!("changed")
                    } else {
                        json!(1363)
                    }
                );
                let state = work_state(&model_projection(&body)?)?;
                let verified = state["host"]["workspace_changes"]["unchanged_reads"]
                    .as_array()
                    .ok_or("missing verified reads")?;
                let original = outputs[0]["reads"].as_array().ok_or("missing reads")?;
                // Only beta is still current after changing a line in many.
                // Revision-only lookups never certify their own output.
                assert_eq!(verified.len(), if changed { 1 } else { original.len() });
                assert_eq!(verified.first(), original.last());
                assert!(verified.iter().all(|seq| original.contains(seq)));
                assert_eq!(last["reused"].is_i64(), !changed);
                assert_eq!(last["reads"].as_array().map(Vec::len), Some(2));
                Ok(next)
            },
        )?;
    }
    Ok(())
}

#[test]
fn desktop_previous_rejects_pending_pages_and_other_sources() -> Result<(), Failure> {
    for code in [
        "rexy.call('workspace.read',{path='many',count=1}) return 42",
        "rexy.call('workspace.list',{path='.'}) return 42",
    ] {
        run_program_host(
            "extensions={}",
            "plan",
            true,
            |listener, connection, _, _, _| {
                send_programs(connection, &[program(code)])?;
                let (next, _, body) = read_provider_request(listener)?;
                assert_eq!(results(&body)?[0]["result"], 42);
                send_programs(next, &[program("return rexy.previous()==nil")])?;
                let (next, _, body) = read_provider_request(listener)?;
                let outputs = results(&body)?;
                let last = outputs.last().ok_or("missing output")?;
                assert_eq!(last["result"], true);
                assert_eq!(last["reads"], json!([]));
                Ok(next)
            },
        )?;
    }
    Ok(())
}
