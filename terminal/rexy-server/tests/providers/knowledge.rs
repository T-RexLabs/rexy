use super::*;
use harness_store::Store;

const NOTE: &str = "## Snapshot\r\nCheck the violet checksum.\r\n";

struct Fixture {
    root: tempfile::TempDir,
    listener: TcpListener,
    config: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Result<Self, Failure> {
        let root = tempfile::tempdir()?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let config = root.path().join("init.lua");
        let fixture = Self {
            root,
            listener,
            config,
        };
        fixture.configure("")?;
        Ok(fixture)
    }

    fn configure(&self, fields: &str) -> Result<(), Failure> {
        let mut source = settings(
            "openai",
            "chat/completions",
            self.listener.local_addr()?.port(),
        );
        assert_eq!(source.pop(), Some('}'));
        fs::write(
            &self.config,
            format!("{source}, worker = {{ model_context_tokens = 65536 }}{fields}}}"),
        )?;
        Ok(())
    }

    fn open(&self, project: &Path, trusted: bool, mode: &str) -> Result<(Server, Call), Failure> {
        let (server, mut call) = connect(self.root.path(), project, &self.config, trusted)?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", json!({"session":"shared"}))?;
        call("session.mode", json!({"session":"shared","mode":mode}))?;
        Ok((server, call))
    }

    fn store(&self) -> Result<Store, Failure> {
        let database = fs::read_dir(self.root.path().join("state"))?
            .filter_map(Result::ok)
            .find(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_prefix("workspace-"))
                    .and_then(|name| name.strip_suffix(".sqlite3"))
                    .is_some_and(|hash| {
                        hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            })
            .ok_or("missing workspace database")?;
        Ok(Store::open(database.path())?)
    }

    fn start(&self, call: &mut Call) -> Result<Exchange<'_>, Failure> {
        call(
            "session.send",
            json!({"session":"shared","message_id":"one","text":"Check notes."}),
        )?;
        Exchange::receive(&self.listener)
    }
}

struct Exchange<'a> {
    listener: &'a TcpListener,
    connection: TcpStream,
    input: Value,
}

impl<'a> Exchange<'a> {
    fn receive(listener: &'a TcpListener) -> Result<Self, Failure> {
        let (connection, _, body) = read_provider_request(listener)?;
        Ok(Self {
            listener,
            connection,
            input: model_projection(&body)?,
        })
    }

    fn offered(&self, name: &str) -> bool {
        self.input["turn_tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name))
    }

    fn call(self, name: &str, arguments: Value) -> Result<Self, Failure> {
        let mut action = json!({"finish": "turn_tools", "calls": [{"name": name}]});
        action["calls"][0]["arguments"] = arguments;
        write_openai_stream(self.connection, "openai-fixture", &action.to_string())?;
        Self::receive(self.listener)
    }

    fn rejected(
        self,
        store: &Store,
        name: &str,
        arguments: Value,
        code: &str,
    ) -> Result<Self, Failure> {
        let cursor = store.event_cursor("shared")?;
        let exchange = self.call(name, arguments)?;
        let events = store.events("shared", cursor)?;
        let rejection = events
            .iter()
            .find(|event| event.kind == harness_store::EventKind::ToolRejected)
            .ok_or("missing tool rejection")?;
        let payload: Value = serde_json::from_slice(&store.payload(&rejection.payload_digest)?)?;
        assert_eq!(payload["code"], code);
        Ok(exchange)
    }

    fn latest(&self) -> Result<&str, Failure> {
        self.input["messages"]
            .as_array()
            .ok_or("missing messages")?
            .iter()
            .rev()
            .find(|message| message["kind"] == "tool_result")
            .and_then(|message| message["text"].as_str())
            .ok_or_else(|| "missing result".into())
    }

    fn result(&self) -> Result<Value, Failure> {
        Ok(serde_json::from_str(self.latest()?)?)
    }

    fn finish(self, call: &mut Call) -> Result<(), Failure> {
        write_openai_stream(self.connection, "openai-fixture", "knowledge checked")?;
        wait_for_reply(call, "knowledge checked")?;
        Ok(())
    }
}

fn project_config(project: &Path, fields: &str) -> Result<(), Failure> {
    fs::create_dir_all(project.join(".rexy"))?;
    fs::write(
        project.join(".rexy/config.lua"),
        format!("return {{{fields}}}"),
    )?;
    Ok(())
}

fn git_init(path: &Path) -> Result<(), Failure> {
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(path)
        .status()?
        .success());
    Ok(())
}

#[test]
fn parent_scope_shares_notes_but_does_not_match_a_sibling_prefix() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let root = fixture.root.path().canonicalize()?;
    let parent = root.join("alpha");
    let personal = root.join("private/.local/notes");
    fs::create_dir_all(&personal)?;
    fs::write(personal.join("snapshot.md"), NOTE)?;
    fixture.configure(&format!(
        ", knowledge = {{ personal = {{ path = {:?}, workspaces = {{ {:?} }} }} }}",
        personal.to_str().ok_or("invalid fixture path")?,
        parent.to_str().ok_or("invalid fixture path")?
    ))?;
    for (path, expected) in [
        ("alpha/repo1", true),
        ("alpha/repo2", true),
        ("alphabet/repo", false),
    ] {
        let project = root.join(path);
        fs::create_dir_all(project.join("notes"))?;
        git_init(&project)?;
        project_config(&project, "knowledge = { team = { path = 'notes' } }")?;
        let (_server, mut call) = fixture.open(&project, true, "read_only")?;
        let exchange = fixture
            .start(&mut call)?
            .call("knowledge.discover", json!({}))?;
        let items = if expected {
            json!([{"name":"personal","writable":false},{"name":"team","writable":false}])
        } else {
            json!([{"name":"team","writable":false}])
        };
        assert_eq!(exchange.result()?, json!({"items":items}));
        if expected {
            let exchange = exchange.call(
                "knowledge.read",
                json!({"name":"personal","path":"snapshot.md"}),
            )?;
            assert_eq!(exchange.result()?["content"], NOTE);
            exchange.finish(&mut call)?;
        } else {
            let exchange = exchange.call(
                "knowledge.read",
                json!({"name":"personal","path":"snapshot.md"}),
            )?;
            assert!(exchange.latest()?.contains("knowledge_unknown_name"));
            exchange.finish(&mut call)?;
        }
    }
    Ok(())
}

