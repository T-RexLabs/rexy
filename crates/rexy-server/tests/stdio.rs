//! Verifies durable session behavior through the real server process.

use rexy_protocol::{
    read_frame, write_frame, Call, Event, EventItem, EventPage, Reply, ReplyBody, JSON_RPC, VERSION,
};
use serde_json::{json, Value};
use std::{
    io::{self, BufReader},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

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

    fn with_options(root: &Path, delay: u64, options: &[&str]) -> Result<Self> {
        let workspace = root.join("project");
        std::fs::create_dir_all(&workspace)?;
        let mut child = Command::new(env!("CARGO_BIN_EXE_rexy-server"))
            .args(["--offline", "--offline-delay-ms", &delay.to_string()])
            .args(options)
            .arg("--workspace")
            .arg(workspace)
            .arg("--state-dir")
            .arg(root.join("state"))
            .env_remove("OPENAI_API_KEY")
            .env_remove("HARNESS_OPENAI_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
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

    fn until(
        &mut self,
        session: &str,
        after: i64,
        done: impl Fn(&EventPage, &[Event]) -> bool,
    ) -> Result<(i64, Vec<Event>)> {
        let mut cursor = after;
        let mut events = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(8);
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
                    format!("no expected event: {events:?}"),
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
        .next()
        .ok_or("missing database")??;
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
        .next()
        .ok_or("missing database")??;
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
