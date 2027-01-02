//! Verifies durable session behavior through the real server process.

use rexy_protocol::{
    read_frame, write_frame, ActivityItem, Call, ContextReport, Event, EventItem, EventPage,
    QueueChange, QueuedPrompt, Reply, ReplyBody, ToolOutcome, WorkStep, JSON_RPC, VERSION,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod support;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[test]
fn desktop_reports_occupied_history_without_displacing_the_owner() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut owner = Server::start(root.path(), 0)?;
    for chat in ["0", "1"] {
        let duplicate = Server::start_configured(root.path(), "project", 0, &[], |command| {
            command.env("REXY_DESKTOP", "1").env("REXY_CHAT_ONLY", chat);
        });
        let error = duplicate.err().ok_or("duplicate took the lock")?;
        let subject = if chat == "1" {
            "standalone chats"
        } else {
            "project"
        };
        assert!(error.to_string().contains(subject), "{error}");
    }
    owner.open("still-in-use")?;
    Ok(())
}

struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Server {
    fn start(root: &Path, delay: u64) -> Result<Self> {
        Self::with_options(root, delay, &[])
    }

    /// Starts a server whose commands use the isolated sandbox, not the host.
    fn sandboxed(root: &Path, delay: u64) -> Result<Self> {
        let config = root.join("sandboxed.lua");
        std::fs::write(&config, "return { permissions = { host = false } }")?;
        let config = config
            .to_str()
            .ok_or("config path is not UTF-8")?
            .to_owned();
        Self::with_options(root, delay, &["--config", &config])
    }

    fn with_options(root: &Path, delay: u64, options: &[&str]) -> Result<Self> {
        Self::in_workspace(root, "project", delay, options)
    }

    fn in_workspace(root: &Path, name: &str, delay: u64, options: &[&str]) -> Result<Self> {
        Self::start_configured(root, name, delay, options, |command| {
            // Only probe the large guest when the test run explicitly selects it.
            if cfg!(target_os = "macos") && std::env::var_os("REXY_MACOS_DEV_SANDBOX_DIR").is_none()
            {
                command.env("REXY_MACOS_DEV_SANDBOX_DIR", root.join("no-rust-guest"));
            }
        })
    }

    fn start_configured(
        root: &Path,
        name: &str,
        delay: u64,
        options: &[&str],
        setup: impl FnOnce(&mut Command),
    ) -> Result<Self> {
        let workspace = root.join(name);
        std::fs::create_dir_all(&workspace)?;
        let binary = std::env::var_os("REXY_TEST_SERVER")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_rexy-server").into());
        let mut command = Command::new(binary);
        // The guest cache uses the default state directory even with --state-dir.
        // Keep both the cache and interrupted VM runs inside the fixture.
        #[cfg(target_os = "macos")]
        command
            .env("TMPDIR", root)
            .env("XDG_STATE_HOME", root)
            .env_remove("REXY_MACOS_DEV_CACHE_DIR");
        command
            .args(["--offline", "--offline-delay-ms", &delay.to_string()])
            .args(options)
            .arg("--workspace")
            .arg(workspace)
            .arg("--state-dir")
            .arg(root.join("state"))
            .env_remove("OPENAI_API_KEY")
            .env_remove("HARNESS_OPENAI_API_KEY")
            .stdin(Stdio::piped())
            .env_remove("REXY_GOAL_REGISTRY")
            .stdout(Stdio::piped());
        setup(&mut command);
        let mut child = command.spawn()?;
        let input = child.stdin.take().ok_or("input unavailable")?;
        let output = BufReader::new(child.stdout.take().ok_or("output unavailable")?);
        let mut server = Self {
            child,
            input,
            output,
            id: 0,
        };
        server.call(&Call::Initialize { version: VERSION })?;
        Ok(server)
    }

    fn reply(&mut self, call: &Call) -> Result<ReplyBody> {
        self.id += 1;
        let mut request = serde_json::to_value(call)?;
        request["jsonrpc"] = JSON_RPC.into();
        request["id"] = self.id.into();
        write_frame(&mut self.input, &request)?;
        let frame = read_frame(&mut self.output)?.ok_or("missing response")?;
        let reply: Reply = serde_json::from_slice(&frame)?;
        assert_eq!(reply.id, Some(self.id));
        assert_eq!(reply.jsonrpc, JSON_RPC);
        Ok(reply.body)
    }

    fn call(&mut self, call: &Call) -> Result<Value> {
        match self.reply(call)? {
            ReplyBody::Success { result } => Ok(result),
            ReplyBody::Failure { error } => Err(error.message.into()),
        }
    }

    fn open(&mut self, session: &str) -> Result<Value> {
        self.call(&Call::Open {
            session: session.into(),
            inherit_from: None,
            recent: false,
        })
    }

    fn send(&mut self, session: &str, message_id: &str, text: &str) -> Result<Value> {
        self.call(&Call::Send {
            session: session.into(),
            message_id: message_id.into(),
            text: text.into(),
        })
    }

    fn history(&mut self, session: &str, after: i64) -> Result<EventPage> {
        let value = self.call(&Call::Events {
            session: session.into(),
            after,
        })?;
        Ok(serde_json::from_value(value)?)
    }

    fn sandbox_info(&mut self) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let info = self.call(&Call::Initialize { version: VERSION })?;
            if info["sandbox"]["startup"] != "starting"
                && info["sandbox"]["development"]["starting"] != true
            {
                return Ok(info);
            }
            if Instant::now() >= deadline {
                return Err("The sandbox check did not finish".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn until(
        &mut self,
        session: &str,
        after: i64,
        done: impl Fn(&EventPage, &[Event]) -> bool,
    ) -> Result<(i64, Vec<Event>)> {
        self.until_within(session, after, Duration::from_secs(8), done)
    }

    /// Waits up to `limit`; native guest runs include a virtual machine boot.
    fn until_within(
        &mut self,
        session: &str,
        after: i64,
        limit: Duration,
        done: impl Fn(&EventPage, &[Event]) -> bool,
    ) -> Result<(i64, Vec<Event>)> {
        let mut cursor = after;
        let mut events = Vec::new();
        let deadline = Instant::now() + limit;
        loop {
            let mut page = self.history(session, cursor)?;
            cursor = page.through;
            events.append(&mut page.events);
            if done(&page, &events) {
                return Ok((cursor, events));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "no expected event: {events:?}; commands: {:?}",
                        page.commands
                    ),
                )
                .into());
            }
            thread::sleep(Duration::from_millis(15));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ended(events: &[Event]) -> bool {
    events
        .iter()
        .any(|event| matches!(event.item, EventItem::Ended))
}

#[test]
fn recent_open_restores_the_last_exchange_before_earlier_pages() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("saved")?;
    server.send("saved", "first", "First prompt")?;
    let (first_end, _) = server.until("saved", 0, |_, events| ended(events))?;
    server.send("saved", "last", "Latest prompt")?;
    let (end, last_turn) = server.until("saved", first_end, |_, events| ended(events))?;
    let reply = last_turn
        .iter()
        .find(|event| matches!(event.item, EventItem::Assistant { .. }))
        .ok_or("missing saved reply")?
        .sequence;
    drop(server);

    // Keep the latest exchange outside the raw event window, just as a long
    // series of internal events can do on a tool-heavy session.
    let database = std::fs::read_dir(root.path().join("state"))?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .find(|entry| {
            entry.file_name().to_string_lossy().starts_with("offline-")
                && entry.path().extension().is_some_and(|ext| ext == "sqlite3")
        })
        .ok_or("missing offline session database")?;
    {
        let db = rusqlite::Connection::open(database.path())?;
        db.execute(
            "WITH RECURSIVE padding(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM padding WHERE n<64)
             INSERT INTO events(session_id,sequence,schema_version,run_id,kind,at_ms,payload_digest)
             SELECT session_id,?1+n,schema_version,run_id,'model_input',at_ms,payload_digest
             FROM events,padding WHERE session_id='saved' AND sequence=?1",
            [end],
        )?;
    }
    let mut server = Server::start(root.path(), 0)?;
    let open = server.call(&Call::Open {
        session: "saved".into(),
        inherit_from: None,
        recent: true,
    })?;
    let recent: rexy_protocol::RecentHistory = serde_json::from_value(open["recent"].clone())?;
    assert_eq!(recent.page.through, end + 64);
    assert!(recent.earlier_through > end);
    assert!(!recent.page.more);
    assert!(recent.page.events.iter().any(|e| e.sequence == reply));
    assert!(recent
        .page
        .events
        .iter()
        .any(|e| matches!(&e.item, EventItem::User { text, .. } if text == "Latest prompt")));
    assert!(!recent
        .page
        .events
        .iter()
        .any(|e| matches!(&e.item, EventItem::User { text, .. } if text == "First prompt")));
    let mut through = recent.earlier_through;
    let mut prompts = Vec::new();
    while through > 0 {
        let earlier: rexy_protocol::EarlierHistory =
            serde_json::from_value(server.call(&Call::Earlier {
                session: "saved".into(),
                through,
            })?)?;
        assert_eq!(earlier.through, through);
        assert!(earlier.earlier_through < through);
        prompts.extend(
            earlier
                .events
                .into_iter()
                .filter_map(|event| match event.item {
                    EventItem::User { text, .. } => Some((event.sequence, text)),
                    _ => None,
                }),
        );
        through = earlier.earlier_through;
    }
    prompts.sort();
    assert_eq!(
        prompts
            .into_iter()
            .map(|(_, text)| text)
            .collect::<Vec<_>>(),
        ["First prompt", "Latest prompt"]
    );
    server.send("saved", "new", "New live turn")?;
    let (_, live) = server.until("saved", recent.page.through, |_, events| ended(events))?;
    assert!(live
        .iter()
        .all(|event| event.sequence > recent.page.through));
    assert!(live.iter().any(
        |event| matches!(&event.item, EventItem::User { text, .. } if text == "New live turn")
    ));
    Ok(())
}

fn save_large_replies(root: &Path, session: &str) -> Result<Vec<i64>> {
    use harness_runtime::model::{Content, Response, Usage};
    use harness_store::{RunOutcome, Store};

    Server::start(root, 0)?.open(session)?;

    // Eight replies fit in a normal event window but overflow a protocol frame
    // after JSON escapes the newlines. Write through the store without a provider.
    let database = std::fs::read_dir(root.join("state"))?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "sqlite3"))
        .ok_or("missing session database")?;
    let mut store = Store::open(database)?;
    store.enqueue_owned(
        &harness_store::Message {
            session,
            actor: "rexy-user",
            id: "request",
            payload: b"Write a long reply",
        },
        1,
    )?;
    store.activate(session, 1)?;
    let lease = store.claim_next(1, 1000)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 2)?;
    let (source, _) = store
        .latest_user_message(session)?
        .ok_or("missing prompt")?;
    let mut expected = Vec::new();
    for index in 0..12 {
        let input = store.begin_model_turn(&lease, source, b"{}", 3)?;
        let text = format!("{}End of reply {index} — complete", "a\n".repeat(220_000));
        let reply = Response::new(
            "fixture",
            "fixture",
            Content::Reply { text },
            Usage::default(),
        );
        let bytes = serde_json::to_vec(&reply)?;
        let sequence = store.record_model_response(&lease, input, &bytes, false, 3)?;
        store.finish_model_turn(&lease, input, index < 11, 3)?;
        expected.push(sequence);
    }
    store.finish_run(&lease, RunOutcome::Succeeded, 5)?;
    Ok(expected)
}

#[test]
fn large_replies_survive_forward_and_backward_pagination() -> Result<()> {
    let root = tempfile::tempdir()?;
    let session = "long-replies";
    let expected = save_large_replies(root.path(), session)?;
    let mut server = Server::start(root.path(), 0)?;
    let mut after = 0;
    let mut forward = Vec::new();
    loop {
        let page = server.history(session, after)?;
        assert!(page.through > after || !page.more);
        after = page.through;
        for event in page.events {
            if let EventItem::Assistant { text } = event.item {
                let index = forward.len();
                assert!(text.ends_with(&format!("End of reply {index} — complete")));
                forward.push(event.sequence);
            }
        }
        if !page.more {
            break;
        }
    }
    assert_eq!(forward, expected);

    let mut opening = server.call(&Call::Open {
        session: session.into(),
        inherit_from: None,
        recent: true,
    })?;
    let recent: rexy_protocol::RecentHistory = serde_json::from_value(opening["recent"].take())?;
    let mut through = recent.earlier_through;
    let mut events = recent.page.events;
    while through > 0 {
        let earlier: rexy_protocol::EarlierHistory =
            serde_json::from_value(server.call(&Call::Earlier {
                session: session.into(),
                through,
            })?)?;
        assert_eq!(earlier.through, through);
        assert!(earlier.earlier_through < through);
        through = earlier.earlier_through;
        events.extend(earlier.events);
    }
    let mut backward = Vec::new();
    for event in events {
        if let EventItem::Assistant { text } = event.item {
            assert!(text.len() > 440_000);
            backward.push(event.sequence);
        }
    }
    backward.sort_unstable();
    assert_eq!(backward, expected);
    Ok(())
}

#[test]
fn earlier_pages_cross_sparse_fork_history_without_reading_later_source_turns() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("parent")?;
    let mut cursor = 0;
    let mut fork_at = 0;
    for n in 0..10 {
        let prompt = format!("Parent message {n}");
        server.send("parent", &format!("parent-{n}"), &prompt)?;
        let (end, events) = server.until("parent", cursor, |_, events| ended(events))?;
        cursor = end;
        if n == 8 {
            fork_at = events
                .iter()
                .find(|e| matches!(e.item, EventItem::Assistant { .. }))
                .ok_or("missing fork point")?
                .sequence;
        }
    }
    server.call(&Call::SessionFork {
        session: "parent".into(),
        through: fork_at,
        target: "child".into(),
    })?;
    server.send("child", "child-1", "Child message")?;
    server.until("child", fork_at, |_, events| ended(events))?;
    let mut reply = server.call(&Call::Open {
        session: "child".into(),
        inherit_from: None,
        recent: true,
    })?;
    let recent: rexy_protocol::RecentHistory = serde_json::from_value(reply["recent"].take())?;
    let through = recent.earlier_through;
    assert!(through > 0 && through < fork_at);
    let earlier: rexy_protocol::EarlierHistory =
        serde_json::from_value(server.call(&Call::Earlier {
            session: "child".into(),
            through,
        })?)?;
    assert_eq!(earlier.earlier_through, 0);
    let prompts: Vec<_> = earlier
        .events
        .iter()
        .chain(recent.page.events.iter().filter(|e| e.sequence > through))
        .filter_map(|e| match &e.item {
            EventItem::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let mut expected = (0..9)
        .map(|n| format!("Parent message {n}"))
        .collect::<Vec<_>>();
    expected.push("Child message".into());
    assert_eq!(prompts, expected);
    Ok(())
}

#[test]
fn only_the_latest_queued_revisions_are_delivered_after_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 1000)?;
    let session = "main".to_owned();
    server.open(&session)?;
    server.send(&session, "initial", "Pause during this turn")?;
    server.until(&session, 0, |page, _| page.draft.is_some())?;
    let pause = server.call(&Call::Interrupt {
        session: session.clone(),
    })?;
    assert_eq!(pause["accepted"], true);
    let (paused_at, paused) = server.until(&session, 0, |_, events| ended(events))?;
    assert!(paused.iter().any(|event| matches!(&event.item,
        EventItem::Suspended { reason, .. } if reason == "user_paused")
        && event.turn_elapsed_ms.is_some()));
    server.send(&session, "one", "Original text")?;
    server.send(&session, "two", "Withdraw this")?;
    let queue = Call::SessionQueue {
        session: session.clone(),
    };
    let queued: Vec<QueuedPrompt> = serde_json::from_value(server.call(&queue)?)?;
    let [edit, withdraw] = queued.as_slice() else {
        return Err("expected two queued prompts".into());
    };
    let revise = Call::QueueRevise {
        session: session.clone(),
        ordinal: edit.ordinal,
        revision: edit.revision,
        change: QueueChange::Edit {
            text: "Updated text\nSecond line".into(),
        },
    };
    server.call(&revise)?;
    assert!(matches!(server.reply(&revise)?, ReplyBody::Failure { .. }));
    server.call(&Call::QueueRevise {
        session: session.clone(),
        ordinal: withdraw.ordinal,
        revision: withdraw.revision,
        change: QueueChange::Withdraw,
    })?;
    assert_eq!(
        server.send(&session, "two", "Withdraw this")?["added"],
        false
    );
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    let queued: Vec<QueuedPrompt> = serde_json::from_value(server.call(&queue)?)?;
    let [saved] = queued.as_slice() else {
        return Err("expected one revised prompt".into());
    };
    assert_eq!(saved.ordinal, edit.ordinal);
    assert_eq!(saved.revision, edit.revision + 1);
    assert_eq!(saved.text, "Updated text\nSecond line");
    server.call(&Call::Resume {
        session: session.clone(),
    })?;
    let (_, events) = server.until(&session, paused_at, |page, events| {
        ended(events)
            && page
                .conversation
                .as_ref()
                .is_some_and(|view| view.waiting == 0)
    })?;
    let messages: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.item {
            EventItem::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(messages, ["Updated text\nSecond line"]);
    assert!(matches!(
        server.reply(&Call::QueueRevise {
            session,
            ordinal: saved.ordinal,
            revision: saved.revision,
            change: QueueChange::Withdraw,
        })?,
        ReplyBody::Failure { .. }
    ));
    Ok(())
}

#[test]
fn forks_keep_only_the_selected_conversation_and_consume_own_messages() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("main")?;
    server.send("main", "one", "Keep this prompt")?;
    let (cursor, first) = server.until("main", 0, |_, events| ended(events))?;
    let kept_prompt = first
        .iter()
        .find(|event| matches!(event.item, EventItem::User { .. }))
        .ok_or("missing first user prompt")?
        .sequence;
    let kept_reply = first
        .iter()
        .find(|event| matches!(event.item, EventItem::Assistant { .. }))
        .ok_or("missing first reply")?
        .sequence;
    server.send("main", "two", "Exclude this later prompt")?;
    server.until("main", cursor, |_, events| ended(events))?;
    let fork = Call::SessionFork {
        session: "main".into(),
        through: kept_reply,
        target: "branch".into(),
    };
    let invalid = Call::SessionFork {
        session: "main".into(),
        through: kept_prompt,
        target: "invalid".into(),
    };
    assert!(matches!(server.reply(&invalid)?, ReplyBody::Failure { .. }));
    server.call(&fork)?;
    server.call(&fork)?;
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    let branch = server.history("branch", 0)?;
    assert_eq!(branch.through, kept_reply);
    assert_eq!(branch.title.as_deref(), Some("Fork of main"));
    assert_eq!(
        branch
            .events
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        [kept_prompt, kept_reply]
    );
    assert!(branch.edits.is_empty() && branch.commands.is_empty());
    assert_eq!(
        branch
            .conversation
            .ok_or("missing conversation view")?
            .waiting,
        0
    );
    let context = Call::SessionContext {
        session: "branch".into(),
    };
    assert!(server.call(&context)?.is_null());

    server.send("branch", "one", "A separate follow-up")?;
    let (_, followup) = server.until("branch", kept_reply, |_, events| ended(events))?;
    let own_prompt = followup
        .iter()
        .find(|event| matches!(event.item, EventItem::User { .. }))
        .ok_or("missing branch prompt")?
        .sequence;
    assert!(own_prompt > kept_reply);
    let report: ContextReport = serde_json::from_value(server.call(&context)?)?;
    assert!(report
        .records
        .iter()
        .any(|record| record.kind == "work_state"));
    assert_eq!(
        report
            .records
            .iter()
            .filter(|record| record.kind != "work_state")
            .map(|record| (record.sequence, record.kind.as_str()))
            .collect::<Vec<_>>(),
        [
            (kept_prompt, "message"),
            (kept_reply, "model_output"),
            (own_prompt, "message"),
        ]
    );
    assert!(report.request > own_prompt);

    server.call(&Call::SessionFork {
        session: "branch".into(),
        through: kept_reply,
        target: "another-branch".into(),
    })?;
    assert_eq!(server.history("another-branch", 0)?.through, kept_reply);
    let mut elsewhere = Server::in_workspace(root.path(), "elsewhere", 0, &[])?;
    assert!(matches!(elsewhere.reply(&fork)?, ReplyBody::Failure { .. }));
    assert!(matches!(
        elsewhere.reply(&context)?,
        ReplyBody::Failure { .. }
    ));
    Ok(())
}

#[test]
fn catalog_names_and_conversation_boundaries_survive_reopen() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 1200)?;
    server.open("main")?;
    server.call(&Call::SessionRename {
        session: "main".into(),
        title: "Review the release".into(),
    })?;
    server.open("empty")?;
    server.send("main", "first", "First prompt")?;
    server.until("main", 0, |page, _| page.draft.is_some())?;
    server.send("main", "second", "Second prompt")?;
    let view = server
        .history("main", 0)?
        .conversation
        .ok_or("missing conversation")?;
    assert_eq!(view.waiting, 1);
    assert_eq!(view.previews, ["Second prompt"]);
    server.until("main", 0, |_, events| ended(events))?;
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    let catalog = server.call(&Call::SessionCatalog)?;
    assert_eq!(catalog[0]["title"], "Review the release");
    assert_eq!(catalog[0]["preview"], "First prompt");
    assert_eq!(catalog[1]["session"], "empty");
    let page = server.history("main", 0)?;
    let view = page.conversation.ok_or("missing conversation")?;
    let prompts: Vec<_> = page
        .events
        .iter()
        .filter_map(|event| matches!(event.item, EventItem::User { .. }).then_some(event.sequence))
        .collect();
    assert_eq!(view.waiting, 0);
    assert_eq!(
        view.replies.iter().map(|reply| reply.1).collect::<Vec<_>>(),
        prompts
    );
    Ok(())
}

#[test]
fn unnamed_sessions_use_the_same_short_label_in_the_catalog_and_history() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("main")?;
    server.send("main", "greeting", "Hello!")?;
    let (through, _) = server.until("main", 0, |_, events| ended(events))?;
    assert!(server.history("main", 0)?.fallback_title.is_none());

    server.send(
        "main",
        "subject",
        "```text\nPasted terminal output with a long first line\n```\n\nCould you please fix session picker scrolling? Here are the details.",
    )?;
    server.until("main", through, |_, events| ended(events))?;
    let page = server.history("main", 0)?;
    assert!(page.title.is_none());
    assert_eq!(
        page.fallback_title.as_deref(),
        Some("fix session picker scrolling")
    );
    let catalog = server.call(&Call::SessionCatalog)?;
    assert_eq!(catalog[0]["fallback_title"], "fix session picker scrolling");
    assert_eq!(catalog[0]["preview"], "Hello!");

    server.call(&Call::SessionRename {
        session: "main".into(),
        title: "Session picker UX".into(),
    })?;
    drop(server);
    let mut reopened = Server::start(root.path(), 0)?;
    let page = reopened.history("main", 0)?;
    assert_eq!(page.title.as_deref(), Some("Session picker UX"));
    assert!(page.fallback_title.is_none());
    let catalog = reopened.call(&Call::SessionCatalog)?;
    assert_eq!(catalog[0]["title"], "Session picker UX");
    assert_eq!(catalog[0]["session"], "main");

    for (session, subject) in [("alpha", "Review indexing"), ("beta", "Check pagination")] {
        reopened.open(session)?;
        reopened.send(session, "subject", subject)?;
        reopened.until(session, 0, |_, events| ended(events))?;
    }
    reopened.open("empty")?;
    let catalog = reopened.call(&Call::SessionCatalog)?;
    let sessions = catalog.as_array().ok_or("missing catalog")?;
    for (session, expected) in [
        ("main", None),
        ("alpha", Some("Review indexing")),
        ("beta", Some("Check pagination")),
        ("empty", None),
    ] {
        let entry = sessions
            .iter()
            .find(|entry| entry["session"] == session)
            .ok_or("missing session")?;
        assert_eq!(entry["fallback_title"].as_str(), expected);
    }
    Ok(())
}

#[test]
fn history_reports_current_work_and_replays_memory_activity() -> Result<()> {
    let root = tempfile::tempdir()?;
    let config = root.path().join("init.lua");
    std::fs::write(&config, "return { memory = { capture = true } }")?;
    let options = [
        "--config",
        config.to_str().ok_or("invalid configuration path")?,
    ];
    let mut server = Server::with_options(root.path(), 1000, &options)?;
    server.open("main")?;
    server.send("main", "memory", "Remember: Aurora is the migration marker")?;
    server.until("main", 0, |page, _| {
        matches!(
            page.activity
                .as_ref()
                .and_then(|activity| activity.work.as_ref()),
            Some(WorkStep::WaitingForModel)
        )
    })?;
    server.until("main", 0, |page, _| {
        page.draft.is_some()
            && matches!(
                page.activity
                    .as_ref()
                    .and_then(|activity| activity.work.as_ref()),
                Some(WorkStep::WritingReply)
            )
    })?;
    let (last, _) = server.until("main", 0, |_, events| ended(events))?;
    assert!(server
        .history("main", last)?
        .activity
        .ok_or("missing activity")?
        .work
        .is_none());
    drop(server);

    let mut server = Server::with_options(root.path(), 0, &options)?;
    server.open("main")?;
    let saved = server.history("main", 0)?;
    let records = saved.activity.ok_or("missing memory activity")?.records;
    let prompt = saved
        .events
        .iter()
        .find(|event| matches!(event.item, EventItem::User { .. }))
        .ok_or("missing memory prompt")?;
    let memory: Vec<_> = records
        .iter()
        .filter(|record| record.turn == prompt.sequence)
        .collect();
    assert_eq!(memory.len(), 2);
    assert!(matches!(memory[0].item, ActivityItem::MemorySaved));
    assert!(matches!(
        memory[1].item,
        ActivityItem::MemoryContext { count: 1 }
    ));
    assert!(!serde_json::to_string(&memory)?.contains("Aurora"));
    Ok(())
}

#[test]
fn standalone_chat_refuses_workspace_reads_even_with_a_real_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start_configured(root.path(), "chat", 0, &[], |command| {
        command.env("REXY_CHAT_ONLY", "1");
    })?;
    server.open("main")?;
    std::fs::write(root.path().join("chat/sample.txt"), "private fixture")?;
    server.send("main", "read", ":read sample.txt")?;
    server.until("main", 0, |_, events| ended(events))?;
    let page = server.history("main", 0)?;
    assert!(!page
        .events
        .iter()
        .any(|event| matches!(event.item, EventItem::Tool { .. })));
    assert!(page.events.iter().any(|event| matches!(
        &event.item,
        EventItem::Assistant { text } if text == "Workspace tools are unavailable."
    )));
    Ok(())
}

#[test]
fn tool_history_links_dispatches_and_returns_owned_outputs() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 1000)?;
    server.open("main")?;
    std::fs::write(root.path().join("project/sample.txt"), "fixture")?;
    server.send("main", "read", ":read sample.txt")?;
    let (result_at, _) = server.until("main", 0, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Tool { .. }))
            && !events
                .iter()
                .any(|event| matches!(event.item, EventItem::Assistant { .. }))
    })?;
    server.until("main", result_at, |_, events| ended(events))?;
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    server.open("main")?;
    let read = server.history("main", 0)?;
    let prompt = read
        .events
        .iter()
        .find(|event| matches!(event.item, EventItem::User { .. }))
        .ok_or("missing read prompt")?;
    let activity = read.activity.ok_or("missing tool activity")?;
    let [call] = activity.tool_calls.as_slice() else {
        return Err("expected one saved dispatch".into());
    };
    assert_eq!(call.turn, prompt.sequence);
    assert_eq!(call.label.as_deref(), Some("Read sample.txt"));
    let records = activity.records;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].turn, prompt.sequence);
    assert!(matches!(&records[0].item,
        ActivityItem::Tool { name, outcome: ToolOutcome::Succeeded, call_id, edit_id: None, summary }
            if name == "workspace.read" && call_id.as_ref() == Some(&call.id)
                && summary.as_deref() == Some("Line 1")
    ));
    assert!(read
        .events
        .iter()
        .any(|event| event.sequence == records[0].sequence
            && matches!(event.item, EventItem::Tool { .. })));
    let output = server.call(&Call::ToolOutput {
        session: "main".into(),
        sequence: records[0].sequence,
    })?;
    assert!(output
        .as_str()
        .is_some_and(|text| text.contains("\"text\": \"fixture\"")));
    for sequence in [prompt.sequence, call.sequence] {
        assert!(matches!(
            server.reply(&Call::ToolOutput {
                session: "main".into(),
                sequence,
            })?,
            ReplyBody::Failure { .. }
        ));
    }
    server.open("other")?;
    assert!(matches!(
        server.reply(&Call::ToolOutput {
            session: "other".into(),
            sequence: records[0].sequence,
        })?,
        ReplyBody::Failure { .. }
    ));
    Ok(())
}