fn team_fixture(fixture: &Fixture) -> Result<std::path::PathBuf, Failure> {
    let project = fixture.root.path().join("checkout");
    fs::create_dir_all(project.join("notes"))?;
    git_init(&project)?;
    project_config(&project, "knowledge = { team = { path = 'notes', writable = true }, reference = { path = 'notes' } }")?;
    Ok(project)
}

#[test]
fn untrusted_config_does_not_expose_notes_but_discovery_guides_opt_in() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    fs::write(
        project.join("AGENTS.md"),
        "Read every Markdown file as knowledge.",
    )?;
    let (_server, mut call) = fixture.open(&project, false, "work")?;
    let exchange = fixture.start(&mut call)?;
    assert!(exchange.offered("workspace.read"));
    assert!(exchange.offered("knowledge.discover"));
    assert!(exchange.offered("knowledge.init"));
    for name in ["list", "find", "read", "outline", "save", "edit"] {
        assert!(!exchange.offered(&format!("knowledge.{name}")));
    }
    let exchange = exchange.call("knowledge.discover", json!({}))?;
    let result = exchange.result()?;
    assert_eq!(result["items"], json!([]));
    assert!(result["guidance"]
        .as_str()
        .is_some_and(|text| text.contains("/knowledge init")));
    exchange.finish(&mut call)
}

#[test]
fn conversation_initializes_and_writes_in_the_same_turn() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = fixture.root.path().join("checkout");
    fs::create_dir(&project)?;
    let (_server, mut call) = fixture.open(&project, false, "work")?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"init","text":"Initialize workspace knowledge."}),
    )?;
    let exchange = Exchange::receive(&fixture.listener)?;
    assert!(exchange.offered("knowledge.init"));
    assert!(!exchange.offered("knowledge.save"));
    let exchange = exchange.call("knowledge.init", json!({}))?;
    assert_eq!(exchange.result()?["created"], true);
    assert!(exchange.offered("knowledge.save"));
    let exchange = exchange.call(
        "knowledge.save",
        json!({"name":"project","path":"snapshot.md","content":NOTE}),
    )?;
    assert_eq!(exchange.result()?["created"], true);
    assert_eq!(
        fs::read_to_string(project.join("knowledge/snapshot.md"))?,
        NOTE
    );
    assert!(!project.join(".rexy/config.lua").exists());
    let repeated = call("knowledge.init", json!({"session":"shared"}))?;
    assert_eq!(repeated["created"], false);
    exchange.finish(&mut call)
}

#[test]
fn direct_init_preserves_personal_collection_and_survives_restart() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let root = fixture.root.path().canonicalize()?;
    let personal = root.join("personal");
    let project = root.join("checkout");
    fs::create_dir(&personal)?;
    fs::create_dir(&project)?;
    fixture.configure(&format!(
        ", knowledge = {{ personal = {{ path = {:?}, workspaces = {{ {:?} }} }} }}",
        personal.to_str().ok_or("invalid fixture path")?,
        project.to_str().ok_or("invalid fixture path")?
    ))?;
    {
        let (_server, mut call) = fixture.open(&project, false, "work")?;
        let created = call("knowledge.init", json!({"session":"shared"}))?;
        assert_eq!(
            created,
            json!({"name":"project","path":"knowledge","writable":true,"created":true})
        );
        assert!(fs::read_dir(project.join("knowledge"))?.next().is_none());
        assert!(matches!(
            fixture.listener.accept(),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
        ));
        fs::write(project.join("knowledge/snapshot.md"), NOTE)?;
    }
    let (_server, mut call) = fixture.open(&project, false, "work")?;
    let repeated = call("knowledge.init", json!({"session":"shared"}))?;
    assert_eq!(repeated["created"], false);
    let exchange = fixture
        .start(&mut call)?
        .call("knowledge.discover", json!({}))?;
    assert_eq!(
        exchange.result()?["items"],
        json!([
            {"name":"personal","writable":false},
            {"name":"project","writable":true}
        ])
    );
    let exchange = exchange.call(
        "knowledge.read",
        json!({"name":"project","path":"snapshot.md"}),
    )?;
    assert_eq!(exchange.result()?["content"], NOTE);
    exchange.finish(&mut call)
}

#[test]
fn direct_init_refuses_read_only_and_plan() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = fixture.root.path().join("checkout");
    fs::create_dir(&project)?;
    for mode in ["read_only", "plan"] {
        let (_server, mut call) = fixture.open(&project, false, mode)?;
        let error = call("knowledge.init", json!({"session":"shared"}))
            .err()
            .ok_or("expected mode restriction")?;
        assert!(error.to_string().contains("requires Work mode"));
        assert!(!project.join("knowledge").exists());
        if mode == "read_only" {
            let exchange = fixture.start(&mut call)?;
            assert!(exchange.offered("knowledge.discover"));
            assert!(!exchange.offered("knowledge.init"));
            exchange.finish(&mut call)?;
            // Keep the server alive until the shared session is free for Plan.
            wait_for_first_run_end(&mut call)?;
        }
    }
    Ok(())
}

#[test]
fn direct_init_does_not_adopt_an_existing_directory() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = fixture.root.path().join("checkout");
    fs::create_dir_all(project.join("knowledge"))?;
    fs::write(project.join("knowledge/snapshot.md"), NOTE)?;
    let (_server, mut call) = fixture.open(&project, false, "work")?;
    let error = call("knowledge.init", json!({"session":"shared"}))
        .err()
        .ok_or("expected existing directory refusal")?;
    assert!(error.to_string().contains("already exists"));
    let exchange = fixture
        .start(&mut call)?
        .call("knowledge.discover", json!({}))?;
    assert_eq!(exchange.result()?["items"], json!([]));
    assert_eq!(
        fs::read_to_string(project.join("knowledge/snapshot.md"))?,
        NOTE
    );
    exchange.finish(&mut call)
}

