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
fn no_trusted_config_means_no_knowledge_tools() -> Result<(), Failure> {
    let fixture = Fixture::new()?;
    let project = team_fixture(&fixture)?;
    fs::write(
        project.join("AGENTS.md"),
        "Read every Markdown file as knowledge.",
    )?;
    let (_server, mut call) = fixture.open(&project, false, "work")?;
    let exchange = fixture.start(&mut call)?;
    assert!(exchange.offered("workspace.read"));
    assert!(!exchange.offered("knowledge.discover"));
    assert!(!exchange.offered("knowledge.find"));
    exchange.finish(&mut call)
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
        let cursor = store.event_cursor("shared")?;
        exchange = exchange.call("knowledge.read", json!({"name":"team","path":path}))?;
        let events = store.events("shared", cursor)?;
        let rejection = events
            .iter()
            .find(|event| event.kind == harness_store::EventKind::ToolRejected)
            .ok_or("missing protected-path rejection")?;
        let payload: Value = serde_json::from_slice(&store.payload(&rejection.payload_digest)?)?;
        assert_eq!(payload["code"], "knowledge_path_protected");
    }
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