#[test]
fn session_catalog_and_references_respect_workspace_boundaries() -> Result<()> {
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let mut one = Server::start(first.path(), 0)?;
    let mut two = Server::start(second.path(), 0)?;
    one.open("main")?;
    two.open("main")?;
    one.call(&Call::SessionTag {
        session: "main".into(),
        tag: "review".into(),
        enabled: true,
    })?;
    assert_eq!(
        one.call(&Call::SessionCatalog)?,
        json!([{"session":"main", "tags":["review"]}])
    );
    assert_eq!(
        two.call(&Call::SessionCatalog)?,
        json!([{"session":"main", "tags":[]} ])
    );
    std::fs::write(
        first.path().join("project").join("sample notes.txt"),
        "visible text",
    )?;
    std::fs::write(
        first.path().join("project").join(".env"),
        "synthetic secret",
    )?;
    let references = |prefix: &str| Call::References {
        prefix: prefix.into(),
    };
    assert_eq!(
        one.call(&references("sam"))?,
        json!([{"path":"sample notes.txt", "directory":false}])
    );
    assert_eq!(one.call(&references(".env"))?, json!([]));
    assert!(matches!(
        one.reply(&references("../"))?,
        ReplyBody::Failure { .. }
    ));
    assert_eq!(two.call(&references("sam"))?, json!([]));
    one.send("main", "reference", ":read @\"sample notes.txt\"")?;
    let (_, events) = one.until("main", 0, |_, events| ended(events))?;
    assert!(messages(&events)
        .iter()
        .any(|text| text.contains("visible text")));
    Ok(())
}

#[test]
fn workspace_skill_discovery_requires_opt_in_and_prefers_explicit_skills() -> Result<()> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    let discovered = workspace.join(".agents/skills");
    for (path, name, text) in [
        (
            discovered.join("check"),
            "check",
            "Discovered review instructions.",
        ),
        (
            discovered.join("prepare"),
            "prepare",
            "Preparation instructions.",
        ),
        (
            workspace.join("manual/check"),
            "check",
            "Explicit review instructions.",
        ),
    ] {
        std::fs::create_dir_all(&path)?;
        std::fs::write(
            path.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {text}\n---\n{text}\n"),
        )?;
    }
    std::fs::create_dir(discovered.join("notes"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(workspace.join("manual/check"), discovered.join("linked"))?;
    let config = root.path().join("user.lua");
    std::fs::write(&config, "return {}")?;
    let config = config.to_str().ok_or("invalid config path")?;
    let mut default = Server::with_options(root.path(), 0, &["--config", config])?;
    assert_eq!(default.call(&Call::ExtensionCatalog)?, json!([]));
    drop(default);

    let options = ["--config", config, "--workspace-config"];
    let mut server = Server::with_options(root.path(), 0, &options)?;
    assert_eq!(
        server.call(&Call::ExtensionCatalog)?,
        json!([
            {"kind":"skill","name":"check","detail":"Discovered review instructions."},
            {"kind":"skill","name":"prepare","detail":"Preparation instructions."}
        ])
    );
    assert_eq!(
        server.call(&Call::References {
            prefix: "skill:ch".into()
        })?,
        json!([{"path":"skill:check","directory":false}])
    );
    drop(server);

    let project = workspace.join(".rexy");
    std::fs::create_dir(&project)?;
    std::fs::write(
        project.join("config.lua"),
        "return { extensions = { skills = {'manual/check'} } }",
    )?;
    let mut server = Server::with_options(root.path(), 0, &options)?;
    let catalog = server.call(&Call::ExtensionCatalog)?;
    assert_eq!(
        catalog,
        json!([
            {"kind":"skill","name":"check","detail":"Explicit review instructions."},
            {"kind":"skill","name":"prepare","detail":"Preparation instructions."}
        ])
    );
    server.open("main")?;
    server.send("main", "check", "@skill:check")?;
    let (_, events) = server.until("main", 0, |_, events| ended(events))?;
    assert!(messages(&events)
        .iter()
        .any(|text| text.contains("Explicit review instructions.")));
    assert!(events.iter().any(|event| matches!(&event.item, EventItem::Tool { name, outcome: rexy_protocol::ToolOutcome::Succeeded } if name == "skill.load")));

    let mut other = Server::in_workspace(root.path(), "other-project", 0, &options)?;
    assert_eq!(other.call(&Call::ExtensionCatalog)?, json!([]));
    Ok(())
}

#[test]
fn authorized_plugin_tools_and_skills_pass_through_the_gateway() -> Result<()> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    let package = workspace.join("reference");
    let skill = package.join("skills").join("inspect");
    std::fs::create_dir_all(&skill)?;
    std::fs::write(
        package.join("plugin.json"),
        r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"reference"}"#,
    )?;
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: inspect\ndescription: Review a text file\n---\nRead one page first.\n",
    )?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    std::fs::write(package.join("mcp.json"), json!({
        "$schema":"https://agent-plugins.org/schemas/1.0.0/mcp.schema.json",
        "mcpServers": {"docs": {"type":"streamable-http","url":format!("http://127.0.0.1:{port}/mcp")}}
    }).to_string())?;
    let config = root.path().join("config.lua");
    std::fs::write(
        &config,
        "return { extensions = { plugins = {'reference'}, allow = { ['reference/docs'] = {'lookup','erase'} } } }",
    )?;
    let worker =
        thread::spawn(move || serve_mcp_fixture(&listener).map_err(|error| error.to_string()));
    let mut server = Server::with_options(
        root.path(),
        0,
        &["--config", config.to_str().ok_or("invalid path")?],
    )?;
    let catalog = server.call(&Call::ExtensionCatalog)?;
    assert_eq!(catalog[0]["kind"], "plugin");
    assert_eq!(catalog[1]["name"], "reference/inspect");
    assert_eq!(catalog[2]["detail"], "Read-only tools: lookup");
    assert_eq!(
        server.call(&Call::References {
            prefix: "skill:ref".into()
        })?,
        json!([{"path":"skill:reference/inspect","directory":false}])
    );
    server.open("main")?;
    server.send("main", "skill-id", "@skill:reference/inspect")?;
    let (cursor, events) = server.until("main", 0, |_, events| ended(events))?;
    assert!(messages(&events)
        .iter()
        .any(|text| text.contains("Read one page first")));
    server.send(
        "main",
        "mcp-id",
        r#":mcp reference/docs lookup {"keyword":"paper"}"#,
    )?;
    let (cursor, events) = server.until("main", cursor, |_, events| ended(events))?;
    let result = events
        .iter()
        .find(|event| matches!(&event.item, EventItem::Tool { name, outcome: ToolOutcome::Succeeded } if name.starts_with("mcp.")))
        .ok_or("MCP response within the gateway limit did not succeed")?;
    let output = server.call(&Call::ToolOutput {
        session: "main".into(),
        sequence: result.sequence,
    })?;
    assert!(output.as_str().is_some_and(|text| {
        text.contains("one document found") && text.contains("end of document")
    }));

    server.send(
        "main",
        "oversize-id",
        r#":mcp reference/docs lookup {"keyword":"oversize"}"#,
    )?;
    let (cursor, events) = server.until("main", cursor, |_, events| ended(events))?;
    let rejected = events
        .iter()
        .find(|event| matches!(&event.item, EventItem::Tool { name, outcome: ToolOutcome::Failed } if name.starts_with("mcp.")))
        .ok_or("Oversized MCP response did not fail")?;
    let output = server.call(&Call::ToolOutput {
        session: "main".into(),
        sequence: rejected.sequence,
    })?;
    assert!(output
        .as_str()
        .is_some_and(|text| text.contains("mcp_output_limit")));

    server.send("main", "blocked-id", ":mcp reference/docs erase {}")?;
    let (_, events) = server.until("main", cursor, |_, events| ended(events))?;
    assert!(!events
        .iter()
        .any(|event| matches!(event.item, EventItem::Tool { .. })));
    worker.join().map_err(|_| "MCP fixture panicked")??;
    Ok(())
}

fn write_lua_plugin(root: &Path, id: &str, source: &str, declared: &[&str]) -> Result<String> {
    use sha2::{Digest, Sha256};
    let directory = root.join(id);
    std::fs::create_dir_all(&directory)?;
    std::fs::write(directory.join("main.lua"), source)?;
    let digest = format!("sha256:{:x}", Sha256::digest(source.as_bytes()));
    std::fs::write(
        directory.join("rexy-plugin.json"),
        json!({
            "schema": 1, "plugin_id": id, "version": "1.0.0", "api_version": 1,
            "digest": digest, "entry_point": "main.lua", "capabilities": declared,
            "owner": "tests", "description": "Fixture plugin.",
            "arguments": {"type": "object", "properties": {"path": {"type": "string"}}},
        })
        .to_string(),
    )?;
    Ok(digest)
}

#[test]
fn lua_plugins_run_with_only_their_granted_capabilities() -> Result<()> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    let plugins = workspace.join("plugins");
    std::fs::create_dir_all(&plugins)?;
    std::fs::write(workspace.join("notes.txt"), "one two three\nfour\n")?;
    let count = write_lua_plugin(
        &plugins,
        "count",
        "return { run = function(input)
            local page = rexy.call('workspace.read', { path = input.path, format = 'items' })
            local words = 0
            for _, item in ipairs(page.items) do
                for _ in string.gmatch(item.text, '%a+') do words = words + 1 end
            end
            return { words = words }
        end }",
        &["workspace.read"],
    )?;
    let escape = write_lua_plugin(
        &plugins,
        "escape",
        "return { run = function(input) return io.open(input.path):read('a') end }",
        &[],
    )?;
    let greedy = write_lua_plugin(
        &plugins,
        "greedy",
        "return { run = function() return rexy.call('workspace.list', { path = '.' }) end }",
        &["workspace.list"],
    )?;
    let config = root.path().join("config.lua");
    std::fs::write(
        &config,
        format!(
            "return {{ extensions = {{ lua = {{
                {{ path = 'plugins/count', digest = '{count}', capabilities = {{'workspace.read'}} }},
                {{ path = 'plugins/escape', digest = '{escape}' }},
                {{ path = 'plugins/greedy', digest = '{greedy}' }},
            }} }} }}"
        ),
    )?;
    let mut server = Server::with_options(
        root.path(),
        0,
        &["--config", config.to_str().ok_or("invalid path")?],
    )?;
    let catalog = server.call(&Call::ExtensionCatalog)?;
    assert_eq!(catalog[0]["kind"], "lua");
    assert_eq!(catalog[0]["name"], "count");
    let detail = catalog[0]["detail"].as_str().unwrap_or_default();
    assert!(detail.starts_with("1.0.0 · tests · Grants workspace.read · "));
    if cfg!(target_os = "macos") {
        assert!(detail.ends_with("sandboxed"), "{detail}");
    }
    server.open("main")?;
    let mut cursor = 0;
    for (message, plugin, expected) in [
        ("count", "count", Ok("\"words\": 4")),
        ("escape", "escape", Err("lua_script_failed")),
        ("greedy", "greedy", Err("lua_capability_denied")),
    ] {
        server.send(
            "main",
            message,
            &format!(r#":lua {plugin} {{"path":"notes.txt"}}"#),
        )?;
        let (next, events) = server.until("main", cursor, |_, events| ended(events))?;
        cursor = next;
        let succeeded = expected.is_ok();
        let event = events
            .iter()
            .find(|event| matches!(&event.item, EventItem::Tool { name, outcome } if name.starts_with(&format!("lua.{plugin}.")) && matches!(outcome, ToolOutcome::Succeeded) == succeeded))
            .ok_or_else(|| format!("{plugin} did not record the expected outcome"))?;
        let output = server.call(&Call::ToolOutput {
            session: "main".into(),
            sequence: event.sequence,
        })?;
        let text = expected.unwrap_or_else(|code| code);
        assert!(
            output.as_str().is_some_and(|output| output.contains(text)),
            "{plugin}: {output}"
        );
    }
    Ok(())
}

#[test]
fn init_lua_hooks_refuse_tool_calls_and_fail_closed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    std::fs::create_dir_all(&workspace)?;
    std::fs::write(workspace.join("notes.txt"), "shared\n")?;
    std::fs::write(workspace.join("secret.txt"), "private\n")?;
    let config = root.path().join("init.lua");
    std::fs::write(
        &config,
        "return {
            hooks = {
                tool_call = function(call)
                    if call.tool == 'workspace.read' and call.arguments.path == 'secret.txt' then
                        return 'deny'
                    end
                    if call.tool == 'workspace.list' then
                        return io.open('secret.txt')
                    end
                end,
            },
        }",
    )?;
    let mut server = Server::with_options(
        root.path(),
        0,
        &["--config", config.to_str().ok_or("invalid path")?],
    )?;
    server.open("main")?;
    let mut cursor = 0;
    for (message, text, expected) in [
        ("allowed", ":read notes.txt", Ok("shared")),
        ("denied", ":read secret.txt", Err("operator_policy_denied")),
        ("broken", ":list", Err("operator_policy_unavailable")),
    ] {
        server.send("main", message, text)?;
        let (next, events) = server.until("main", cursor, |_, events| ended(events))?;
        cursor = next;
        let succeeded = expected.is_ok();
        let event = events
            .iter()
            .find(|event| matches!(&event.item, EventItem::Tool { outcome, .. } if matches!(outcome, ToolOutcome::Succeeded) == succeeded))
            .ok_or_else(|| format!("{message} did not record the expected outcome"))?;
        let output = server.call(&Call::ToolOutput {
            session: "main".into(),
            sequence: event.sequence,
        })?;
        let text = expected.unwrap_or_else(|code| code);
        assert!(
            output.as_str().is_some_and(|output| output.contains(text)),
            "{message}: {output}"
        );
    }
    drop(server);

    std::fs::write(
        &config,
        "return { hooks = { approve = function() return 'allow' end } }",
    )?;
    assert!(Server::with_options(
        root.path(),
        0,
        &["--config", config.to_str().ok_or("invalid path")?],
    )
    .is_err());
    Ok(())
}

fn serve_mcp_fixture(listener: &TcpListener) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(12);
    for method in [
        "initialize",
        "notifications/initialized",
        "tools/list",
        "tools/call",
        "tools/call",
    ] {
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    // macOS hands out accepted sockets in the listener's non-blocking mode.
                    stream.set_nonblocking(false)?;
                    break stream;
                }
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => return Err(error.into()),
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        let (headers, request) = read_mcp_fixture_request(&stream)?;
        assert!(headers.starts_with("post /mcp "));
        assert!(headers.contains("accept: application/json, text/event-stream"));
        assert_eq!(request["method"], method);
        if method == "initialize" {
            assert_eq!(request["params"]["protocolVersion"], "2025-11-25");
        } else {
            assert!(headers.contains("mcp-session-id: fixture"));
        }
        if method == "notifications/initialized" {
            write!(
                stream,
                "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            continue;
        }
        let schema = json!({"type":"object"});
        let result = match method {
            "initialize" => {
                json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}})
            }
            "tools/list" => json!({"tools":[
                {"name":"lookup","description":"Find a document","inputSchema":schema,"annotations":{"readOnlyHint":true}},
                {"name":"erase","description":"Remove a document","inputSchema":schema,"annotations":{"readOnlyHint":false}}
            ]}),
            _ => {
                assert_eq!(request["params"]["name"], "lookup");
                assert!(request["params"]["_meta"]["rexy/action-id"].is_string());
                let text = match request["params"]["arguments"]["keyword"].as_str() {
                    Some("paper") => {
                        format!("one document found\n{}\nend of document", "x".repeat(8_192))
                    }
                    Some("oversize") => "x".repeat(harness_runtime::gateway::MAX_PAYLOAD_BYTES),
                    _ => return Err("unexpected MCP search keyword".into()),
                };
                json!({"content":[{"type":"text","text":text}]})
            }
        };
        let body = json!({"jsonrpc":"2.0","id":request["id"],"result":result});
        let (content_type, body) = if method == "tools/call" {
            ("text/event-stream", format!("data: {body}\n\n"))
        } else {
            ("application/json", body.to_string())
        };
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nMcp-Session-Id: fixture\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
    }
    Ok(())
}

fn read_mcp_fixture_request(stream: &std::net::TcpStream) -> Result<(String, Value)> {
    let mut reader = BufReader::new(stream);
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err("Incomplete MCP request headers".into());
        }
        if line == "\r\n" {
            break;
        }
        headers.push_str(&line.to_ascii_lowercase());
    }
    let length: usize = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .ok_or("Missing content length")?
        .parse()?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok((headers, serde_json::from_slice(&body)?))
}

#[test]
fn snapshots_require_an_explicit_workspace_grant_and_can_be_revoked() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut source = Server::in_workspace(root.path(), "source", 0, &[])?;
    let mut target = Server::in_workspace(root.path(), "target", 0, &[])?;
    let mut other = Server::in_workspace(root.path(), "other", 0, &[])?;
    source.open("main")?;
    target.open("main")?;
    source.send("main", "one", "Visible only after sharing")?;
    let (cursor, _) = source.until("main", 0, |_, events| ended(events))?;
    assert_eq!(target.call(&Call::SharedCatalog)?, json!([]));
    let target_path = root.path().join("target").display().to_string();
    let share = |enabled| Call::SessionShare {
        session: "main".into(),
        workspace: target_path.clone(),
        enabled,
    };
    let result = source.call(&share(true))?;
    let id = result["id"].as_str().ok_or("Missing share ID")?.to_owned();
    let read = Call::SharedRead { id };
    assert_eq!(target.call(&Call::SharedCatalog)?[0]["session"], "main");
    let snapshot = target.call(&read)?;
    assert_eq!(
        snapshot["messages"][0]["text"],
        "Visible only after sharing"
    );
    assert!(target.history("main", 0)?.events.is_empty());
    assert!(matches!(other.reply(&read)?, ReplyBody::Failure { .. }));
    source.send("main", "two", "Arrived after the snapshot")?;
    source.until("main", cursor, |_, events| ended(events))?;
    assert_eq!(target.call(&read)?, snapshot);
    assert_eq!(source.call(&share(false))?["removed"], true);
    assert_eq!(target.call(&Call::SharedCatalog)?, json!([]));
    assert!(matches!(target.reply(&read)?, ReplyBody::Failure { .. }));
    Ok(())
}

fn messages(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match &event.item {
            EventItem::User { text, .. } | EventItem::Assistant { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn reports_first_send_latency_for_cold_and_warm_server() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;

    for session in ["cold", "warm"] {
        assert_eq!(server.open(session)?["created"], true);
        let sent = Instant::now();
        assert_eq!(server.send(session, "first", "Hello")?["added"], true);
        let acknowledged = sent.elapsed();
        let mut claimed = None;
        let mut first_output = None;
        let mut cursor = 0;
        loop {
            let page = server.history(session, cursor)?;
            let observed = sent.elapsed();
            cursor = page.through;
            if page
                .events
                .iter()
                .any(|e| matches!(e.item, EventItem::Started))
            {
                claimed.get_or_insert(observed);
            }
            if page.draft.is_some()
                || page
                    .events
                    .iter()
                    .any(|e| matches!(e.item, EventItem::Assistant { .. }))
            {
                first_output.get_or_insert(observed);
            }
            if ended(&page.events) {
                break;
            }
            if observed >= Duration::from_secs(8) {
                return Err(format!("{session} prompt did not finish").into());
            }
            thread::sleep(Duration::from_millis(2));
        }
        let claimed = claimed.ok_or("missing start event")?;
        let first_output = first_output.ok_or("missing first output")?;
        assert!(claimed <= first_output);
        eprintln!(
            "{session} offline send: acknowledged at {acknowledged:?}, start observed at {claimed:?}, first output observed at {first_output:?}"
        );
    }
    Ok(())
}

fn offline_database(root: &Path) -> Result<std::path::PathBuf> {
    std::fs::read_dir(root.join("state"))?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("offline-") && name.ends_with(".sqlite3"))
        })
        .ok_or_else(|| "missing offline workspace database".into())
}

#[test]
fn operator_can_list_and_cancel_only_children_in_the_selected_parent_attempt() -> Result<()> {
    use harness_store::{ContractPin, GoalKind, Store, Submission};

    let root = tempfile::tempdir()?;
    drop(Server::start(root.path(), 0)?);
    let mut store = Store::open(offline_database(root.path())?)?;
    let request = |session| Submission {
        actor: "rexy-user",
        session,
        source: "fixture",
        idempotency_key: session,
        kind: GoalKind::new("fixture"),
        contract: ContractPin {
            id: "fixture",
            digest: "pinned",
        },
        payload: b"{}",
    };
    let parent = store.submit(&request("parent"), 1)?;
    store.submit(&request("other"), 1)?;
    let child = store.submit_child(parent.goal_id, &request("child"), &[], 2)?;
    let link = store
        .child_parent(child.goal_id)?
        .ok_or("missing child link")?;

    let mut server = Server::start(root.path(), 0)?;
    let list = Call::Children {
        session: link.session.clone(),
        goal_id: Some(link.goal_id),
        attempt: Some(link.attempt),
    };
    let children = server.call(&list)?;
    assert_eq!(children[0]["goal_id"], child.goal_id);
    assert_eq!(children[0]["session"], "child");

    let denied = server.reply(&Call::ChildCancel {
        session: "other".into(),
        goal_id: link.goal_id,
        attempt: link.attempt,
        child_goal_id: child.goal_id,
    })?;
    assert!(matches!(denied, ReplyBody::Failure { error } if error.code == -32002));

    let cancel = Call::ChildCancel {
        session: link.session,
        goal_id: link.goal_id,
        attempt: link.attempt,
        child_goal_id: child.goal_id,
    };
    assert_eq!(server.call(&cancel)?["accepted"], true);
    assert_ne!(children[0]["status"], server.call(&list)?[0]["status"]);
    assert_eq!(server.call(&cancel)?["accepted"], false);
    Ok(())
}

fn delegate_new_work(server: &mut Server) -> Result<()> {
    server.call(&Call::SessionDelegation {
        session: "interactive".into(),
        mode: Some(rexy_protocol::DelegationMode::Manual),
    })?;
    server.send(
        "interactive",
        "new",
        r#":delegate {"question":"Check this excerpt"}"#,
    )?;
    server.until("interactive", 0, |_, events| {
        messages(events)
            .iter()
            .any(|text| text.starts_with("I received the sub-agent"))
    })?;
    Ok(())
}