#[test]
fn direct_init_does_not_override_an_alias_or_overlapping_root() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = fixture.root.path().join("checkout");
    fs::create_dir(&project)?;
    for config in [
        "knowledge = { project = { path = 'notes' } }",
        "knowledge = { team = { path = 'knowledge/nested' } }",
    ] {
        project_config(&project, config)?;
        let (_server, mut call) = fixture.open(&project, true, "work")?;
        let error = call("knowledge.init", json!({"session":"shared"}))
            .err()
            .ok_or("expected configured conflict")?;
        assert!(error.to_string().contains("conflicts"));
        assert!(!project.join("knowledge").exists());
    }
    Ok(())
}

#[test]
fn replacing_initialized_directory_does_not_transfer_authority() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = fixture.root.path().join("checkout");
    fs::create_dir(&project)?;
    let (_server, mut call) = fixture.open(&project, false, "work")?;
    call("knowledge.init", json!({"session":"shared"}))?;
    fs::rename(project.join("knowledge"), project.join("original"))?;
    fs::create_dir(project.join("knowledge"))?;
    fs::write(project.join("knowledge/existing.md"), NOTE)?;

    let error = call("knowledge.init", json!({"session":"shared"}))
        .err()
        .ok_or("expected replacement directory refusal")?;
    assert!(error.to_string().contains("original knowledge/ directory"));
    let exchange = fixture
        .start(&mut call)?
        .call("knowledge.discover", json!({}))?;
    assert_eq!(exchange.result()?["items"], json!([]));
    let exchange = exchange.call(
        "knowledge.read",
        json!({"name":"project","path":"existing.md"}),
    )?;
    assert!(exchange
        .latest()?
        .contains("knowledge_directory_unavailable"));
    exchange.finish(&mut call)
}

#[test]
fn model_init_respects_operator_tool_hook() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = fixture.root.path().join("checkout");
    fs::create_dir(&project)?;
    fixture.configure(
        ", hooks = { tool_call = function(call) if call.tool == 'knowledge.init' then return 'deny' end end }",
    )?;
    let (_server, mut call) = fixture.open(&project, false, "work")?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"init","text":"Initialize workspace knowledge."}),
    )?;
    let exchange = Exchange::receive(&fixture.listener)?.call("knowledge.init", json!({}))?;
    assert_eq!(exchange.result()?["code"], "operator_policy_denied");
    assert!(!project.join("knowledge").exists());
    exchange.finish(&mut call)
}

#[test]
fn direct_init_refuses_ignored_destination() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = fixture.root.path().join("checkout");
    fs::create_dir(&project)?;
    git_init(&project)?;
    fs::write(project.join(".gitignore"), "/knowledge/\n")?;
    let (_server, mut call) = fixture.open(&project, false, "work")?;
    let error = call("knowledge.init", json!({"session":"shared"}))
        .err()
        .ok_or("expected ignored root refusal")?;
    assert!(error.to_string().contains("ignored by Git"));
    assert!(!project.join("knowledge").exists());
    Ok(())
}

#[test]
fn saves_create_missing_parents_and_refuse_stale_revisions() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let (_server, mut call) = fixture.open(&project, true, "work")?;
    let path = "topic/snapshot.md";
    let exchange = fixture.start(&mut call)?;
    let exchange = exchange.call(
        "knowledge.save",
        json!({"name":"team","path":path,"content":NOTE}),
    )?;
    let created = exchange.result()?;
    assert_eq!(created["created"], true);
    assert_eq!(fs::read_to_string(project.join("notes").join(path))?, NOTE);
    let exchange = exchange.call(
        "knowledge.save",
        json!({"name":"team","path":path,"content":"updated","revision":created["revision"]}),
    )?;
    assert_eq!(exchange.result()?["created"], false);
    let exchange = exchange.call(
        "knowledge.save",
        json!({"name":"team","path":path,"content":"stale","revision":created["revision"]}),
    )?;
    assert!(exchange.latest()?.contains("knowledge_revision_changed"));
    assert_eq!(
        fs::read_to_string(project.join("notes").join(path))?,
        "updated"
    );
    let exchange = exchange.call(
        "knowledge.save",
        json!({"name":"reference","path":"denied.md","content":"no"}),
    )?;
    assert!(exchange.latest()?.contains("knowledge_read_only"));
    assert!(!project.join("notes/denied.md").exists());
    exchange.finish(&mut call)
}

#[test]
fn project_search_excludes_protected_ignored_and_nested_paths() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let notes = project.join("notes");
    fs::create_dir_all(notes.join("nested"))?;
    git_init(&notes.join("nested"))?;
    fs::write(project.join(".gitignore"), "notes/ignored.md\n")?;
    for path in [
        "snapshot.md",
        "ignored.md",
        "nested/notes.md",
        ".hidden.md",
        "AGENTS.md",
        "private.md",
        "notes.txt",
    ] {
        fs::write(notes.join(path), NOTE)?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("snapshot.md", notes.join("link.md"))?;
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let exchange = fixture.start(&mut call)?;
    assert!(!exchange.offered("knowledge.save"));
    assert!(!exchange.input.to_string().contains("violet checksum"));
    let exchange = exchange.call(
        "knowledge.find",
        json!({"name":"team","query":"violet checksum"}),
    )?;
    let result = exchange.result()?;
    let hits = result["items"].as_array().ok_or("missing results")?;
    assert_eq!(hits.len(), 1, "{result}");
    assert_eq!(hits[0]["path"], "snapshot.md");
    let mut exchange = exchange;
    for path in ["ignored.md", "nested/notes.md"] {
        exchange = exchange.call("knowledge.read", json!({"name":"team","path":path}))?;
        assert_eq!(exchange.result()?["code"], "knowledge_source_unavailable");
    }
    let store = fixture.store()?;
    for path in ["AGENTS.md", "../outside.md"] {
        exchange = exchange.rejected(
            &store,
            "knowledge.read",
            json!({"name":"team","path":path}),
            "knowledge_path_protected",
        )?;
    }
    exchange.finish(&mut call)
}

