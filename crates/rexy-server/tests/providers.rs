//! Exercises each configured provider through the real workspace server.

use rexy_protocol::{read_frame, write_frame, Reply, ReplyBody, JSON_RPC, VERSION};
use serde_json::{json, Value};
use std::{
    fmt::Write as _,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

type Failure = Box<dyn std::error::Error + Send + Sync>;
type Call = Box<dyn FnMut(&str, Value) -> Result<Value, Failure>>;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn projects_select_distinct_native_protocols_and_keep_their_own_sessions() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let first = TcpListener::bind(("127.0.0.1", 0))?;
    let second = TcpListener::bind(("127.0.0.1", 0))?;
    first.set_nonblocking(true)?;
    second.set_nonblocking(true)?;
    let decisions = TcpListener::bind(("127.0.0.1", 0))?;
    decisions.set_nonblocking(true)?;
    let user = root.path().join("user.lua");
    fs::write(
        &user,
        settings("openai", "chat/completions", first.local_addr()?.port()),
    )?;
    let a = root.path().join("first");
    let b = root.path().join("second");
    fs::create_dir(&a)?;
    let project = b.join(".rexy");
    fs::create_dir_all(&project)?;
    let mut workspace = settings("anthropic", "messages", second.local_addr()?.port());
    assert_eq!(workspace.pop(), Some('}'));
    write!(
        workspace,
        r#", triage = {{ mode = "decisions", provider = "openai", model = "decisions-fixture",
            endpoint = "http://127.0.0.1:{}/v1/decisions", credential_env = "REXY_TEST_PROVIDER_KEY" }}}}"#,
        decisions.local_addr()?.port()
    )?;
    fs::write(project.join("config.lua"), workspace)?;

    let openai = thread::spawn(move || reply(&first, "openai"));
    let classifier = thread::spawn(move || reply(&decisions, "decisions"));
    let anthropic = thread::spawn(move || reply(&second, "anthropic"));
    run_session(root.path(), &a, &user, "openai", false)?;
    run_session(root.path(), &b, &user, "anthropic", true)?;
    openai
        .join()
        .map_err(|_| "OpenAI fixture worker failed")??;
    anthropic
        .join()
        .map_err(|_| "Anthropic fixture worker failed")??;
    classifier
        .join()
        .map_err(|_| "Decisions fixture worker failed")??;
    assert_eq!(
        fs::read_dir(root.path().join("state"))?
            .filter_map(Result::ok)
            .filter(|entry| entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "sqlite3"))
            .count(),
        2
    );
    Ok(())
}

#[test]
fn model_selection_routes_the_next_turn_and_survives_reopen() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture = thread::spawn(move || {
        let (connection, headers, body) = read_provider_request(&listener)?;
        thread::sleep(Duration::from_millis(30));
        write_provider_reply(connection, &headers, &body, "openai", "switched-model")
    });
    let session = json!({"session": "shared"});
    let saved_reply = {
        let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version": VERSION}))?;
        call("session.open", session.clone())?;
        let before = call("model.catalog", session.clone())?;
        assert_eq!(before["current"], "openai-fixture");
        assert_eq!(before["selectable"], true);
        assert_eq!(
            call(
                "model.select",
                json!({"session": "shared", "model": "switched-model"})
            )?,
            json!({"model": "switched-model", "changed": true, "retry": false}),
        );
        call(
            "session.send",
            json!({"session": "shared", "message_id": "one", "text": "hello"}),
        )?;
        let page = wait_for_reply(&mut call, "reply from openai")?;
        assert_eq!(page["model"], "switched-model");
        let reply = assistant_event(&page)?;
        assert!(reply["at_ms"]
            .as_i64()
            .is_some_and(|timestamp| timestamp > 0));
        assert_eq!(reply["generation"]["output_tokens"], 1);
        assert!(reply["generation"]["duration_ms"]
            .as_u64()
            .is_some_and(|ms| ms >= 30));
        reply.clone()
    };
    fixture
        .join()
        .map_err(|_| "Provider fixture worker failed")??;
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", session.clone())?;
    assert_eq!(call("model.catalog", session)?["current"], "switched-model");
    let history = call("session.events", json!({"session": "shared", "after": 0}))?;
    assert_eq!(assistant_event(&history)?, &saved_reply);
    call("session.open", json!({"session": "separate"}))?;
    assert_eq!(
        call("model.catalog", json!({"session": "separate"}))?["current"],
        "openai-fixture"
    );
    Ok(())
}