#[test]
fn durable_child_work_requires_opt_in_after_restart() -> Result<()> {
    use harness_store::{
        ClaimScope, ContractPin, EventKind, GoalKind, GoalStatus, Store, Submission,
    };

    let root = tempfile::tempdir()?;
    drop(Server::start(root.path(), 0)?);
    let mut store = Store::open(offline_database(root.path())?)?;
    let request = |session| Submission {
        actor: "fixture",
        session,
        source: "fixture",
        idempotency_key: session,
        kind: GoalKind::new("fixture"),
        contract: ContractPin {
            id: "fixture",
            digest: "pinned",
        },
        payload: b"{}",
    };
    let parent = store.submit(&request("parent"), 1)?;
    let child = store.submit_child(
        parent.goal_id,
        &Submission {
            kind: GoalKind::new(harness_store::ADVISORY_KIND),
            contract: harness_store::ADVISORY_CONTRACT,
            ..request("child")
        },
        &[],
        2,
    )?;
    store.activate("child", 2)?;

    let mut server = Server::start(root.path(), 0)?;
    server.open("interactive")?;
    server.send("interactive", "first", "Ordinary prompt")?;
    let (_, events) = server.until("interactive", 0, |_, events| ended(events))?;
    assert_eq!(
        messages(&events),
        ["Ordinary prompt", "Received: Ordinary prompt"]
    );
    assert!(!store.session_has_run("child")?);

    // Activating the new pool for this launch must still exclude older work.
    delegate_new_work(&mut server)?;
    assert!(!store.session_has_run("child")?);
    drop(server);

    let _server = Server::with_options(root.path(), 0, &["--sub-agents"])?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let timings = store.run_timings("child")?;
        if timings
            .iter()
            .any(|run| run.ended_at_ms.is_some() && !run.lease_expired)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "child did not finish: {timings:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert!(store.claim_next_in(ClaimScope::Child, 3, 100)?.is_none());
    let status = store.goal(child.goal_id)?.map(|goal| goal.status);
    assert_eq!(status, Some(GoalStatus::NeedsReview));
    loop {
        let results = store
            .events("parent", 0)?
            .into_iter()
            .filter(|event| event.kind == EventKind::ChildResult)
            .collect::<Vec<_>>();
        if let [result] = results.as_slice() {
            let payload = store.event_payload("parent", result.sequence)?;
            let payload: serde_json::Value = serde_json::from_slice(&payload)?;
            assert_eq!(payload["child_goal"], child.goal_id);
            assert_eq!(payload["advisory"], true);
            assert_eq!(payload["status"], "needs_review");
            assert!(payload["reply"]
                .as_str()
                .is_some_and(|reply| !reply.is_empty()));
            break;
        }
        assert!(
            results.is_empty(),
            "child reply was delivered more than once"
        );
        assert!(
            Instant::now() < deadline,
            "parent did not receive child reply"
        );
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[test]
fn sub_agent_worker_limit_allows_two_overlapping_runs() -> Result<()> {
    use harness_store::{EventKind, GoalKind, Store, Submission, ADVISORY_CONTRACT, ADVISORY_KIND};

    let root = tempfile::tempdir()?;
    drop(Server::start(root.path(), 0)?);
    let mut store = Store::open(offline_database(root.path())?)?;
    let request = |session| Submission {
        actor: "fixture",
        session,
        source: "fixture",
        idempotency_key: session,
        kind: GoalKind::new(ADVISORY_KIND),
        contract: ADVISORY_CONTRACT,
        payload: b"{}",
    };
    let parent = store.submit(&request("parent"), 1)?;
    let sessions = ["agent-one", "agent-two", "agent-three"];
    for session in sessions {
        store.submit_child(parent.goal_id, &request(session), &[], 2)?;
        store.activate(session, 2)?;
    }

    let _server = Server::with_options(
        root.path(),
        500,
        &["--sub-agents", "--sub-agent-workers", "2"],
    )?;
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut intervals = loop {
        let mut intervals = Vec::new();
        for session in sessions {
            let runs = store.run_timings(session)?;
            if let [run] = runs.as_slice() {
                if let Some(ended) = run.ended_at_ms {
                    assert!(!run.lease_expired);
                    intervals.push((run.started_at_ms, ended));
                }
            }
        }
        if intervals.len() == sessions.len() {
            break intervals;
        }
        assert!(Instant::now() < deadline, "sub-agent runs: {intervals:?}");
        thread::sleep(Duration::from_millis(20));
    };
    intervals.sort_unstable();
    let first_finish = intervals[0].1.min(intervals[1].1);
    assert!(intervals[1].0 < first_finish, "{intervals:?}");
    assert!(intervals[2].0 >= first_finish, "{intervals:?}");

    loop {
        let results = store
            .events("parent", 0)?
            .into_iter()
            .filter(|event| event.kind == EventKind::ChildResult)
            .count();
        if results == sessions.len() {
            break;
        }
        assert!(Instant::now() < deadline, "delivered results: {results}");
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[test]
fn delegation_default_and_session_override_survive_restart() -> Result<()> {
    use rexy_protocol::DelegationMode::{Ask, Auto, Off};
    let root = tempfile::tempdir()?;
    let user = root.path().join("user.lua");
    let options = ["--config", user.to_str().ok_or("config path")?];
    fs::write(
        &user,
        "return { delegation = { mode = 'ask', max_workers = 3 } }",
    )?;
    let mut server = Server::with_options(root.path(), 0, &options)?;
    for session in ["custom", "inherited"] {
        server.open(session)?;
        assert_eq!(server.history(session, 0)?.delegation, Some(Ask));
    }
    server.call(&Call::SessionDelegation {
        session: "custom".into(),
        mode: Some(Off),
    })?;
    drop(server);
    fs::write(&user, "return { delegation = { max_workers = 5 } }")?;
    let mut server = Server::with_options(root.path(), 0, &options)?;
    assert_eq!(server.history("custom", 0)?.delegation, Some(Off));
    assert_eq!(server.history("inherited", 0)?.delegation, Some(Auto));
    Ok(())
}

#[test]
fn approval_cannot_start_a_second_request() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("parent")?;
    let mut cursor = 0;
    server.call(&Call::SessionDelegation {
        session: "parent".into(),
        mode: Some(rexy_protocol::DelegationMode::Ask),
    })?;
    let mut previous = None;
    for (id, approve) in [("first", true), ("next", false)] {
        server.send(
            "parent",
            id,
            r#":delegate {"question":"Review the excerpt","context":"One"}"#,
        )?;
        server.until("parent", cursor, |page, _| page.access.is_some())?;
        let request = server
            .history("parent", cursor)?
            .access
            .ok_or("Missing decision")?;
        assert_ne!(previous.as_ref(), Some(&request.id));
        assert_eq!(request.assignments.len(), 1);
        server.call(&Call::AccessDecide {
            session: "parent".into(),
            id: request.id.clone(),
            approve,
        })?;
        previous = Some(request.id);
        let (end, _) = server.until("parent", cursor, |_, events| {
            ended(events)
                && (!approve
                    || messages(events)
                        .iter()
                        .any(|text| text.starts_with("I received the sub-agent")))
        })?;
        cursor = end;
    }
    let store = harness_store::Store::open(offline_database(root.path())?)?;
    assert_eq!(store.recent_children("parent", "rexy-user")?.len(), 1);
    Ok(())
}

#[test]
fn root_model_can_delegate_and_receive_advice() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::with_options(root.path(), 150, &["--sub-agents"])?;
    server.open("parent")?;
    server.call(&Call::SessionDelegation {
        session: "parent".into(),
        mode: Some(rexy_protocol::DelegationMode::Manual),
    })?;
    server.send(
        "parent",
        "delegate",
        r#":delegate {"question":"Review the excerpt","context":"Scoped detail"}"#,
    )?;
    let (_, events) = server.until("parent", 0, |_, events| {
        // The reply is visible before the run timing has an end timestamp.
        events
            .last()
            .is_some_and(|event| matches!(event.item, EventItem::Ended))
            && messages(events)
                .iter()
                .any(|text| text.starts_with("I received the sub-agent's findings:"))
    })?;
    let replies: Vec<_> = messages(&events)
        .into_iter()
        .filter(|text| text.starts_with("I received the sub-agent's findings:"))
        .collect();
    assert_eq!(replies.len(), 1);
    assert!(replies[0].contains("Scoped detail"));

    let store = harness_store::Store::open(offline_database(root.path())?)?;
    let results: Vec<_> = store
        .events("parent", 0)?
        .into_iter()
        .filter(|event| event.kind == harness_store::EventKind::ChildResult)
        .collect();
    assert_eq!(results.len(), 1);
    let payload: serde_json::Value =
        serde_json::from_slice(&store.event_payload("parent", results[0].sequence)?)?;
    let child_session = payload["child_session"]
        .as_str()
        .ok_or("missing child session in result")?;
    assert!(store.runnable_goals("parent")?.is_empty());
    assert!(store.pending_verifications("parent")?.is_empty());
    let child_runs = store.run_timings(child_session)?;
    let parent_runs = store.run_timings("parent")?;
    assert_eq!(child_runs.len(), 1);
    let child_started = child_runs[0].started_at_ms;
    assert!(
        parent_runs.iter().any(|parent| {
            parent.started_at_ms <= child_started
                && parent
                    .ended_at_ms
                    .is_some_and(|ended| child_started < ended)
        }),
        "child did not start while the parent was active: {parent_runs:?}, {child_runs:?}"
    );
    Ok(())
}

#[test]
fn root_model_can_delegate_a_scoped_read() -> Result<()> {
    scoped_explorer_read(&["--sub-agents", "--explorer-scope", "scope"], 3, None)
}

#[test]
fn explorer_profile_admits_only_the_selected_read_tool() -> Result<()> {
    scoped_explorer_read(
        &[
            "--sub-agents",
            "--explorer-scope",
            "scope",
            "--explorer-profile",
            "review:22:read",
        ],
        1,
        None,
    )
}

#[test]
fn explorer_profile_selection_pins_only_the_named_policy() -> Result<()> {
    scoped_explorer_read(
        &[
            "--sub-agents",
            "--explorer-scope",
            "scope",
            "--explorer-profile",
            "index:0:list",
            "--explorer-profile",
            "review:22:read",
        ],
        1,
        Some("review"),
    )
}

fn scoped_explorer_read(
    options: &[&str],
    expected_pins: usize,
    profile: Option<&str>,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    std::fs::create_dir_all(workspace.join("scope"))?;
    std::fs::write(workspace.join("scope/report.txt"), "scoped finding")?;
    std::fs::write(workspace.join("report.txt"), "outside finding")?;
    let mut server = Server::with_options(root.path(), 0, options)?;
    server.open("parent")?;
    server.call(&Call::SessionDelegation {
        session: "parent".into(),
        mode: Some(rexy_protocol::DelegationMode::Manual),
    })?;
    let mut arguments = serde_json::json!({
        "question": ":read report.txt",
        "context": "first line\nsecond line",
    });
    if let Some(profile) = profile {
        arguments["profile"] = profile.into();
    }
    server.send("parent", "explore", &format!(":explore {arguments}"))?;
    let store = harness_store::Store::open(offline_database(root.path())?)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let results: Vec<_> = store
            .events("parent", 0)?
            .into_iter()
            .filter(|event| event.kind == harness_store::EventKind::ChildResult)
            .collect();
        if let [result] = results.as_slice() {
            let payload: serde_json::Value =
                serde_json::from_slice(&store.event_payload("parent", result.sequence)?)?;
            let reply = payload["reply"].as_str().ok_or("missing explorer reply")?;
            assert!(reply.contains("scoped finding"), "{reply:?}");
            assert!(!reply.contains("outside finding"));
            let children = store.recent_children("parent", "rexy-user")?;
            let [explorer] = children.as_slice() else {
                return Err("expected one Explorer".into());
            };
            let pins = store.session_tools(&explorer.session)?;
            assert_eq!(pins.len(), expected_pins);
            assert!(pins.iter().any(|pin| pin.name == "subagent.read"));
            let turn = store
                .latest_model_turn(&explorer.session)?
                .ok_or("missing explorer turn")?;
            let request: harness_runtime::model::Request = serde_json::from_slice(
                &store.event_payload(&explorer.session, turn.input_sequence)?,
            )?;
            let intent = request
                .messages
                .iter()
                .find(|item| item.kind == "tool_intent")
                .ok_or("read result without its call")?;
            assert!(intent.action_id.is_some());
            assert!(request
                .messages
                .iter()
                .any(|item| item.kind == "tool_result"
                    && item.action_id == intent.action_id
                    && item.text.contains("scoped finding")));
            if let Some(profile) = profile {
                let payload = store
                    .explorer_request(&explorer.session)?
                    .ok_or("missing saved Explorer policy")?;
                let request: Value = serde_json::from_slice(&payload)?;
                assert_eq!(request["profile"]["name"], profile);
                assert_eq!(request["profile"]["tools"], json!(["read"]));
            }
            break;
        }
        if Instant::now() >= deadline {
            let children = store.recent_children("parent", "rexy-user")?;
            for child in &children {
                eprintln!("{child:?}");
                for event in store.events(&child.session, 0)? {
                    let payload = store.event_payload(&child.session, event.sequence)?;
                    eprintln!("{:?}: {}", event.kind, String::from_utf8_lossy(&payload));
                }
            }
            return Err("expected one durable explorer result".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
    let (_, events) = server.until("parent", 0, |_, events| {
        messages(events)
            .iter()
            .any(|text| text.starts_with("I received the sub-agent's findings:"))
    })?;
    let replies: Vec<_> = messages(&events)
        .into_iter()
        .filter(|text| text.starts_with("I received the sub-agent's findings:"))
        .collect();
    let [reply] = replies.as_slice() else {
        return Err("expected one parent reply using the Explorer findings".into());
    };
    assert!(reply.contains("scoped finding"), "{reply:?}");
    assert!(!reply.contains("outside finding"));
    Ok(())
}

#[test]
fn root_model_cannot_delegate_an_explorer_without_operator_scope() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::with_options(root.path(), 0, &["--sub-agents"])?;
    server.open("parent")?;
    let command = r#":explore {"question":":read report.txt"}"#;
    server.send("parent", "explore", command)?;
    let (_, events) = server.until("parent", 0, |_, events| ended(events))?;
    assert_eq!(
        messages(&events),
        [command, "Workspace tools are unavailable."]
    );
    Ok(())
}

#[test]
fn restarted_explorer_resumes_under_the_same_scope_and_model() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, _) = prepare_explorer_restart(root.path(), "Offline", None)?;
    let _server =
        Server::with_options(root.path(), 0, &["--sub-agents", "--explorer-scope", "old"])?;
    let result = wait_for_explorer_result(&store)?;
    assert_eq!(result["status"], "needs_review");
    assert!(!store.worker_pause_requested("explorer")?);
    Ok(())
}

#[test]
fn restarted_explorer_can_be_cancelled_under_a_different_scope() -> Result<()> {
    cancel_restarted_explorer(
        &["--sub-agents", "--explorer-scope", "new"],
        true,
        false,
        "Offline",
        None,
    )
}

#[test]
fn restarted_explorer_can_be_cancelled_with_sub_agents_disabled() -> Result<()> {
    cancel_restarted_explorer(&[], false, false, "Offline", None)
}

#[test]
fn restarted_explorer_can_be_cancelled_without_operator_scope() -> Result<()> {
    cancel_restarted_explorer(&["--sub-agents"], false, false, "Offline", None)
}

#[test]
fn restarted_explorer_can_be_cancelled_after_same_path_replacement() -> Result<()> {
    cancel_restarted_explorer(
        &["--sub-agents", "--explorer-scope", "old"],
        true,
        true,
        "Offline",
        None,
    )
}

#[test]
fn restarted_explorer_can_be_cancelled_under_a_different_model() -> Result<()> {
    cancel_restarted_explorer(
        &["--sub-agents", "--explorer-scope", "old"],
        true,
        false,
        "Previous model",
        None,
    )
}

#[test]
fn restarted_explorer_can_be_cancelled_with_an_expired_server_generation() -> Result<()> {
    cancel_restarted_explorer(
        &["--sub-agents", "--explorer-scope", "old"],
        true,
        false,
        "Offline",
        Some([1; 16]),
    )
}

#[test]
fn restarted_explorer_resumes_with_its_profile_among_other_policies() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, _) = prepare_profile_restart(root.path())?;
    let _server = Server::with_options(
        root.path(),
        0,
        &[
            "--sub-agents",
            "--explorer-scope",
            "old",
            "--explorer-profile",
            "review:32:read",
            "--explorer-profile",
            "index:0:list",
        ],
    )?;
    assert_eq!(wait_for_explorer_result(&store)?["status"], "needs_review");
    assert!(!store.worker_pause_requested("explorer")?);
    Ok(())
}

#[test]
fn restarted_explorer_is_held_under_a_changed_profile() -> Result<()> {
    cancel_profile_restart(&[
        "--sub-agents",
        "--explorer-scope",
        "old",
        "--explorer-profile",
        "review:32:list",
        "--explorer-profile",
        "other:32:read",
    ])
}

#[test]
fn restarted_explorer_is_held_when_its_profile_is_removed() -> Result<()> {
    cancel_profile_restart(&[
        "--sub-agents",
        "--explorer-scope",
        "old",
        "--explorer-profile",
        "other:32:read",
    ])
}

fn cancel_profile_restart(options: &[&str]) -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, goal) = prepare_profile_restart(root.path())?;
    let mut server = Server::with_options(root.path(), 0, options)?;
    assert_cancelled_explorer(&mut server, &store, goal, true)
}

#[test]
fn explorer_dispatch_refuses_a_tool_from_another_profile() -> Result<()> {
    use harness_store::{EventKind, EXPLORER_TOOLS};

    let root = tempfile::tempdir()?;
    let read = EXPLORER_TOOLS[0];
    let profile = json!({"name": "review", "context_bytes": 32, "tools": ["list"]});
    // Deliberately give the fixture a stale read pin and a saved request that offers it.
    // The adapter is registered for index, but review never authorizes it.
    let (mut store, _) =
        seed_explorer_restart(root.path(), "Offline", None, profile, &[read], false)?;
    std::fs::write(root.path().join("project/old/report.txt"), "not for review")?;
    save_explorer_read_call(&mut store, read)?;

    let _server = Server::with_options(
        root.path(),
        0,
        &[
            "--sub-agents",
            "--explorer-scope",
            "old",
            "--explorer-profile",
            "review:32:list",
            "--explorer-profile",
            "index:32:read",
        ],
    )?;

    let deadline = Instant::now() + Duration::from_secs(8);
    let result = loop {
        if let Some(event) = store
            .events("explorer", 0)?
            .into_iter()
            .find(|event| event.kind == EventKind::ToolResult)
        {
            break store
                .tool_result_page("explorer", "session.tool_result", event.sequence, 0, 16384)?
                .ok_or("missing saved Explorer tool outcome")?;
        }
        assert!(
            Instant::now() < deadline,
            "Explorer tool call did not settle"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(result.tool, read.name);
    assert_eq!(
        serde_json::from_slice::<Value>(&result.bytes)?,
        json!({"code": "turn_tool_unavailable"})
    );
    Ok(())
}

fn save_explorer_read_call(
    store: &mut harness_store::Store,
    read: harness_store::ToolPin<'_>,
) -> Result<()> {
    use harness_runtime::model::{
        Content, Request, Response, Selection, TurnProposal, TurnToolDefinition, Usage, SCHEMA,
    };
    use harness_store::{ClaimScope, EventKind};

    let lease = store
        .claim_next_in(ClaimScope::Explorer, 10, 100)?
        .ok_or("missing Explorer lease")?;
    let source = store
        .events("explorer", 0)?
        .into_iter()
        .find(|event| event.kind == EventKind::Request)
        .ok_or("missing Explorer brief")?
        .sequence;
    let request = Request {
        schema: SCHEMA,
        session: "explorer".into(),
        selection: Selection::new("offline", "Offline"),
        messages: Vec::new(),
        tools: Vec::new(),
        turn_tools: vec![TurnToolDefinition {
            name: read.name.into(),
            version: read.version.into(),
            description: "Read the report".into(),
            arguments: json!({}),
            deferred: false,
            program_deferred: false,
        }],
        memory: Vec::new(),
        max_output_tokens: 256,
        images: std::collections::BTreeMap::new(),
        response_cache: None,
    };
    let input = store.begin_model_turn(&lease, source, &serde_json::to_vec(&request)?, 11)?;
    let response = Response::new(
        "explorer-read",
        "offline",
        Content::TurnTools {
            calls: vec![TurnProposal {
                name: read.name.into(),
                arguments: json!({"path": "report.txt"}),
            }],
        },
        Usage::default(),
    );
    store.record_model_response(&lease, input, &serde_json::to_vec(&response)?, false, 12)?;
    store.defer_worker(&lease, "fixture_restart", 13)?;
    Ok(())
}

fn prepare_profile_restart(root: &Path) -> Result<(harness_store::Store, i64)> {
    let profile = json!({"name": "review", "context_bytes": 32, "tools": ["read"]});
    seed_explorer_restart(
        root,
        "Offline",
        None,
        profile,
        &harness_store::EXPLORER_TOOLS[..1],
        false,
    )
}

fn seed_deferred_explorer(
    store: &mut harness_store::Store,
    payload: &[u8],
    tools: &[harness_store::ToolPin<'_>],
    parent_tool: Option<&str>,
) -> Result<i64> {
    use harness_runtime::model::{Content, Response, Usage};
    use harness_store::{ClaimScope, GoalKind, Message, RunOutcome, Submission};
    use harness_store::{EXPLORER_CONTRACT, EXPLORER_KIND};

    store.open_session("parent", "rexy-user")?;
    store.enqueue_owned(
        &Message {
            session: "parent",
            actor: "rexy-user",
            id: "first",
            payload: b"Explore the old directory",
        },
        1,
    )?;
    store.activate("parent", 1)?;
    let parent = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("missing parent lease")?;
    store.import_inbox(&parent, 2)?;
    let (source, _) = store
        .latest_user_message("parent")?
        .ok_or("missing brief")?;
    let turn = store.begin_model_turn_for_owner_source(&parent, source, Some(source), b"{}", 3)?;
    let explorer_goal = store.submit_turn_explorer_with_tools(
        &parent,
        turn,
        &Submission {
            actor: "rexy-user",
            session: "explorer",
            source: "subagent.explore",
            idempotency_key: "explore-once",
            kind: GoalKind::new(EXPLORER_KIND),
            contract: EXPLORER_CONTRACT,
            payload,
        },
        tools,
        4,
    )?;
    let response = Response::new(
        "parent-delegation",
        "offline",
        Content::Reply {
            text: "Exploration delegated.".into(),
        },
        Usage::default(),
    );
    store.record_model_response(&parent, turn, &serde_json::to_vec(&response)?, false, 4)?;
    store.finish_model_turn(&parent, turn, false, 4)?;
    if let Some(name) = parent_tool {
        save_parent_control(store, &parent, source, explorer_goal.goal_id, name)?;
    } else {
        store.finish_run(&parent, RunOutcome::Succeeded, 4)?;
    }
    let explorer = store
        .claim_next_in(ClaimScope::Explorer, 5, 100)?
        .ok_or("missing explorer lease")?;
    store.import_inbox(&explorer, 6)?;
    store.defer_worker(&explorer, "fixture_restart", 7)?;
    Ok(explorer_goal.goal_id)
}

fn prepare_explorer_restart(
    root: &Path,
    model: &str,
    generation: Option<[u8; 16]>,
) -> Result<(harness_store::Store, i64)> {
    seed_explorer_restart(
        root,
        model,
        generation,
        Value::Null,
        &harness_store::EXPLORER_TOOLS,
        false,
    )
}

fn seed_explorer_restart(
    root: &Path,
    model: &str,
    generation: Option<[u8; 16]>,
    profile: Value,
    tools: &[harness_store::ToolPin<'_>],
    cancel_on_resume: bool,
) -> Result<(harness_store::Store, i64)> {
    use cap_fs_ext::MetadataExt;
    use harness_store::Store;

    drop(Server::start(root, 0)?);
    let scope = root.join("project/old");
    std::fs::create_dir_all(&scope)?;
    std::fs::create_dir_all(root.join("project/new"))?;
    let directory = cap_std::fs::Dir::open_ambient_dir(&scope, cap_std::ambient_authority())?;
    let metadata = directory.dir_metadata()?;
    let created = metadata.created()?.into_std();
    let identity = format!("{}:{}:{created:?}", metadata.dev(), metadata.ino());
    let mut payload = json!({
        "question": "Summarize",
        "context": "old scoped context",
        "scope": "old",
        "directory_identity": identity,
        "selection": {"provider": "offline", "model": model},
        "generation": generation,
    });
    if !profile.is_null() {
        payload["profile"] = profile;
    }
    let mut store = Store::open(offline_database(root)?)?;
    let explorer_goal_id = seed_deferred_explorer(
        &mut store,
        &serde_json::to_vec(&payload)?,
        tools,
        cancel_on_resume.then_some("subagent.cancel"),
    )?;
    Ok((store, explorer_goal_id))
}

fn cancel_restarted_explorer(
    options: &[&str],
    held: bool,
    replace_scope: bool,
    model: &str,
    generation: Option<[u8; 16]>,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, explorer_goal_id) = prepare_explorer_restart(root.path(), model, generation)?;
    if replace_scope {
        let scope = root.path().join("project/old");
        std::fs::rename(&scope, root.path().join("project/moved"))?;
        std::fs::create_dir(&scope)?;
    }

    let mut server = Server::with_options(root.path(), 0, options)?;
    assert_cancelled_explorer(&mut server, &store, explorer_goal_id, held)
}

fn assert_cancelled_explorer(
    server: &mut Server,
    store: &harness_store::Store,
    explorer_goal_id: i64,
    held: bool,
) -> Result<()> {
    use harness_store::EventKind;

    if held {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !store.worker_pause_requested("explorer")? {
            assert!(Instant::now() < deadline, "explorer was not held");
            thread::sleep(Duration::from_millis(20));
        }
    } else {
        assert_eq!(store.run_timings("explorer")?.len(), 1);
    }
    let link = store
        .child_parent(explorer_goal_id)?
        .ok_or("missing explorer link")?;
    let cancel = Call::ChildCancel {
        session: link.session,
        goal_id: link.goal_id,
        attempt: link.attempt,
        child_goal_id: explorer_goal_id,
    };
    assert_eq!(server.call(&cancel)?["accepted"], true);
    assert_eq!(wait_for_explorer_result(store)?["status"], "cancelled");
    assert_eq!(server.call(&cancel)?["accepted"], false);
    assert!(
        !store
            .events("explorer", 0)?
            .iter()
            .any(|event| event.kind == EventKind::ModelInput),
        "a held explorer built a model request"
    );
    Ok(())
}

fn prepare_implementation(
    root: &Path,
) -> Result<(harness_store::Store, harness_store::ParentLink, i64)> {
    use harness_store::{
        ClaimScope, GoalKind, Message, RunOutcome, Store, Submission, IMPLEMENTATION_CONTRACT,
        IMPLEMENTATION_KIND,
    };

    drop(Server::start(root, 0)?);
    let path = offline_database(root)?;
    let mut store = Store::open(&path)?;
    store.open_session("parent", "rexy-user")?;
    store.enqueue_owned(
        &Message {
            session: "parent",
            actor: "rexy-user",
            id: "first",
            payload: b"Prepare a proposal",
        },
        1,
    )?;
    store.activate("parent", 1)?;
    let parent = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("missing parent lease")?;
    store.import_inbox(&parent, 2)?;
    let (source, _) = store
        .latest_user_message("parent")?
        .ok_or("missing brief")?;
    let turn = store.begin_model_turn_for_owner_source(&parent, source, Some(source), b"{}", 3)?;
    let child = store.submit_turn_implementation(
        &parent,
        turn,
        &Submission {
            session: "implementation",
            actor: "rexy-user",
            source: "fixture",
            idempotency_key: "implementation-once",
            kind: GoalKind::new(IMPLEMENTATION_KIND),
            contract: IMPLEMENTATION_CONTRACT,
            payload: b"{}",
        },
        4,
    )?;
    let reply = br#"{"content":{"finish":"reply","text":"Delegated"}}"#;
    store.record_model_response(&parent, turn, reply, false, 5)?;
    store.finish_model_turn(&parent, turn, false, 6)?;
    store.finish_run(&parent, RunOutcome::Succeeded, 7)?;
    let link = store
        .child_parent(child.goal_id)?
        .ok_or("missing parent link")?;
    Ok((store, link, child.goal_id))
}

#[test]
fn paused_implementation_can_be_cancelled_after_restart_without_sub_agents() -> Result<()> {
    use harness_store::{EventKind, Store};

    let root = tempfile::tempdir()?;
    let (mut store, link, child) = prepare_implementation(root.path())?;
    assert!(store.request_worker_pause("implementation", 8)?);
    assert!(store.claim_implementation_cancellation(9, 100)?.is_none());
    drop(store);

    let mut server = Server::start(root.path(), 0)?;
    let cancel = Call::ChildCancel {
        session: link.session.clone(),
        goal_id: link.goal_id,
        attempt: link.attempt,
        child_goal_id: child,
    };
    assert_eq!(server.call(&cancel)?["accepted"], true);

    let store = Store::open(offline_database(root.path())?)?;
    let result = wait_for_explorer_result(&store)?;
    assert_eq!(result["status"], "cancelled");
    assert_eq!(result["child_goal"], child);
    assert_eq!(result["child_attempt"], 1);
    assert_eq!(server.call(&cancel)?["accepted"], false);
    assert!(store.worker_pause_requested("implementation")?);
    assert!(store
        .events("implementation", 0)?
        .iter()
        .all(|event| event.kind != EventKind::ModelInput));
    assert!(store
        .implementation_proposal(&link, "rexy-user", child, 1)?
        .is_none());
    Ok(())
}

#[test]
fn sub_agent_proposal_inspection_is_exact_and_read_only() -> Result<()> {
    use harness_store::ClaimScope;

    let root = tempfile::tempdir()?;
    let file = root.path().join("file.txt");
    fs::write(&file, "base\n")?;
    let (mut store, link, child) = prepare_implementation(root.path())?;
    store.open_session("other-owner", "someone-else")?;
    let worker = store
        .claim_next_in(ClaimScope::Implementation, 8, 100)?
        .ok_or("missing implementation lease")?;
    store.import_inbox(&worker, 9)?;
    let input = store.begin_model_turn(&worker, 0, b"{}", 10)?;
    let reply = br#"{"content":{"finish":"reply","text":"Patch ready"}}"#;
    store.record_model_response(&worker, input, reply, false, 11)?;
    store.finish_model_turn(&worker, input, false, 12)?;
    let plan = serde_json::to_vec(&json!({
        "base": {"directory": "inspection-fixture", "stamp": "inspection-fixture"},
        "plan": [{
            "path": "file.txt",
            "before": {"text":"base\n", "executable":false},
            "after": {"text":"changed\u{202e}\\u{202e}\n", "executable":true},
        }],
    }))?;
    assert!(store.complete_implementation_reply(&worker, child, &plan, 13)?);
    drop(store);

    let mut server = Server::start(root.path(), 0)?;
    let inspect = |session: &str, attempt, child_attempt| Call::SubAgentProposal {
        session: session.into(),
        goal_id: link.goal_id,
        attempt,
        child_goal_id: child,
        child_attempt,
    };
    let list = server.call(&Call::Children {
        session: link.session.clone(),
        goal_id: Some(link.goal_id),
        attempt: Some(link.attempt),
    })?;
    assert_eq!(list[0]["goal_id"], child);
    assert_eq!(list[0]["proposal_attempt"], 1);
    let call = inspect(&link.session, link.attempt, 1);
    let proposal = server.call(&call)?;
    assert_eq!(proposal["parent"]["session"], link.session);
    assert_eq!(proposal["child_goal_id"], child);
    assert_eq!(proposal["child_attempt"], 1);
    assert_eq!(proposal["digest"].as_str().map(str::len), Some(64));
    let diff = proposal["diff"].as_str().ok_or("missing diff")?;
    assert!(diff.contains("old mode 100644\nnew mode 100755\n"));
    assert!(diff.contains("-base\n+changed\\u{202e}\\\\u{202e}\n"));
    assert!(!diff.contains('\u{202e}'));
    assert_eq!(server.call(&call)?, proposal);
    for denied in [
        inspect("other-owner", link.attempt, 1),
        inspect(&link.session, link.attempt + 1, 1),
        inspect(&link.session, link.attempt, 2),
    ] {
        assert!(server.call(&denied).is_err());
    }
    let decide_for = |session: &str, attempt, child_attempt, digest: &str, approve| {
        Call::SubAgentProposalDecide {
            session: session.into(),
            goal_id: link.goal_id,
            attempt,
            child_goal_id: child,
            child_attempt,
            digest: digest.to_owned(),
            approve,
        }
    };
    let digest = proposal["digest"]
        .as_str()
        .ok_or("missing proposal digest")?;
    for denied in [
        decide_for("other-owner", link.attempt, 1, digest, false),
        decide_for(&link.session, link.attempt + 1, 1, digest, false),
        decide_for(&link.session, link.attempt, 2, digest, false),
    ] {
        assert!(server.call(&denied).is_err());
    }
    let wrong_digest = "0".repeat(64);
    let decide = |digest, approve| decide_for(&link.session, link.attempt, 1, digest, approve);
    assert!(server.call(&decide(&wrong_digest, false)).is_err());
    assert_eq!(server.call(&call)?["state"], "pending");
    assert_eq!(server.call(&decide(digest, false))?["state"], "rejected");
    drop(server);
    let mut server = Server::start(root.path(), 0)?;
    assert_eq!(server.call(&call)?["state"], "rejected");
    assert_eq!(server.call(&decide(digest, false))?["state"], "rejected");
    assert!(server.call(&decide(digest, true)).is_err());
    assert_eq!(fs::read_to_string(file)?, "base\n");
    Ok(())
}

#[test]
fn sub_agent_thread_shows_steering_and_settled_findings_only() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut store, goal_id) = prepare_explorer_restart(root.path(), "Offline", None)?;
    let instructions = ["Focus on activation\r", "Explain the scheduler wake-up"];
    save_stale_explorer_reply(&mut store, goal_id, &instructions)?;
    let link = store.child_parent(goal_id)?.ok_or("missing child link")?;
    let inspect = Call::SubAgentThread {
        session: link.session,
        goal_id: link.goal_id,
        attempt: link.attempt,
        child_goal_id: goal_id,
    };

    let before = store.event_cursor("explorer")?;
    let mut server = Server::start(root.path(), 0)?;
    let queued = server.call(&inspect)?;
    assert_eq!(queued["reply"], Value::Null);
    assert_eq!(
        queued["steering"],
        serde_json::json!([
            {"text": "Focus on activation ", "imported": false},
            {"text": instructions[1], "imported": false},
        ])
    );
    assert_eq!(queued.as_object().map(serde_json::Map::len), Some(3));
    assert_eq!(store.event_cursor("explorer")?, before);
    drop(server);

    let mut server =
        Server::with_options(root.path(), 0, &["--sub-agents", "--explorer-scope", "old"])?;
    let result = wait_for_explorer_result(&store)?;
    let settled = server.call(&inspect)?;
    assert_eq!(settled["status"], "needs_review");
    assert_eq!(settled["reply"], result["reply"]);
    assert_eq!(settled["steering"][0]["imported"], true);
    assert_eq!(settled["steering"][1]["imported"], true);
    Ok(())
}

#[test]
fn sub_agent_result_replays_with_the_same_parent_and_origin() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, child) = prepare_explorer_restart(root.path(), "Offline", None)?;
    let parent = store.child_parent(child)?.ok_or("missing child link")?;
    let before = store.event_cursor(&parent.session)?;

    let mut server = Server::start(root.path(), 0)?;
    assert!(server
        .history(&parent.session, before)?
        .sub_agent_results
        .is_empty());
    drop(server);

    let mut server =
        Server::with_options(root.path(), 0, &["--sub-agents", "--explorer-scope", "old"])?;
    let result = wait_for_explorer_result(&store)?;
    let page = server.history(&parent.session, before)?;
    let [event] = page.sub_agent_results.as_slice() else {
        return Err("expected one attributed result".into());
    };
    let projected = serde_json::to_value(event)?;
    assert_eq!(projected["kind"], "sub_agent_result");
    assert_eq!(projected["sub_agent_goal_id"], child);
    assert_eq!(projected["sub_agent_attempt"], 1);
    assert_eq!(projected["parent_goal_id"], parent.goal_id);
    assert_eq!(projected["parent_attempt"], parent.attempt);
    assert_eq!(projected["status"], "needs_review");
    assert_eq!(projected["preview"], result["reply"]);
    assert!(page
        .events
        .iter()
        .all(|other| other.sequence != event.sequence));
    assert!(server
        .history(&parent.session, page.through)?
        .sub_agent_results
        .is_empty());
    assert_eq!(
        serde_json::to_value(server.history(&parent.session, before)?.sub_agent_results)?,
        serde_json::json!([projected])
    );
    assert!(store
        .imported_child_result("explorer", event.sequence)?
        .is_none());
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    let open = server.call(&Call::Open {
        session: parent.session.clone(),
        inherit_from: None,
        recent: true,
    })?;
    assert_eq!(
        open["recent"]["page"]["sub_agent_results"],
        serde_json::json!([projected])
    );
    let earlier = server.call(&Call::Earlier {
        session: parent.session,
        through: event.sequence,
    })?;
    assert_eq!(earlier["sub_agent_results"], serde_json::json!([projected]));
    Ok(())
}