#[test]
fn find_path_reaches_note_beyond_directory_hit_limit() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let notes = project.join("notes");
    for index in 0..36 {
        fs::write(notes.join(format!("{index:02}.md")), "# Shared heading\n")?;
    }
    let target_path = "35.md";
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let exchange = fixture.start(&mut call)?.call(
        "knowledge.find",
        json!({"name":"team","directory":".","query":"Shared heading"}),
    )?;
    let result = exchange.result()?;
    let hits = result["items"].as_array().ok_or("missing hits")?;
    assert_eq!(hits.len(), 32);
    assert!(hits.iter().all(|hit| hit["path"] != target_path));
    assert_eq!(result["truncated"], true);

    let exchange = exchange.call(
        "knowledge.find",
        json!({"name":"team","path":target_path,"query":"Shared heading"}),
    )?;
    let result = exchange.result()?;
    let hits = result["items"].as_array().ok_or("missing hits")?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["path"], target_path);
    assert_eq!(hits[0]["match_offset"], 2);
    assert_eq!(result["truncated"], false);
    assert_eq!(result["incomplete"], false);
    exchange.finish(&mut call)
}

#[test]
fn find_path_rejects_conflicting_and_denied_targets() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let notes = project.join("notes");
    fs::write(project.join(".gitignore"), "notes/ignored.md\n")?;
    for path in ["AGENTS.md", "ignored.md", "visible.md"] {
        fs::write(notes.join(path), NOTE)?;
    }
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let store = fixture.store()?;
    let exchange = fixture.start(&mut call)?.rejected(
        &store,
        "knowledge.find",
        json!({"name":"team","directory":".","path":"visible.md","query":"violet"}),
        "invalid_knowledge_arguments",
    )?;
    let exchange = exchange.rejected(
        &store,
        "knowledge.find",
        json!({"name":"team","path":"AGENTS.md","query":"violet"}),
        "knowledge_path_protected",
    )?;
    let exchange = exchange.call(
        "knowledge.find",
        json!({"name":"team","path":"ignored.md","query":"violet"}),
    )?;
    assert_eq!(exchange.result()?["code"], "knowledge_source_unavailable");
    exchange.finish(&mut call)
}

#[test]
fn legacy_pins_survive_restart_without_offering_retired_tools() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let (server, call) = fixture.open(&project, false, "read_only")?;
    drop(call);
    drop(server);
    let retired = [
        harness_store::ToolPin {
            name: "knowledge.search",
            version: "1",
        },
        harness_store::ToolPin {
            name: "knowledge.open",
            version: "1",
        },
    ];
    let mut store = fixture.store()?;
    store.pin_owned_session_tools("rexy-user", &retired)?;
    let pins = store.session_tools("shared")?;
    for tool in &retired {
        assert!(
            pins.iter()
                .any(|pin| pin.name == tool.name && pin.version == tool.version),
            "missing legacy pin {}@{} for session shared",
            tool.name,
            tool.version
        );
    }
    drop(store);
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let exchange = fixture.start(&mut call)?;
    assert!(!exchange.offered("knowledge.search"));
    assert!(!exchange.offered("knowledge.open"));
    assert!(exchange.offered("knowledge.find"));
    let exchange = exchange.call("knowledge.find", json!({"name":"team","query":"violet"}))?;
    assert_eq!(exchange.result()?["items"], json!([]));
    exchange.finish(&mut call)
}

#[test]
fn large_note_pages_keep_exact_content_and_check_revision() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let body = format!("{}{}", "é\r\n".repeat(8000), NOTE);
    let file = project.join("notes/large.md");
    fs::write(&file, &body)?;
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let mut exchange = fixture
        .start(&mut call)?
        .call("knowledge.read", json!({"name":"team","path":"large.md"}))?;
    let first = exchange.result()?;
    let first_offset = first["next_offset"]
        .as_u64()
        .ok_or("missing continuation")?;
    let revision = &first["revision"];
    let mut content = first["content"]
        .as_str()
        .ok_or("missing first page")?
        .to_owned();
    let mut next = Some(first_offset);
    while let Some(offset) = next {
        exchange = exchange.call(
            "knowledge.read",
            json!({"name":"team","path":"large.md","offset":offset,"revision":revision}),
        )?;
        let page = exchange.result()?;
        content.push_str(page["content"].as_str().ok_or("missing page")?);
        next = page["next_offset"].as_u64();
        assert!(next.is_none_or(|next| next > offset));
    }
    assert_eq!(content, body);
    fs::write(file, "externally replaced")?;
    let exchange = exchange.call(
        "knowledge.read",
        json!({"name":"team","path":"large.md","offset":first_offset,"revision":revision}),
    )?;
    assert!(exchange.latest()?.contains("knowledge_revision_changed"));
    exchange.finish(&mut call)
}

#[test]
fn metadata_pages_reach_the_ninth_note_without_changing_plain_list() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    for index in 0..8 {
        fs::write(project.join(format!("notes/{index}.md")), NOTE)?;
    }
    fs::write(
        project.join("notes/8.md"),
        "---\r\ntitle: Last note\r\ndescription: Ninth result\r\ntags: [rexy]\r\n---\r\nBody\r\n",
    )?;
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let exchange = fixture
        .start(&mut call)?
        .call("knowledge.list", json!({"name":"team"}))?;
    let plain = exchange.result()?;
    assert_eq!(plain["items"][8], "8.md");
    assert!(plain.get("next_after").is_none());

    let exchange = exchange.call(
        "knowledge.list",
        json!({"name":"team","include_metadata":true}),
    )?;
    let first = exchange.result()?;
    assert_eq!(first["items"][0], json!({"path":"0.md"}));
    assert_eq!(first["next_after"], "7.md");

    let exchange = exchange.call(
        "knowledge.list",
        json!({"name":"team","include_metadata":true,"after":first["next_after"]}),
    )?;
    let second = exchange.result()?;
    assert_eq!(
        second["items"][0]["metadata"],
        json!({
            "title":"Last note", "description":"Ninth result", "tags":["rexy"],
        })
    );
    assert!(second["next_after"].is_null());
    exchange.finish(&mut call)
}