#[test]
fn a_stopped_request_can_switch_models_and_retry_after_restart() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let (accepted, request_started) = mpsc::channel();
    let (reject, allow_rejection) = mpsc::channel();
    let fixture = thread::spawn(move || {
        let (mut connection, _, original) = read_provider_request(&listener)?;
        assert_eq!(original["model"], "openai-fixture");
        accepted.send(())?;
        allow_rejection.recv_timeout(Duration::from_secs(5))?;
        write!(
            connection,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        let (connection, headers, replacement) = read_provider_request(&listener)?;
        let mut expected = original;
        expected["model"] = json!("switched-model");
        let mut context: Value = serde_json::from_str(
            expected["messages"][1]["content"]
                .as_str()
                .ok_or("Missing request context")?,
        )?;
        context["selection"]["model"] = json!("switched-model");
        expected["messages"][1]["content"] = json!(context.to_string());
        let mut actual = replacement.clone();
        let actual_context: Value = serde_json::from_str(
            actual["messages"][1]["content"]
                .as_str()
                .ok_or("Missing replacement context")?,
        )?;
        actual["messages"][1]["content"] = json!(actual_context.to_string());
        assert_eq!(actual, expected);
        write_provider_reply(
            connection,
            &headers,
            &replacement,
            "openai",
            "switched-model",
        )
    });
    let session = json!({"session": "shared"});
    let switch = json!({"session": "shared", "model": "switched-model"});
    {
        let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version": VERSION}))?;
        call("session.open", session.clone())?;
        call(
            "session.send",
            json!({"session": "shared", "message_id": "one", "text": "hello"}),
        )?;
        request_started.recv_timeout(Duration::from_secs(5))?;
        let same = call(
            "model.select",
            json!({"session": "shared", "model": "openai-fixture"}),
        )?;
        assert_eq!(same["changed"], false);
        let busy = call("model.select", switch.clone())?;
        assert_eq!(busy["code"], -32002);
        assert_eq!(
            busy["message"],
            "A turn is running. Pause it or wait for it to stop."
        );
        reject.send(())?;
        wait_for_reply(&mut call, "provider_http_status")?;
        assert_eq!(
            call("model.select", switch)?,
            json!({"model": "switched-model", "changed": true, "retry": true}),
        );
    }
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", session.clone())?;
    assert_eq!(
        call("model.catalog", session.clone())?["current"],
        "switched-model"
    );
    call("session.resume", session)?;
    let page = wait_for_reply(&mut call, "reply from openai")?;
    let events = page["events"]
        .as_array()
        .ok_or("Missing transcript events")?;
    assert_eq!(
        events
            .iter()
            .filter(|event| event["message_id"] == "one")
            .count(),
        1
    );
    fixture
        .join()
        .map_err(|_| "Provider fixture worker failed")??;
    Ok(())
}

fn settings(provider: &str, route: &str, port: u16) -> String {
    format!(
        r#"return {{conversation = {{ provider = "{provider}", model = "{provider}-fixture",
        endpoint = "http://127.0.0.1:{port}/v1/{route}", credential_env = "REXY_TEST_PROVIDER_KEY" }}}}"#
    )
}

fn run_session(
    root: &Path,
    workspace: &Path,
    config: &Path,
    provider: &str,
    override_config: bool,
) -> Result<(), Failure> {
    let (_server, mut call) = connect(root, workspace, config, override_config)?;
    let info = call("initialize", json!({"version": VERSION}))?;
    assert_eq!(info["model"], format!("{provider}-fixture"));
    assert_eq!(call("session.list", Value::Null)?, json!([]));
    assert_eq!(
        call("session.open", json!({"session": "shared"}))?["created"],
        true
    );
    assert_eq!(
        call(
            "session.send",
            json!({"session": "shared", "message_id": "one", "text": provider})
        )?["added"],
        true
    );
    wait_for_reply(&mut call, &format!("reply from {provider}"))?;
    Ok(())
}

fn connect(
    root: &Path,
    workspace: &Path,
    config: &Path,
    override_config: bool,
) -> Result<(Server, Call), Failure> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rexy-server"));
    command
        .arg("--workspace")
        .arg(workspace)
        .arg("--state-dir")
        .arg(root.join("state"))
        .arg("--config")
        .arg(config)
        .env("REXY_TEST_PROVIDER_KEY", "fixture-key")
        .env("REXY_MACOS_SANDBOX_DIR", root.join("absent"))
        .env("REXY_WINDOWS_SANDBOX_DIR", root.join("absent"))
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if override_config {
        command.arg("--workspace-config");
    }
    let mut server = Server(command.spawn()?);
    let mut input = server.0.stdin.take().ok_or("Missing input")?;
    let mut output = BufReader::new(server.0.stdout.take().ok_or("Missing output")?);
    let call = move |method: &str, params: Value| -> Result<Value, Failure> {
        write_frame(
            &mut input,
            &json!({"jsonrpc": JSON_RPC, "id": 1, "method": method, "params": params}),
        )?;
        let bytes = read_frame(&mut output)?.ok_or("Server closed the transport")?;
        let reply: Reply = serde_json::from_slice(&bytes)?;
        match reply.body {
            ReplyBody::Success { result } => Ok(result),
            ReplyBody::Failure { error } if method == "model.select" => {
                Ok(serde_json::to_value(error)?)
            }
            ReplyBody::Failure { error } => Err(format!("{method}: {}", error.message).into()),
        }
    };
    Ok((server, Box::new(call)))
}