#[test]
fn sub_agent_thread_requires_the_exact_owned_parent_attempt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut store, child) = prepare_explorer_restart(root.path(), "Offline", None)?;
    let parent = store.child_parent(child)?.ok_or("missing child link")?;
    store.open_session("foreign", "another-owner")?;
    let mut server = Server::start(root.path(), 0)?;
    for (session, goal_id, attempt, child_goal_id) in [
        ("foreign", parent.goal_id, parent.attempt, child),
        ("explorer", parent.goal_id, parent.attempt, child),
        (
            parent.session.as_str(),
            parent.goal_id,
            parent.attempt + 1,
            child,
        ),
        (parent.session.as_str(), child, parent.attempt, child),
        (
            parent.session.as_str(),
            parent.goal_id,
            parent.attempt,
            parent.goal_id,
        ),
    ] {
        let response = server.reply(&Call::SubAgentThread {
            session: session.into(),
            goal_id,
            attempt,
            child_goal_id,
        })?;
        assert!(matches!(response, ReplyBody::Failure { error } if error.code == -32002));
    }
    Ok(())
}

#[test]
fn legacy_review_mutations_require_a_non_delegated_session() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (_store, _) = prepare_explorer_restart(root.path(), "Offline", None)?;
    let mut server = Server::start(root.path(), 0)?;

    for (session, expected_edit, expected_command) in
        [("explorer", -32002, -32002), ("parent", -32005, -32004)]
    {
        let binding = "0".repeat(64);
        let calls = [
            (
                Call::EditDecide {
                    session: session.into(),
                    id: 1,
                    digest: binding.clone(),
                    approve: false,
                },
                expected_edit,
            ),
            (
                Call::CommandDecide {
                    session: session.into(),
                    id: 1,
                    snapshot: binding,
                    decision: rexy_protocol::CommandDecision::Reject,
                },
                expected_command,
            ),
        ];
        for (call, expected) in calls {
            let reply = server.reply(&call)?;
            assert!(matches!(reply, ReplyBody::Failure { error } if error.code == expected));
        }
    }
    Ok(())
}

#[test]
fn restarted_explorer_projects_ordered_steering_before_publishing() -> Result<()> {
    use harness_runtime::model::Request;
    use harness_store::{EventKind, Store};

    let root = tempfile::tempdir()?;
    let (mut store, goal_id) = prepare_explorer_restart(root.path(), "Offline", None)?;
    let instructions = ["Focus on activation", "Explain the scheduler wake-up"];
    let stale_input = save_stale_explorer_reply(&mut store, goal_id, &instructions)?;
    drop(store);

    let store = Store::open(offline_database(root.path())?)?;
    let _server =
        Server::with_options(root.path(), 0, &["--sub-agents", "--explorer-scope", "old"])?;
    let result = wait_for_explorer_result(&store)?;
    assert_eq!(result["child_goal"], goal_id);
    assert_eq!(result["status"], "needs_review");
    assert_eq!(result["reply"], format!("Received: {}", instructions[1]));

    let explorer = store
        .latest_model_turn("explorer")?
        .ok_or("missing refreshed turn")?;
    assert!(explorer.handled && explorer.input_sequence > stale_input);
    let request: Request =
        serde_json::from_slice(&store.event_payload("explorer", explorer.input_sequence)?)?;
    let projected: Vec<_> = request
        .messages
        .iter()
        .filter(|item| matches!(item.kind.as_str(), "request" | "message"))
        .collect();
    assert_eq!(
        projected.len(),
        3,
        "expected the brief and two steering messages"
    );
    assert_eq!(projected[0].kind, "request");
    for (message, instruction) in projected[1..].iter().zip(instructions) {
        assert_eq!(message.text, instruction);
        assert!(!message.truncated);
    }
    assert_eq!(explorer.source_through, projected[2].sequence);

    let result_sequence = store
        .events("parent", 0)?
        .into_iter()
        .find(|event| event.kind == EventKind::ChildResult)
        .ok_or("missing result event")?
        .sequence;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(turn) = store.latest_model_turn("parent")? {
            if turn.handled && turn.source_through >= result_sequence {
                let request: Request =
                    serde_json::from_slice(&store.event_payload("parent", turn.input_sequence)?)?;
                let results = request
                    .messages
                    .iter()
                    .filter(|item| item.kind == "child_result")
                    .map(|item| serde_json::from_str::<Value>(&item.text))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                assert_eq!(results, [result]);
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "parent did not consume the refreshed result"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        store
            .events("parent", 0)?
            .iter()
            .filter(|event| event.kind == EventKind::ChildResult)
            .count(),
        1
    );
    Ok(())
}

fn save_stale_explorer_reply(
    store: &mut harness_store::Store,
    goal_id: i64,
    instructions: &[&str],
) -> Result<i64> {
    use harness_runtime::model::{Content, Response, Usage};
    use harness_store::{ClaimScope, RunOutcome};

    let explorer = store
        .claim_next_in(ClaimScope::Explorer, 10, 100)?
        .ok_or("missing explorer lease")?;
    let source = store
        .events("explorer", 0)?
        .into_iter()
        .find(|event| event.kind == harness_store::EventKind::Request)
        .ok_or("missing Explorer brief")?
        .sequence;
    let stale_input = store.begin_model_turn(&explorer, source, b"{}", 11)?;
    let stale = Response::new(
        "stale",
        "offline",
        Content::Reply {
            text: "Stale finding".into(),
        },
        Usage::default(),
    );
    let stale = serde_json::to_vec(&stale)?;
    store.record_model_response(&explorer, stale_input, &stale, false, 12)?;
    store.finish_model_turn(&explorer, stale_input, false, 13)?;

    store.enqueue_owned(
        &harness_store::Message {
            session: "parent",
            actor: "rexy-user",
            id: "resume-parent-fixture",
            payload: b"Resume the parent fixture",
        },
        14,
    )?;
    store.activate("parent", 14)?;
    let parent = store
        .claim_next_in(ClaimScope::Root, 14, 100)?
        .ok_or("missing parent lease")?;
    let (source, _) = store
        .latest_user_message("parent")?
        .ok_or("missing parent brief")?;
    for instruction in instructions {
        let input =
            store.begin_model_turn_for_owner_source(&parent, source, Some(source), b"{}", 15)?;
        assert!(store.steer_turn_child(&parent, input, "rexy-user", goal_id, instruction, 16)?);
        store.record_model_response(&parent, input, b"{}", false, 17)?;
        store.finish_model_turn(&parent, input, false, 18)?;
    }
    assert!(!store.complete_child_reply(&explorer, 19)?);
    store.finish_run(&parent, RunOutcome::Succeeded, 20)?;
    store.defer_worker(&explorer, "fixture_restart", 20)?;
    Ok(stale_input)
}

#[test]
fn saved_parent_model_action_can_cancel_a_deferred_explorer() -> Result<()> {
    use harness_store::EventKind;

    let root = tempfile::tempdir()?;
    let (store, goal_id) = seed_explorer_restart(
        root.path(),
        "Offline",
        None,
        Value::Null,
        &harness_store::EXPLORER_TOOLS,
        true,
    )?;
    let _server = Server::with_options(root.path(), 0, &["--sub-agents"])?;

    let result = wait_for_explorer_result(&store)?;
    assert_eq!(result["child_goal"], goal_id);
    assert_eq!(result["status"], "cancelled");
    assert!(result.get("reply").is_none());
    assert!(!store
        .events("explorer", 0)?
        .iter()
        .any(|event| event.kind == EventKind::ModelInput));
    Ok(())
}

#[test]
fn saved_parent_model_steer_is_queued_without_authorizing_the_explorer() -> Result<()> {
    use harness_store::{EventKind, Store, EXPLORER_TOOLS};

    let root = tempfile::tempdir()?;
    drop(Server::start(root.path(), 0)?);
    let mut store = Store::open(offline_database(root.path())?)?;
    let goal_id =
        seed_deferred_explorer(&mut store, b"{}", &EXPLORER_TOOLS, Some("subagent.steer"))?;
    let mut server = Server::with_options(root.path(), 0, &["--sub-agents"])?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if store.events("parent", 0)?.iter().any(|event| {
            store
                .event_payload("parent", event.sequence)
                .is_ok_and(|bytes| {
                    String::from_utf8_lossy(&bytes).contains("\"steering_queued\":true")
                })
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "parent did not queue steering");
        thread::sleep(Duration::from_millis(20));
    }

    // The Explorer has no authorized scope and must not send a model request.
    // Cancellation imports the pending input for audit without calling a model.
    assert_cancelled_explorer(&mut server, &store, goal_id, false)?;
    let inputs = store.events("explorer", 0)?;
    let steering = inputs
        .iter()
        .filter(|event| event.kind == EventKind::Message)
        .map(|event| store.event_payload("explorer", event.sequence))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(
        steering
            .iter()
            .filter(|bytes| *bytes == b"Focus on the scheduler")
            .count(),
        1
    );
    assert!(!inputs
        .iter()
        .any(|event| event.kind == EventKind::ModelInput));
    Ok(())
}

#[test]
fn saved_parent_model_wait_resumes_after_operator_cancels_the_explorer() -> Result<()> {
    use harness_store::{EventKind, Store, EXPLORER_TOOLS};

    let root = tempfile::tempdir()?;
    drop(Server::start(root.path(), 0)?);
    let mut store = Store::open(offline_database(root.path())?)?;
    let goal_id =
        seed_deferred_explorer(&mut store, b"{}", &EXPLORER_TOOLS, Some("subagent.wait"))?;
    let mut server = Server::with_options(root.path(), 0, &["--sub-agents"])?;

    let start = Instant::now();
    loop {
        let events = store.events("parent", 0)?;
        if events.iter().any(|e| {
            e.kind == EventKind::RunSuspended
                && store
                    .event_payload("parent", e.sequence)
                    .is_ok_and(|bytes| bytes == b"subagent_wait")
        }) {
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e.kind == EventKind::ModelInput)
                    .count(),
                2
            );
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "parent did not wait"
        );
        thread::sleep(Duration::from_millis(20));
    }

    assert_cancelled_explorer(&mut server, &store, goal_id, false)?;
    // A cancelled Explorer has no findings. Inspect what the next parent
    // request actually received, independent of the offline model's prose.
    let deadline = Instant::now() + Duration::from_secs(8);
    let turn = loop {
        if let Some(turn) = store.latest_model_turn("parent")? {
            if turn.handled && !turn.followup {
                break turn;
            }
        }
        assert!(Instant::now() < deadline, "parent did not resume");
        thread::sleep(Duration::from_millis(20));
    };
    let request: harness_runtime::model::Request =
        serde_json::from_slice(&store.event_payload("parent", turn.input_sequence)?)?;
    let mut results = request
        .messages
        .iter()
        .filter(|item| item.kind == "child_result");
    let result = results
        .next()
        .ok_or("missing cancellation in parent input")?;
    assert!(results.next().is_none());
    let payload: Value = serde_json::from_str(&result.text)?;
    assert_eq!(payload["child_goal"], goal_id);
    assert_eq!(payload["status"], "cancelled");
    assert!(payload.get("reply").is_none());
    let (source, _) = store
        .latest_user_message("parent")?
        .ok_or("missing request")?;
    assert_eq!(turn.owner_source, Some(source));
    Ok(())
}

fn save_parent_control(
    store: &mut harness_store::Store,
    lease: &harness_store::Lease,
    source: i64,
    goal_id: i64,
    name: &str,
) -> Result<()> {
    use harness_runtime::model::{
        Content, Request, Response, Selection, TurnProposal, TurnToolDefinition, Usage, SCHEMA,
    };
    let request = Request {
        schema: SCHEMA,
        session: "parent".into(),
        selection: Selection::new("offline", "Offline"),
        messages: Vec::new(),
        tools: Vec::new(),
        turn_tools: vec![TurnToolDefinition {
            name: name.into(),
            version: "1".into(),
            description: "Cancel pending sub-agent work".into(),
            arguments: json!({}),
            deferred: false,
            program_deferred: false,
        }],
        memory: Vec::new(),
        max_output_tokens: 256,
        images: std::collections::BTreeMap::new(),
        response_cache: None,
    };
    let input = store.begin_model_turn_for_owner_source(
        lease,
        source,
        Some(source),
        &serde_json::to_vec(&request)?,
        5,
    )?;
    let response = Response::new(
        "parent-control",
        "offline",
        Content::TurnTools {
            calls: vec![TurnProposal {
                name: name.into(),
                arguments: if name == "subagent.steer" {
                    json!({"sub_agent_goal_id": goal_id, "instruction": "Focus on the scheduler"})
                } else {
                    json!({"sub_agent_goal_id": goal_id})
                },
            }],
        },
        Usage::default(),
    );
    store.record_model_response(lease, input, &serde_json::to_vec(&response)?, false, 6)?;
    store.defer_worker(lease, "fixture_restart", 7)?;
    Ok(())
}

fn wait_for_explorer_result(store: &harness_store::Store) -> Result<Value> {
    use harness_store::EventKind;

    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let events = store.events("parent", 0)?;
        let results: Vec<_> = events
            .iter()
            .filter(|event| event.kind == EventKind::ChildResult)
            .collect();
        if let [result] = results.as_slice() {
            return Ok(serde_json::from_slice(
                &store.event_payload("parent", result.sequence)?,
            )?);
        }
        assert!(
            Instant::now() < deadline,
            "expected one explorer result; found {}",
            results.len()
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn restart_replays_history_and_send_retry_cannot_duplicate_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    assert_eq!(server.open("test")?["created"], true);
    assert_eq!(server.send("test", "stable-id", "Hello")?["added"], true);
    let (cursor, events) = server.until("test", 0, |_, events| ended(events))?;
    assert_eq!(messages(&events), ["Hello", "Received: Hello"]);
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    assert_eq!(server.call(&Call::List)?, json!(["test"]));
    assert_eq!(server.open("test")?["created"], false);
    assert_eq!(server.send("test", "stable-id", "Hello")?["added"], false);
    let conflict = server.reply(&Call::Send {
        session: "test".into(),
        message_id: "stable-id".into(),
        text: "Changed".into(),
    })?;
    assert!(matches!(conflict, ReplyBody::Failure { error } if error.code == -32003));
    assert!(server.history("test", cursor)?.events.is_empty());
    assert_eq!(
        messages(&server.history("test", 0)?.events),
        ["Hello", "Received: Hello"]
    );
    server.send("test", "next-id", "Next")?;
    let (_, events) = server.until("test", cursor, |_, events| ended(events))?;
    assert_eq!(messages(&events), ["Next", "Received: Next"]);
    Ok(())
}

#[test]
fn drafts_are_visible_only_during_their_own_model_call() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 1_200)?;
    server.open("stream")?;
    server.open("other")?;
    let message = "first segment, second segment";
    let full = format!("Received: {message}");
    server.send("stream", "preview", message)?;
    let (cursor, events) = server.until("stream", 0, |page, _| {
        page.draft
            .as_deref()
            .is_some_and(|draft| draft != full && full.starts_with(draft))
    })?;
    assert_eq!(messages(&events), [message]);
    assert!(server.history("other", 0)?.draft.is_none());
    let (_, events) = server.until("stream", cursor, |page, events| {
        page.draft.is_none() && ended(events)
    })?;
    assert_eq!(messages(&events), [&full]);
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    let history = server.history("stream", 0)?;
    assert!(history.draft.is_none());
    assert_eq!(messages(&history.events), [message, &full]);
    Ok(())
}

#[test]
fn pause_survives_restart_and_does_not_stop_a_different_session() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 500)?;
    server.open("paused")?;
    server.open("other")?;
    server.send("paused", "first", "First")?;
    server.until("paused", 0, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Started))
    })?;
    let pause = server.call(&Call::Interrupt {
        session: "paused".into(),
    })?;
    assert_eq!(pause["accepted"], true);
    let (cursor, _) = server.until("paused", 0, |page, events| page.paused && ended(events))?;
    server.send("paused", "second", "Second")?;
    server.send("other", "independent", "Independent")?;
    let (_, events) = server.until("other", 0, |_, events| ended(events))?;
    assert_eq!(messages(&events), ["Independent", "Received: Independent"]);
    assert!(server.history("paused", cursor)?.events.is_empty());
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    let page = server.history("paused", cursor)?;
    assert!(page.paused);
    assert!(page.events.is_empty());
    let resume = server.call(&Call::Resume {
        session: "paused".into(),
    })?;
    assert_eq!(resume["accepted"], true);
    let (_, events) = server.until("paused", cursor, |page, events| {
        !page.paused && ended(events)
    })?;
    assert!(messages(&events).contains(&"Second"));
    assert!(messages(&events).contains(&"Received: Second"));
    Ok(())
}

#[test]
fn a_crash_during_the_model_call_recovers_the_admitted_message_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server =
        Server::with_options(root.path(), 30_000, &["--offline-run-budget-ms", "1500"])?;
    server.open("test")?;
    server.send("test", "saved", "Recover this")?;
    let state = std::fs::read_dir(root.path().join("state"))?
        .filter_map(std::result::Result::ok)
        .find(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "sqlite3")
        })
        .ok_or("missing database")?;
    let store = harness_store::Store::open(state.path())?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let events = store.events("test", 0)?;
        if events
            .iter()
            .any(|event| event.kind == harness_store::EventKind::ModelInput)
        {
            assert!(!events
                .iter()
                .any(|event| event.kind == harness_store::EventKind::ModelOutput));
            break;
        }
        if Instant::now() >= deadline {
            return Err("model request was not recorded".into());
        }
        thread::sleep(Duration::from_millis(15));
    }
    drop(store);
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    assert_eq!(
        server.send("test", "saved", "Recover this")?["added"],
        false
    );
    let (_, events) = server.until("test", 0, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Assistant { .. }))
            && events
                .iter()
                .filter(|event| matches!(event.item, EventItem::Ended))
                .count()
                == 2
    })?;
    assert_eq!(
        messages(&events),
        ["Recover this", "Received: Recover this"]
    );
    Ok(())
}