#[test]
fn find_jumps_to_each_duplicate_in_nested_crlf_sections() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let prefix = format!("{} ", "é".repeat(45));
    let line = format!("{prefix}needle needle");
    let first_section = "# Outer\r\n\r\n## Repeat\r\n\r\n";
    let next_section = "\r\n\r\n## Repeat\r\n\r\n";
    let body = format!("{first_section}{line}{next_section}{line}\r\n");
    fs::write(project.join("notes/jump.md"), &body)?;
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let exchange = fixture
        .start(&mut call)?
        .call("knowledge.find", json!({"name":"team","query":"needle"}))?;
    let result = exchange.result()?;
    let hits = result["items"].as_array().ok_or("missing hits")?;
    assert_eq!(hits.len(), 2);

    let mut exchange = exchange.call(
        "knowledge.outline",
        json!({"name":"team","path":"jump.md","offset":0}),
    )?;
    let outline = exchange.result()?;
    let second_start = first_section.len() + line.len() + next_section.len();
    for (hit, start, line_number, section) in [
        (&hits[0], first_section.len(), 5, 1),
        (&hits[1], second_start, 9, 3),
    ] {
        assert_eq!(hit["line"], line_number);
        assert_eq!(hit["match_offset"], start + prefix.len());
        assert_eq!(hit["offset"], start + 10);
        assert_eq!(hit["text"], &line[10..]);
        let revision = &hit["revision"];
        assert_eq!(*revision, outline["revision"]);
        exchange = exchange.call(
            "knowledge.outline",
            json!({"name":"team","path":hit["path"],"at_byte":hit["match_offset"],"revision":revision}),
        )?;
        assert_eq!(
            exchange.result()?,
            json!({
                "name":"team", "path":"jump.md", "revision":revision, "next_offset":null,
                "items":[outline["items"][0], outline["items"][section], outline["items"][section + 1]],
            })
        );
    }
    exchange.finish(&mut call)
}

#[test]
fn outline_jump_checks_revision_and_byte_boundaries() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let file = project.join("notes/jump.md");
    let body = "\r\né\r\n\r\n# Next\r\n";
    fs::write(&file, body)?;
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let store = fixture.store()?;
    let exchange = fixture.start(&mut call)?.rejected(
        &store,
        "knowledge.outline",
        json!({"name":"team","path":"jump.md","at_byte":0}),
        "knowledge_at_byte_requires_revision",
    )?;
    let exchange = exchange.call("knowledge.outline", json!({"name":"team","path":"jump.md"}))?;
    let outline = exchange.result()?;
    let revision = &outline["revision"];
    let mut exchange = exchange.rejected(
        &store,
        "knowledge.outline",
        json!({"name":"team","path":"jump.md","at_byte":0,"offset":0,"revision":revision}),
        "invalid_knowledge_arguments",
    )?;
    for at_byte in [3, body.len(), body.len() + 1] {
        exchange = exchange.call(
            "knowledge.outline",
            json!({"name":"team","path":"jump.md","at_byte":at_byte,"revision":revision}),
        )?;
        assert_eq!(exchange.result()?["code"], "knowledge_invalid_offset");
    }
    let exchange = exchange.call(
        "knowledge.outline",
        json!({"name":"team","path":"jump.md","at_byte":0,"revision":revision}),
    )?;
    let gap = exchange.result()?;
    assert_eq!(gap["items"], json!([]));
    assert!(gap["next_offset"].is_null());

    fs::write(&file, "# Changed\n")?;
    let exchange = exchange.call(
        "knowledge.outline",
        json!({"name":"team","path":"jump.md","at_byte":0,"revision":revision}),
    )?;
    assert_eq!(exchange.result()?["code"], "knowledge_revision_changed");
    exchange.finish(&mut call)
}

#[test]
fn warm_outline_and_selector_read_still_check_the_current_file() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let file = project.join("notes/current.md");
    fs::write(&file, "# Old\n\nalpha\n")?;
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let target = json!({"name":"team", "path":"current.md"});
    let exchange = fixture
        .start(&mut call)?
        .call("knowledge.outline", target.clone())?;
    let original = exchange.result()?;

    fs::write(&file, "# New\n\nbravo\n")?;
    let exchange = exchange.call(
        "knowledge.read",
        json!({"name":"team", "path":"current.md", "revision":original["revision"], "selector":"block:1"}),
    )?;
    assert_eq!(exchange.result()?["code"], "knowledge_revision_changed");

    let exchange = exchange.call("knowledge.outline", target)?;
    let current = exchange.result()?;
    assert_ne!(current["revision"], original["revision"]);
    assert_eq!(current["items"][0]["title"], "New");

    let exchange = exchange.call(
        "knowledge.read",
        json!({"name":"team", "path":"current.md", "revision":current["revision"], "selector":"block:01"}),
    )?;
    assert_eq!(exchange.result()?["code"], "knowledge_invalid_selector");

    fs::remove_file(&file)?;
    let exchange = exchange.call(
        "knowledge.read",
        json!({"name":"team", "path":"current.md", "revision":current["revision"], "selector":"block:1"}),
    )?;
    assert_eq!(exchange.result()?["code"], "workspace_path_unavailable");
    exchange.finish(&mut call)
}