fn assistant_event(page: &Value) -> Result<&Value, Failure> {
    page["events"]
        .as_array()
        .and_then(|events| events.iter().find(|event| event["kind"] == "assistant"))
        .ok_or_else(|| "Missing assistant event".into())
}

fn wait_for_reply(
    call: &mut impl FnMut(&str, Value) -> Result<Value, Failure>,
    expected: &str,
) -> Result<Value, Failure> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let page = call("session.events", json!({"session": "shared", "after": 0}))?;
        if page.to_string().contains(expected) {
            return Ok(page);
        }
        if Instant::now() >= deadline {
            return Err(format!("Missing provider response: {page}").into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn reply(listener: &TcpListener, provider: &str) -> Result<(), Failure> {
    reply_with_model(listener, provider, &format!("{provider}-fixture"))
}

fn reply_with_model(listener: &TcpListener, provider: &str, model: &str) -> Result<(), Failure> {
    let (connection, headers, body) = read_provider_request(listener)?;
    write_provider_reply(connection, &headers, &body, provider, model)
}

fn read_provider_request(listener: &TcpListener) -> Result<(TcpStream, String, Value), Failure> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let connection = loop {
        match listener.accept() {
            Ok((connection, _)) => break connection,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error.into()),
        }
    };
    connection.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(&connection);
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err("Incomplete request".into());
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
    let body = serde_json::from_slice(&body)?;
    Ok((connection, headers, body))
}

fn write_provider_reply(
    mut connection: TcpStream,
    headers: &str,
    body: &Value,
    provider: &str,
    model: &str,
) -> Result<(), Failure> {
    assert_eq!(body["model"], model);
    if provider == "decisions" {
        assert!(headers.starts_with("post /v1/decisions "));
        assert!(headers.contains("authorization: bearer fixture-key"));
        assert_eq!(body["input"], "anthropic");
        assert_eq!(body["questions"][0]["name"], "route");
        let result = json!({"answers":[{"type":"choice","name":"route","choice":"inspect"}],
            "usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}})
        .to_string();
        write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{result}", result.len())?;
        return Ok(());
    }
    let text = json!({"finish":"reply","text":format!("reply from {provider}")}).to_string();
    let mut events = String::new();
    if provider == "openai" {
        assert!(headers.starts_with("post /v1/chat/completions "));
        assert!(headers.contains("authorization: bearer fixture-key"));
        let common =
            |choices, usage| json!({"id":"fixture","model":model,"choices":choices,"usage":usage});
        for event in [
            common(json!([{"index":0,"delta":{"content":text}}]), Value::Null),
            common(
                json!([{"index":0,"delta":{},"finish_reason":"stop"}]),
                Value::Null,
            ),
            common(json!([]), json!({"prompt_tokens":1,"completion_tokens":1})),
        ] {
            writeln!(events, "data: {event}\n")?;
        }
        events.push_str("data: [DONE]\n\n");
    } else {
        assert!(headers.starts_with("post /v1/messages "));
        assert!(headers.contains("x-api-key: fixture-key"));
        assert!(headers.contains("anthropic-version: 2023-06-01"));
        assert!(body["system"].is_string());
        let saved: Value = serde_json::from_str(
            body["messages"][0]["content"]
                .as_str()
                .ok_or("Missing transcript")?,
        )?;
        let messages = saved["messages"].as_array().ok_or("Missing messages")?;
        assert!(messages
            .iter()
            .any(|message| message["kind"] == "model_triage" && message["text"] == "inspect"));
        for event in [
            json!({"type":"message_start","message":{"id":"fixture","model":"anthropic-fixture","content":[],"usage":{"input_tokens":1,"output_tokens":0,"cache_read_input_tokens":0,"service_tier":"standard"}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
            json!({"type":"message_stop"}),
        ] {
            writeln!(events, "data: {event}\n")?;
        }
    }
    write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{events}", events.len())?;
    Ok(())
}