#[test]
fn workspace_tools_produce_real_references_without_creating_a_goal() -> Result<()> {
    use harness_store::{ActionState, EventKind, Store};
    use rexy_protocol::ToolOutcome;

    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    std::fs::create_dir_all(workspace.join("src"))?;
    std::fs::write(
        workspace.join("src/main.rs"),
        "one\nfind workspace content\n",
    )?;
    std::fs::write(workspace.join(".env"), "TEST=private marker\n")?;
    std::fs::write(workspace.join(".ENVrc"), "private marker\n")?;
    let outside = root.path().join("outside");
    std::fs::write(&outside, "private marker\n")?;
    std::fs::hard_link(outside, workspace.join("hard-link"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("../outside", workspace.join("symbolic-link"))?;

    let mut server = Server::start(root.path(), 0)?;
    server.open("workspace")?;
    let prompts = [
        (
            ":read src/main.rs",
            "src/main.rs:2  find workspace content",
            true,
        ),
        (
            ":search find workspace",
            "src/main.rs:2  find workspace content",
            true,
        ),
        (":list", "src/", true),
        (":read hard-link", "That path is unavailable", false),
        (":read .env", "That path is unavailable", false),
        (":read ../outside", "That path is unavailable", false),
        (":search private marker", "No results.", true),
    ];
    let mut cursor = 0;
    for (index, (prompt, expected, success)) in prompts.into_iter().enumerate() {
        server.send("workspace", &format!("prompt-{index}"), prompt)?;
        let (through, events) = server.until("workspace", cursor, |_, events| ended(events))?;
        let replies: Vec<_> = events
            .iter()
            .filter_map(|event| match &event.item {
                EventItem::Assistant { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(replies.len(), 1, "{prompt}: {events:?}");
        assert!(replies[0].contains(expected), "{prompt}: {replies:?}");
        assert!(
            !replies[0].contains("private marker"),
            "{prompt}: {replies:?}"
        );
        assert_eq!(
            success,
            events.iter().any(|event| matches!(
                event.item,
                EventItem::Tool {
                    outcome: ToolOutcome::Succeeded,
                    ..
                }
            ))
        );
        cursor = through;
    }

    let database = std::fs::read_dir(root.path().join("state"))?
        .filter_map(std::result::Result::ok)
        .find(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "sqlite3")
        })
        .ok_or("missing database")?;
    let store = Store::open(database.path())?;
    assert!(store.runnable_goals("workspace")?.is_empty());
    let history = store.events("workspace", 0)?;
    let actions: Vec<_> = history
        .iter()
        .filter(|event| event.kind == EventKind::ToolResult)
        .collect();
    assert_eq!(actions.len(), 5);
    for event in actions {
        assert!(event.goal_id.is_none());
        let id = event.action_id.as_deref().ok_or("action missing ID")?;
        let action = store.turn_action(id)?.ok_or("action missing turn")?;
        assert_eq!(action.session, "workspace");
        assert_eq!(action.version, "1");
        assert!(matches!(
            action.state,
            ActionState::Succeeded | ActionState::Failed
        ));
        assert!(history
            .iter()
            .any(|parent| parent.sequence == action.input_sequence
                && parent.kind == EventKind::ModelInput));
        assert!(
            !String::from_utf8(store.payload(&event.payload_digest)?)?.contains("private marker")
        );
    }
    Ok(())
}

#[test]
fn an_unavailable_sandbox_does_not_offer_command_execution() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::sandboxed(root.path(), 0)?;
    let info = server.sandbox_info()?;
    if info["commands_unavailable"].is_null() {
        return Ok(());
    }
    server.open("sandbox")?;
    server.send(
        "sandbox",
        "run",
        r#":run ["/usr/bin/printf","must not run"]"#,
    )?;
    let (_, events) = server.until("sandbox", 0, |_, events| ended(events))?;
    assert!(messages(&events)
        .iter()
        .any(|line| line.contains("Command execution is unavailable")));
    assert!(server.history("sandbox", 0)?.commands.is_empty());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn macos_opens_sessions_and_reads_files_while_the_rust_guest_starts() -> Result<()> {
    let Some(standard) = std::env::var_os("REXY_TEST_TASK_SANDBOX") else {
        return Ok(());
    };
    let development = std::env::var_os("REXY_MACOS_DEV_SANDBOX_DIR").map_or_else(
        || Path::new(&standard).with_file_name("rexy-macos-dev-sandbox"),
        Into::into,
    );
    if !development.join("development").is_file() {
        return Ok(());
    }

    let root = tempfile::tempdir()?;
    let mut server = Server::start_configured(root.path(), "project", 0, &[], |command| {
        command
            .env("REXY_MACOS_SANDBOX_DIR", &standard)
            .env("REXY_MACOS_DEV_SANDBOX_DIR", &development)
            .env("REXY_MACOS_DEV_CACHE_DIR", root.path());
    })?;
    std::fs::write(
        root.path().join("project/sample.txt"),
        "read before sandbox",
    )?;
    server.open("startup")?;
    server.send("startup", "read", ":read sample.txt")?;
    let (cursor, events) = server.until("startup", 0, |_, events| ended(events))?;
    assert!(messages(&events)
        .iter()
        .any(|message| message.contains("read before sandbox")));
    let sandbox = server
        .history("startup", cursor)?
        .sandbox
        .ok_or("Missing sandbox status")?;
    assert!(sandbox.development.is_some_and(|guest| guest.starting));
    Ok(())
}

#[cfg(windows)]
#[test]
fn windows_approval_runs_a_staged_executable() -> Result<()> {
    use rexy_protocol::{CommandDecision, CommandOutput, CommandState};

    const SESSION: &str = "windows-sandbox";
    let root = tempfile::tempdir()?;
    let mut server = Server::sandboxed(root.path(), 0)?;
    let info = server.sandbox_info()?;
    if !info["commands_unavailable"].is_null() {
        if std::env::var_os("REXY_REQUIRE_SANDBOX").is_some() {
            return Err(format!("native sandbox unavailable: {info}").into());
        }
        return Ok(());
    }
    let program = std::env::var_os("REXY_TEST_SERVER")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_rexy-server").into());
    let bundle = std::env::var_os("REXY_WINDOWS_SANDBOX_DIR").map_or_else(
        || Path::new(&program).with_file_name("rexy-windows-sandbox"),
        std::path::PathBuf::from,
    );
    std::fs::copy(
        bundle.join("launcher.exe"),
        root.path().join("project/tool.exe"),
    )?;
    server.open(SESSION)?;
    server.send(
        SESSION,
        "windows",
        r#":run ["./tool.exe","--fixture-echo","approved Windows output"]"#,
    )?;
    server.until(SESSION, 0, |page, _| !page.commands.is_empty())?;
    let command = server
        .history(SESSION, 0)?
        .commands
        .pop()
        .ok_or("command expected")?;
    assert_eq!(command.state, CommandState::Pending);
    server.call(&Call::CommandDecide {
        session: SESSION.into(),
        id: command.id,
        snapshot: command.snapshot,
        decision: CommandDecision::Approve,
    })?;
    server.until(SESSION, 0, |page, _| {
        page.commands
            .iter()
            .any(|command| command.state == CommandState::Succeeded)
    })?;
    let output: CommandOutput = serde_json::from_value(server.call(&Call::CommandOutput {
        session: SESSION.into(),
        id: command.id,
    })?)?;
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(output.stdout, "approved Windows output");
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod native_commands {
    use super::*;
    use rexy_protocol::{CommandDecision, CommandOutput, CommandState, CommandSummary};

    const SESSION: &str = "sandbox";

    #[test]
    fn preflight_asks_in_the_guest_and_rechecks_the_snapshot() -> Result<()> {
        let root = tempfile::tempdir()?;
        let config = root.path().join("permissions.lua");
        std::fs::write(
            &config,
            "return { permissions = { commands = { ask = { 'printf *' }, deny = { 'touch *' } } } }",
        )?;
        let mut server = Server::with_options(
            root.path(),
            0,
            &["--config", config.to_str().ok_or("config")?],
        )?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true
            || !server.sandbox_info()?["commands_unavailable"].is_null()
        {
            assert!(std::env::var_os("REXY_REQUIRE_SANDBOX").is_none());
            return Ok(());
        }
        let request = r#":exec {"argv":["printf","check"],"verification":true,"resume":false}"#;
        let row = propose(&mut server, "first", request)?;
        assert!(row.policy.starts_with("Reviewed preflight · "));
        assert!(decide(&mut server, &row, CommandDecision::SessionApprove).is_err());
        assert!(decide(&mut server, &row, CommandDecision::ConfigSessionApprove).is_err());
        std::fs::write(root.path().join("project/change"), "after")?;
        decide(&mut server, &row, CommandDecision::Approve)?;
        wait_state(&mut server, row.id, CommandState::Stale)?;
        let current = propose(&mut server, "second", request)?;
        decide(&mut server, &current, CommandDecision::Approve)?;
        wait_state(&mut server, current.id, CommandState::Succeeded)?;
        assert_eq!(
            output(&mut server, current.id)?.ok_or("output")?.stdout,
            "check"
        );
        let cursor = latest(&mut server)?;
        server.send(
            SESSION,
            "deny",
            r#":exec {"argv":["touch","blocked"],"verification":true}"#,
        )?;
        server.until(SESSION, cursor, |_, events| ended(events))?;
        assert_eq!(server.history(SESSION, 0)?.commands.len(), 2);
        Ok(())
    }

    #[test]
    fn approvals_reject_stale_requests_and_run_the_exact_command() -> Result<()> {
        let project = tempfile::tempdir()?;
        let mut server = Server::sandboxed(project.path(), 0)?;
        let info = server.sandbox_info()?;
        if !info["commands_unavailable"].is_null() {
            if std::env::var_os("REXY_REQUIRE_SANDBOX").is_some() {
                return Err(format!("native sandbox unavailable: {info}").into());
            }
            return Ok(());
        }
        server.open(SESSION)?;
        let rejected = propose(
            &mut server,
            "reject",
            r#":run ["/usr/bin/printf","must not run"]"#,
        )?;
        drop(server);

        let mut server = Server::sandboxed(project.path(), 0)?;
        assert_eq!(get(&mut server, rejected.id)?.state, CommandState::Pending);
        decide(&mut server, &rejected, CommandDecision::Reject)?;
        assert_eq!(get(&mut server, rejected.id)?.state, CommandState::Rejected);
        assert!(output(&mut server, rejected.id)?.is_none());
        assert!(decide(&mut server, &rejected, CommandDecision::Approve).is_err());

        let stale = propose(
            &mut server,
            "stale",
            r#":run ["/usr/bin/printf","old snapshot"]"#,
        )?;
        std::fs::write(project.path().join("project/new.txt"), "changed")?;
        decide(&mut server, &stale, CommandDecision::Approve)?;
        wait_state(&mut server, stale.id, CommandState::Stale)?;
        assert!(output(&mut server, stale.id)?
            .ok_or("missing stale outcome")?
            .stdout
            .is_empty());

        let command = propose(
            &mut server,
            "approve",
            r#":run ["/usr/bin/printf","%s","two words"]"#,
        )?;
        assert_eq!(command.argv, ["/usr/bin/printf", "%s", "two words"]);
        assert!(output(&mut server, command.id)?.is_none());
        decide(&mut server, &command, CommandDecision::Approve)?;
        wait_state(&mut server, command.id, CommandState::Succeeded)?;
        decide(&mut server, &command, CommandDecision::Approve)?;
        let result = output(&mut server, command.id)?.ok_or("missing result")?;
        assert_eq!(result.exit_code, Some(0));
        assert_eq!(result.stdout, "two words");

        let sleeping = propose(&mut server, "cancel", r#":run ["/usr/bin/sleep","30"]"#)?;
        decide(&mut server, &sleeping, CommandDecision::Approve)?;
        wait_state(&mut server, sleeping.id, CommandState::Running)?;
        decide(&mut server, &sleeping, CommandDecision::Cancel)?;
        wait_state(&mut server, sleeping.id, CommandState::Cancelled)?;

        let interrupted = propose(&mut server, "crash", r#":run ["/usr/bin/sleep","30"]"#)?;
        decide(&mut server, &interrupted, CommandDecision::Approve)?;
        wait_state(&mut server, interrupted.id, CommandState::Running)?;
        #[cfg(target_os = "macos")]
        let launcher = wait_for_launcher(server.child.id())?;
        drop(server);
        #[cfg(target_os = "macos")]
        wait_for_launcher_exit(launcher)?;
        let mut server = Server::start(project.path(), 0)?;
        wait_state(&mut server, interrupted.id, CommandState::Interrupted)?;
        decide(&mut server, &interrupted, CommandDecision::Approve)?;
        assert_eq!(
            get(&mut server, interrupted.id)?.state,
            CommandState::Interrupted
        );
        assert!(output(&mut server, interrupted.id)?.is_none());
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn wait_for_launcher(owner: u32) -> Result<u32> {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let processes = Command::new("/bin/ps")
                .args(["-axo", "pid=,ppid=,comm="])
                .output()?;
            let lines = String::from_utf8(processes.stdout)?;
            for line in lines.lines() {
                let mut columns = line.split_whitespace();
                let pid = columns.next().and_then(|column| column.parse().ok());
                let parent = columns.next().and_then(|column| column.parse().ok());
                if parent == Some(owner) && line.trim_end().ends_with("/launcher") {
                    return pid.ok_or_else(|| "missing launcher PID".into());
                }
            }
            if Instant::now() >= until {
                return Err("The authorized command never started a VM launcher".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    #[cfg(target_os = "macos")]
    fn wait_for_launcher_exit(pid: u32) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let live = Command::new("/bin/ps")
                .args(["-p", &pid.to_string(), "-o", "pid="])
                .output()?;
            if live.stdout.is_empty() {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err("The VM launcher survived a broker crash".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn approved_test_runs_against_the_edit_before_the_live_file_changes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut server = Server::start(root.path(), 0)?;
        let info = server.sandbox_info()?;
        if !info["commands_unavailable"].is_null() {
            if std::env::var_os("REXY_REQUIRE_SANDBOX").is_some() {
                return Err(format!("native sandbox unavailable: {info}").into());
            }
            return Ok(());
        }
        server.open("edits")?;
        let file = root.path().join("project/sample.txt");
        std::fs::write(&file, "live version\n")?;
        let edit = propose_edit(
            &mut server,
            "edit",
            r#":edit {"path":"sample.txt","content":"candidate version\n"}"#,
        )?;
        let cursor = server.history("edits", 0)?.through;
        let request = format!(r#":run-edit {} ["/usr/bin/cat","sample.txt"]"#, edit.id);
        server.send("edits", "verify", &request)?;
        server.until("edits", cursor, |_, events| ended(events))?;
        let command = server
            .history("edits", 0)?
            .commands
            .into_iter()
            .next()
            .ok_or("missing test command")?;
        assert_eq!(command.edit_id, Some(edit.id));
        server.call(&Call::CommandDecide {
            session: "edits".into(),
            id: command.id,
            snapshot: command.snapshot,
            decision: CommandDecision::Approve,
        })?;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let row = server
                .history("edits", 0)?
                .commands
                .into_iter()
                .next()
                .ok_or("missing test state")?;
            if row.state == CommandState::Succeeded {
                break;
            }
            if row.state.settled() || Instant::now() >= deadline {
                return Err(format!("test command reached {:?}", row.state).into());
            }
            thread::sleep(Duration::from_millis(20));
        }
        let result = server.call(&Call::CommandOutput {
            session: "edits".into(),
            id: command.id,
        })?;
        assert_eq!(result["stdout"], "candidate version\n");
        assert_eq!(std::fs::read_to_string(&file)?, "live version\n");
        apply_edit(&mut server, &edit, true)?;
        assert_eq!(std::fs::read_to_string(&file)?, "candidate version\n");
        Ok(())
    }

    /// The sequence of the session's latest event, reading every page.
    fn latest(server: &mut Server) -> Result<i64> {
        let mut cursor = server.history(SESSION, 0)?.through;
        loop {
            let page = server.history(SESSION, cursor)?;
            cursor = page.through;
            if !page.more {
                return Ok(cursor);
            }
        }
    }

    fn propose(server: &mut Server, message: &str, input: &str) -> Result<CommandSummary> {
        let cursor = latest(server)?;
        server.send(SESSION, message, input)?;
        server.until(SESSION, cursor, |_, events| ended(events))?;
        server
            .history(SESSION, 0)?
            .commands
            .into_iter()
            .find(|row| row.state == CommandState::Pending)
            .ok_or_else(|| "approval was not saved".into())
    }

    /// Sends one `:exec` request and returns the session's commands once the turn ends.
    fn exec(server: &mut Server, message: &str, argv: &[&str]) -> Result<Vec<CommandSummary>> {
        let cursor = latest(server)?;
        server.send(
            SESSION,
            message,
            &format!(":exec {}", json!({ "argv": argv })),
        )?;
        server.until(SESSION, cursor, |_, events| ended(events))?;
        Ok(server.history(SESSION, 0)?.commands)
    }

    fn check_inventory_queries(server: &mut Server) -> Result<()> {
        // Tool inventory queries must reach the confined runner with no review.
        // An SDK or tool can be absent on this host; that is an execution failure,
        // not a permission request.
        for (message, argv) in [
            ("mise-version", ["mise", "--version"]),
            ("dotnet-sdks", ["dotnet", "--list-sdks"]),
        ] {
            let commands = exec(server, message, &argv)?;
            let query = commands
                .iter()
                .find(|row| row.argv.iter().map(String::as_str).eq(argv))
                .ok_or("missing inventory command")?;
            assert!(query.policy.starts_with("Host v1"), "{query:?}");
            assert!(
                matches!(query.state, CommandState::Succeeded | CommandState::Failed),
                "{query:?}"
            );
        }

        Ok(())
    }

    fn check_restricted_approval(server: &mut Server, asked: &CommandSummary) -> Result<()> {
        server.call(&Call::SessionMode {
            session: SESSION.into(),
            mode: rexy_protocol::WorkspaceMode::ReadOnly,
        })?;
        assert!(server
            .call(&Call::CommandDecide {
                session: SESSION.into(),
                id: asked.id,
                snapshot: asked.snapshot.clone(),
                decision: CommandDecision::Approve,
            })
            .is_err());
        server.call(&Call::SessionMode {
            session: SESSION.into(),
            mode: rexy_protocol::WorkspaceMode::Work,
        })?;
        Ok(())
    }

    #[test]
    fn host_git_write_is_scoped_to_the_reviewed_invocation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let config = root.path().join("host.lua");
        std::fs::write(
            &config,
            r#"return { permissions = { network = true, commands = {
            ask = { "git commit *" }, allow = { "git add *", "git merge *", "git switch *", "git restore *", "bash *" } } } }"#,
        )?;
        let mut server = Server::with_options(
            root.path(),
            0,
            &["--config", config.to_str().ok_or("config")?],
        )?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let project = root.path().join("project");
        let git = |args: &[&str]| -> Result<String> {
            let result = Command::new("git")
                .current_dir(&project)
                .args(args)
                .output()?;
            assert!(result.status.success(), "{result:?}");
            Ok(String::from_utf8(result.stdout)?)
        };
        git(&["init", "-q", "-b", "main"])?;
        git(&["config", "user.name", "Fixture"])?;
        git(&["config", "user.email", "fixture@example.invalid"])?;
        git(&["config", "commit.gpgsign", "false"])?;
        let hook = project.join(".git/hooks/pre-commit");
        std::fs::create_dir_all(hook.parent().ok_or("hooks")?)?;
        std::fs::write(&hook, "#!/bin/sh\ntouch hook-ran\nexit 1\n")?;
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        let original_config = std::fs::read(project.join(".git/config"))?;
        std::fs::write(project.join("notes.txt"), "first\n")?;
        std::fs::write(project.join("other.txt"), "unrelated\n")?;
        let rows = exec(&mut server, "stage", &["git", "add", "--", "notes.txt"])?;
        let staged = rows.first().ok_or("missing git add")?;
        assert!(staged.policy.contains("network off"));
        assert_eq!(
            staged.state,
            CommandState::Succeeded,
            "{staged:?} {:?}",
            output(&mut server, staged.id)?
        );
        assert_eq!(git(&["diff", "--cached", "--name-only"])?, "notes.txt\n");

        let commit = r#":exec {"argv":["git","commit","-m","docs: add notes"]}"#;
        let asked = propose(&mut server, "commit", commit)?;
        assert!(asked.policy.contains("network off") && asked.policy.contains("hooks off"));
        check_restricted_approval(&mut server, &asked)?;
        let cursor = latest(&mut server)?;
        decide(&mut server, &asked, CommandDecision::Approve)?;
        wait_state(&mut server, asked.id, CommandState::Succeeded)?;
        server.until(SESSION, cursor, |_, events| {
            ended(events)
                && events.iter().any(|event| {
                    matches!(&event.item, EventItem::Assistant { text }
                        if text.contains("docs: add notes"))
                })
        })?;
        assert!(!project.join("hook-ran").exists());
        assert_eq!(git(&["show", "HEAD:notes.txt"])?, "first\n");
        assert_eq!(git(&["status", "--porcelain"])?, "?? other.txt\n");
        let wrapped = exec(&mut server, "wrapped", &["bash", "-c", "git add other.txt"])?;
        assert_eq!(wrapped[0].state, CommandState::Failed);
        assert!(git(&["diff", "--cached", "--name-only"])?.is_empty());

        exec(&mut server, "switch", &["git", "switch", "-c", "feature"])?;
        assert_eq!(git(&["branch", "--show-current"])?, "feature\n");
        git(&["add", "other.txt"])?;
        exec(
            &mut server,
            "unstage",
            &["git", "restore", "--staged", "--", "other.txt"],
        )?;
        assert!(git(&["diff", "--cached", "--name-only"])?.is_empty());
        assert_eq!(std::fs::read(project.join(".git/config"))?, original_config);
        let merge = propose(
            &mut server,
            "merge",
            r#":exec {"argv":["git","merge","main"],"resume":false}"#,
        )?;
        assert!(merge.policy.contains("hooks off"));
        decide(&mut server, &merge, CommandDecision::Reject)?;
        let stale = propose(&mut server, "stale", commit)?;
        git(&["add", "other.txt"])?;
        decide(&mut server, &stale, CommandDecision::Approve)?;
        wait_state(&mut server, stale.id, CommandState::Stale)?;
        assert_eq!(git(&["rev-list", "--count", "HEAD"])?, "1\n");
        Ok(())
    }

    #[test]
    fn escalation_only_runs_the_reviewed_invocation() -> Result<()> {
        use rexy_protocol::PermissionProfile::{Restricted, Trusted};
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir()?;
        let config = root.path().join("host.lua");
        fs::write(
            &config,
            r#"return { permissions = { commands = {
            allow = { "./probe *" }, deny = { "./probe blocked" } } } }"#,
        )?;
        let mut server = Server::start_configured(
            root.path(),
            "project",
            0,
            &["--config", config.to_str().ok_or("config")?],
            |child| {
                child
                    .env("REXY_FIXTURE_TOKEN", "filtered")
                    .env("SSH_AUTH_SOCK", "filtered");
            },
        )?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let project = root.path().join("project");
        fs::create_dir_all(project.join(".git"))?;
        let marker = project.join(".git/probe");
        let tool = project.join("probe");
        fs::write(
            &tool,
            r#"#!/bin/sh
set -eu
test -z "${REXY_FIXTURE_TOKEN-}${SSH_AUTH_SOCK-}"
echo "$1" >> .git/probe
echo done
"#,
        )?;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755))?;
        let change = |profile| Call::SessionPermissions {
            session: SESSION.into(),
            profile: Some(profile),
            clear: false,
        };
        server.call(&change(Trusted))?;
        let normal = propose(
            &mut server,
            "preview",
            r#":exec {"argv":["./probe","once"],"preview":true}"#,
        )?;
        decide(&mut server, &normal, CommandDecision::Approve)?;
        wait_state(&mut server, normal.id, CommandState::Failed)?;
        assert!(!marker.exists());
        let request = r#":exec {"argv":["./probe","once"],"sandbox_permissions":"require_escalated","justification":"Test the native launcher"}"#;
        let row = propose(&mut server, "escalate", request)?;
        assert!(row.policy.contains("outside sandbox"));
        let permission = row.permission.as_ref().ok_or("missing warning")?;
        assert!(permission.reason.contains("Test the native launcher"));
        assert!(permission.suggested_rules.is_empty() && !permission.session_allowed);
        for decision in [
            CommandDecision::SessionApprove,
            CommandDecision::AlwaysApprove,
            CommandDecision::ToolWorkspaceApprove,
            CommandDecision::PrefixSessionApprove,
        ] {
            assert!(decide(&mut server, &row, decision).is_err());
        }
        server.call(&change(Restricted))?;
        assert!(decide(&mut server, &row, CommandDecision::Approve).is_err());
        assert!(!marker.exists());
        server.call(&change(Trusted))?;
        let cursor = latest(&mut server)?;
        decide(&mut server, &row, CommandDecision::Approve)?;
        let reply = format!("Command #{} · Succeeded\ndone\n", row.id);
        server.until(SESSION, cursor, |_, events| {
            ended(events)
                && events.iter().any(|event| {
                    matches!(&event.item,
                EventItem::Assistant { text } if text == &reply)
                })
        })?;
        assert_eq!(
            output(&mut server, row.id)?.ok_or("output")?.stdout,
            "done\n"
        );
        let again = propose(&mut server, "again", request)?;
        let cursor = latest(&mut server)?;
        decide(&mut server, &again, CommandDecision::Reject)?;
        server.until(SESSION, cursor, |_, events| ended(events))?;
        let cursor = latest(&mut server)?;
        server.send(SESSION, "deny", &request.replace("once", "blocked"))?;
        server.until(SESSION, cursor, |_, events| ended(events))?;
        assert_eq!(server.history(SESSION, 0)?.commands.len(), 3);
        assert_eq!(fs::read_to_string(marker)?, "once\n");
        Ok(())
    }

    #[test]
    fn pending_escalation_rechecks_network_and_supports_cancellation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let config = root.path().join("host.lua");
        let start = |network: bool| -> Result<Server> {
            std::fs::write(
                &config,
                format!("return {{ permissions = {{ network = {network} }} }}"),
            )?;
            let mut server = Server::with_options(
                root.path(),
                0,
                &["--config", config.to_str().ok_or("config")?],
            )?;
            server.open(SESSION)?;
            Ok(server)
        };
        let mut server = start(true)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let row = propose(
            &mut server,
            "wait",
            r#":exec {"argv":["/bin/sleep","30"],"resume":false,"sandbox_permissions":"require_escalated","justification":"Check cancellation"}"#,
        )?;
        drop(server);
        let mut offline = start(false)?;
        assert!(decide(&mut offline, &row, CommandDecision::Approve).is_err());
        assert_eq!(get(&mut offline, row.id)?.state, CommandState::Pending);
        drop(offline);
        let mut server = start(true)?;
        decide(&mut server, &row, CommandDecision::Approve)?;
        wait_state(&mut server, row.id, CommandState::Running)?;
        decide(&mut server, &row, CommandDecision::Cancel)?;
        wait_state(&mut server, row.id, CommandState::Cancelled)?;
        Ok(())
    }

    #[test]
    fn host_commands_follow_the_operators_permissions() -> Result<()> {
        let root = tempfile::tempdir()?;
        let config = root.path().join("host.lua");
        std::fs::write(
            &config,
            r#"return { permissions = { network = false, reviewer = "manual", commands = {
                allow = { "touch allowed.txt" }, deny = { "rm *" } } } }"#,
        )?;
        let config = config
            .to_str()
            .ok_or("config path is not UTF-8")?
            .to_owned();
        let mut server = Server::with_options(root.path(), 0, &["--config", &config])?;
        let project = root.path().join("project");
        std::fs::write(project.join("notes.txt"), "kept\n")?;
        server.open(SESSION)?;

        // Read-only commands run on the host right away. Without host
        // confinement the request uses the sandbox or is refused.
        let commands = exec(&mut server, "list", &["ls"])?;
        let host = commands
            .last()
            .filter(|row| row.policy.starts_with("Host v1"));
        let Some(listed) = host else {
            if std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_some() {
                return Err(format!("host commands unavailable: {commands:?}").into());
            }
            return Ok(());
        };
        assert_eq!(listed.state, CommandState::Succeeded, "{listed:?}");
        let listing = output(&mut server, listed.id)?.ok_or("missing ls output")?;
        assert!(listing.stdout.contains("notes.txt"), "{listing:?}");

        check_inventory_queries(&mut server)?;

        // An allow rule lets a writing command run without asking.
        let commands = exec(&mut server, "allowed", &["touch", "allowed.txt"])?;
        assert_eq!(
            commands.last().map(|row| row.state),
            Some(CommandState::Succeeded)
        );
        assert!(project.join("allowed.txt").exists());

        // Without a rule the command waits, then runs in the live workspace once approved.
        let asked = propose(
            &mut server,
            "asked",
            r#":exec {"argv":["touch","asked.txt"]}"#,
        )?;
        assert_eq!(asked.policy, "Host v1 · workspace write · network off");
        assert!(!project.join("asked.txt").exists());
        check_restricted_approval(&mut server, &asked)?;
        assert!(!project.join("asked.txt").exists());
        approve_and_wait_for_reply(&mut server, &asked, CommandDecision::Approve)?;
        assert!(project.join("asked.txt").exists());

        // "Always allow" saves the suggested rule, so the next match runs at once.
        let always = propose(
            &mut server,
            "always",
            r#":exec {"argv":["mkdir","-p","logs"]}"#,
        )?;
        let permission = always
            .permission
            .clone()
            .ok_or("missing permission reason")?;
        assert!(
            permission.reason.contains("no allow rule covers mkdir"),
            "{permission:?}"
        );
        assert_eq!(permission.suggested_rules, vec!["mkdir *".to_owned()]);
        approve_and_wait_for_reply(&mut server, &always, CommandDecision::AlwaysApprove)?;
        let commands = exec(&mut server, "saved", &["mkdir", "-p", "cache"])?;
        assert_eq!(
            commands.first().map(|row| row.state),
            Some(CommandState::Succeeded)
        );
        assert!(project.join("cache").is_dir(), "{commands:?}");
        let info: rexy_protocol::PermissionsInfo =
            serde_json::from_value(server.call(&Call::Permissions)?)?;
        assert_eq!(info.saved, vec!["mkdir *".to_owned()]);
        assert_eq!(info.allow, vec!["touch allowed.txt".to_owned()]);
        assert!(info.host && !info.network);
        let forgotten = server.call(&Call::PermissionsForget {
            rule: "mkdir *".into(),
        })?;
        assert_eq!(forgotten["changed"], true);
        let again = propose(
            &mut server,
            "again",
            r#":exec {"argv":["mkdir","-p","tmp"]}"#,
        )?;
        assert_eq!(again.state, CommandState::Pending);

        // A deny rule refuses the command without recording it.
        let before = server.history(SESSION, 0)?.commands.len();
        let commands = exec(&mut server, "denied", &["rm", "notes.txt"])?;
        assert_eq!(commands.len(), before);
        assert!(project.join("notes.txt").exists());
        Ok(())
    }

    #[test]
    fn cedar_routes_inline_commands_and_preserves_operator_limits() -> Result<()> {
        use rexy_protocol::PermissionProfile::{Restricted, Trusted};
        let root = tempfile::tempdir()?;
        let config = root.path().join("host.lua");
        std::fs::write(
            &config,
            r#"return {permissions = {commands = {
            allow = {"python3 *"}, ask = {"python3 -c print(2)"}, deny = {"python3 -c print(3)"}
        }}}"#,
        )?;
        let mut server = Server::with_options(
            root.path(),
            0,
            &["--config", config.to_str().ok_or("config")?],
        )?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let change = |profile| Call::SessionPermissions {
            session: SESSION.into(),
            profile: Some(profile),
            clear: false,
        };
        let python = &["python3", "-c", "print(1)"];
        let rows = exec(&mut server, "standard", python)?;
        assert_eq!(rows[0].state, CommandState::Succeeded, "{rows:?}");
        assert!(rows[0].policy.contains("network off"));
        server.call(&change(Restricted))?;
        let restricted = propose(
            &mut server,
            "restricted",
            r#":exec {"argv":["python3","-c","print(1)"]}"#,
        )?;
        server.call(&change(Trusted))?;
        assert_eq!(
            get(&mut server, restricted.id)?.state,
            CommandState::Pending
        );
        decide(&mut server, &restricted, CommandDecision::Withdraw)?;
        let rows = exec(&mut server, "trusted", python)?;
        assert_eq!(rows[0].state, CommandState::Succeeded);
        assert!(rows[0].policy.contains("network on"));
        let manual = propose(
            &mut server,
            "manual",
            r#":exec {"argv":["python3","-c","print(2)"]}"#,
        )?;
        assert!(!manual
            .permission
            .as_ref()
            .is_some_and(|p| p.session_allowed));
        decide(&mut server, &manual, CommandDecision::Withdraw)?;
        let denied = exec(&mut server, "denied", &["python3", "-c", "print(3)"])?;
        assert_eq!(denied.len(), 4);
        Ok(())
    }

    #[test]
    fn new_tools_run_in_confinement_without_a_command_allowlist() -> Result<()> {
        use rexy_protocol::PermissionProfile::{Restricted, Trusted};
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir()?;
        let mut server = Server::start(root.path(), 0)?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let project = root.path().join("project");
        fs::create_dir_all(project.join(".git"))?;
        let tool = project.join("new-tool");
        fs::write(
            &tool,
            r"#!/bin/sh
set -eu
if (echo changed > .git/config) 2>/dev/null; then exit 13; fi
echo ran >> log
",
        )?;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755))?;
        let first = exec(&mut server, "standard", &["./new-tool", "check"])?;
        assert_eq!(first[0].state, CommandState::Succeeded, "{first:?}");
        assert!(first[0].policy.contains("network off"));
        assert!(!project.join(".git/config").exists());
        let change = |profile| Call::SessionPermissions {
            session: SESSION.into(),
            profile: Some(profile),
            clear: false,
        };
        server.call(&change(Restricted))?;
        let pending = propose(
            &mut server,
            "restricted",
            r#":exec {"argv":["./new-tool","check"]}"#,
        )?;
        server.call(&change(Trusted))?;
        assert_eq!(get(&mut server, pending.id)?.state, CommandState::Pending);
        decide(&mut server, &pending, CommandDecision::Withdraw)?;
        let second = exec(&mut server, "trusted", &["./new-tool", "check"])?;
        assert_eq!(second[0].state, CommandState::Succeeded);
        assert!(second[0].policy.contains("network on"));
        let date = exec(&mut server, "date", &["bash", "-c", "echo $(date)"])?;
        assert_eq!(date[0].state, CommandState::Succeeded);
        assert!(date[0].policy.contains("confined"));
        for (id, request) in [
            (
                "preview",
                r#":exec {"argv":["./new-tool","check"],"preview":true}"#,
            ),
            ("delete", r#":exec {"argv":["rm","log"]}"#),
            (
                "opaque",
                r#":exec {"argv":["bash","-c","$(cat tool) --version"]}"#,
            ),
            (
                "remote",
                r#":exec {"argv":["example","publish"],"access":"network"}"#,
            ),
        ] {
            let cmd = propose(&mut server, id, request)?;
            decide(&mut server, &cmd, CommandDecision::Withdraw)?;
        }
        assert_eq!(fs::read_to_string(project.join("log"))?, "ran\nran\n");
        Ok(())
    }

    #[test]
    fn trusted_shell_inventory_stays_confined_and_checks_each_branch() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut server = Server::start(root.path(), 0)?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }

        let script = r#"p=$(command -v git) && ls -l "$p" && "$p" --version"#;
        let argv = ["bash", "-c", script];
        let standard = exec(&mut server, "standard", &argv)?;
        assert_eq!(standard[0].state, CommandState::Pending);
        decide(&mut server, &standard[0], CommandDecision::Withdraw)?;
        server.call(&Call::SessionPermissions {
            session: SESSION.into(),
            profile: Some(rexy_protocol::PermissionProfile::Trusted),
            clear: false,
        })?;

        let commands = exec(&mut server, "trusted", &argv)?;
        let query = &commands[0];
        assert_eq!(query.state, CommandState::Succeeded, "{query:?}");
        assert_eq!(query.argv, argv);
        assert!(query.policy.contains("confined"));
        let result = output(&mut server, query.id)?.ok_or("missing inventory output")?;
        assert!(result.stdout.contains("git version"), "{result:?}");

        let project = root.path().join("project");
        std::fs::create_dir_all(project.join(".git"))?;
        let write = exec(
            &mut server,
            "confined",
            &["bash", "-c", "if true; then touch .git/probe; fi"],
        )?;
        assert_eq!(write[0].state, CommandState::Failed, "{write:?}");
        assert!(!project.join(".git/probe").exists());
        let risk = exec(
            &mut server,
            "branch",
            &["bash", "-c", "if false; then rm -rf fixture; fi"],
        )?;
        assert_eq!(risk[0].state, CommandState::Pending);
        decide(&mut server, &risk[0], CommandDecision::Withdraw)?;
        Ok(())
    }

    #[test]
    fn permission_profiles_and_exact_grants_survive_reopening() -> Result<()> {
        use rexy_protocol::PermissionProfile::{Restricted, Standard, Trusted};
        let root = tempfile::tempdir()?;
        let mut server = Server::start(root.path(), 0)?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let policy = |profile, clear| Call::SessionPermissions {
            session: SESSION.into(),
            profile,
            clear,
        };
        assert_eq!(
            server.history(SESSION, 0)?.permission_profile,
            Some(Standard)
        );
        let list = exec(&mut server, "inventory", &["git", "remote", "-v"])?;
        assert!(list[0].state.settled() && list[0].policy.contains("network off"));
        assert!(list[0]
            .permission
            .as_ref()
            .is_some_and(|p| p.reason.contains("confinement")));
        server.call(&policy(Some(Restricted), false))?;
        let review = propose(
            &mut server,
            "old",
            r#":exec {"argv":["git","remote","-v"]}"#,
        )?;
        assert_eq!(
            server.call(&policy(Some(Trusted), false))?["profile"],
            "trusted"
        );
        assert_eq!(get(&mut server, review.id)?.state, CommandState::Pending);
        server.call(&policy(Some(Restricted), false))?;
        assert!(!review.permission.as_ref().ok_or("missing review")?.optional);
        assert!(review.policy.contains("network off"));
        let read = exec(&mut server, "new", &["ls"])?;
        assert!(read[0].policy.contains("network off"));
        assert!(
            get(&mut server, review.id)?
                .permission
                .ok_or("missing reason")?
                .optional
        );
        decide(&mut server, &review, CommandDecision::Withdraw)?;
        assert!(decide(&mut server, &review, CommandDecision::Approve).is_err());
        assert_eq!(get(&mut server, review.id)?.state, CommandState::Cancelled);

        server.call(&policy(Some(Trusted), false))?;
        drop(server);
        let config = root.path().join("manual.lua");
        std::fs::write(&config, r#"return {permissions={reviewer="manual"}}"#)?;
        let reopen = || {
            Server::with_options(
                root.path(),
                0,
                &["--config", config.to_str().ok_or("config")?],
            )
        };
        let mut server = reopen()?;
        server.open(SESSION)?;
        let first = propose(&mut server, "first", r#":exec {"argv":["touch","one"]}"#)?;
        assert!(first.permission.as_ref().is_some_and(|p| p.session_allowed));
        assert!(first.policy.contains("network off"));
        approve_and_wait_for_reply(&mut server, &first, CommandDecision::SessionApprove)?;
        drop(server);
        let mut server = reopen()?;
        server.open(SESSION)?;
        assert_eq!(
            server.history(SESSION, 0)?.permission_profile,
            Some(Trusted)
        );
        let repeated = exec(&mut server, "repeat", &["touch", "one"])?;
        assert_eq!(repeated[0].state, CommandState::Succeeded);
        assert!(repeated[0].policy.contains("network off"));
        let changed = propose(&mut server, "changed", r#":exec {"argv":["touch","two"]}"#)?;
        decide(&mut server, &changed, CommandDecision::Withdraw)?;
        server.open("separate")?;
        assert_eq!(
            server.call(&Call::SessionPermissions {
                session: "separate".into(),
                profile: None,
                clear: false
            })?["session_grants"],
            json!([])
        );
        assert_eq!(
            server.call(&policy(None, true))?["session_grants"],
            json!([])
        );
        let again = propose(&mut server, "again", r#":exec {"argv":["touch","one"]}"#)?;
        decide(&mut server, &again, CommandDecision::Withdraw)?;
        Ok(())
    }

    #[test]
    fn user_config_is_scoped_to_one_installed_command() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir()?;
        let home = root.path().join("home");
        let bin = home.join(".local/bin");
        let config = home.join(".config/rxfixture");
        fs::create_dir_all(&bin)?;
        fs::create_dir_all(&config)?;
        fs::create_dir_all(home.join(".aws"))?;
        fs::write(home.join(".aws/private"), "hidden")?;
        fs::write(config.join("profile"), "fixture")?;
        let program = bin.join("rxfixture");
        fs::write(
            &program,
            r#"#!/bin/sh
set -eu
test -z "${REXY_TEST_TOKEN:-}"
test ! -e "$HOME/.aws/private"
mkdir -p "$XDG_CACHE_HOME/rxfixture"
echo temporary > "$XDG_CACHE_HOME/rxfixture/log"
printf '%s\n' "$XDG_CACHE_HOME"
if (echo overwrite > "$XDG_CONFIG_HOME/rxfixture/profile") 2>/dev/null; then exit 4; fi
if (touch .git/unapproved) 2>/dev/null; then exit 5; fi
printf '%s|%s' "$(cat "$XDG_CONFIG_HOME/rxfixture/profile")" "$1"
"#,
        )?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let workspace = root.path().join("project");
        fs::create_dir_all(workspace.join(".git"))?;
        fs::write(workspace.join("rxfixture"), "#!/bin/sh\necho shadowed")?;
        fs::set_permissions(
            workspace.join("rxfixture"),
            fs::Permissions::from_mode(0o755),
        )?;
        let settings = root.path().join("user.lua");
        fs::write(
            &settings,
            r#"return {permissions={commands={allow={"rxfixture *"}}}}"#,
        )?;
        let launch = || {
            Server::start_configured(
                root.path(),
                "project",
                0,
                &["--config", settings.to_str().ok_or("config")?],
                |child| {
                    child
                        .env("HOME", &home)
                        .env("REXY_TEST_TOKEN", "masked")
                        .env("PATH", format!("{}:/usr/bin:/bin", workspace.display()));
                },
            )
        };
        let mut server = launch()?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let request = r#":exec {"argv":["rxfixture","line one\nline two"],"user_config":true,"preview":false,"resume":false}"#;
        let row = propose(&mut server, "one", request)?;
        assert!(row.policy.contains("user configuration · network off"));
        assert!(row.policy.contains(".local/bin/rxfixture"));
        assert!(row.policy.contains(".config/rxfixture"));
        assert!(decide(&mut server, &row, CommandDecision::SessionApprove).is_err());
        assert!(decide(&mut server, &row, CommandDecision::AlwaysApprove).is_err());
        drop(server);
        let mut server = launch()?;
        server.open(SESSION)?;
        decide(&mut server, &row, CommandDecision::Approve)?;
        wait_state(&mut server, row.id, CommandState::Succeeded)?;
        let result = output(&mut server, row.id)?.ok_or("missing output")?;
        let (cache, text) = result.stdout.split_once('\n').ok_or("missing cache path")?;
        let cache = Path::new(cache);
        assert!(cache.is_absolute() && !cache.exists());
        assert!(!home.join(".cache/rxfixture/log").exists());
        assert_eq!(text, "fixture|line one\nline two");
        assert_eq!(fs::read_to_string(config.join("profile"))?, "fixture");
        let again = propose(&mut server, "again", request)?;
        fs::rename(&program, bin.join("previous"))?;
        fs::copy(bin.join("previous"), &program)?;
        assert!(decide(&mut server, &again, CommandDecision::Approve).is_err());
        decide(&mut server, &again, CommandDecision::Withdraw)?;
        Ok(())
    }

    #[test]
    fn configuration_and_network_are_independent_grants() -> Result<()> {
        use rexy_protocol::PermissionProfile::{Restricted, Trusted};
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir()?;
        let home = root.path().join("home");
        fs::create_dir_all(home.join(".local/bin"))?;
        fs::create_dir_all(home.join(".rxother"))?;
        let program = home.join(".local/bin/rxother");
        fs::write(&program, "#!/bin/sh\necho other")?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let mut server = Server::start_configured(root.path(), "project", 0, &[], |child| {
            child.env("HOME", &home);
        })?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let network = propose(
            &mut server,
            "network",
            r#":exec {"argv":["rxother","status"],"access":"network"}"#,
        )?;
        assert!(!network.policy.contains("user configuration"));
        decide(&mut server, &network, CommandDecision::Withdraw)?;
        let change = |profile| Call::SessionPermissions {
            session: SESSION.into(),
            profile: Some(profile),
            clear: false,
        };
        server.call(&change(Trusted))?;
        let both = propose(
            &mut server,
            "both",
            r#":exec {"argv":["rxother","status"],"access":"network","user_config":true}"#,
        )?;
        assert!(both.policy.contains("user configuration · network on"));
        assert!(both.policy.contains(".rxother"));
        server.call(&change(Restricted))?;
        assert!(decide(&mut server, &both, CommandDecision::Approve).is_err());
        assert_eq!(get(&mut server, both.id)?.state, CommandState::Pending);
        server.call(&change(rexy_protocol::PermissionProfile::Standard))?;
        let offer = get(&mut server, both.id)?.permission.ok_or("offer")?;
        assert!(offer.config_session_allowed && !offer.session_allowed);
        assert!(decide(&mut server, &both, CommandDecision::SessionApprove).is_err());
        assert!(decide(&mut server, &both, CommandDecision::PrefixSessionApprove).is_err());
        assert_eq!(get(&mut server, both.id)?.state, CommandState::Pending);
        decide(&mut server, &both, CommandDecision::ConfigSessionApprove)?;
        wait_state(&mut server, both.id, CommandState::Succeeded)?;
        let repeat = r#":exec {"argv":["rxother","status"],"access":"network","user_config":true,"preview":false}"#;
        let cursor = latest(&mut server)?;
        server.send(SESSION, "repeat", repeat)?;
        // The approval continuation can end after the repeat was sent.
        // Wait for the repeat's own tool result and the end that follows it.
        server.until(SESSION, cursor, |page, events| {
            page.commands.iter().any(|row| row.id == both.id + 1)
                && events
                    .iter()
                    .rposition(|event| matches!(&event.item, EventItem::Tool { name, .. } if name == "workspace.command"))
                    .is_some_and(|index| ended(&events[index + 1..]))
        })?;
        let repeated = get(&mut server, both.id + 1)?;
        assert_eq!(repeated.state, CommandState::Succeeded, "{repeated:?}");
        assert_eq!(repeated.snapshot, both.snapshot);
        let ordinary = exec(&mut server, "ordinary", &["rxother", "status"])?;
        assert!(ordinary[0].policy.contains("network off"));
        assert!(!ordinary[0].policy.contains("user configuration"));
        for (message, request) in [
            ("different", repeat.replace("status", "edit")),
            ("offline", repeat.replace(r#""access":"network","#, "")),
            ("preview", repeat.replace("false", "true")),
        ] {
            let other = propose(&mut server, message, &request)?;
            decide(&mut server, &other, CommandDecision::Withdraw)?;
        }
        server.call(&Call::SessionPermissions {
            session: SESSION.into(),
            profile: None,
            clear: true,
        })?;
        let after = propose(&mut server, "cleared", repeat)?;
        decide(&mut server, &after, CommandDecision::Withdraw)?;
        Ok(())
    }

    fn check_prefix_limits(server: &mut Server, repeat: &str) -> Result<()> {
        for (id, request) in [
            ("other", repeat.replace("view", "edit")),
            ("offline", repeat.replace(r#""access":"network","#, "")),
            (
                "directory",
                repeat.replace(r#""argv""#, r#""directory":"nested","argv""#),
            ),
            (
                "preview",
                repeat.replace(r#""resume":false"#, r#""preview":true,"resume":false"#),
            ),
            ("manual", repeat.replace('3', "manual")),
            ("multiline", repeat.replace('3', r"line\nnext")),
        ] {
            let asked = propose(server, id, &request)?;
            if matches!(id, "manual" | "multiline") {
                assert!(decide(server, &asked, CommandDecision::PrefixSessionApprove).is_err());
            }
            decide(server, &asked, CommandDecision::Withdraw)?;
        }
        let before = server.history(SESSION, 0)?.commands.len();
        let cursor = latest(server)?;
        server.send(SESSION, "deny", &repeat.replace('3', "denied"))?;
        server.until(SESSION, cursor, |_, events| ended(events))?;
        assert_eq!(server.history(SESSION, 0)?.commands.len(), before);
        Ok(())
    }

    fn check_tool_execution(
        server: &mut Server,
        session: &str,
        id: &str,
        request: &str,
        source: &str,
    ) -> Result<()> {
        let cursor = server.history(session, 0)?.through;
        server.send(session, id, request)?;
        server.until(session, cursor, |_, events| ended(events))?;
        let row = &server.history(session, 0)?.commands[0];
        assert_eq!(row.state, CommandState::Succeeded, "{row:?}");
        assert!(row.policy.ends_with(source), "{row:?}");
        Ok(())
    }

    fn check_tool_limits(server: &mut Server, next: &str, program: &std::path::Path) -> Result<()> {
        check_tool_execution(server, "another", "other", next, " · workspace")?;
        let get = next.replace(r#""jobs","view""#, r#""api","--method","GET","jobs""#);
        check_tool_execution(server, "another", "get", &get, " · workspace")?;
        check_tool_execution(
            server,
            SESSION,
            "user",
            &next.replace(r#""access":"network","#, ""),
            " · user",
        )?;
        let ordinary = exec(
            server,
            "plain",
            &[program.to_str().ok_or("program")?, "status"],
        )?;
        assert_eq!(ordinary[0].state, CommandState::Failed);
        for (id, request) in [
            ("manual", next.replace("jobs", "manual")),
            ("write", next.replace("view", "edit")),
            ("preview", next.replace("false", r#"false,"preview":true"#)),
        ] {
            let cmd = propose(server, id, &request)?;
            if id != "preview" {
                assert!(decide(server, &cmd, CommandDecision::ToolWorkspaceApprove).is_err());
            }
            decide(server, &cmd, CommandDecision::Withdraw)?;
        }
        let post = propose(server, "post", &get.replace("GET", "POST"))?;
        assert!(post
            .permission
            .as_ref()
            .is_some_and(|p| p.workspace_tool.is_none()));
        decide(server, &post, CommandDecision::Withdraw)?;
        let count = server.history(SESSION, 0)?.commands.len();
        let cursor = latest(server)?;
        server.send(SESSION, "deny", &next.replace("jobs", "denied"))?;
        server.until(SESSION, cursor, |_, events| ended(events))?;
        assert_eq!(server.history(SESSION, 0)?.commands.len(), count);
        Ok(())
    }

    #[test]
    fn tool_trust_is_explicit_scoped_and_revocable() -> Result<()> {
        use rexy_protocol::PermissionProfile::{Standard, Trusted};
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir()?;
        let home = root.path().join("home");
        fs::create_dir_all(home.join(".local/bin"))?;
        fs::create_dir_all(home.join(".rxcli"))?;
        fs::write(home.join(".rxcli/login"), "test")?;
        let program = home.join(".local/bin/rxcli");
        fs::write(&program, "#!/bin/sh\ntest -r \"$HOME/.rxcli/login\"")?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let config = root.path().join("operator.lua");
        fs::write(
            &config,
            r#"return {permissions={tools={rxcli={trust="offline"}}, commands={ask={"rxcli manual *"},deny={"rxcli denied *"}}}}"#,
        )?;
        let launch = || {
            Server::start_configured(
                root.path(),
                "project",
                0,
                &["--config", config.to_str().ok_or("config")?],
                |child| {
                    child.env("HOME", &home);
                },
            )
        };
        let mut server = launch()?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let first = r#":exec {"argv":["rxcli","run","view"],"user_config":true,"access":"network","resume":false}"#;
        let change = |session: &str, profile| Call::SessionPermissions {
            session: session.into(),
            profile: Some(profile),
            clear: false,
        };
        let pending = propose(&mut server, "pending", first)?;
        assert!(pending
            .permission
            .as_ref()
            .ok_or("offer")?
            .workspace_tool
            .is_none());
        let trust = CommandDecision::ToolWorkspaceApprove;
        assert!(decide(&mut server, &pending, trust).is_err());
        server.call(&change(SESSION, Trusted))?;
        assert_eq!(
            get(&mut server, pending.id)?
                .permission
                .ok_or("offer")?
                .workspace_tool
                .as_deref(),
            Some("rxcli")
        );
        decide(&mut server, &pending, trust)?;
        wait_state(&mut server, pending.id, CommandState::Succeeded)?;
        drop(server);
        let mut server = launch()?;
        server.open(SESSION)?;
        let grants = server.call(&Call::Permissions)?;
        assert!(grants["trusted_tools"].to_string().contains("rxcli"));
        assert_eq!(grants["user_tools"], json!(["rxcli · network off"]));
        let next = first.replace("run", "jobs");
        server.open("another")?;
        server.call(&change("another", Trusted))?;
        check_tool_limits(&mut server, &next, &program)?;
        server.call(&change(SESSION, Standard))?;
        let standard = propose(&mut server, "standard", &next)?;
        decide(&mut server, &standard, CommandDecision::Withdraw)?;
        server.call(&change(SESSION, Trusted))?;
        let revoke = Call::PermissionsUntrust {
            program: "rxcli".into(),
        };
        assert_eq!(server.call(&revoke)?["changed"], true);
        let revoked = propose(&mut server, "revoked", &next)?;
        decide(&mut server, &revoked, trust)?;
        wait_state(&mut server, revoked.id, CommandState::Succeeded)?;
        fs::write(&program, "#!/bin/sh\nexit 0")?;
        let replaced = propose(&mut server, "replacement", &next)?;
        decide(&mut server, &replaced, CommandDecision::Withdraw)?;
        Ok(())
    }

    #[test]
    fn cli_prefix_requires_consent_and_matching_resources() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir()?;
        let home = root.path().join("home");
        fs::create_dir_all(home.join(".local/bin"))?;
        fs::create_dir_all(home.join(".rxcli"))?;
        let program = home.join(".local/bin/rxcli");
        fs::write(&program, "#!/bin/sh\necho \"$@\"")?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let config = root.path().join("operator.lua");
        fs::write(
            &config,
            r#"return {permissions={commands={ask={"rxcli run view manual *"},deny={"rxcli run view denied *"}}}}"#,
        )?;
        let launch = || {
            Server::start_configured(
                root.path(),
                "project",
                0,
                &["--config", config.to_str().ok_or("config")?],
                |child| {
                    child.env("HOME", &home);
                },
            )
        };
        let mut server = launch()?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let first = r#":exec {"argv":["rxcli","run","view","1","--json"],"access":"network","user_config":true,"resume":false}"#;
        let exact = propose(&mut server, "exact", first)?;
        assert_eq!(
            exact
                .permission
                .as_ref()
                .and_then(|p| p.session_prefix.as_deref()),
            Some("rxcli run view *")
        );
        decide(&mut server, &exact, CommandDecision::ConfigSessionApprove)?;
        wait_state(&mut server, exact.id, CommandState::Succeeded)?;

        let next = first.replace('1', "2").replace("--json", "--log");
        let prefix = propose(&mut server, "prefix", &next)?;
        let change = |profile| Call::SessionPermissions {
            session: SESSION.into(),
            profile: Some(profile),
            clear: false,
        };
        server.call(&change(rexy_protocol::PermissionProfile::Restricted))?;
        assert!(decide(&mut server, &prefix, CommandDecision::PrefixSessionApprove).is_err());
        assert!(get(&mut server, prefix.id)?
            .permission
            .ok_or("permission")?
            .session_prefix
            .is_none());
        server.call(&change(rexy_protocol::PermissionProfile::Standard))?;
        decide(&mut server, &prefix, CommandDecision::PrefixSessionApprove)?;
        wait_state(&mut server, prefix.id, CommandState::Succeeded)?;
        drop(server);
        let mut server = launch()?;
        server.open(SESSION)?;
        let repeat = first.replace('1', "3");
        let cursor = latest(&mut server)?;
        server.send(SESSION, "repeat", &repeat)?;
        server.until(SESSION, cursor, |_, events| ended(events))?;
        let reused = get(&mut server, prefix.id + 1)?;
        assert_eq!(reused.state, CommandState::Succeeded);
        assert!(reused.policy.ends_with(" · session"));
        assert_ne!(reused.snapshot, prefix.snapshot);
        let grants = |clear| Call::SessionPermissions {
            session: SESSION.into(),
            profile: None,
            clear,
        };
        assert!(server.call(&grants(false))?["session_grants"]
            .to_string()
            .contains("rxcli run view *"));

        fs::create_dir_all(root.path().join("project/nested"))?;
        check_prefix_limits(&mut server, &repeat)?;
        fs::rename(home.join(".rxcli"), home.join("old"))?;
        fs::create_dir(home.join(".rxcli"))?;
        let replaced = propose(&mut server, "replaced", &repeat)?;
        decide(&mut server, &replaced, CommandDecision::Withdraw)?;
        fs::remove_dir(home.join(".rxcli"))?;
        fs::rename(home.join("old"), home.join(".rxcli"))?;
        assert_eq!(server.call(&grants(true))?["session_grants"], json!([]));
        let cleared = propose(&mut server, "cleared", &repeat)?;
        decide(&mut server, &cleared, CommandDecision::Withdraw)?;
        Ok(())
    }

    #[test]
    fn operator_tool_resources_are_private_and_bound_to_one_review() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir()?;
        let program = root.path().join("custom-cli");
        let settings = root.path().join("settings");
        fs::create_dir_all(settings.join("nested"))?;
        let profile = settings.join("nested/profile");
        fs::write(&profile, "original")?;
        fs::write(
            &program,
            r#"#!/bin/sh
set -eu
test "$EXAMPLE_TOKEN" = fixture-only
test -z "${OTHER_TOKEN:-}"
if test "$1" = "copy"; then
    test "$(cat "$EXAMPLE_DIR/nested/profile")" = original
    echo temporary > "$EXAMPLE_DIR/nested/profile"
    printf '%s\n' "$EXAMPLE_DIR"
fi
echo "$EXAMPLE_TOKEN"
echo "$EXAMPLE_TOKEN" >&2
"#,
        )?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let config = root.path().join("operator.lua");
        fs::write(
            &config,
            format!(
                r"return {{permissions = {{tools = {{
          example = {{ executable = '{}', directory = '{}', config_env = 'EXAMPLE_DIR', writable_copy = true, token_env = 'EXAMPLE_TOKEN' }},
          justtoken = {{ executable = '{}', token_env = 'EXAMPLE_TOKEN' }}
        }} }} }}",
                program.display(),
                settings.display(),
                program.display()
            ),
        )?;
        let mut server = Server::start_configured(
            root.path(),
            "project",
            0,
            &["--config", config.to_str().ok_or("config")?],
            |child| {
                child
                    .env("EXAMPLE_TOKEN", "fixture-only")
                    .env("OTHER_TOKEN", "not-for-cli");
            },
        )?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        for (name, action) in [("example", "copy"), ("justtoken", "status")] {
            let request = format!(
                ":exec {}",
                json!({"argv":[name,action],"user_config":true,"resume":false})
            );
            let row = propose(&mut server, name, &request)?;
            assert!(row.policy.contains("EXAMPLE_TOKEN") && !row.policy.contains("fixture-only"));
            assert!(decide(&mut server, &row, CommandDecision::SessionApprove).is_err());
            assert!(decide(&mut server, &row, CommandDecision::ConfigSessionApprove).is_err());
            decide(&mut server, &row, CommandDecision::Approve)?;
            wait_state(&mut server, row.id, CommandState::Succeeded)?;
            let result = output(&mut server, row.id)?.ok_or("output")?;
            assert_eq!(result.stderr, "[redacted]\n");
            assert!(result.stdout.ends_with("[redacted]\n"));
            if action == "copy" {
                assert!(row.policy.contains("temporary writable copy"));
                let scratch = Path::new(result.stdout.lines().next().ok_or("scratch")?);
                assert!(scratch.is_absolute() && !scratch.exists());
                assert_eq!(fs::read_to_string(&profile)?, "original");
            }
        }
        Ok(())
    }

    #[test]
    fn permission_requests_cannot_override_operator_limits_or_change_services() -> Result<()> {
        let root = tempfile::tempdir()?;
        let config = root.path().join("host.lua");
        let settings = r#"return {permissions = {
            commands = {ask={"cargo check *"},deny={"pnpm test *"}},
            services = {draft = {url="https://example.invalid/pulls", method="POST", token_env="REXY_FIXTURE_TOKEN"}}
        }}"#;
        std::fs::write(&config, settings)?;
        let launch = || {
            Server::with_options(
                root.path(),
                0,
                &["--config", config.to_str().ok_or("config")?],
            )
        };
        let mut server = launch()?;
        server.open(SESSION)?;
        if server.call(&Call::Permissions)?["host"] != true {
            assert!(std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_none());
            return Ok(());
        }
        let denied = exec(&mut server, "deny", &["pnpm", "test"])?;
        assert!(denied.is_empty());
        let manual = propose(&mut server, "rule", r#":exec {"argv":["cargo","check"]}"#)?;
        assert!(decide(&mut server, &manual, CommandDecision::SessionApprove).is_err());
        decide(&mut server, &manual, CommandDecision::Withdraw)?;
        let network = propose(
            &mut server,
            "network",
            r#":exec {"argv":["git","--version"],"access":"network"}"#,
        )?;
        assert!(network.policy.contains("network on"));
        assert!(decide(&mut server, &network, CommandDecision::SessionApprove).is_err());
        let change = |profile| Call::SessionPermissions {
            session: SESSION.into(),
            profile: Some(profile),
            clear: false,
        };
        server.call(&change(rexy_protocol::PermissionProfile::Restricted))?;
        assert!(decide(&mut server, &network, CommandDecision::Approve).is_err());
        assert_eq!(get(&mut server, network.id)?.state, CommandState::Pending);
        decide(&mut server, &network, CommandDecision::Withdraw)?;
        server.call(&change(rexy_protocol::PermissionProfile::Standard))?;
        let service = propose(
            &mut server,
            "service",
            r#":exec {"argv":["rexy-service","draft","{}"]}"#,
        )?;
        assert!(service
            .policy
            .contains("POST https://example.invalid/pulls"));
        assert!(!service.policy.contains("TOKEN"));
        assert!(decide(&mut server, &service, CommandDecision::SessionApprove).is_err());
        drop(server);
        std::fs::write(&config, settings.replace("/pulls", "/issues"))?;
        let mut server = launch()?;
        server.open(SESSION)?;
        assert!(decide(&mut server, &service, CommandDecision::Approve).is_err());
        decide(&mut server, &service, CommandDecision::Withdraw)?;
        drop(server);
        std::fs::write(
            &config,
            settings.replace(
                "permissions = {",
                r#"permissions = { network = "services","#,
            ),
        )?;
        let mut server = launch()?;
        server.open(SESSION)?;
        let limits = server.call(&change(rexy_protocol::PermissionProfile::Trusted))?;
        assert_eq!(limits["network"], false);
        assert_eq!(limits["services_only"], true);
        let cursor = latest(&mut server)?;
        server.send(
            SESSION,
            "blocked",
            r#":exec {"argv":["git","--version"],"access":"network"}"#,
        )?;
        server.until(SESSION, cursor, |_, events| ended(events))?;
        assert!(server
            .history(SESSION, 0)?
            .commands
            .iter()
            .all(|cmd| cmd.state != CommandState::Pending));
        let limited = propose(
            &mut server,
            "limited",
            r#":exec {"argv":["rexy-service","draft","{}"]}"#,
        )?;
        decide(&mut server, &limited, CommandDecision::Withdraw)?;
        Ok(())
    }

    fn approve_and_wait_for_reply(
        server: &mut Server,
        row: &CommandSummary,
        decision: CommandDecision,
    ) -> Result<()> {
        let cursor = latest(server)?;
        decide(server, row, decision)?;
        wait_state(server, row.id, CommandState::Succeeded)?;
        let expected = format!("Command #{} · Succeeded", row.id);
        server.until(SESSION, cursor, |_, events| {
            ended(events)
                && events.iter().any(|event| {
                    matches!(&event.item, EventItem::Assistant { text } if text == &expected)
                })
        })?;
        Ok(())
    }

    fn decide(server: &mut Server, row: &CommandSummary, decision: CommandDecision) -> Result<()> {
        server.call(&Call::CommandDecide {
            session: SESSION.into(),
            id: row.id,
            snapshot: row.snapshot.clone(),
            decision,
        })?;
        Ok(())
    }

    fn get(server: &mut Server, id: i64) -> Result<CommandSummary> {
        server
            .history(SESSION, 0)?
            .commands
            .into_iter()
            .find(|row| row.id == id)
            .ok_or_else(|| "missing command".into())
    }

    fn wait_state(server: &mut Server, id: i64, state: CommandState) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let command = get(server, id)?;
            if command.state == state {
                return Ok(());
            }
            if command.state.settled() || Instant::now() >= deadline {
                return Err(format!(
                    "command #{id} reached {:?}, expected {state:?}",
                    command.state
                )
                .into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn output(server: &mut Server, id: i64) -> Result<Option<CommandOutput>> {
        let response = server.call(&Call::CommandOutput {
            session: SESSION.into(),
            id,
        })?;
        Ok(serde_json::from_value(response)?)
    }
}

#[test]
fn project_edit_history_pages_past_poll_limit_and_isolates_sessions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("edits")?;
    for index in 0..33 {
        let input = format!(
            ":edit {}",
            json!({"path":format!("page{index}.txt"),"content":"Example"})
        );
        let edit = propose_edit(&mut server, &format!("edit-{index}"), &input)?;
        apply_edit(&mut server, &edit, false)?;
    }
    assert_eq!(server.history("edits", 0)?.edits.len(), 32);
    let first = server.call(&Call::EditHistory {
        session: "edits".into(),
        before: None,
    })?;
    assert_eq!(first["entries"].as_array().map(Vec::len), Some(32));
    let before = first["before"].as_i64().ok_or("missing history cursor")?;
    let second = server.call(&Call::EditHistory {
        session: "edits".into(),
        before: Some(before),
    })?;
    assert_eq!(second["entries"].as_array().map(Vec::len), Some(1));
    assert_eq!(second["entries"][0]["edit"]["path"], "page0.txt");
    assert_eq!(second["entries"][0]["edit"]["state"], "rejected");
    assert!(second["entries"][0]["source"].is_number());
    assert!(second["before"].is_null());
    server.open("other")?;
    let other = server.call(&Call::EditHistory {
        session: "other".into(),
        before: None,
    })?;
    assert_eq!(other["entries"], json!([]));
    Ok(())
}

#[test]
fn edit_review_survives_restart_and_never_replaces_a_changed_file() -> Result<()> {
    use rexy_protocol::EditState;
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    let file = root.path().join("project/sample.txt");
    std::fs::write(&file, "original\n")?;
    server.open("edits")?;
    let first = propose_edit(
        &mut server,
        "replace",
        r#":edit {"path":"sample.txt","content":"reviewed\n"}"#,
    )?;
    assert_eq!(std::fs::read_to_string(&file)?, "original\n");
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    let diff = server.call(&Call::EditDiff {
        session: "edits".into(),
        id: first.id,
    })?;
    let diff = diff.as_str().ok_or("missing review")?;
    assert!(diff.contains("-original") && diff.contains("+reviewed"));
    assert!(server
        .call(&Call::EditDecide {
            session: "edits".into(),
            id: first.id,
            digest: "0".repeat(64),
            approve: true,
        })
        .is_err());
    apply_edit(&mut server, &first, true)?;
    assert_eq!(std::fs::read_to_string(&file)?, "reviewed\n");
    assert_eq!(edit_state(&mut server, first.id)?, EditState::Applied);
    apply_edit(&mut server, &first, true)?;

    let stale = propose_edit(
        &mut server,
        "stale",
        r#":edit {"path":"sample.txt","content":"stale"}"#,
    )?;
    std::fs::write(&file, "user edit\n")?;
    apply_edit(&mut server, &stale, true)?;
    assert_eq!(edit_state(&mut server, stale.id)?, EditState::Stale);
    assert_eq!(std::fs::read_to_string(&file)?, "user edit\n");

    let rejected = propose_edit(
        &mut server,
        "delete",
        r#":edit {"path":"sample.txt","content":null}"#,
    )?;
    apply_edit(&mut server, &rejected, false)?;
    assert_eq!(edit_state(&mut server, rejected.id)?, EditState::Rejected);
    assert_eq!(std::fs::read_to_string(&file)?, "user edit\n");
    Ok(())
}

#[test]
fn reverse_edit_requires_review_and_preserves_concurrent_changes() -> Result<()> {
    use rexy_protocol::{EditState, WorkspaceMode};
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("edits")?;
    let file = root.path().join("project/source/nested/file.txt");
    let original = propose_edit(
        &mut server,
        "nested",
        r#":edit {"path":"source/nested/file.txt","content":"first"}"#,
    )?;
    assert!(!file.exists());
    apply_edit(&mut server, &original, true)?;
    assert_eq!(std::fs::read_to_string(&file)?, "first");
    let request = |nonce: &str| Call::EditRevert {
        session: "edits".into(),
        id: original.id,
        request: nonce.repeat(32),
    };
    server.call(&Call::SessionMode {
        session: "edits".into(),
        mode: WorkspaceMode::Plan,
    })?;
    assert!(server.call(&request("1")).is_err());
    server.call(&Call::SessionMode {
        session: "edits".into(),
        mode: WorkspaceMode::Work,
    })?;
    std::fs::write(&file, "human")?;
    assert!(server.call(&request("1")).is_err());
    std::fs::write(&file, "first")?;
    let reply = server.call(&request("2"))?;
    assert_eq!(server.call(&request("2"))?, reply);
    let inverse_id = reply["id"].as_i64().ok_or("missing reverse edit")?;
    assert_ne!(inverse_id, original.id);
    assert_eq!(std::fs::read_to_string(&file)?, "first");
    drop(server);
    let mut server = Server::start(root.path(), 0)?;
    let inverse = server
        .history("edits", 0)?
        .edits
        .into_iter()
        .find(|edit| edit.id == inverse_id)
        .ok_or("missing inverse")?;
    let diff = server.call(&Call::EditDiff {
        session: "edits".into(),
        id: inverse_id,
    })?;
    assert!(diff.as_str().is_some_and(|diff| diff.contains("-first")));
    std::fs::write(&file, "human")?;
    apply_edit(&mut server, &inverse, true)?;
    assert_eq!(edit_state(&mut server, inverse_id)?, EditState::Stale);
    assert_eq!(std::fs::read_to_string(&file)?, "human");
    std::fs::write(&file, "first")?;
    let id = server.call(&request("3"))?["id"]
        .as_i64()
        .ok_or("missing new reverse edit")?;
    let inverse = server
        .history("edits", 0)?
        .edits
        .into_iter()
        .find(|edit| edit.id == id)
        .ok_or("missing inverse")?;
    apply_edit(&mut server, &inverse, true)?;
    assert!(!file.exists());
    assert_eq!(edit_state(&mut server, original.id)?, EditState::Applied);
    assert_eq!(edit_state(&mut server, id)?, EditState::Applied);
    Ok(())
}

fn propose_edit(
    server: &mut Server,
    message: &str,
    input: &str,
) -> Result<rexy_protocol::EditSummary> {
    let mut cursor = 0;
    loop {
        let page = server.history("edits", cursor)?;
        cursor = page.through;
        if !page.more {
            break;
        }
    }
    server.send("edits", message, input)?;
    server.until("edits", cursor, |_, events| ended(events))?;
    server
        .history("edits", 0)?
        .edits
        .into_iter()
        .find(|edit| edit.state == rexy_protocol::EditState::Pending)
        .ok_or_else(|| "missing pending edit".into())
}

fn apply_edit(server: &mut Server, edit: &rexy_protocol::EditSummary, approve: bool) -> Result<()> {
    server.call(&Call::EditDecide {
        session: "edits".into(),
        id: edit.id,
        digest: edit.digest.clone(),
        approve,
    })?;
    Ok(())
}

fn edit_state(server: &mut Server, id: i64) -> Result<rexy_protocol::EditState> {
    server
        .history("edits", 0)?
        .edits
        .into_iter()
        .find(|edit| edit.id == id)
        .map(|edit| edit.state)
        .ok_or_else(|| "edit state unavailable".into())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn workspace_file_goals_record_and_reopen_independent_verdicts() -> Result<()> {
    use rexy_protocol::{FileExpectation, FileGoal, GoalCall, GoalReply};
    let root = tempfile::tempdir()?;
    let external_registry = std::env::var_os("REXY_TEST_GOAL_REGISTRY");
    let registry_path = external_registry
        .as_ref()
        .map_or_else(|| root.path().join("registry"), std::path::PathBuf::from);
    if external_registry.is_none() {
        support::write_file_goal_registry(&registry_path).map_err(|error| error.to_string())?;
    }
    let start = || {
        Server::start_configured(root.path(), "project", 0, &[], |command| {
            command.env("REXY_GOAL_REGISTRY", &registry_path);
        })
    };
    let goal_call = |server: &mut Server, session: &str, request: GoalCall| -> Result<GoalReply> {
        Ok(serde_json::from_value(server.call(&Call::Goal {
            session: session.into(),
            request,
        })?)?)
    };
    let mut server = start()?;
    server.open("checks")?;
    let workspace = root.path().join("project");
    std::fs::write(workspace.join("note.txt"), "hello\n")?;
    std::os::unix::fs::symlink(workspace.join("note.txt"), workspace.join("link.txt"))?;
    assert!(matches!(
        goal_call(&mut server, "checks", GoalCall::Capabilities)?,
        GoalReply::Capabilities { unavailable: None }
    ));
    let mut passed = None;
    for (path, expected, status) in [
        ("note.txt", "hello\n", "completed"),
        ("note.txt", "hello", "failed"),
        ("missing.txt", "", "needs_review"),
        ("link.txt", "hello\n", "needs_review"),
    ] {
        let submission = || GoalCall::Check {
            key: format!("{path}-{status}"),
            file: FileExpectation {
                path: path.into(),
                expected: expected.into(),
            },
        };
        let GoalReply::Status { goal } = goal_call(&mut server, "checks", submission())? else {
            return Err("missing file goal".into());
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let saved: FileGoal = loop {
            let GoalReply::Status { goal: current } =
                goal_call(&mut server, "checks", GoalCall::Status { id: goal.id })?
            else {
                return Err("missing goal status".into());
            };
            if matches!(
                current.status.as_str(),
                "completed" | "failed" | "needs_review"
            ) {
                break current;
            }
            if Instant::now() >= deadline {
                return Err(format!("File check did not settle: {current:?}").into());
            }
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(saved.status, status, "{saved:?}");
        assert_eq!(saved.revision.as_deref(), Some("1"));
        assert!(saved.verifier_digest.is_some());
        assert!(
            matches!(goal_call(&mut server, "checks", submission())?, GoalReply::Status { goal: repeated } if repeated.id == saved.id)
        );
        if status == "completed" {
            passed = Some(saved.id);
        }
    }
    let id = passed.ok_or("missing passing verdict")?;
    drop(server);
    let mut reopened = start()?;
    reopened.open("checks")?;
    reopened.open("other")?;
    assert!(
        matches!(goal_call(&mut reopened, "checks", GoalCall::Status { id })?, GoalReply::Status { goal } if goal.status == "completed")
    );
    assert!(goal_call(&mut reopened, "other", GoalCall::Status { id }).is_err());
    Ok(())
}

#[test]
fn read_only_and_plan_modes_refuse_commands_edits_and_protected_reads() -> Result<()> {
    use rexy_protocol::WorkspaceMode;
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    let mut server = Server::start(root.path(), 0)?;
    std::fs::write(project.join(".env"), "private-fixture-canary")?;
    std::fs::write(project.join("visible.txt"), "visible-fixture-canary")?;
    server.open("restricted")?;
    let mut cursor = 0;
    for mode in [WorkspaceMode::ReadOnly, WorkspaceMode::Plan] {
        server.call(&Call::SessionMode {
            session: "restricted".into(),
            mode,
        })?;
        for (index, request) in [
            ":read visible.txt",
            ":read .env",
            r#":edit {"path":"new.txt","content":"should not exist"}"#,
            r#":exec {"argv":["touch","command.txt"]}"#,
        ]
        .into_iter()
        .enumerate()
        {
            server.send("restricted", &format!("{}-{index}", mode.name()), request)?;
            let (through, _) = server.until("restricted", cursor, |_, events| ended(events))?;
            cursor = through;
        }
        let page = server.history("restricted", 0)?;
        assert_eq!(page.mode, Some(mode));
        let history = serde_json::to_string(&page)?;
        assert!(history.contains("visible-fixture-canary"), "{history}");
        assert!(!history.contains("private-fixture-canary"));
        assert!(page.commands.is_empty());
        assert!(page.edits.is_empty());
        assert!(!project.join("new.txt").exists());
        assert!(!project.join("command.txt").exists());
        drop(server);
        server = Server::start(root.path(), 0)?;
        server.open("restricted")?;
        assert_eq!(server.history("restricted", cursor)?.mode, Some(mode));
    }
    Ok(())
}

#[test]
fn workspace_mode_applies_targeted_edits_and_survives_restart() -> Result<()> {
    use rexy_protocol::WorkspaceMode;
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    let file = root.path().join("project/README.md");
    let before = format!(
        "Original introduction.\r\n{}",
        "Keep this line.\r\n".repeat(1200)
    );
    let after = before.replacen("Original introduction.", "Updated introduction.", 1);
    std::fs::write(&file, &before)?;
    server.open("mode")?;
    let switch = |mode| Call::SessionMode {
        session: "mode".into(),
        mode,
    };
    let edit = format!(
        ":replace {}",
        json!({
            "path": "README.md",
            "revision": format!("{:x}", Sha256::digest(before.as_bytes())),
            "expected_text": "Original introduction.",
            "replacement": "Updated introduction.",
        })
    );

    assert_eq!(server.history("mode", 0)?.mode, Some(WorkspaceMode::Work));
    server.call(&switch(WorkspaceMode::Plan))?;
    server.send("mode", "plan", &edit)?;
    let (cursor, _) = server.until("mode", 0, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Ended))
    })?;
    assert_eq!(std::fs::read(&file)?, before.as_bytes());
    assert!(server.history("mode", cursor)?.edits.is_empty());
    drop(server);

    let mut server = Server::start(root.path(), 0)?;
    server.open("mode")?;
    assert_eq!(
        server.history("mode", cursor)?.mode,
        Some(WorkspaceMode::Plan)
    );
    server.call(&switch(WorkspaceMode::Work))?;
    server.send("mode", "work", &edit)?;
    let (_, events) = server.until("mode", cursor, |page, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Ended))
            && page
                .edits
                .iter()
                .any(|edit| edit.state == rexy_protocol::EditState::Applied)
    })?;
    assert_eq!(std::fs::read(&file)?, after.as_bytes());
    assert!(events.iter().any(|event| {
        event.edit_diff_id.is_some()
            && event
                .edit_diff
                .as_ref()
                .is_some_and(|diff| diff.contains("+Updated introduction."))
    }));
    Ok(())
}

#[test]
fn applied_edit_links_survive_restart_and_fetch_the_full_patch() -> Result<()> {
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("edits")?;
    server.send(
        "edits",
        "first",
        r#":edit {"path":"first.txt","content":"First edit","preview":false}"#,
    )?;
    let (cursor, first_events) = server.until("edits", 0, |_, events| ended(events))?;
    let id = first_events
        .iter()
        .find_map(|event| event.edit_diff_id)
        .ok_or("First preview has no edit ID")?;

    let before = format!("Secondary note {}\n", "表".repeat(1500));
    std::fs::write(root.path().join("project/second.txt"), &before)?;
    let second = format!(
        ":replace {}",
        json!({
            "path": "second.txt",
            "revision": format!("{:x}", Sha256::digest(before.as_bytes())),
            "expected_text": "Secondary note",
            "replacement": "Second edit",
        })
    );
    server.send("edits", "second", &second)?;
    let (_, events) = server.until("edits", cursor, |_, events| ended(events))?;
    let second_event = events
        .iter()
        .find(|event| event.edit_diff.is_some())
        .ok_or("Missing second preview")?;
    let second = second_event
        .edit_diff_id
        .ok_or("Second preview has no edit ID")?;
    assert!(second_event.edit_diff.as_ref().is_some_and(|diff| {
        diff.ends_with("Open F3 for the full diff.")
            && diff.contains("-Secondary note 表")
            && diff.contains("+Second edit 表")
            && diff.len() <= 4096
    }));
    assert_ne!(second, id);

    drop(server);
    let mut server = Server::start(root.path(), 0)?;
    server.open("edits")?;
    let history = server.history("edits", 0)?;
    let replayed: Vec<_> = history
        .events
        .iter()
        .filter_map(|event| event.edit_diff_id)
        .collect();
    assert_eq!(replayed, [id, second]);
    let activity = history.activity.ok_or("missing edit activity")?;
    let applied: Vec<_> = activity
        .records
        .iter()
        .filter_map(|record| match &record.item {
            ActivityItem::Tool {
                edit_id: Some(edit),
                summary: Some(label),
                ..
            } if label == "Applied" => Some(*edit),
            _ => None,
        })
        .collect();
    assert_eq!(applied, [id, second]);
    for (id, expected) in [(id, "+First edit"), (second, "+Second edit 表")] {
        let diff = server.call(&Call::EditDiff {
            session: "edits".into(),
            id,
        })?;
        assert!(diff.as_str().is_some_and(|patch| patch.contains(expected)));
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn outside_read_requires_one_decision_for_the_exact_session_and_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let file = root.path().canonicalize()?.join("outside.txt");
    std::fs::write(&file, "outside file fixture")?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("owner")?;
    server.open("other")?;
    let prompt = format!(":access-read {}", file.display());
    server.send("owner", "denied", &prompt)?;
    let (cursor, _) = server.until("owner", 0, |page, _| page.access.is_some())?;
    let request = server
        .history("owner", cursor)?
        .access
        .ok_or("Missing access request")?;
    assert_eq!(Path::new(&request.path), file);
    assert!(server.history("other", 0)?.access.is_none());
    let decide = |session: &str, approve| Call::AccessDecide {
        session: session.into(),
        id: request.id.clone(),
        approve,
    };
    assert!(server.call(&decide("other", true)).is_err());
    server.call(&decide("owner", false))?;
    assert!(server.call(&decide("owner", true)).is_err());
    let (cursor, events) = server.until("owner", cursor, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Ended))
    })?;
    assert!(events.iter().any(|event| matches!(&event.item,
        EventItem::Assistant { text } if text == "Outside access was denied."
    )));

    server.send("owner", "allowed", &prompt)?;
    let (cursor, _) = server.until("owner", cursor, |page, _| page.access.is_some())?;
    let next = server
        .history("owner", cursor)?
        .access
        .ok_or("Missing second request")?;
    assert_ne!(request.id, next.id);
    assert!(server.call(&decide("owner", true)).is_err());
    server.call(&Call::AccessDecide {
        session: "owner".into(),
        id: next.id,
        approve: true,
    })?;
    let (_, events) = server.until("owner", cursor, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Ended))
    })?;
    assert!(events.iter().any(|event| matches!(&event.item,
        EventItem::Tool { name, outcome: ToolOutcome::Succeeded } if name == "external.read"
    )));
    Ok(())
}