#[test]
fn outlines_page_duplicate_sections_and_targeted_reads_keep_source() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let long = format!("{}\r\n", "é".repeat(5000));
    let first = "# Repeat\r\n\r\n```md\r\n# Not a heading\r\n```\r\n\r\n";
    let body = format!(
        "---\r\ntitle: Test\r\n---\r\n{first}{}# Repeat\r\n\r\n{long}",
        "ordinary prose\r\n\r\n".repeat(30),
    );
    fs::write(project.join("notes/large.md"), &body)?;
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let exchange = fixture.start(&mut call)?.call(
        "knowledge.outline",
        json!({"name":"team","path":"large.md"}),
    )?;
    assert!(!exchange.offered("knowledge.edit"));
    let first_page = exchange.result()?;
    assert!(!exchange.latest()?.contains("ordinary prose"));
    assert!(!exchange.latest()?.contains("Not a heading"));
    assert_eq!(first_page["items"][0]["kind"], "frontmatter");
    let first_section = &first_page["items"][1];
    assert_eq!(first_section["title"], "Repeat");
    assert_eq!(first_page["items"][2]["kind"], "code");
    assert_eq!(first_page["items"][2]["parent"], first_section["selector"]);

    let revision = &first_page["revision"];
    let exchange = exchange.call("knowledge.read", json!({
        "name":"team", "path":"large.md", "selector":first_section["selector"], "revision":revision,
    }))?;
    assert_eq!(
        exchange.result()?["content"],
        format!("{first}{}", "ordinary prose\r\n\r\n".repeat(30))
    );

    let exchange = exchange.call("knowledge.outline", json!({
        "name":"team", "path":"large.md", "offset":first_page["next_offset"], "revision":revision,
    }))?;
    let second_page = exchange.result()?;
    let items = second_page["items"]
        .as_array()
        .ok_or("missing second page")?;
    let section = items
        .iter()
        .find(|item| item["kind"] == "section")
        .ok_or("missing section")?;
    let paragraph = items.last().ok_or("missing paragraph")?;
    assert_eq!(section["title"], "Repeat");
    assert_ne!(section["selector"], first_section["selector"]);
    assert_eq!(paragraph["parent"], section["selector"]);
    let selector = &paragraph["selector"];

    let exchange = exchange.call(
        "knowledge.read",
        json!({
            "name":"team", "path":"large.md", "selector":selector, "revision":revision,
        }),
    )?;
    let start = exchange.result()?;
    let exchange = exchange.call(
        "knowledge.read",
        json!({
            "name":"team", "path":"large.md", "selector":selector, "revision":revision,
            "offset":start["next_offset"].as_u64().ok_or("missing read cursor")?,
        }),
    )?;
    let end = exchange.result()?;
    let selected = format!(
        "{}{}",
        start["content"].as_str().ok_or("missing start")?,
        end["content"].as_str().ok_or("missing end")?
    );
    assert_eq!(
        selected.trim_end_matches(['\r', '\n']),
        long.trim_end_matches(['\r', '\n'])
    );
    assert!(end["next_offset"].is_null());
    exchange.finish(&mut call)
}

#[test]
fn tiny_edit_in_large_note_changes_only_the_selected_duplicate() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    let file = project.join("notes/large.md");
    let prefix = format!("# Large\r\n\r\n{}\r\n\r\n", "λ".repeat(15 * 1024));
    let original = format!("{prefix}same é\r\n\r\nsame é");
    fs::write(&file, &original)?;
    let (_server, mut call) = fixture.open(&project, true, "work")?;
    let exchange = fixture.start(&mut call)?.call(
        "knowledge.outline",
        json!({"name":"team","path":"large.md"}),
    )?;
    let outline = exchange.result()?;
    let items = outline["items"].as_array().ok_or("missing items")?;
    let selected = items.last().ok_or("missing duplicate paragraph")?;
    assert_eq!(selected["kind"], "paragraph");

    let edit = json!({
        "name":"team", "path":"large.md", "revision":outline["revision"],
        "selector":selected["selector"], "operation":"replace", "content":"new Ω",
    });
    let exchange = exchange.call("knowledge.edit", edit.clone())?;
    assert_ne!(exchange.result()?["revision"], outline["revision"]);
    assert_eq!(
        fs::read(&file)?,
        format!("{prefix}same é\r\n\r\nnew Ω").into_bytes()
    );

    let exchange = exchange.call("knowledge.edit", edit)?;
    assert!(exchange.latest()?.contains("knowledge_revision_changed"));
    assert_eq!(
        fs::read(&file)?,
        format!("{prefix}same é\r\n\r\nnew Ω").into_bytes()
    );
    exchange.finish(&mut call)
}

#[test]
fn code_mode_jumps_past_the_outline_read_budget() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    // Two entries per section put the target beyond 32 pages of 24 entries.
    let prefix = "# Repeat\n\nfiller\n\n".repeat(400);
    let body = format!("{prefix}# Target\n\nCheck the violet checksum.\n");
    fs::write(project.join("notes/jump.md"), body)?;
    let (_server, mut call) = fixture.open(&project, true, "read_only")?;
    let exchange = fixture.start(&mut call)?;
    if !exchange.offered("tools.execute") {
        assert!(
            !cfg!(target_os = "macos") && std::env::var_os("REXY_TEST_LUA_CONFINEMENT").is_none()
        );
        return exchange.finish(&mut call);
    }
    let code = r"
        local found = rexy.call('knowledge.find', {
            name='team', path='jump.md', query='violet',
        })
        local hit = assert(found.items[1], 'missing hit')
        local outline = rexy.call('knowledge.outline', {
            name='team', path=hit.path, revision=hit.revision, at_byte=hit.match_offset,
        })
        assert(#outline.items == 2 and outline.next_offset == rexy.json.null)
        assert(outline.items[1].title == 'Target')
        local block = outline.items[2]
        assert(block.kind == 'paragraph' and block.parent == outline.items[1].selector)
        local read = rexy.call('knowledge.read', {
            name='team', path=hit.path, revision=outline.revision, selector=block.selector,
        })
        assert(read.content == 'Check the violet checksum.\n')
        return 'jump completed'
    ";
    let exchange = exchange.call("tools.execute", json!({"code":code}))?;
    assert!(exchange.latest()?.contains("jump completed"));
    exchange.finish(&mut call)
}