/// Exercises the offline Cargo cache, the Bend C compiler and guest loopback on
/// the actual checkout. Run explicitly after building the macOS development guest.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a provisioned macOS development guest"]
fn development_guest_runs_rexys_own_verification_test() -> Result<()> {
    let root = tempfile::tempdir()?;
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let config = root.path().join("permissions.lua");
    std::fs::write(&config, "return { permissions = { host = false } }")?;
    let mut server = Server::start_configured(
        root.path(),
        checkout.to_str().ok_or("Non-UTF-8 checkout")?,
        0,
        &["--config", config.to_str().ok_or("Non-UTF-8 config path")?],
        |_| {},
    )?;
    let info = server.sandbox_info()?;
    let development = &info["sandbox"]["development"];
    assert!(
        development.is_object() && development["unavailable"].is_null(),
        "{info}"
    );
    let test = "requested_verification_edits_before_host_review_and_never_accepts_unmapped_checks";
    let args = json!({
        "argv": ["cargo", "test", "--locked", "-p", "rexy-server", "--test", "providers", test, "--", "--exact"],
        "verification": true,
    });
    let session = "self-development";
    server.open(session)?;
    server.send(session, "test", &format!(":exec {args}"))?;
    server.until_within(session, 0, Duration::from_secs(660), |page, events| {
        page.commands.iter().any(|command| command.state.settled())
            || (page.commands.is_empty() && ended(events))
    })?;
    let page = server.history(session, 0)?;
    let command = page.commands.first().ok_or("Missing guest test command")?;
    assert!(
        command
            .policy
            .starts_with("Apple Virtualization Rust verification"),
        "{command:?}"
    );
    let output = server.call(&Call::CommandOutput {
        session: session.into(),
        id: command.id,
    })?;
    assert_eq!(output["exit_code"], 0, "{output}");
    assert!(
        output["stdout"]
            .as_str()
            .is_some_and(|text| text.contains(&format!("test {test} ... ok"))),
        "{output}"
    );
    Ok(())
}

fn operator_command_server(root: &Path) -> Result<(Server, bool)> {
    let config = root.join("commands.lua");
    std::fs::write(
        &config,
        r#"return { permissions = {host = true, network = false, commands = {allow = {"cat *"}}} }"#,
    )?;
    let mut server = Server::with_options(
        root,
        0,
        &["--config", config.to_str().ok_or("invalid config path")?],
    )?;
    let permissions: rexy_protocol::PermissionsInfo =
        serde_json::from_value(server.call(&Call::Permissions)?)?;
    if std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_some() {
        assert!(permissions.host, "native test requires host confinement");
    }
    let can_execute = permissions.host || server.sandbox_info()?["commands_unavailable"].is_null();
    Ok((server, can_execute))
}

#[test]
fn host_commands_run_once_on_operator_retry() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut server, can_execute) = operator_command_server(root.path())?;
    let session = "operator";
    server.open(session)?;
    std::fs::write(
        root.path().join("project/operator notes.txt"),
        "manual observation",
    )?;
    let command = serde_json::from_value(json!({
        "method": "session.command",
        "params": {"session": session, "message_id": "once", "command": "cat 'operator notes.txt'"}
    }))?;
    assert_eq!(server.call(&command)?["added"], true);
    assert_eq!(server.call(&command)?["added"], false);
    assert!(server
        .call(&Call::OperatorCommand {
            session: session.into(),
            message_id: "once".into(),
            command: "git status".into(),
        })
        .is_err());
    server.until_within(session, 0, Duration::from_secs(90), |page, _| {
        page.activity.as_ref().is_some_and(|activity| {
            activity
                .tool_calls
                .iter()
                .filter(|call| call.name == "workspace.command")
                .count()
                == 1
        })
    })?;
    let (_, events) = server.until_within(session, 0, Duration::from_secs(90), |_, events| {
        events.iter().any(|e| matches!(e.item, EventItem::Ended))
    })?;
    let event = events
        .iter()
        .find(|e| matches!(e.item, EventItem::Tool { .. }))
        .ok_or("missing tool result")?;
    let display = event
        .operator_command
        .as_ref()
        .ok_or("missing inline result")?;
    assert_eq!(
        shlex::split(&display.command).ok_or("invalid display command")?,
        ["cat", "operator notes.txt"]
    );
    assert!(!display.output.is_empty());
    let sequence = event.sequence;
    drop(server);
    let files =
        std::fs::read_dir(root.path().join("state"))?.collect::<std::io::Result<Vec<_>>>()?;
    let database = files
        .iter()
        .map(std::fs::DirEntry::path)
        .find(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("offline-") && n.ends_with(".sqlite3"))
        })
        .ok_or("missing session database")?;
    let store = harness_store::Store::open_read_only(database)?;
    assert!(store.latest_model_turn(session)?.is_none());
    let saved = store
        .tool_result_page(session, "session.tool_result", sequence, 0, 16384)?
        .ok_or("missing saved output")?;
    assert_eq!(saved.tool, "workspace.command");
    if can_execute {
        assert!(std::str::from_utf8(&saved.bytes)?.contains("manual observation"));
        assert!(display.output.contains("manual observation"));
    } else {
        assert_eq!(
            serde_json::from_slice::<Value>(&saved.bytes)?,
            json!({"code":"turn_tool_unavailable"})
        );
        assert_eq!(display.output, "turn_tool_unavailable");
    }
    let records = store.conversation_records(session, 0, sequence, 32, 16384)?;
    let intent = records
        .iter()
        .find(|r| r.kind == "tool_intent")
        .ok_or("missing intent")?;
    assert_eq!(
        serde_json::from_slice::<Value>(&intent.bytes)?["origin"],
        "operator"
    );
    let result = records
        .iter()
        .find(|r| r.sequence == sequence)
        .ok_or("missing context output")?;
    assert_eq!(result.bytes, saved.bytes);
    Ok(())
}

#[test]
fn operator_commands_respect_session_mode_and_reject_malformed_arguments() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("mode")?;
    let command = |text: &str| Call::OperatorCommand {
        session: "mode".into(),
        message_id: "manual".into(),
        command: text.into(),
    };
    assert!(server.call(&command("cat 'unfinished")).is_err());
    server.call(&Call::SessionMode {
        session: "mode".into(),
        mode: rexy_protocol::WorkspaceMode::ReadOnly,
    })?;
    assert!(server.call(&command("git status")).is_err());
    server.send("mode", "ordinary", "!git status")?;
    let (_, events) = server.until("mode", 0, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Assistant { .. }))
    })?;
    assert!(!events.is_empty());
    assert!(server
        .history("mode", 0)?
        .activity
        .iter()
        .all(|activity| activity.tool_calls.is_empty()));
    Ok(())
}

/// Native acceptance also boots the larger development guest on macOS.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const GUEST_RUN: Duration = Duration::from_secs(180);

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn expected_automatic_policy() -> Result<String> {
    if cfg!(target_os = "macos") {
        if let Some(directory) = std::env::var_os("REXY_MACOS_DEV_SANDBOX_DIR") {
            let identity = std::fs::read_to_string(Path::new(&directory).join("development"))?;
            return Ok(format!(
                "Apple Virtualization Rust development v1 · {}",
                identity.trim()
            ));
        }
    }
    Ok("Native sandbox v2 · isolated workspace · network off".into())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn native_automatic_command_runs_without_review_and_keeps_the_live_workspace_read_only(
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::sandboxed(root.path(), 0)?;
    let info = server.sandbox_info()?;
    if !info["commands_unavailable"].is_null() {
        if std::env::var_os("REXY_REQUIRE_SANDBOX").is_some() {
            return Err(format!("native sandbox unavailable: {info}").into());
        }
        return Ok(());
    }
    let policy = expected_automatic_policy()?;
    server.open("automatic")?;
    server.send("automatic", "execute", &format!(":exec {}", json!({
        "argv": ["/bin/sh", "-c", "if touch no-write 2>/dev/null; then exit 3; fi; printf 'sandboxed result'"]
    })))?;
    let (_, _) = server.until_within("automatic", 0, GUEST_RUN, |page, _| {
        page.commands
            .iter()
            .any(|command| command.state == rexy_protocol::CommandState::Succeeded)
    })?;
    assert!(!root.path().join("project/no-write").exists());
    let page = server.history("automatic", 0)?;
    assert_eq!(page.commands.len(), 1);
    assert_eq!(page.commands[0].policy, policy);
    #[cfg(target_os = "macos")]
    if std::env::var_os("REXY_MACOS_DEV_SANDBOX_DIR").is_some() {
        let cache = root.path().join("rexy/cache/macos-dev");
        assert!(std::fs::read_dir(cache)?.any(|entry| {
            entry.is_ok_and(|file| file.path().extension().is_some_and(|ext| ext == "parked"))
        }));
    }
    let output = server.call(&Call::CommandOutput {
        session: "automatic".into(),
        id: page.commands[0].id,
    })?;
    assert_eq!(output["stdout"], "sandboxed result");
    let outside = root.path().canonicalize()?.join("input.txt");
    std::fs::write(&outside, "approved input")?;
    let cursor = page.through;
    server.send("automatic", "read-input", &format!(":exec {}", json!({
        "argv": ["/bin/sh", "-c", "cat /workspace/.rexy-input/input.txt; test ! -w /workspace/.rexy-input/input.txt"],
        "external_input": outside,
    })))?;
    let (cursor, _) = server.until("automatic", cursor, |page, _| page.access.is_some())?;
    let access = server
        .history("automatic", cursor)?
        .access
        .ok_or("Missing command input request")?;
    assert_eq!(Path::new(&access.path), outside);
    server.call(&Call::AccessDecide {
        session: "automatic".into(),
        id: access.id,
        approve: true,
    })?;
    server.until_within("automatic", cursor, GUEST_RUN, |page, _| {
        page.commands.iter().any(|command| {
            command.id != 1 && command.state == rexy_protocol::CommandState::Succeeded
        })
    })?;
    let page = server.history("automatic", cursor)?;
    let command = page
        .commands
        .iter()
        .find(|command| command.id != 1)
        .ok_or("Missing command")?;
    assert_eq!(command.policy, policy);
    let output = server.call(&Call::CommandOutput {
        session: "automatic".into(),
        id: command.id,
    })?;
    assert_eq!(output["stdout"], "approved input");

    check_failed_command_display(&mut server, &policy)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn check_failed_command_display(server: &mut Server, policy: &str) -> Result<()> {
    // The command ledger can settle before the preceding tool result is recorded.
    // Observe the exit-code display in its own session.
    let session = "exit-code";
    server.open(session)?;
    server.send(
        session,
        "failed-command",
        &format!(":exec {}", json!({"argv": ["/bin/sh", "-c", "exit 7"]})),
    )?;
    server.until_within(session, 0, GUEST_RUN, |page, _| {
        page.activity.as_ref().is_some_and(|activity| {
            activity.records.iter().any(|record| {
                matches!(&record.item,
                    ActivityItem::Tool { name, .. } if name == "workspace.command"
                )
            })
        })
    })?;
    let page = server.history(session, 0)?;
    let command = page.commands.first().ok_or("Missing exit-code command")?;
    assert_eq!(command.policy, policy);
    let output = server.call(&Call::CommandOutput {
        session: session.into(),
        id: command.id,
    })?;
    assert_eq!(output["exit_code"], 7, "{output}");
    let activity = page.activity.ok_or("Missing command activity")?;
    let dispatch = activity
        .tool_calls
        .iter()
        .find(|call| call.name == "workspace.command")
        .ok_or("Missing command dispatch")?;
    assert_eq!(dispatch.label.as_deref(), Some("Run /bin/sh"));
    assert!(activity.records.iter().any(|record| matches!(&record.item,
        ActivityItem::Tool { name, outcome: ToolOutcome::Failed, call_id, edit_id: None, summary }
            if name == "workspace.command" && call_id.as_ref() == Some(&dispatch.id)
                && summary.as_deref() == Some("Exit code 7")
    )));
    Ok(())
}

#[cfg(unix)]
#[test]
fn outside_edit_refuses_a_replaced_file_after_approval() -> Result<()> {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir()?;
    let file = root.path().canonicalize()?.join("outside.txt");
    std::fs::write(&file, "old text")?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("owner")?;
    let prompt = format!(
        ":access-replace {}",
        json!({
            "path": file, "revision": format!("{:x}", Sha256::digest(b"old text")),
            "expected_text": "old text", "replacement": "new text",
        })
    );
    server.send("owner", "edit", &prompt)?;
    let (cursor, _) = server.until("owner", 0, |page, _| page.access.is_some())?;
    let request = server
        .history("owner", cursor)?
        .access
        .ok_or("Missing edit request")?;
    assert_eq!(request.replacement.as_deref(), Some("new text"));
    let relocated = file.with_extension("original");
    std::fs::rename(&file, &relocated)?;
    std::fs::write(&file, "old text")?;
    server.call(&Call::AccessDecide {
        session: "owner".into(),
        id: request.id,
        approve: true,
    })?;
    let (cursor, events) = server.until("owner", cursor, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Ended))
    })?;
    assert!(events.iter().any(|event| matches!(&event.item,
        EventItem::Assistant { text } if text == "The outside file changed before access."
    )));
    assert_eq!(std::fs::read_to_string(&file)?, "old text");
    assert_eq!(std::fs::read_to_string(&relocated)?, "old text");

    server.send("owner", "retry", &prompt)?;
    let (cursor, _) = server.until("owner", cursor, |page, _| page.access.is_some())?;
    let request = server
        .history("owner", cursor)?
        .access
        .ok_or("Missing fresh request")?;
    server.call(&Call::AccessDecide {
        session: "owner".into(),
        id: request.id,
        approve: true,
    })?;
    server.until("owner", cursor, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Ended))
    })?;
    assert_eq!(std::fs::read_to_string(file)?, "new text");
    assert_eq!(std::fs::read_to_string(relocated)?, "old text");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn linux_publishes_only_declared_outputs_on_success() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::sandboxed(root.path(), 0)?;
    let info = server.call(&Call::Initialize { version: VERSION })?;
    if info["sandbox"]["output_publication"] != true {
        if std::env::var_os("REXY_REQUIRE_SANDBOX").is_some() {
            return Err(format!("native output publication unavailable: {info}").into());
        }
        return Ok(());
    }
    server.open("publish")?;
    let output = root.path().join("project/result.txt");
    std::fs::write(&output, "original")?;
    let command = |tail: &str| {
        format!(
            ":exec {}",
            json!({
                "argv": ["/bin/sh", "-c", format!("printf result > result.txt; touch undeclared; {tail}")],
                "outputs": ["result.txt"],
            })
        )
    };
    server.send("publish", "failed", &command("exit 1"))?;
    let (cursor, _) = server.until("publish", 0, |page, events| {
        page.commands
            .iter()
            .any(|command| command.state == rexy_protocol::CommandState::Failed)
            && events
                .iter()
                .any(|event| matches!(event.item, EventItem::Ended))
    })?;
    assert_eq!(std::fs::read_to_string(&output)?, "original");
    server.send("publish", "succeeded", &command("exit 0"))?;
    server.until("publish", cursor, |page, _| {
        page.commands
            .iter()
            .any(|command| command.state == rexy_protocol::CommandState::Succeeded)
    })?;
    assert_eq!(std::fs::read_to_string(output)?, "result");
    assert!(!root.path().join("project/undeclared").exists());
    Ok(())
}