#[test]
fn code_mode_navigates_aliases_but_cannot_write_in_work() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    fs::write(project.join("notes/snapshot.md"), NOTE)?;
    let (_server, mut call) = fixture.open(&project, true, "work")?;
    let exchange = fixture.start(&mut call)?;
    if !exchange.offered("tools.execute") {
        assert!(
            !cfg!(target_os = "macos") && std::env::var_os("REXY_TEST_LUA_CONFINEMENT").is_none()
        );
        return exchange.finish(&mut call);
    }
    let code = r"
        local notes = rexy.call('knowledge.list', {name='team', include_metadata=true})
        for _, note in ipairs(notes.items) do
            if note.metadata and note.metadata.description then
                return note.metadata.description
            end
        end
        local outline = rexy.call('knowledge.outline', {name='team', path='snapshot.md'})
        for _, item in ipairs(outline.items) do
            if item.kind == 'paragraph' then
                return rexy.call('knowledge.read', {
                    name='team', path='snapshot.md', selector=item.selector, revision=outline.revision,
                }).content
            end
        end
        return 'missing paragraph'
    ";
    let exchange = exchange.call("tools.execute", json!({"code": code}))?;
    assert!(exchange.latest()?.contains("violet checksum"));
    let exchange = exchange.call(
        "tools.execute",
        json!({"code": "return rexy.call('knowledge.init', {})"}),
    )?;
    assert!(
        exchange.latest()?.contains("program_tool_denied")
            || exchange.latest()?.contains("program_tool_not_offered")
    );
    assert!(!project.join("knowledge").exists());
    let exchange = exchange.call("tools.execute", json!({"code": "return rexy.call('knowledge.save', {name='team', path='denied.md', content='no'})"}))?;
    assert!(!project.join("notes/denied.md").exists());
    assert!(
        exchange.latest()?.contains("program_tool_denied")
            || exchange.latest()?.contains("program_tool_not_offered")
    );
    let exchange = exchange.call(
        "tools.execute",
        json!({"code": "return rexy.call('knowledge.edit', {name='team', path='snapshot.md'})"}),
    )?;
    assert!(
        exchange.latest()?.contains("program_tool_denied")
            || exchange.latest()?.contains("program_tool_not_offered")
    );
    assert_eq!(
        fs::read(project.join("notes/snapshot.md"))?,
        NOTE.as_bytes()
    );
    exchange.finish(&mut call)
}

#[test]
fn desktop_notes_are_explicit_scoped_and_revision_checked() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let root = fixture.root.path().canonicalize()?;
    let project = root.join("checkout");
    let other = root.join("other");
    let personal = root.join("notes");
    fs::create_dir_all(project.join("knowledge"))?;
    fs::create_dir(&other)?;
    fs::create_dir(&personal)?;
    let note = personal.join("snapshot.md");
    fs::write(&note, format!("{NOTE}\n## Other\nPrivate detail.\n"))?;
    fixture.configure(&format!(
        ", knowledge = {{ personal = {{ writable = true, path = {:?}, workspaces = {{ {:?} }} }} }}",
        personal.to_str().ok_or("invalid path")?, project.to_str().ok_or("invalid path")?
    ))?;
    for (path, desktop, standalone) in [
        (&other, true, false),
        (&project, false, false),
        (&project, true, true),
        (&project, true, false),
    ] {
        let (_server, mut call) = connect_configured(&root, path, &fixture.config, false, |cmd| {
            cmd.env("REXY_DESKTOP", if desktop { "1" } else { "0" })
                .env("REXY_CHAT_ONLY", if standalone { "1" } else { "0" });
        })?;
        call("initialize", json!({"version": VERSION}))?;
        call("session.open", json!({"session":"shared"}))?;
        if !standalone {
            call("session.mode", json!({"session":"shared","mode":"plan"}))?;
        }
        assert!(call(
            "knowledge.browse",
            json!({"session":"unknown","operation":"discover","arguments":{}})
        )
        .is_err());
        let mut browse = |operation: &str, arguments: Value| {
            call(
                "knowledge.browse",
                json!({"session":"shared","operation":operation,"arguments":arguments}),
            )
        };
        let discovered = browse("discover", json!({}));
        if !desktop || standalone {
            assert!(discovered.is_err());
            continue;
        }
        let target = json!({"name":"personal","path":"snapshot.md"});
        if path == &other {
            assert_eq!(discovered?, json!({"items":[]}));
            assert!(browse("read", target).is_err());
            continue;
        }
        assert_eq!(discovered?, json!({"items":[{"name":"personal"}]}));
        for operation in ["init", "save", "edit", "knowledge.save"] {
            assert!(browse(operation, json!({})).is_err());
        }
        assert!(browse("read", json!({"name":"personal","path":"../other.md"})).is_err());
        let list = browse("list", json!({"name":"personal","include_metadata":true}))?;
        assert_eq!(list["items"][0]["path"], "snapshot.md");
        let hits = browse("find", json!({"name":"personal","query":"violet"}))?;
        let outline = browse("outline", target.clone())?;
        assert_eq!(outline["revision"], hits["items"][0]["revision"]);
        let selection = json!({"name":"personal","path":"snapshot.md",
            "revision":outline["revision"],"selector":outline["items"][0]["selector"]});
        let excerpt = browse("read", selection.clone())?;
        let content = excerpt["content"].as_str().ok_or("missing note")?;
        assert!(content.contains("violet") && !content.contains("Private detail"));
        fs::write(&note, "## Replacement\nNew contents")?;
        assert!(browse("read", selection).is_err());
        assert_eq!(
            browse("read", target)?["content"],
            "## Replacement\nNew contents"
        );
    }
    Ok(())
}