#[test]
fn workspace_history_queues_an_authorized_descendant_finding_once() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut child = Server::in_workspace(temp.path(), "project/nested", 0, &[])?;
    child.open("diagnosis")?;
    child.send("diagnosis", "first", "needle E403 isolated diagnosis")?;
    child.until("diagnosis", 0, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Assistant { .. }))
    })?;
    drop(child);

    let mut outside = Server::in_workspace(temp.path(), "project-side", 0, &[])?;
    outside.open("foreign")?;
    outside.send("foreign", "first", "needle E403 unrelated workspace")?;
    outside.until("foreign", 0, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Assistant { .. }))
    })?;

    let mut server = Server::start(temp.path(), 0)?;
    server.open("destination")?;
    let results: rexy_protocol::HistoryResults =
        serde_json::from_value(server.call(&Call::HistorySearch {
            session: "destination".into(),
            query: rexy_protocol::HistoryQuery {
                query: "needle E403".into(),
                repository: None,
                session: None,
                kind: Some("message".into()),
            },
        })?)?;
    assert_eq!(results.findings.len(), 1);
    let finding = &results.findings[0];
    assert_eq!(finding.workspace_path, "nested");
    assert_eq!(finding.source.session, "diagnosis");
    let send = Call::HistorySend {
        session: "destination".into(),
        source: finding.source.clone(),
    };
    assert_eq!(server.call(&send)?["added"], true);
    assert_eq!(server.call(&send)?["added"], false);
    assert!(server.history("destination", 0)?.events.is_empty());
    drop(server);

    let mut server = Server::start(temp.path(), 0)?;
    server.open("destination")?;
    server.send("destination", "next", "Resume")?;
    let (_, events) = server.until("destination", 0, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Assistant { .. }))
    })?;
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event.item, EventItem::RelatedFinding { .. }))
            .count(),
        1
    );
    let report = server.call(&Call::SessionContext {
        session: "destination".into(),
    })?;
    assert!(report.to_string().contains("related_finding"));
    Ok(())
}

#[test]
fn a_finding_arriving_during_a_model_call_reaches_the_next_tool_followup() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut server = Server::start(temp.path(), 300)?;
    server.open("source")?;
    server.send("source", "seed", "earlier observation")?;
    server.until("source", 0, |_, events| ended(events))?;
    server.open("current")?;
    let results: rexy_protocol::HistoryResults =
        serde_json::from_value(server.call(&Call::HistorySearch {
            session: "current".into(),
            query: rexy_protocol::HistoryQuery {
                query: "earlier observation".into(),
                repository: None,
                session: Some("source".into()),
                kind: Some("message".into()),
            },
        })?)?;
    let source = results
        .findings
        .first()
        .ok_or("missing saved observation")?
        .source
        .clone();
    server.send("current", "query", ":search-history earlier observation")?;
    let (cursor, _) = server.until("current", 0, |_, events| {
        events
            .iter()
            .any(|event| matches!(event.item, EventItem::Started))
    })?;
    assert_eq!(
        server.call(&Call::HistorySend {
            session: "current".into(),
            source
        })?["added"],
        true
    );
    let (_, events) = server.until("current", cursor, |_, events| ended(events))?;
    assert!(events.iter().any(|event| matches!(event.item, EventItem::Tool { ref name, .. } if name == "workspace.search_history")));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event.item, EventItem::RelatedFinding { .. }))
            .count(),
        1
    );
    let report: ContextReport = serde_json::from_value(server.call(&Call::SessionContext {
        session: "current".into(),
    })?)?;
    assert!(report
        .records
        .iter()
        .any(|record| record.kind == "related_finding"));
    Ok(())
}

#[test]
fn desktop_file_access_cannot_upgrade_a_standalone_or_paused_turn() -> Result<()> {
    use rexy_protocol::WorkspaceMode;
    let switch = |mode| Call::SessionMode {
        session: "test".into(),
        mode,
    };
    for standalone in [true, false] {
        let root = tempfile::tempdir()?;
        let mut server = Server::start_configured(root.path(), "project", 500, &[], |command| {
            command.env("REXY_DESKTOP", "1");
            if standalone {
                command.env("REXY_CHAT_ONLY", "1");
            }
        })?;
        server.open("test")?;
        server.call(&switch(WorkspaceMode::Plan))?;
        if !standalone {
            server.send("test", "first", "First")?;
            server.until("test", 0, |_, events| {
                events
                    .iter()
                    .any(|event| matches!(event.item, EventItem::Started))
            })?;
            assert!(server.call(&switch(WorkspaceMode::EditFiles)).is_err());
            server.call(&Call::Interrupt {
                session: "test".into(),
            })?;
            server.until("test", 0, |page, events| page.paused && ended(events))?;
            server.send("test", "queued", "Second")?;
        }
        for mode in [
            WorkspaceMode::EditFiles,
            WorkspaceMode::Review,
            WorkspaceMode::Work,
        ] {
            assert!(server.call(&switch(mode)).is_err());
        }
        assert_eq!(server.history("test", 0)?.mode, Some(WorkspaceMode::Plan));
    }
    Ok(())
}

#[test]
fn desktop_file_access_limits_writes_and_keeps_old_proposals_pending() -> Result<()> {
    use rexy_protocol::{EditState, WorkspaceMode};
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir()?;
    let start = || {
        Server::start_configured(root.path(), "project", 0, &[], |command| {
            command.env("REXY_DESKTOP", "1");
        })
    };
    let mut server = start()?;
    let project = root.path().join("project");
    let file = project.join("title.txt");
    let switch = |mode| Call::SessionMode {
        session: "desktop".into(),
        mode,
    };
    server.open("desktop")?;
    server.call(&switch(WorkspaceMode::Plan))?;
    server.call(&switch(WorkspaceMode::Review))?;
    server.send(
        "desktop",
        "preview",
        r#":edit {"path":"old.txt","content":"pending","preview":false}"#,
    )?;
    let mut cursor = server.until("desktop", 0, |_, events| ended(events))?.0;
    let pending = server.history("desktop", cursor)?.edits[0].clone();
    server.call(&switch(WorkspaceMode::EditFiles))?;
    assert!(server.call(&switch(WorkspaceMode::Work)).is_err());
    let revision = format!("{:x}", Sha256::digest("One"));
    for (index, request) in [
        r#":exec {"argv":["touch","bypass"]}"#,
        r#":edit {"path":".rexy/private","content":"new","preview":false}"#,
        r#":edit {"path":"title.txt","content":"One","preview":false}"#,
        r#":edit {"path":"title.txt","content":"bad","preview":false}"#,
        &format!(":replace {}", json!({"path":"title.txt","revision":revision,"expected_text":"One","replacement":"Two","preview":false})),
    ].iter().enumerate() {
        server.send("desktop", &format!("message-{index}"), request)?;
        cursor = server.until("desktop", cursor, |_, events| ended(events))?.0;
    }
    assert_eq!(fs::read_to_string(&file)?, "Two");
    assert!(!project.join(".rexy/private").exists());
    assert!(!project.join("bypass").exists());
    assert!(!project.join("old.txt").exists());
    drop(server);
    let mut server = start()?;
    server.open("desktop")?;
    let history = server.history("desktop", cursor)?;
    assert_eq!(history.mode, Some(WorkspaceMode::EditFiles));
    assert!(history.commands.is_empty());
    assert_eq!(history.edits.len(), 3);
    assert!(history
        .edits
        .iter()
        .any(|e| e.id == pending.id && e.state == EditState::Pending));
    let deletion = json!({"path":"title.txt","revision":format!("{:x}",Sha256::digest("Two")),"content":null,"preview":false});
    server.send("desktop", "delete", &format!(":edit {deletion}"))?;
    cursor = server
        .until("desktop", cursor, |_, events| ended(events))?
        .0;
    assert_eq!(fs::read_to_string(&file)?, "Two");
    assert_eq!(
        server
            .history("desktop", cursor)?
            .edits
            .iter()
            .filter(|e| e.state == EditState::Pending)
            .count(),
        2
    );
    server.call(&switch(WorkspaceMode::Plan))?;
    assert!(server
        .call(&Call::EditDecide {
            session: "desktop".into(),
            id: pending.id,
            digest: pending.digest,
            approve: true
        })
        .is_err());
    server.send(
        "desktop",
        "read",
        r#":edit {"path":"blocked.txt","content":"no","preview":false}"#,
    )?;
    server.until("desktop", cursor, |_, events| ended(events))?;
    assert!(!project.join("blocked.txt").exists());
    server.call(&switch(WorkspaceMode::Review))?;
    Ok(())
}

#[test]
fn review_stages_even_direct_writes_and_binds_decisions_across_restart() -> Result<()> {
    use rexy_protocol::{EditState, WorkspaceMode};
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    let project = root.path().join("project");
    let file = project.join("page.css");
    let original = "h1 { margin: 0; }\n";
    fs::write(&file, original)?;
    let switch = |mode| Call::SessionMode {
        session: "review".into(),
        mode,
    };
    server.open("review")?;
    assert!(server.call(&switch(WorkspaceMode::Review)).is_err());
    server.call(&switch(WorkspaceMode::Plan))?;
    server.call(&switch(WorkspaceMode::Review))?;
    let mut cursor = 0;
    for (index, request) in [
        r#":exec {"argv":["touch","bypass"]}"#,
        r#":edit {"path":".rexy/private","content":"new","preview":true}"#,
        r#":edit {"path":"page.css","content":"changed","preview":true}"#,
        r#":edit {"path":"new.css","content":"created","preview":false}"#,
    ]
    .iter()
    .enumerate()
    {
        server.send("review", &format!("review-{index}"), request)?;
        cursor = server.until("review", cursor, |_, events| ended(events))?.0;
    }
    let history = server.history("review", cursor)?;
    assert_eq!(history.edits.len(), 1);
    let creation = &history.edits[0];
    assert_eq!(creation.state, EditState::Pending);
    assert!(history.commands.is_empty());
    assert!(!project.join("bypass").exists());
    assert!(!project.join("new.css").exists());
    assert_eq!(fs::read_to_string(&file)?, original);
    let decision = |digest: &str, approve| Call::EditDecide {
        session: "review".into(),
        id: creation.id,
        digest: digest.into(),
        approve,
    };
    assert!(server.call(&decision("wrong", true)).is_err());
    assert!(!project.join("new.css").exists());
    server.call(&decision(&creation.digest, false))?;
    assert!(server.call(&decision(&creation.digest, true)).is_err());
    assert!(!project.join("new.css").exists());

    let replace = format!(
        ":replace {}",
        json!({
            "path": "page.css", "revision":format!("{:x}", Sha256::digest(original.as_bytes())),
            "expected_text":"margin: 0", "replacement":"margin: 8px", "preview":false
        })
    );
    server.send("review", "replace", &replace)?;
    cursor = server.until("review", cursor, |_, events| ended(events))?.0;
    drop(server);
    let mut server = Server::start(root.path(), 0)?;
    server.open("review")?;
    let history = server.history("review", cursor)?;
    assert_eq!(history.mode, Some(WorkspaceMode::Review));
    assert!(server.call(&switch(WorkspaceMode::Work)).is_err());
    assert!(server.call(&switch(WorkspaceMode::Plan)).is_err());
    assert_eq!(fs::read_to_string(&file)?, original);
    let edit = &history.edits[0];
    assert_eq!(edit.state, EditState::Pending);
    let diff = server.call(&Call::EditDiff {
        session: "review".into(),
        id: edit.id,
    })?;
    assert!(diff
        .as_str()
        .is_some_and(|text| text.contains("+h1 { margin: 8px; }")));
    let accept = Call::EditDecide {
        session: "review".into(),
        id: edit.id,
        digest: edit.digest.clone(),
        approve: true,
    };
    server.call(&accept)?;
    server.call(&accept)?;
    assert_eq!(fs::read_to_string(&file)?, "h1 { margin: 8px; }\n");
    assert_eq!(
        server.history("review", cursor)?.edits[0].state,
        EditState::Applied
    );
    Ok(())
}

#[test]
fn review_base_check_is_read_only_and_bound_to_the_pending_diff() -> Result<()> {
    use rexy_protocol::{EditState, WorkspaceMode};

    let root = tempfile::tempdir()?;
    let mut server = Server::start(root.path(), 0)?;
    let file = root.path().join("project/page.css");
    let original = "h1 { margin: 0; }\n";
    fs::write(&file, original)?;
    server.open("review")?;
    for mode in [WorkspaceMode::Plan, WorkspaceMode::Review] {
        server.call(&Call::SessionMode {
            session: "review".into(),
            mode,
        })?;
    }
    server.send(
        "review",
        "move",
        r#":review-css {"path":"page.css","selector":"h1","x":0,"y":-20}

Move up"#,
    )?;
    let cursor = server.until("review", 0, |_, events| ended(events))?.0;
    let history = server.history("review", cursor)?;
    let edit = history.edits.first().ok_or("Missing proposal")?;
    let check = |digest: &str| Call::EditCheckBase {
        session: "review".into(),
        id: edit.id,
        digest: digest.into(),
    };
    assert!(server.call(&check("wrong")).is_err());
    let inspect = check(&edit.digest);
    assert_eq!(server.call(&inspect)?, "current");
    fs::write(&file, "h1 { margin: 4px; }\n")?;
    assert_eq!(server.call(&inspect)?, "filesChanged");
    assert_eq!(
        server.history("review", cursor)?.edits[0].state,
        EditState::Pending
    );
    assert_eq!(fs::read_to_string(&file)?, "h1 { margin: 4px; }\n");
    fs::write(&file, original)?;
    assert_eq!(server.call(&inspect)?, "current");
    server.call(&Call::EditDecide {
        session: "review".into(),
        id: edit.id,
        digest: edit.digest.clone(),
        approve: false,
    })?;
    assert!(server.call(&inspect).is_err());
    Ok(())
}

fn desktop_pending(worktree: &Path, sessions: &Path) -> Result<Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_rexy-server"))
        .args(["desktop-pending", "--worktree"])
        .arg(worktree)
        .arg("--sessions")
        .arg(sessions)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[test]
fn review_rejects_an_identical_file_on_another_branch_after_restart() -> Result<()> {
    use rexy_protocol::{EditState, WorkspaceMode};

    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let git = |args: &[&str]| -> Result<()> {
        let status = Command::new("git")
            .current_dir(&project)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .status()?;
        assert!(status.success());
        Ok(())
    };
    git(&["init", "-q", "-b", "main"])?;
    fs::write(project.join("page.css"), "button {}\n")?;
    git(&["add", "page.css"])?;
    git(&["commit", "-qm", "fixture"])?;
    git(&["branch", "alternate"])?;

    let mut server = Server::start(root.path(), 0)?;
    server.open("review")?;
    for mode in [WorkspaceMode::Plan, WorkspaceMode::Review] {
        server.call(&Call::SessionMode {
            session: "review".into(),
            mode,
        })?;
    }
    server.send(
        "review",
        "move",
        r#":review-css {"path":"page.css","selector":"button","x":0,"y":-28}

Move up"#,
    )?;
    let cursor = server.until("review", 0, |_, events| ended(events))?.0;
    let history = server.history("review", cursor)?;
    let edit = history.edits.first().ok_or("Missing proposal")?;
    assert_eq!(edit.state, EditState::Pending);
    server.open("another-chat")?;
    let state = root.path().join("state");
    let mut routes = json!([{
        "project": project.canonicalize()?, "connection": null, "offline": true, "session": "review"
    }]);
    assert_eq!(desktop_pending(&project, &state)?, routes);
    let sibling = root.path().join("other-project");
    fs::create_dir(&sibling)?;
    assert_eq!(desktop_pending(&sibling, &state)?, json!([]));
    drop(server);
    assert_eq!(desktop_pending(&project, &state)?, routes);
    // A named provider stores its history one directory below Sessions.
    routes[0]["connection"] = json!("state");
    assert_eq!(desktop_pending(&project, root.path())?, routes);

    git(&["switch", "-q", "alternate"])?;
    let mut server = Server::start(root.path(), 0)?;
    server.open("review")?;
    let inspect = Call::EditCheckBase {
        session: "review".into(),
        id: edit.id,
        digest: edit.digest.clone(),
    };
    assert_eq!(server.call(&inspect)?, "checkoutChanged");
    assert_eq!(
        server.history("review", cursor)?.edits[0].state,
        EditState::Pending
    );
    let approval = Call::EditDecide {
        session: "review".into(),
        id: edit.id,
        digest: edit.digest.clone(),
        approve: true,
    };
    server.call(&approval)?;
    server.call(&approval)?;
    assert_eq!(fs::read_to_string(project.join("page.css"))?, "button {}\n");
    let history = server.history("review", cursor)?;
    assert_eq!(history.edits[0].state, EditState::Stale);
    assert_eq!(desktop_pending(&project, &state)?, json!([]));
    assert!(history.edits[0]
        .detail
        .as_deref()
        .is_some_and(|text| text.contains("Git")));
    Ok(())
}

#[test]
fn desktop_undo_and_combined_changes_preserve_other_work() -> Result<()> {
    use rexy_protocol::{UndoTarget, WorkspaceMode};
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir()?;
    let mut server = Server::start_configured(root.path(), "project", 0, &[], |command| {
        command.env("REXY_DESKTOP", "1");
    })?;
    let file = root.path().join("project/test.txt");
    let original = "one\nkeep\nthree\n";
    fs::write(&file, original)?;
    let switch = |mode| Call::SessionMode {
        session: "test".into(),
        mode,
    };
    let changes = Call::EditChanges {
        session: "test".into(),
    };
    let undo = |target, nonce: u64| Call::EditUndo {
        session: "test".into(),
        target,
        request: format!("{nonce:032x}"),
    };
    server.open("test")?;
    server.call(&switch(WorkspaceMode::Plan))?;
    server.call(&switch(WorkspaceMode::EditFiles))?;
    let mut cursor = 0;
    for (n, content) in ["ONE\nkeep\nthree\n", "ONE\nkeep\nTHREE", "ONE\nkeep\nLAST"]
        .iter()
        .enumerate()
    {
        let revision = format!("{:x}", Sha256::digest(fs::read(&file)?));
        let input =
            json!({"path":"test.txt","content":content,"revision":revision,"preview":false});
        server.send("test", &format!("edit-{n}"), &format!(":edit {input}"))?;
        cursor = server.until("test", cursor, |_, events| ended(events))?.0;
    }
    let history = server.history("test", cursor)?;
    let last = &history.edits[0];
    let reverse = undo(
        UndoTarget::Edit {
            id: last.id,
            digest: last.digest.clone(),
        },
        1,
    );
    server.call(&switch(WorkspaceMode::Plan))?;
    assert!(server.call(&reverse).is_err());
    server.call(&switch(WorkspaceMode::EditFiles))?;
    let receipt = server.call(&reverse)?;
    assert_eq!(server.call(&reverse)?, receipt);
    assert_eq!(
        server.history("test", cursor)?.edits[0].undo_of,
        Some(last.id)
    );
    assert_eq!(fs::read_to_string(&file)?, "ONE\nkeep\nTHREE");
    let net = server.call(&changes)?;
    assert_eq!(net[0]["blocks"].as_array().map(Vec::len), Some(2), "{net}");
    let target = |row: &Value, section| UndoTarget::File {
        path: "test.txt".into(),
        digest: row["digest"].as_str().unwrap_or_default().into(),
        section,
    };
    let revert = undo(target(&net[0], Some(0)), 2);
    fs::write(&file, "changed elsewhere")?;
    assert!(server.call(&revert).is_err());
    assert_eq!(fs::read_to_string(&file)?, "changed elsewhere");
    assert!(server.call(&changes)?[0]["blocked"].is_string());
    fs::write(&file, "ONE\nkeep\nTHREE")?;
    server.call(&revert)?;
    assert_eq!(fs::read_to_string(&file)?, "one\nkeep\nTHREE");
    assert!(server.call(&undo(target(&net[0], Some(1)), 3)).is_err());
    let latest = server.call(&changes)?;
    server.call(&switch(WorkspaceMode::Review))?;
    let pending = server.call(&undo(target(&latest[0], None), 4))?;
    assert_eq!(fs::read_to_string(&file)?, "one\nkeep\nTHREE");
    let summary = server.history("test", cursor)?.edits[0].clone();
    assert_eq!(pending["id"], summary.id);
    server.call(&Call::EditDecide {
        session: "test".into(),
        id: summary.id,
        digest: summary.digest,
        approve: true,
    })?;
    assert_eq!(fs::read_to_string(&file)?, original);
    assert_eq!(server.call(&changes)?, json!([]));
    Ok(())
}

#[test]
fn desktop_reverting_a_new_file_still_requires_review() -> Result<()> {
    use rexy_protocol::{EditState, UndoTarget, WorkspaceMode};
    let root = tempfile::tempdir()?;
    let mut server = Server::start_configured(root.path(), "project", 0, &[], |command| {
        command.env("REXY_DESKTOP", "1");
    })?;
    server.open("test")?;
    for mode in [WorkspaceMode::Plan, WorkspaceMode::EditFiles] {
        server.call(&Call::SessionMode {
            session: "test".into(),
            mode,
        })?;
    }
    server.send(
        "test",
        "create",
        r#":edit {"path":"new.txt","content":"new","preview":false}"#,
    )?;
    let cursor = server.until("test", 0, |_, events| ended(events))?.0;
    let original = server.history("test", cursor)?.edits[0].clone();
    assert_eq!(original.state, EditState::Applied);
    server.call(&Call::EditUndo {
        session: "test".into(),
        target: UndoTarget::Edit {
            id: original.id,
            digest: original.digest,
        },
        request: "0123456789abcdef0123456789abcdef".into(),
    })?;
    let pending = server.history("test", cursor)?.edits[0].clone();
    assert_eq!(pending.state, EditState::Pending);
    assert_eq!(pending.undo_of, Some(original.id));
    assert_eq!(
        fs::read_to_string(root.path().join("project/new.txt"))?,
        "new"
    );
    Ok(())
}

#[test]
fn desktop_delete_removes_decisions_without_reverting_files() -> Result<()> {
    use rexy_protocol::WorkspaceMode;

    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut server = Server::start_configured(root, "project", 0, &[], |command| {
        command.env("REXY_DESKTOP", "1");
    })?;
    let project = root.join("project").canonicalize()?;
    server.open("kept")?;
    server.open("discard")?;
    server.call(&Call::SessionMode {
        session: "discard".into(),
        mode: WorkspaceMode::Plan,
    })?;
    let mut cursor = 0;
    for (mode, file) in [
        (WorkspaceMode::EditFiles, "saved"),
        (WorkspaceMode::Review, "pending"),
    ] {
        server.call(&Call::SessionMode {
            session: "discard".into(),
            mode,
        })?;
        let edit = json!({"path":file,"content":"retained on disk","preview":false});
        server.send("discard", file, &format!(":edit {edit}"))?;
        cursor = server
            .until("discard", cursor, |_, events| ended(events))?
            .0;
    }
    assert_eq!(server.history("discard", cursor)?.edits.len(), 2);
    let delete = |sessions: &[&str]| -> Result<bool> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rexy-server"))
            .args(["desktop-delete", "--offline", "--state"])
            .arg(root.join("state"))
            .stdin(Stdio::piped())
            .spawn()?;
        let visits: Vec<_> = sessions
            .iter()
            .map(|session| json!({"project":project,"session":session}))
            .collect();
        serde_json::to_writer(child.stdin.take().ok_or("stdin")?, &visits)?;
        Ok(child.wait()?.success())
    };
    // Offline projects lack the per-session guidance pins used by live providers.
    let database = fs::read_dir(root.join("state"))?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "sqlite3"))
        .ok_or("missing session database")?;
    let pins = database.with_extension("improvements.sqlite3");
    let index = rusqlite::Connection::open(&pins)?;
    index.execute_batch(
        "CREATE TABLE session_revisions(session TEXT PRIMARY KEY, digest TEXT NOT NULL);
         INSERT INTO session_revisions VALUES ('discard','shared'), ('kept','shared');",
    )?;
    let pinned = |id: &str| {
        index.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_revisions WHERE session=?1)",
            [id],
            |row| row.get::<_, bool>(0),
        )
    };
    assert!(!delete(&["discard", "missing"])?);
    assert!(pinned("discard")?);
    assert_eq!(server.history("discard", cursor)?.edits.len(), 2);
    assert!(delete(&["discard"])?);
    assert!(!pinned("discard")?);
    assert!(pinned("kept")?);
    drop(index);
    fs::remove_file(pins)?;
    assert!(server.history("discard", 0).is_err());
    server.history("kept", 0)?;
    assert_eq!(
        fs::read_to_string(project.join("saved"))?,
        "retained on disk"
    );
    assert!(!project.join("pending").exists());
    drop(server);
    let mut restarted = Server::start(root, 0)?;
    assert!(restarted.history("discard", 0).is_err());
    restarted.open("discard")?;
    let empty = restarted.history("discard", 0)?;
    assert!(empty.events.is_empty());
    assert!(empty.edits.is_empty());
    Ok(())
}

fn fact_call(action: Value) -> Result<Call> {
    Ok(Call::DesktopFacts {
        session: "main".into(),
        action: Box::new(serde_json::from_value(action)?),
    })
}

#[test]
fn desktop_facts_preserve_request_history_and_reject_stale_changes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Server::start_configured(root.path(), "chat", 0, &[], |cmd| {
        cmd.env("REXY_DESKTOP", "1").env("REXY_CHAT_ONLY", "1");
    })?;
    let list = fact_call(json!({"kind":"list","query":"","offset":0}))?;
    assert!(server.call(&list).is_err());
    server.open("main")?;
    let add = fact_call(json!({"kind":"add","key":"orchard","text":"Orchard is Maple"}))?;
    server.call(&add)?;
    assert!(server.call(&add).is_err());
    let before = server.call(&list)?["items"][0].clone();
    let preview = fact_call(json!({"kind":"preview","text":"Orchard?"}))?;
    assert_eq!(server.call(&preview)?["items"], json!([before]));
    let change = fact_call(json!({"kind":"edit","previous":before,"text":"Orchard is Cedar"}))?;
    server.call(&change)?;
    assert!(server.call(&change).is_err());
    assert!(server
        .call(&fact_call(json!({"kind":"forget","previous":before}))?)
        .is_err());
    let revised = server.call(&preview)?["items"][0].clone();
    assert_eq!(revised["revision"], 2);
    assert_eq!(revised["text"], "Orchard is Cedar");
    let snapshot = fact_call(json!({"kind":"last"}))?;
    assert!(server.call(&snapshot)?["request"].is_null());
    server.send("main", "question", "Orchard?")?;
    server.until("main", 0, |_, events| ended(events))?;
    assert_eq!(server.call(&snapshot)?["items"], json!([revised]));

    let mut other = Server::start_configured(root.path(), "project", 0, &[], |cmd| {
        cmd.env("REXY_DESKTOP", "1");
    })?;
    other.open("main")?;
    assert_eq!(other.call(&list)?["items"], json!([]));
    server.call(&Call::MemoryShare {
        key: "orchard".into(),
        workspace: root.path().join("project").to_string_lossy().into_owned(),
        enabled: true,
    })?;
    assert_eq!(other.call(&list)?["items"], json!([revised]));
    let forget = fact_call(json!({"kind":"forget","previous":revised}))?;
    assert!(other.call(&forget).is_err());
    server.call(&forget)?;
    assert_eq!(other.call(&list)?["items"], json!([]));
    assert_eq!(server.call(&preview)?["items"], json!([]));
    assert_eq!(server.call(&snapshot)?["items"], json!([revised]));
    server.call(&add)?;
    assert!(server.call(&forget).is_err());
    Ok(())
}

#[test]
fn desktop_facts_respect_policy_and_paging() -> Result<()> {
    let root = tempfile::tempdir()?;
    let config = root.path().join("settings.lua");
    fs::write(&config, "return {memory = {retrieve = 0, capture = true}}")?;
    let mut server = Server::start_configured(
        root.path(),
        "project",
        0,
        &["--config", config.to_str().ok_or("path")?],
        |cmd| {
            cmd.env("REXY_DESKTOP", "1");
        },
    )?;
    server.open("main")?;
    for index in 0..33 {
        server.call(&fact_call(
            json!({"kind":"add","key":format!("fact-{index}"),"text":format!("Orchard {index}")}),
        )?)?;
    }
    let list = fact_call(json!({"kind":"list","query":"","offset":0}))?;
    let first = server.call(&list)?;
    assert_eq!(first["more"], true);
    assert_eq!(first["capture"], true);
    let next = server.call(&fact_call(json!({"kind":"list","query":"","offset":32}))?)?;
    assert_eq!(next["items"].as_array().ok_or("items")?.len(), 1);
    let preview = server.call(&fact_call(
        json!({"kind":"preview","text":"Remember: Orchard"}),
    )?)?;
    assert_eq!(preview["items"], json!([]));
    assert_eq!(server.call(&list)?, first);
    drop(server);
    let mut terminal = Server::start(root.path(), 0)?;
    terminal.open("main")?;
    assert!(terminal.call(&list).is_err());
    Ok(())
}