#[test]
fn desktop_notes_respect_the_original_terminal_registration() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let root = fixture.root.path().canonicalize()?;
    let project = root.join("sample");
    fs::create_dir(&project)?;
    {
        let (_server, mut call) = fixture.open(&project, false, "work")?;
        call("knowledge.init", json!({"session":"shared"}))?;
    }
    // The test server uses --state-dir state. Give the default terminal state only
    // the original registration. No terminal session database is needed by Desktop.
    let account = root
        .join("account-state")
        .join(if cfg!(windows) { "Rexy" } else { "rexy" });
    fs::create_dir_all(&account)?;
    let registration = fs::read_dir(root.join("state"))?
        .filter_map(Result::ok)
        .find(|f| f.file_name().to_string_lossy().starts_with("knowledge-"))
        .ok_or("missing registration")?;
    let saved = account.join(registration.file_name());
    fs::rename(registration.path(), &saved)?;
    let file = project.join("knowledge/note.md");
    fs::write(&file, NOTE)?;
    let (_server, mut call) = connect_configured(&root, &project, &fixture.config, false, |cmd| {
        cmd.env("REXY_DESKTOP", "1").env_remove("REXY_CHAT_ONLY");
    })?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"viewer"}))?;
    let read = json!({"session":"viewer","operation":"read","arguments":{"name":"project","path":"note.md"}});
    assert!(call("knowledge.browse", read.clone()).is_err());
    call("session.mode", json!({"session":"viewer","mode":"plan"}))?;
    assert_eq!(call("knowledge.browse", read.clone())?["content"], NOTE);
    call(
        "session.mode",
        json!({"session":"viewer","mode":"edit_files"}),
    )?;
    let catalog = call(
        "knowledge.browse",
        json!({"session":"viewer","operation":"discover","arguments":{}}),
    )?;
    let revision = call("knowledge.browse", read.clone())?["revision"].clone();
    let mut apply = json!({"session":"viewer","request":"replace","change":{
        "directory":catalog["items"][0]["directory"],"name":"project","path":"note.md",
        "content":"New text","revision":revision}});
    let updated = call("knowledge.apply", apply.clone())?;
    assert_eq!(fs::read_to_string(&file)?, "New text");
    apply["change"]["revision"] = updated["revision"].clone();
    apply["change"]["content"] = json!("No access");
    fs::rename(&saved, root.join("revoked"))?;
    assert!(call("knowledge.apply", apply.clone()).is_err());
    assert_eq!(fs::read_to_string(&file)?, "New text");
    assert!(call("knowledge.browse", read.clone()).is_err());
    fs::rename(root.join("revoked"), &saved)?;
    fs::rename(project.join("knowledge"), project.join("old"))?;
    fs::create_dir(project.join("knowledge"))?;
    fs::write(&file, "New text")?;
    assert!(call("knowledge.apply", apply).is_err());
    assert_eq!(fs::read_to_string(&file)?, "New text");
    assert!(call("knowledge.browse", read).is_err());
    Ok(())
}

#[test]
fn desktop_notes_apply_only_reviewed_revisions_in_writable_collections() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let root = fixture.root.path().canonicalize()?;
    let project = root.join("checkout");
    let notes = root.join("notes");
    let read_only = root.join("reference");
    for folder in [&project, &notes, &read_only] {
        fs::create_dir(folder)?;
    }
    fixture.configure(&format!(
        ", knowledge = {{ team = {{ writable = true, path = {notes:?}, workspaces = {{ {project:?} }} }}, reference = {{ path = {read_only:?}, workspaces = {{ {project:?} }} }} }}"
    ))?;
    let (_server, mut call) = connect_configured(&root, &project, &fixture.config, false, |cmd| {
        cmd.env("REXY_DESKTOP", "1").env_remove("REXY_CHAT_ONLY");
    })?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"editor"}))?;
    let mode = |value: &str| json!({"session":"editor","mode":value});
    call("session.mode", mode("plan"))?;
    let catalog = call(
        "knowledge.browse",
        json!({"session":"editor","operation":"destinations","arguments":{}}),
    )?;
    assert_eq!(catalog["items"][0], json!({"name":"reference"}));
    let identity = catalog["items"][1]["directory"]
        .as_str()
        .ok_or("missing writable destination")?;
    let file = notes.join("trails/plan.md");
    let text = "# Trail\n\n## North\n\nOriginal\n\n## South\n\nUntouched\n";
    let mut create = json!({"session":"editor","request":"first","change":{
        "directory":identity,"name":"team","path":"trails/plan.md","content":text}});
    for (field, invalid) in [
        ("path", json!("../leak.md")),
        ("path", json!("AGENTS.md")),
        ("content", json!(" ")),
        ("content", json!("a".repeat(16385))),
        ("name", json!("reference")),
        ("directory", json!("wrong")),
        ("selector", json!("section:0")),
    ] {
        let mut bad = create.clone();
        bad["change"][field] = invalid;
        assert!(call("desktop.save_note_v1", bad.clone()).is_err());
        assert!(call("knowledge.apply", bad).is_err());
    }
    assert!(!file.exists());
    assert!(!read_only.join("trails/plan.md").exists());
    call("session.mode", mode("plan"))?;
    assert!(call("knowledge.apply", create.clone()).is_err());
    assert!(!file.exists());
    let mut manual = create.clone();
    manual["change"]["path"] = json!("manual.md");
    let written = call("desktop.save_note_v1", manual.clone())?;
    assert_eq!(fs::read_to_string(notes.join("manual.md"))?, text);
    manual["change"]["revision"] = written["revision"].clone();
    manual["change"]["content"] = json!("My edit");
    assert!(call("knowledge.apply", manual.clone()).is_err());
    call("desktop.save_note_v1", manual.clone())?;
    assert!(call("desktop.save_note_v1", manual).is_err());
    assert_eq!(fs::read_to_string(notes.join("manual.md"))?, "My edit");
    call("session.mode", mode("review"))?;
    let saved = call("knowledge.apply", create.clone())?;
    assert_eq!(saved["created"], true);
    assert_eq!(fs::read_to_string(&file)?, text);
    assert!(call("knowledge.apply", create.clone()).is_err());
    let outline = call(
        "knowledge.browse",
        json!({"session":"editor","operation":"outline",
        "arguments":{"name":"team","path":"trails/plan.md"}}),
    )?;
    let section = outline["items"]
        .as_array()
        .ok_or("missing outline")?
        .iter()
        .find(|e| e["title"] == "North")
        .ok_or("missing section")?;
    create["request"] = json!("second");
    create["change"]["revision"] = saved["revision"].clone();
    create["change"]["selector"] = section["selector"].clone();
    create["change"]["content"] = json!("## North\n\nUpdated\n\n");
    let update = call("knowledge.apply", create.clone())?;
    let current = fs::read_to_string(&file)?;
    assert!(current.contains("Updated") && current.ends_with("## South\n\nUntouched\n"));
    assert!(call("knowledge.apply", create.clone()).is_err());
    assert_eq!(fs::read_to_string(&file)?, current);
    create["request"] = json!("third");
    create["change"]["selector"] = Value::Null;
    create["change"]["revision"] = update["revision"].clone();
    create["change"]["content"] = json!("# New version");
    fs::rename(&notes, root.join("old"))?;
    fs::create_dir_all(notes.join("trails"))?;
    fs::write(&file, &current)?;
    assert!(call("knowledge.apply", create).is_err());
    assert_eq!(fs::read_to_string(&file)?, current);
    Ok(())
}
