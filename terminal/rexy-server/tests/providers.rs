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

#[path = "providers/checkbox.rs"]
mod checkbox;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "providers/coding_checks.rs"]
mod coding_checks;
#[path = "providers/delegation.rs"]
mod delegation;
#[path = "providers/knowledge.rs"]
mod knowledge;
#[path = "providers/library.rs"]
mod library;
#[path = "providers/native.rs"]
mod native;
#[path = "providers/openai_responses.rs"]
mod openai_responses;
#[path = "providers/programs.rs"]
mod programs;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "providers/qualification.rs"]
mod qualification;
#[path = "providers/questions.rs"]
mod questions;
#[path = "providers/routing.rs"]
mod routing;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod support;
#[path = "providers/web_research.rs"]
mod web_research;

type Failure = Box<dyn std::error::Error + Send + Sync>;
type Call = Box<dyn FnMut(&str, Value) -> Result<Value, Failure>>;

fn sandbox_info(call: &mut Call) -> Result<Value, Failure> {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let info = call("initialize", json!({"version":VERSION}))?;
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
            .filter(|entry| {
                entry.file_name().to_str().is_some_and(|name| {
                    let Some(identity) = name
                        .strip_prefix("workspace-")
                        .and_then(|name| name.strip_suffix(".sqlite3"))
                    else {
                        return false;
                    };
                    identity.len() == 64 && identity.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            })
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
    let inherited = call(
        "session.open",
        json!({"session":"new", "inherit_from":"shared"}),
    )?;
    assert_eq!(inherited["created"], true);
    assert_eq!(inherited["model"], "switched-model");
    assert_eq!(
        call("model.catalog", json!({"session":"new"}))?["current"],
        "switched-model"
    );

    call("session.open", json!({"session": "separate"}))?;
    assert_eq!(
        call("model.catalog", json!({"session": "separate"}))?["current"],
        "openai-fixture"
    );
    let reopened = call(
        "session.open",
        json!({"session":"separate", "inherit_from":"shared"}),
    )?;
    assert_eq!(reopened["created"], false);
    assert_eq!(
        call("model.catalog", json!({"session":"separate"}))?["current"],
        "openai-fixture"
    );
    assert!(call(
        "session.open",
        json!({"session":"not-created","inherit_from":"missing"})
    )
    .is_err());
    let sessions = call("session.list", Value::Null)?;
    assert!(sessions
        .as_array()
        .is_some_and(|items| !items.contains(&json!("not-created"))));
    Ok(())
}

#[test]
fn unavailable_saved_connection_stops_until_explicit_reselection() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    let original = settings("openai", "chat/completions", listener.local_addr()?.port());
    fs::write(&config, &original)?;
    let session = json!({"session":"shared"});
    {
        let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", session.clone())?;
        call(
            "model.select",
            json!({"session":"shared","model":"switched-model"}),
        )?;
    }
    // An update to the provider prompt changes the revision, just as a new
    // adapter version does. The saved connection must not silently fall back.
    fs::write(
        &config,
        original.replacen("return {", "return { instructions = 'Updated rules', ", 1),
    )?;
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    let opened = call("session.open", session.clone())?;
    assert_eq!(opened["model_provider"], "Unavailable connection");
    assert_eq!(opened["model"], "switched-model");
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"hello"}),
    )?;
    let stopped = wait_for_reply(&mut call, "provider_connection_unavailable")?;
    let through = stopped["through"].clone();
    // The worker polls once per second. A stopped request must not be claimed
    // again by reconciliation, even though its inbox message is still waiting.
    thread::sleep(Duration::from_millis(2200));
    let later = call(
        "session.events",
        json!({"session":"shared","after":through}),
    )?;
    assert_eq!(later["through"], through);
    assert_eq!(later["paused"], true);
    assert!(matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));

    let fixture = thread::spawn(move || reply_with_model(&listener, "openai", "switched-model"));
    let catalog = call("model.catalog", session.clone())?;
    let choices = catalog["models"]
        .as_array()
        .ok_or("Missing model choices")?;
    let connection = choices.first().ok_or("Missing connection")?["connection"].clone();
    let selected = call(
        "model.select",
        json!({
            "session":"shared","model":"switched-model","connection":connection
        }),
    )?;
    assert_eq!(selected["changed"], true);
    call("session.resume", session)?;
    let page = wait_for_reply(&mut call, "reply from openai")?;
    assert_eq!(page["model"], "switched-model");
    fixture
        .join()
        .map_err(|_| "Provider fixture worker failed")??;
    Ok(())
}

#[test]
fn exported_api_connection_uses_its_own_base_url_and_key() -> Result<(), Failure> {
    discovered_api_connection(false)
}

#[test]
fn workspace_dotenv_takes_precedence_over_exported_api_key() -> Result<(), Failure> {
    discovered_api_connection(true)
}

fn discovered_api_connection(dotenv: bool) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        r#"return {
        conversation = { provider = "anthropic", model = "default-model",
            endpoint = "http://127.0.0.1:1/no-catalog", credential_env = "REXY_TEST_PROVIDER_KEY" },
        permissions = { host = false }
    }"#,
    )?;
    let expected_key = if dotenv {
        "workspace-key"
    } else {
        "exported-key"
    };
    if dotenv {
        fs::write(
            root.path().join(".env"),
            format!("OPENAI_API_KEY={expected_key}\nOPENAI_BASE_URL=http://127.0.0.1:{port}/v1\n"),
        )?;
    }
    let fixture = thread::spawn(move || {
        let (connection, headers, body) = read_provider_request_with_catalog(
            &listener,
            Duration::from_secs(10),
            Some(expected_key),
        )?;
        assert!(headers.starts_with("post /v1/chat/completions "));
        assert!(headers.contains(&format!("authorization: bearer {expected_key}")));
        assert_eq!(body["model"], "shared-model");
        write_openai_stream(
            connection,
            "shared-model",
            r#"{"finish":"reply","text":"exported API"}"#,
        )
    });
    let (_server, mut call) =
        connect_configured(root.path(), root.path(), &config, false, |command| {
            command.env("OPENAI_API_KEY", "exported-key");
            if dotenv {
                // The running server in the reported incident had only the
                // exported key. A conflicting URL must also not take precedence.
                command.env("OPENAI_BASE_URL", "http://127.0.0.1:1/v1");
            } else {
                command.env("OPENAI_BASE_URL", format!("http://127.0.0.1:{port}/v1"));
            }
        })?;
    let session = json!({"session":"shared"});
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", session.clone())?;
    let catalog = call("model.catalog", session)?;
    let rows = catalog["models"].as_array().ok_or("Missing catalog")?;
    let api_models: Vec<_> = rows
        .iter()
        .filter(|row| {
            row["provider"]
                .as_str()
                .is_some_and(|label| label.starts_with("OpenAI API"))
                && row["id"] != ""
        })
        .collect();
    assert_eq!(api_models.len(), 1, "The gateway exposes only one model");
    let row = api_models[0];
    assert_eq!(row["id"], "shared-model");
    assert!(row["provider"]
        .as_str()
        .is_some_and(|label| label.starts_with("OpenAI API")));
    assert_ne!(row["connection"], catalog["current_connection"]);
    assert_eq!(
        call(
            "model.select",
            json!({"session":"shared","model":row["id"],"connection":row["connection"]})
        )?["changed"],
        true
    );
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"hello"}),
    )?;
    wait_for_reply(&mut call, "exported API")?;
    fixture
        .join()
        .map_err(|_| "Exported API fixture failed")??;
    Ok(())
}

#[test]
fn incomplete_workspace_dotenv_does_not_use_exported_connection() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        r#"return {
        conversation = { provider = "anthropic", model = "base",
            endpoint = "http://127.0.0.1:1/no-catalog", credential_env = "REXY_TEST_PROVIDER_KEY" },
        permissions = { host = false }
    }"#,
    )?;
    fs::write(
        root.path().join(".env"),
        "OPENAI_BASE_URL=http://127.0.0.1:2/v1\n",
    )?;
    let (_server, mut call) =
        connect_configured(root.path(), root.path(), &config, false, |command| {
            command
                .env("OPENAI_API_KEY", "exported-key")
                .env("OPENAI_BASE_URL", "http://127.0.0.1:1/v1");
        })?;
    call("initialize", json!({"version": VERSION}))?;
    let session = json!({"session":"shared"});
    call("session.open", session.clone())?;
    let catalog = call("model.catalog", session)?;
    assert!(catalog["notice"]
        .as_str()
        .is_some_and(|notice| notice.contains("OpenAI connection unavailable")));
    let rows = catalog["models"].as_array().ok_or("Missing catalog")?;
    assert!(rows.iter().all(|row| !row["provider"]
        .as_str()
        .unwrap_or_default()
        .starts_with("OpenAI API")));
    Ok(())
}

#[test]
fn picker_distinguishes_equal_model_ids_and_routes_each_connection() -> Result<(), Failure> {
    connection_switch(false)
}

#[test]
fn an_explicit_connection_switch_retries_the_saved_request() -> Result<(), Failure> {
    connection_switch(true)
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep the session switch and reopen scenario in chronological order"
)]
fn connection_switch(retry: bool) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let first = TcpListener::bind(("127.0.0.1", 0))?;
    let second = TcpListener::bind(("127.0.0.1", 0))?;
    first.set_nonblocking(true)?;
    second.set_nonblocking(true)?;
    let first_port = first.local_addr()?.port();
    let second_port = second.local_addr()?.port();
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        format!(
            r#"return {{
        conversation = {{ provider = "openai", model = "shared-model",
            endpoint = "http://127.0.0.1:{first_port}/v1/chat/completions",
            credential_env = "REXY_TEST_PROVIDER_KEY" }},
        connections = {{ {{ provider = "openai", model = "shared-model",
            endpoint = "http://127.0.0.1:{second_port}/v1/chat/completions",
            credential_env = "REXY_SECOND_PROVIDER_KEY" }} }},
        permissions = {{ host = false }}
    }}"#
        ),
    )?;
    let default = thread::spawn(move || {
        let (mut connection, headers, request) = read_provider_request(&first)?;
        assert!(headers.contains("authorization: bearer fixture-key"));
        assert_eq!(request["model"], "shared-model");
        if retry {
            write!(
                connection,
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            return Ok(());
        }
        write_openai_stream(
            connection,
            "shared-model",
            r#"{"finish":"reply","text":"first connection"}"#,
        )
    });
    let alternate = thread::spawn(move || {
        for response in [
            r#"{"finish":"reply","text":"second connection"}"#,
            r#"{"finish":"reply","text":"inherited connection"}"#,
        ] {
            let (connection, headers, request) = read_provider_request(&second)?;
            assert!(headers.contains("authorization: bearer second-key"));
            assert_eq!(request["model"], "shared-model");
            write_openai_stream(connection, "shared-model", response)?;
        }
        Ok::<(), Failure>(())
    });
    let session = json!({"session":"shared"});
    let connect = || {
        connect_configured(root.path(), root.path(), &config, false, |command| {
            command.env("REXY_SECOND_PROVIDER_KEY", "second-key");
        })
    };
    let identity;
    {
        let (_server, mut call) = connect()?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", session.clone())?;
        let catalog = call("model.catalog", session.clone())?;
        let rows = catalog["models"].as_array().ok_or("Missing catalog")?;
        let same_models: Vec<_> = rows
            .iter()
            .filter(|row| row["id"] == "shared-model")
            .collect();
        assert_eq!(same_models.len(), 2);
        assert_ne!(same_models[0]["connection"], same_models[1]["connection"]);
        identity = same_models[1]["connection"].clone();
        call(
            "session.send",
            json!({"session":"shared","message_id":"one","text":"hello"}),
        )?;
        wait_for_reply(
            &mut call,
            if retry {
                "provider_endpoint_not_found"
            } else {
                "first connection"
            },
        )?;
        wait_for_first_run_end(&mut call)?;
        let unknown = call(
            "model.select",
            json!({"session":"shared","model":"shared-model","connection":"unknown"}),
        )?;
        assert_eq!(unknown["code"], -32002);
        let switched = call(
            "model.select",
            json!({"session":"shared","model":"shared-model","connection":identity}),
        )?;
        assert_eq!(switched["changed"], true);
        assert_eq!(switched["retry"], retry);
        let opened = call(
            "session.open",
            json!({"session":"other","inherit_from":"shared"}),
        )?;
        assert_eq!(opened["model"], "shared-model");
        assert!(opened["model_provider"]
            .as_str()
            .is_some_and(|label| label.contains(&second_port.to_string())));
        let other = call("model.catalog", json!({"session":"other"}))?;
        assert_eq!(other["current_connection"], identity);
    }
    default
        .join()
        .map_err(|_| "Default provider fixture failed")??;
    let (_server, mut call) = connect()?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", session.clone())?;
    let reopened = call("model.catalog", session.clone())?;
    assert_eq!(reopened["current_connection"], identity);
    if retry {
        call("session.resume", session)?;
    } else {
        call(
            "session.send",
            json!({"session":"shared","message_id":"two","text":"hello again"}),
        )?;
    }
    let page = wait_for_reply(&mut call, "second connection")?;
    if retry {
        let events = page["events"].as_array().ok_or("Missing events")?;
        assert_eq!(
            events
                .iter()
                .filter(|event| event["message_id"] == "one")
                .count(),
            1
        );
    }
    assert_eq!(page["model"], "shared-model");
    assert!(page["model_provider"]
        .as_str()
        .is_some_and(|label| label.contains(&second_port.to_string())));
    call("session.open", json!({"session":"other"}))?;
    assert_eq!(
        call("model.catalog", json!({"session":"other"}))?["current_connection"],
        identity
    );
    call(
        "session.send",
        json!({"session":"other","message_id":"new","text":"new session"}),
    )?;
    let inherited = wait_for_session_message(&mut call, "other", "inherited connection")?;
    assert_eq!(inherited["model"], "shared-model");
    assert!(inherited["model_provider"]
        .as_str()
        .is_some_and(|label| label.contains(&second_port.to_string())));
    alternate
        .join()
        .map_err(|_| "Alternate provider fixture failed")??;
    Ok(())
}

#[test]
fn reasoning_effort_is_validated_for_the_selected_connection() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        r#"return {
        conversation = { provider = "openai", model = "gpt-5.4",
            endpoint = "https://api.openai.com/v1/responses",
            credential_env = "REXY_TEST_PROVIDER_KEY" },
        connections = { { provider = "openai", model = "gpt-5.4",
            endpoint = "http://127.0.0.1:1/v1/responses",
            credential_env = "REXY_TEST_PROVIDER_KEY" } },
        permissions = { host = false }
    }"#,
    )?;
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session": "shared"}))?;
    let snapshot = json!({"session": "shared", "generation": 1});
    let catalog = call("model.catalog.snapshot", snapshot.clone())?;
    let choices = &catalog["choices"];
    let official = &choices["current_connection"];
    assert!(official.is_string());
    let rows = choices["models"]
        .as_array()
        .ok_or("Missing model choices")?;
    let row = rows
        .iter()
        .find(|row| row["id"] == "gpt-5.4" && row["connection"] == *official)
        .ok_or("Missing official model")?;
    assert_eq!(
        row["reasoning_efforts"],
        json!(["none", "low", "medium", "high", "xhigh"])
    );
    let custom = rows
        .iter()
        .find(|row| row["id"] == "gpt-5.4" && row["connection"] != *official)
        .ok_or("Missing gateway model")?;
    assert!(custom.get("reasoning_efforts").is_none());

    for (model, connection, effort) in [
        ("gpt-5.4", official, "max"),
        ("gpt-5.4", &custom["connection"], "high"),
        (rexy_protocol::AUTO_MODEL, official, "high"),
    ] {
        let rejected = call(
            "model.select",
            json!({
                "session": "shared", "model": model, "connection": connection, "reasoning_effort": effort
            }),
        )?;
        assert_eq!(rejected["code"], -32602);
    }
    let mut params = json!({"session": "shared", "model": "gpt-5.4", "connection": official});
    params["reasoning_effort"] = json!("high");
    assert_eq!(call("model.select", params.clone())?["changed"], true);
    assert_eq!(call("model.select", params.clone())?["changed"], false);
    if let Some(fields) = params.as_object_mut() {
        fields.remove("reasoning_effort");
    }
    assert_eq!(call("model.select", params.clone())?["changed"], false);
    assert_eq!(
        call("model.catalog.snapshot", snapshot.clone())?["choices"]["current_effort"],
        "high"
    );
    params["reasoning_effort"] = json!("default");
    assert_eq!(call("model.select", params)?["changed"], true);
    assert!(call("model.catalog.snapshot", snapshot)?["choices"]["current_effort"].is_null());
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
        assert_eq!(replacement, expected);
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
        wait_for_reply(&mut call, "provider_endpoint_not_found")?;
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

/// Provider settings for these tests, which exercise the isolated sandbox, so
/// host commands stay off.
fn settings(provider: &str, route: &str, port: u16) -> String {
    format!(
        r#"return {{conversation = {{ provider = "{provider}", model = "{provider}-fixture",
        endpoint = "http://127.0.0.1:{port}/v1/{route}", credential_env = "REXY_TEST_PROVIDER_KEY" }},
        permissions = {{ host = false }}}}"#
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

fn workspace_store(state: &Path) -> Result<harness_store::Store, Failure> {
    let database = fs::read_dir(state)?
        .filter_map(Result::ok)
        .find(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.strip_prefix("workspace-")
                    .and_then(|name| name.strip_suffix(".sqlite3"))
                    .is_some_and(|digest| digest.len() == 64)
            })
        })
        .ok_or("Missing task database")?;
    Ok(harness_store::Store::open_read_only(database.path())?)
}

fn session_fixture() -> Result<(tempfile::TempDir, TcpListener, Server, Call), Failure> {
    session_with_settings("")
}

fn session_with_settings(
    extra: &str,
) -> Result<(tempfile::TempDir, TcpListener, Server, Call), Failure> {
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()).replacen(
            "return {",
            &format!("return {{{extra}"),
            1,
        ),
    )?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let (server, mut call) = connect(root.path(), &project, &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    Ok((root, listener, server, call))
}

fn connect(
    root: &Path,
    workspace: &Path,
    config: &Path,
    override_config: bool,
) -> Result<(Server, Call), Failure> {
    connect_configured(root, workspace, config, override_config, |_| {})
}

fn connect_configured(
    root: &Path,
    workspace: &Path,
    config: &Path,
    override_config: bool,
    setup: impl FnOnce(&mut Command),
) -> Result<(Server, Call), Failure> {
    let executable = std::env::var_os("REXY_TEST_SERVER")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_rexy-server").into());
    let mut command = Command::new(executable);
    #[cfg(target_os = "macos")]
    command
        .env("TMPDIR", root)
        .env_remove("REXY_MACOS_DEV_CACHE_DIR");
    command
        .arg("--workspace")
        .arg(workspace)
        .arg("--state-dir")
        .arg(root.join("state"))
        .arg("--config")
        .arg(config)
        .env("REXY_TEST_PROVIDER_KEY", "fixture-key")
        .env("REXY_TASK_VERIFICATION", "off")
        .env("REXY_IMPROVEMENT_AUTOMATION", "off")
        .env("REXY_MACOS_SANDBOX_DIR", root.join("absent"))
        .env("REXY_WINDOWS_SANDBOX_DIR", root.join("absent"))
        .env("XDG_STATE_HOME", root.join("account-state"))
        .env("LOCALAPPDATA", root.join("account-state"))
        .env_remove("HARNESS_OPENAI_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if override_config {
        command.arg("--workspace-config");
    }
    command
        .env_remove("REXY_IMPROVEMENT_SUITE")
        .env_remove("REXY_GOAL_REGISTRY")
        .env_remove("REXY_EVALUATION_CONFIG");
    setup(&mut command);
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
    wait_for_session_message(call, "shared", expected)
}

fn wait_for_session_message(
    call: &mut impl FnMut(&str, Value) -> Result<Value, Failure>,
    session: &str,
    expected: &str,
) -> Result<Value, Failure> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut cursor = 0;
    loop {
        let page = call(
            "session.events",
            json!({"session": session, "after": cursor}),
        )?;
        let matched = page["events"].as_array().is_some_and(|events| {
            events.iter().any(|event| {
                (event["kind"] == "assistant" && event["text"] == expected)
                    || (event["kind"] == "suspended" && event["reason"] == expected)
            })
        });
        if matched {
            return Ok(page);
        }
        if page["more"] == true {
            cursor = page["through"].as_i64().ok_or("Missing history cursor")?;
            continue;
        }
        if Instant::now() >= deadline {
            return Err(format!("Missing provider response: {page}").into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// Waits until the history holds this many suspensions with the reason.
fn wait_for_suspensions(call: &mut Call, reason: &str, count: usize) -> Result<Value, Failure> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let mut seen = 0;
        let mut cursor = 0;
        let last = loop {
            let page = call("session.events", json!({"session":"shared","after":cursor}))?;
            seen += page["events"].as_array().map_or(0, |events| {
                events
                    .iter()
                    .filter(|event| event["kind"] == "suspended" && event["reason"] == reason)
                    .count()
            });
            if page["more"] != true {
                break page;
            }
            cursor = page["through"].as_i64().ok_or("Missing history cursor")?;
        };
        if seen >= count {
            return Ok(last);
        }
        if Instant::now() >= deadline {
            return Err(format!("Missing {count} suspensions: {last}").into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// A saved reply can be visible before its run releases the session lease.
fn wait_for_first_run_end(call: &mut Call) -> Result<(), Failure> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut cursor = 0;
    loop {
        let page = call("session.events", json!({"session":"shared","after":cursor}))?;
        if page["events"]
            .as_array()
            .is_some_and(|events| events.iter().any(|event| event["kind"] == "ended"))
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("The first run did not end: {page}").into());
        }
        cursor = page["through"].as_i64().ok_or("Missing history cursor")?;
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
    read_provider_request_within(listener, Duration::from_secs(10))
}

fn read_provider_request_within(
    listener: &TcpListener,
    timeout: Duration,
) -> Result<(TcpStream, String, Value), Failure> {
    read_provider_request_with_catalog(listener, timeout, None)
}

fn read_provider_request_with_catalog(
    listener: &TcpListener,
    timeout: Duration,
    catalog_key: Option<&str>,
) -> Result<(TcpStream, String, Value), Failure> {
    let deadline = Instant::now() + timeout;
    let connection = loop {
        match listener.accept() {
            Ok((connection, _)) => {
                // macOS hands out accepted sockets in the listener's non-blocking mode.
                connection.set_nonblocking(false)?;
                break connection;
            }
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
    if headers.starts_with("get /v1/models") {
        let response = if let Some(key) = catalog_key {
            assert!(headers.contains(&format!("authorization: bearer {key}")));
            r#"{"data":[{"id":"shared-model"}]}"#
        } else {
            r#"{"data":[{"id":"openai-fixture"},{"id":"shared-model"}]}"#
        };
        let mut connection = connection;
        write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len())?;
        return read_provider_request_with_catalog(
            listener,
            deadline.saturating_duration_since(Instant::now()),
            catalog_key,
        );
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
        return write_openai_stream(connection, model, &text);
    }
    {
        assert!(headers.starts_with("post /v1/messages "));
        assert!(headers.contains("x-api-key: fixture-key"));
        assert!(headers.contains("anthropic-version: 2023-06-01"));
        assert!(body["system"][0]["text"].is_string());
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert!(body.get("response_format").is_none());
        let transcript = body["messages"].to_string();
        assert!(transcript.contains("model_triage") && transcript.contains("inspect"));
        let text = native::turn(&text).text.ok_or("Missing reply text")?;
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

fn write_openai_stream(connection: TcpStream, model: &str, text: &str) -> Result<(), Failure> {
    write_openai_stream_with_usage(connection, model, text, 1)
}

fn write_openai_stream_with_usage(
    mut connection: TcpStream,
    model: &str,
    text: &str,
    input_tokens: u32,
) -> Result<(), Failure> {
    let mut events = String::new();
    let common =
        |choices, usage| json!({"id":"fixture","model":model,"choices":choices,"usage":usage});
    let mut chunks: Vec<Value> = native::stream_deltas(text)
        .into_iter()
        .map(|delta| common(json!([{"index":0,"delta":delta}]), Value::Null))
        .collect();
    chunks.push(common(
        json!([{"index":0,"delta":{},"finish_reason":native::finish_reason(text)}]),
        Value::Null,
    ));
    chunks.push(common(
        json!([]),
        json!({"prompt_tokens":input_tokens,"completion_tokens":1}),
    ));
    for event in chunks {
        writeln!(events, "data: {event}\n")?;
    }
    events.push_str("data: [DONE]\n\n");
    write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{events}", events.len())?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn workspace_improvements_use_matched_runs_and_preserve_session_pins() -> Result<(), Failure> {
    run_improvement_fixture(false)?;
    run_improvement_fixture(true)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_improvement_fixture(override_provider: bool) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let registry = root.path().join("registry");
    support::write_file_goal_registry(&registry)?;
    let path = root.path().join("suite.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({
            "model_calls": 3, "tokens": 12000, "duration_ms": 5000,
            "cases": [{"name":"record note", "prompt":"Set note.txt to the approved line.",
                "files":{"note.txt":"before\n"}, "expected":{"note.txt":"approved fixture text\n"}}]
        }))?,
    )?;
    let evaluation = root.path().join("evaluation.lua");
    if override_provider {
        let source = settings("openai", "chat/completions", listener.local_addr()?.port());
        fs::write(
            &evaluation,
            source.replace("openai-fixture", "evaluation-fixture"),
        )?;
    }
    let fixture = thread::spawn(move || improvement_provider(&listener, override_provider));
    let (_server, mut call) =
        connect_configured(root.path(), &workspace, &config, false, |command| {
            command
                .env("REXY_IMPROVEMENT_SUITE", &path)
                .env("REXY_GOAL_REGISTRY", &registry);
            if override_provider {
                command.env("REXY_EVALUATION_CONFIG", &evaluation);
            }
        })?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"old"}))?;
    let active = improve(&mut call, json!({"action":"list"}))?;
    let draft = improve(
        &mut call,
        json!({"action":"draft", "description":"Complete the edit"}),
    )?;
    let draft = wait_for_draft(&mut call, &draft["id"])?;
    assert!(draft["diff"]
        .as_str()
        .is_some_and(|diff| diff.contains("candidate instructions")));
    let staged = improve(
        &mut call,
        json!({
            "action":"seal_draft", "id":draft["id"], "revision":draft["revision"]
        }),
    )?;
    let candidate = &staged["revision"];
    let preview = improve(&mut call, json!({"action":"preview", "revision":candidate}))?;
    let trial_model = if override_provider {
        "evaluation-fixture"
    } else {
        "openai-fixture"
    };
    assert_eq!(preview["configuration"]["model"], trial_model);
    let run = improve(
        &mut call,
        json!({"action":"run","revision":candidate,"plan":preview["plan"]}),
    )?;
    let trial = wait_for_trial(&mut call)?;
    assert_eq!(trial["status"], "completed", "{trial}");
    assert_eq!(trial["results"]["eligible"], true);
    assert_eq!(
        trial["results"]["cases"][0]["comparison"]["baseline"]["verdict"],
        "fail"
    );
    assert_eq!(
        trial["results"]["cases"][0]["comparison"]["candidate"]["verdict"],
        "pass"
    );
    assert!(!workspace.join("note.txt").exists());
    check_promotion_and_rollback(&mut call, candidate, &active["active"], &run["id"])?;
    fixture
        .join()
        .map_err(|_| "Improvement provider panicked")??;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn check_promotion_and_rollback(
    call: &mut Call,
    candidate: &Value,
    baseline: &Value,
    id: &Value,
) -> Result<(), Failure> {
    let confirm = json!({"action":"promote","id":id,"revision":candidate});
    assert_eq!(improve(call, confirm.clone())?["active"], *candidate);
    assert!(improve(call, confirm.clone()).is_err());
    for session in ["old", "new"] {
        call("session.open", json!({"session":session}))?;
        call(
            "session.send",
            json!({"session":session,"message_id":"one","text":session}),
        )?;
        wait_for_session_reply(call, session)?;
    }
    let rollback = improve(
        call,
        json!({"action":"rollback","active":candidate,"epoch":1}),
    )?;
    assert_eq!(rollback["active"], *baseline);
    assert!(improve(call, confirm).is_err());
    call("session.open", json!({"session":"restored"}))?;
    call(
        "session.send",
        json!({"session":"restored","message_id":"one","text":"check rollback"}),
    )?;
    wait_for_session_reply(call, "restored")?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn improve(call: &mut Call, request: Value) -> Result<Value, Failure> {
    call(
        "workspace.improvements",
        Value::Object(serde_json::Map::from_iter([
            ("session".into(), "old".into()),
            ("request".into(), request),
        ])),
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn wait_for_draft(call: &mut Call, id: &Value) -> Result<Value, Failure> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let draft = improve(call, json!({"action":"draft_status","id":id}))?;
        if draft["status"] == "ready" {
            return Ok(draft);
        }
        if draft["status"] != "running" || Instant::now() >= deadline {
            return Err(format!("Draft did not finish: {draft}").into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn wait_for_trial(call: &mut Call) -> Result<Value, Failure> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let index = improve(call, json!({"action":"list"}))?;
        if index["trials"][0]["status"] != "running" {
            return Ok(index["trials"][0].clone());
        }
        if Instant::now() >= deadline {
            return Err("Trial did not finish".into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn wait_for_session_reply(call: &mut Call, session: &str) -> Result<(), Failure> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let page = call("session.events", json!({"session":session,"after":0}))?;
        if assistant_event(&page).is_ok() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("Missing reply for {session}: {page}").into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn improvement_provider(listener: &TcpListener, override_provider: bool) -> Result<(), Failure> {
    for (turn, expect_candidate) in [false, false, true, true, false, true, false]
        .into_iter()
        .enumerate()
    {
        let (mut connection, headers, body) = read_provider_request(listener)?;
        let system = body["messages"][0]["content"]
            .as_str()
            .ok_or("Missing system message")?;
        let request = model_projection(&body)?;
        assert_eq!(
            system.contains("Use the candidate instructions."),
            expect_candidate
        );
        assert_eq!(
            request["turn_tools"].to_string().contains("skill.load"),
            expect_candidate
        );
        assert!(!request.to_string().contains("approved fixture text") || turn == 3);
        let mut reply = json!({"finish":"reply","text":"Done."});
        if turn == 0 {
            let guidance = json!({
                "instructions":"Use the candidate instructions.",
                "skills":{"notes":"---\nname: notes\ndescription: Write a note\n---\nRecord the approved line."}
            });
            reply = json!({"finish":"reply","text":guidance.to_string()});
        }
        if turn == 2 {
            reply = json!({"finish":"turn_tools","calls":[{"name":"workspace.edit","arguments":{"path":"note.txt","content":"approved fixture text\n"}}]});
        }
        if turn >= 4 {
            write_provider_reply(connection, &headers, &body, "openai", "openai-fixture")?;
        } else {
            let model = if turn > 0 && override_provider {
                "evaluation-fixture"
            } else {
                "openai-fixture"
            };
            assert_eq!(body["model"], model);
            let result = json!({"id": format!("trial-{turn}"),"model":model,
                "choices":[{"finish_reason":native::finish_reason(&reply.to_string()),"message":native::message(&reply.to_string())}],
                "usage":{"prompt_tokens":5,"completion_tokens":5}})
            .to_string();
            write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{result}", result.len())?;
        }
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn cancelled_and_interrupted_comparisons_cannot_promote() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let registry = root.path().join("registry");
    support::write_file_goal_registry(&registry)?;
    let path = root.path().join("suite.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({
            "model_calls":2,"tokens":12000,"duration_ms":5000,
            "cases":[{"name":"note","prompt":"Write it.","files":{},"expected":{"note.txt":"approved"}}]
        }))?,
    )?;
    let (entered, requests) = mpsc::channel();
    let (release, continue_provider) = mpsc::channel();
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        for _ in 0..2 {
            let (mut connection, _, _) = read_provider_request(&listener)?;
            entered.send(())?;
            continue_provider.recv_timeout(Duration::from_secs(8))?;
            let _ = write!(connection, "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
        Ok(())
    });
    let open = || {
        connect_configured(root.path(), &workspace, &config, false, |command| {
            command
                .env("REXY_IMPROVEMENT_SUITE", &path)
                .env("REXY_GOAL_REGISTRY", &registry);
        })
    };
    let (server, mut call) = open()?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"old"}))?;
    let candidate = improve(
        &mut call,
        json!({
            "action":"stage", "base":"active", "description":"Improve instructions",
            "guidance":{"instructions":"Use a specific instruction.", "skills":{}}
        }),
    )?;
    let revision = &candidate["revision"];
    let preview = improve(&mut call, json!({"action":"preview","revision":revision}))?;
    let start = json!({"action":"run","revision":revision,"plan":preview["plan"]});
    let trial = improve(&mut call, start.clone())?;
    requests.recv_timeout(Duration::from_secs(5))?;
    assert_eq!(
        improve(&mut call, json!({"action":"cancel","id":trial["id"]}))?["status"],
        "cancelled"
    );
    assert!(improve(
        &mut call,
        json!({"action":"promote","revision":revision,"id":trial["id"]})
    )
    .is_err());
    release.send(())?;

    let next = wait_for_trial_slot(&mut call, &start)?;
    requests.recv_timeout(Duration::from_secs(5))?;
    drop(call);
    drop(server);
    release.send(())?;
    let (_reopened, mut call) = open()?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"old"}))?;
    let trials = improve(&mut call, json!({"action":"list"}))?;
    assert_eq!(trials["trials"][0]["id"], next["id"]);
    assert_eq!(trials["trials"][0]["status"], "interrupted");
    assert_eq!(trials["trials"][1]["status"], "cancelled");
    assert!(improve(
        &mut call,
        json!({"action":"promote","revision":revision,"id":next["id"]})
    )
    .is_err());
    fixture.join().map_err(|_| "Trial fixture panicked")??;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn wait_for_trial_slot(call: &mut Call, start: &Value) -> Result<Value, Failure> {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match improve(call, start.clone()) {
            Err(error)
                if error.to_string().contains("already running") && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

#[test]
fn a_short_followup_reuses_saved_findings_to_stage_an_edit() -> Result<(), Failure> {
    const REQUEST: &str = "Inspect the notes and plan a change to draft.txt.";
    const PLAN: &str = "Replace draft.txt with the heading from initial.txt.";
    const FOLLOWUP: &str = "Make the changes and let me review them.";
    const REPLY: &str = "The edit is ready for review.";
    let root = tempfile::tempdir()?;
    let draft = root.path().join("draft.txt");
    fs::write(&draft, "original\n")?;
    fs::write(root.path().join("initial.txt"), "Reviewed heading 969\n")?;
    fs::write(root.path().join("notes.txt"), "fixture note ".repeat(150))?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let read = json!({"name":"workspace.read","arguments":{"path":"notes.txt"}});
        let (connection, _, _) = read_provider_request(&listener)?;
        let initial =
            json!({"name":"workspace.read","arguments":{"path":"initial.txt","format":"items"}});
        let calls = std::iter::once(initial).chain(std::iter::repeat_n(read, 12));
        let inspect = json!({"finish":"turn_tools","calls":calls.collect::<Vec<_>>()});
        write_openai_stream(connection, "openai-fixture", &inspect.to_string())?;
        let (connection, _, _) = read_provider_request(&listener)?;
        let plan = json!({"finish":"reply","text":PLAN});
        write_openai_stream(connection, "openai-fixture", &plan.to_string())?;

        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        let texts = projection["messages"]
            .as_array()
            .ok_or("missing messages")?;
        assert!([REQUEST, PLAN, FOLLOWUP]
            .iter()
            .all(|&expected| texts.iter().any(|item| {
                item["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(expected))
            })));
        // The oldest result is a stub by now; the model retrieves it by sequence.
        let shown = projection.to_string();
        assert!(!shown.contains("Reviewed heading 969") && shown.contains("output cleared"));
        let reference = history_reference(&projection, "initial.txt")?;
        let retrieval = json!({"finish":"turn_tools","calls":[
            {"name":"session.tool_result","arguments":{
                "tool":"workspace.read","arguments":{"path":"initial.txt","format":"items"}
            }}
        ]});
        write_openai_stream(connection, "openai-fixture", &retrieval.to_string())?;

        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        let result = saved_result(&projection, reference)?;
        let heading = result["items"][0]["text"]
            .as_str()
            .ok_or("missing recovered heading")?;
        let edit = json!({"finish":"turn_tools","calls":[
            {"name":"workspace.edit","arguments":{"path":"draft.txt","content":format!("{heading}\n")}}
        ]});
        write_openai_stream(connection, "openai-fixture", &edit.to_string())?;
        let (connection, _, _) = read_provider_request(&listener)?;
        let reply = json!({"finish":"reply","text":REPLY});
        write_openai_stream(connection, "openai-fixture", &reply.to_string())
    });

    let session = json!({"session":"shared"});
    {
        let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", session.clone())?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"request","text":REQUEST}),
        )?;
        wait_for_reply(&mut call, PLAN)?;
    }
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", session)?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"followup","text":FOLLOWUP}),
    )?;
    let page = wait_for_reply(&mut call, REPLY)?;
    assert_eq!(page["edits"][0]["state"], "pending");
    assert_eq!(page["edits"][0]["path"], "draft.txt");
    let diff = call(
        "edit.diff",
        json!({"session":"shared","id":page["edits"][0]["id"]}),
    )?;
    assert!(diff
        .as_str()
        .is_some_and(|text| text.contains("+Reviewed heading 969")));
    assert_eq!(fs::read_to_string(draft)?, "original\n");
    fixture
        .join()
        .map_err(|_| "Provider fixture worker failed")??;
    Ok(())
}

#[test]
fn a_followup_refreshes_changed_reads_after_reopening_without_git() -> Result<(), Failure> {
    check_followup_after_file_changes(false)
}

#[test]
fn a_followup_detects_unstaged_changes_after_reopening() -> Result<(), Failure> {
    check_followup_after_file_changes(true)
}

fn check_followup_after_file_changes(with_git: bool) -> Result<(), Failure> {
    const FIRST_REPLY: &str = "The route is north for now.";
    const FINAL_REPLY: &str = "The route now points south.";
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let route = project.join("route.txt");
    fs::write(&route, "north\n")?;
    fs::write(project.join("stable.txt"), "same\n")?;
    fs::write(project.join("removed.txt"), "soon gone\n")?;
    fs::write(project.join("unread.txt"), "before\n")?;
    if with_git {
        for args in [
            &["init", "-q"][..],
            &[
                "add",
                "route.txt",
                "stable.txt",
                "removed.txt",
                "unread.txt",
            ][..],
        ] {
            assert!(Command::new("git")
                .current_dir(&project)
                .args(args)
                .status()?
                .success());
        }
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture =
        thread::spawn(move || workspace_change_provider(&listener, FIRST_REPLY, FINAL_REPLY));

    let session = json!({"session":"shared"});
    {
        let (_server, mut call) = connect(root.path(), &project, &config, false)?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", session.clone())?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"before","text":"Inspect the route and notes."}),
        )?;
        wait_for_reply(&mut call, FIRST_REPLY)?;
    }

    let modified = fs::metadata(&route)?.modified()?;
    fs::write(&route, "south\n")?;
    fs::File::options()
        .write(true)
        .open(&route)?
        .set_times(fs::FileTimes::new().set_modified(modified))?;
    fs::remove_file(project.join("removed.txt"))?;
    fs::write(project.join("unread.txt"), "after\n")?;
    if with_git {
        let staged = Command::new("git")
            .current_dir(&project)
            .args(["show", ":route.txt"])
            .output()?;
        assert!(staged.status.success());
        assert_eq!(staged.stdout, b"north\n");
    }

    let (_server, mut call) = connect(root.path(), &project, &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", session)?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"after","text":"Does the route still point that way?"}),
    )?;
    wait_for_reply(&mut call, FINAL_REPLY)?;
    fixture
        .join()
        .map_err(|_| "Workspace change provider stopped")??;
    Ok(())
}

fn workspace_change_provider(
    listener: &TcpListener,
    first: &str,
    final_reply: &str,
) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let model = model_projection(&body)?;
    assert!(work_state(&model)?["host"]
        .get("workspace_changes")
        .is_none());
    let read =
        |path, format| json!({"name":"workspace.read","arguments":{"path":path,"format":format}});
    let inspect = json!({"finish":"turn_tools","calls":[
        read("route.txt", "items"), read("stable.txt", "text"), read("removed.txt", "text")
    ]});
    write_openai_stream(connection, "openai-fixture", &inspect.to_string())?;
    let (connection, _, body) = read_provider_request(listener)?;
    let model = model_projection(&body)?;
    let report = &work_state(&model)?["host"]["workspace_changes"];
    assert_eq!(report, &json!({"checked":3,"partial":false,"paths":[]}));
    let previous = history_reference(&model, "route.txt")?;
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"reply","text":first}).to_string(),
    )?;

    let (connection, _, body) = read_provider_request(listener)?;
    let model = model_projection(&body)?;
    let state = work_state(&model)?;
    let report = &state["host"]["workspace_changes"];
    assert_eq!(report["checked"], 3);
    assert_eq!(report["partial"], false);
    let paths = report["paths"].as_array().ok_or("Missing stale paths")?;
    assert_eq!(paths.len(), 2);
    assert!(paths
        .iter()
        .any(|entry| entry
            == &json!({"path":"route.txt","state":"modified","read_sequence":previous})));
    assert!(paths
        .iter()
        .any(|entry| entry["path"] == "removed.txt" && entry["state"] == "unavailable"));
    assert!(!model.to_string().contains("south"));
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"turn_tools","calls":[read("route.txt", "text")]}).to_string(),
    )?;

    let (connection, _, body) = read_provider_request(listener)?;
    let model = model_projection(&body)?;
    let state = work_state(&model)?;
    let paths = state["host"]["workspace_changes"]["paths"]
        .as_array()
        .ok_or("Missing refreshed paths")?;
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0]["path"], "removed.txt");
    let reread = model["messages"].as_array().and_then(|messages| {
        messages.iter().find(|item| {
            item["kind"] == "tool_result"
                && item["sequence"]
                    .as_i64()
                    .is_some_and(|sequence| sequence > previous)
                && item["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("1: south"))
        })
    });
    assert!(
        reread.is_some(),
        "The fresh read was absent from the model context"
    );
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"reply","text":final_reply}).to_string(),
    )
}

#[test]
fn targeted_edit_stages_and_applies_one_paragraph_in_a_large_readme() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let readme = root.path().join("README.md");
    let original = format!(
        "# Project\r\n\r\n{EDIT_BEFORE}\r\n\r\n{}End of fixture.\r\n",
        format!("{}\r\n", "Unchanged detail. ".repeat(31)).repeat(40)
    );
    let expected = original.replacen(EDIT_BEFORE, EDIT_AFTER, 1);
    fs::write(&readme, &original)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let legacy_replacement = expected.clone();
    let fixture = thread::spawn(move || serve_targeted_edit(&listener, &legacy_replacement));
    let session = json!({"session":"shared"});
    let id = {
        let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", session.clone())?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"legacy","text":"Try the legacy whole-file edit."}),
        )?;
        let rejected = wait_for_reply(&mut call, "The whole-file edit exceeded its limit.")?;
        assert_eq!(rejected["edits"], json!([]));
        call(
            "session.send",
            json!({"session":"shared","message_id":"inspect","text":"Find the opening paragraph and suggest a small improvement."}),
        )?;
        wait_for_reply(&mut call, "I suggest updating the opening paragraph.")?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"stage","text":"Go ahead and make the change for review."}),
        )?;
        let staged = wait_for_reply(&mut call, "The paragraph change is ready to review.")?;
        let edit = &staged["edits"][0];
        assert_eq!(edit["state"], "pending");
        let id = edit["id"].as_i64().ok_or("Missing edit ID")?;
        wait_for_idle(
            &mut call,
            staged["through"].as_i64().ok_or("Missing event cursor")?,
        )?;
        id
    };
    assert_eq!(fs::read(&readme)?, original.as_bytes());
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", session)?;
    let diff = call("edit.diff", json!({"session":"shared","id":id}))?;
    let diff = diff.as_str().ok_or("Missing diff")?;
    let changes: Vec<_> = diff
        .lines()
        .skip(2)
        .filter(|line| line.starts_with(['-', '+']))
        .collect();
    assert_eq!(
        changes,
        [format!("-{EDIT_BEFORE}"), format!("+{EDIT_AFTER}")]
    );
    let page = call("session.events", json!({"session":"shared","after":0}))?;
    let edit = &page["edits"][0];
    assert_eq!(edit["id"], id);
    assert_eq!(edit["state"], "pending");
    call(
        "edit.decide",
        json!({"session":"shared","id":id,"digest":edit["digest"],"approve":true}),
    )?;
    assert_eq!(fs::read(&readme)?, expected.as_bytes());
    fixture
        .join()
        .map_err(|_| "Targeted edit fixture failed")??;
    Ok(())
}

const EDIT_BEFORE: &str = "The project organizes notes.";
const EDIT_AFTER: &str = "The project organizes notes and links each finding to its source.";

fn serve_targeted_edit(listener: &TcpListener, legacy_replacement: &str) -> Result<(), Failure> {
    let reply = |connection, content: Value| {
        write_openai_stream(connection, "openai-fixture", &content.to_string())
    };
    let (connection, _, _) = read_provider_request(listener)?;
    reply(
        connection,
        json!({"finish":"turn_tools","calls":[{"name":"workspace.edit","arguments":{
            "path":"README.md","content":legacy_replacement
        }}]}),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    assert!(model_projection(&body)?
        .to_string()
        .contains("invalid_edit_arguments"));
    reply(
        connection,
        json!({"finish":"reply","text":"The whole-file edit exceeded its limit."}),
    )?;

    let (connection, _, body) = read_provider_request(listener)?;
    assert!(model_projection(&body)?["turn_tools"]
        .as_array()
        .ok_or("Missing tools")?
        .iter()
        .any(|tool| tool["name"] == "workspace.replace"));
    reply(
        connection,
        json!({"finish":"turn_tools","calls":[{"name":"workspace.read","arguments":{
            "path":"README.md","first":1,"count":3,"format":"items"
        }}]}),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let result = opening_read(&projection)?;
    assert_eq!(result["items"][2]["text"], EDIT_BEFORE);
    assert_eq!(result["next"]["first"], 4);
    reply(
        connection,
        json!({"finish":"reply","text":"I suggest updating the opening paragraph."}),
    )?;

    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let result = opening_read(&projection)?;
    reply(
        connection,
        json!({"finish":"turn_tools","calls":[{"name":"workspace.replace","arguments":{
            "path":"README.md","revision":result["revision"],"expected_text":result["items"][2]["text"],"replacement":EDIT_AFTER
        }}]}),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?.to_string();
    assert!(projection.contains("approval_required"));
    assert!(projection.contains(
        "Open Review diff, or select the edit in F3 and press Enter. Press A in the diff to apply."
    ));
    reply(
        connection,
        json!({"finish":"reply","text":"The paragraph change is ready to review."}),
    )
}

fn opening_read(projection: &Value) -> Result<Value, Failure> {
    let raw = projection["messages"]
        .as_array()
        .ok_or("Missing messages")?
        .iter()
        .find(|item| {
            item["kind"] == "tool_result"
                && item["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(EDIT_BEFORE))
        })
        .and_then(|item| item["text"].as_str())
        .ok_or("Missing excerpt")?;
    let result: Value = serde_json::from_str(raw)?;
    assert_eq!(result["items"].as_array().map(Vec::len), Some(3));
    Ok(result)
}

#[allow(clippy::unnecessary_wraps)] // keeps the call sites that propagate fixture errors
fn model_projection(body: &Value) -> Result<Value, Failure> {
    // Every tool the real gateway registers must reach the provider with an object schema
    // that has none of the keywords providers reject at the top level.
    for tool in body["tools"].as_array().into_iter().flatten() {
        let parameters = &tool["function"]["parameters"];
        assert_eq!(parameters["type"], "object", "{tool}");
        for keyword in ["oneOf", "anyOf", "allOf", "enum", "const", "not"] {
            assert!(parameters.get(keyword).is_none(), "{keyword} in {tool}");
        }
    }
    Ok(native::projection(body))
}

#[test]
fn a_question_about_recent_work_can_use_git_commits() -> Result<(), Failure> {
    const QUESTION: &str = "what recent work was done to this repo?";
    const SUBJECT: &str = "Add the fixture release checklist";
    let root = tempfile::tempdir()?;
    let checkout = root.path().join("checkout");
    fs::create_dir(&checkout)?;
    let git = |arguments: &[&str]| -> Result<(), Failure> {
        let output = Command::new("git")
            .current_dir(&checkout)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .arg("-c")
            .arg(format!(
                "core.hooksPath={}",
                root.path().join("disabled-hooks").display()
            ))
            .args(arguments)
            .output()?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
        }
        Ok(())
    };
    git(&["init", "-qb", "main"])?;
    git(&["commit", "--allow-empty", "-qm", SUBJECT])?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        assert!(projection.to_string().contains(QUESTION));
        let tools = projection["turn_tools"]
            .as_array()
            .ok_or("Missing turn tools")?;
        assert!(tools.iter().any(|tool| tool["name"] == "workspace.git"));
        let plan = json!({"finish":"turn_tools","calls":[
            {"name":"workspace.git","arguments":{"operation":"log","count":5}}
        ]});
        write_openai_stream(connection, "openai-fixture", &plan.to_string())?;

        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        let messages = projection["messages"]
            .as_array()
            .ok_or("Missing messages")?;
        assert!(messages
            .iter()
            .any(|message| message["kind"] == "tool_result"
                && message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(SUBJECT))));
        let reply = json!({"finish":"reply","text":SUBJECT});
        write_openai_stream(connection, "openai-fixture", &reply.to_string())
    });

    let (_server, mut call) = connect(root.path(), &checkout, &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"recent-work","text":QUESTION}),
    )?;
    wait_for_reply(&mut call, SUBJECT)?;
    fixture
        .join()
        .map_err(|_| "Git provider fixture failed")??;
    Ok(())
}

#[test]
fn a_missing_prerequisite_reports_early_and_continues_when_supplied() -> Result<(), Failure> {
    const PLAN: &str = "Update draft.txt after the required baseline check.";
    const BLOCKER: &str = "The baseline has to pass before I edit. Please provide its result.";
    const REPLY: &str = "The edit is ready for review.";
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("draft.txt"), "original\n")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let (connection, _, _) = read_provider_request(&listener)?;
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"reply","text":PLAN}).to_string(),
        )?;
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        assert!(projection.to_string().contains(PLAN));
        assert_eq!(work_state(&projection)?["goal_proposals_available"], false);
        let tools = projection["turn_tools"].as_array().ok_or("Missing tools")?;
        assert!(tools.iter().any(|tool| tool["name"] == "workspace.edit"));
        assert!(!tools.iter().any(|tool| tool["name"] == "workspace.command"));
        let waiting = json!({"finish":"waiting","text":BLOCKER,
            "prerequisite":"A passing baseline", "missing_tool":"workspace.command"});
        write_openai_stream(connection, "openai-fixture", &waiting.to_string())?;
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        assert!(projection.to_string().contains("The baseline passed"));
        let state = work_state(&projection)?;
        assert_eq!(state["waiting"]["prerequisite"], "A passing baseline");
        assert_eq!(state["waiting"]["tool"], "workspace.command");
        assert_eq!(state["waiting"]["tool_available_now"], false);
        let edit = json!({"finish":"turn_tools","calls":[
            {"name":"workspace.edit","arguments":{"path":"draft.txt","content":"reviewed\n"}}
        ]});
        write_openai_stream(connection, "openai-fixture", &edit.to_string())?;
        let (connection, _, _) = read_provider_request(&listener)?;
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"reply","text":REPLY}).to_string(),
        )
    });

    {
        let (_rexy, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", json!({"session":"shared"}))?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"plan","text":"Plan the update."}),
        )?;
        wait_for_reply(&mut call, PLAN)?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"edit","text":"make the changes and then let me review them"}),
        )?;
        let stopped = wait_for_reply(&mut call, BLOCKER)?;
        assert_eq!(stopped["edits"], json!([]));
        assert_eq!(stopped["commands"], json!([]));
        assert!(!stopped["events"]
            .as_array()
            .ok_or("Missing events")?
            .iter()
            .any(|event| event["kind"] == "tool"));
        wait_for_idle(
            &mut call,
            stopped["through"].as_i64().ok_or("Missing event cursor")?,
        )?;
    }
    let (_rexy, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"baseline","text":"The baseline passed. Continue with the edit."}),
    )?;
    let page = wait_for_reply(&mut call, REPLY)?;
    assert_eq!(page["edits"][0]["state"], "pending");
    assert_eq!(
        fs::read_to_string(root.path().join("draft.txt"))?,
        "original\n"
    );
    fixture
        .join()
        .map_err(|_| "Prerequisite provider fixture failed")??;
    Ok(())
}

fn work_state(projection: &Value) -> Result<Value, Failure> {
    let note = projection["messages"]
        .as_array()
        .ok_or("Missing messages")?
        .iter()
        .find(|item| item["kind"] == "work_state")
        .and_then(|item| item["text"].as_str())
        .ok_or("Missing work state")?;
    Ok(serde_json::from_str(note)?)
}

const BASELINE_PLAN: &str = "The baseline must pass before making the change.";
const REVIEW_REQUEST: &str = "make the changes and then let me review them";
const BASELINE_BLOCKER: &str = "Please provide a passing baseline before I propose the edit.";

#[test]
fn one_scoped_search_and_one_patch_complete_related_tui_edits() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let actions = "pub enum Action { Rename }\n";
    let app = "pub fn dispatch() { rename(); }\n";
    fs::write(root.path().join("actions.rs"), actions)?;
    fs::write(root.path().join("app.rs"), app)?;
    fs::write(root.path().join("notes.md"), "Rename\n")?;
    fs::write(
        root.path().join("AGENTS.md"),
        "Keep both command entry points in sync.\n",
    )?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let (connection, _, body) = read_provider_request(&listener)?;
        assert!(body["messages"][0]["content"]
            .as_str()
            .is_some_and(|text| text.contains("Project guidance from AGENTS.md")
                && text.contains("Keep both command entry points in sync.")));
        let search = json!({"finish":"turn_tools","calls":[
            {"name":"workspace.search","arguments":{"path":".","suffix":".rs","queries":["Rename","dispatch"],"context":1}}
        ]});
        write_openai_stream(connection, "openai-fixture", &search.to_string())?;
        let (connection, _, body) = read_provider_request(&listener)?;
        let results = model_projection(&body)?["messages"]
            .as_array()
            .ok_or("Missing projected history")?
            .iter()
            .filter(|item| item["kind"] == "tool_result")
            .filter_map(|item| item["text"].as_str())
            .map(serde_json::from_str::<Value>)
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(results.len(), 1);
        let matches = results[0]["items"]
            .as_array()
            .ok_or("Missing search matches")?;
        assert_eq!(matches.len(), 2);
        let find_hit = |path: &str| {
            matches
                .iter()
                .find(|hit| hit["path"] == path)
                .ok_or("Missing Rust search match")
        };
        let actions_hit = find_hit("actions.rs")?;
        let app_hit = find_hit("app.rs")?;
        assert_eq!(actions_hit["context"], format!("1: {actions}"));
        assert_eq!(app_hit["context"], format!("1: {app}"));
        let patch = "*** Begin Patch\n*** Update File: actions.rs\n@@\n-pub enum Action { Rename }\n+pub enum Action { Rename, CopySessionInfo }\n*** Update File: app.rs\n@@\n-pub fn dispatch() { rename(); }\n+pub fn dispatch() { rename(); copy_session_info(); }\n*** End Patch";
        let edit = json!({"finish":"turn_tools","calls":[{"name":"workspace.apply_patch","arguments":{
            "patch":patch,"preview":false,"revisions":{"actions.rs":actions_hit["revision"],"app.rs":app_hit["revision"]}
        }}]});
        write_openai_stream(connection, "openai-fixture", &edit.to_string())?;
        let (connection, _, body) = read_provider_request(&listener)?;
        assert!(model_projection(&body)?.to_string().contains("applied"));
        let reply = json!({"finish":"reply","text":"Both changes applied."});
        write_openai_stream(connection, "openai-fixture", &reply.to_string())
    });
    let (_server, mut call) = connect(root.path(), root.path(), &config, true)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Add copy session info to both entry points."}),
    )?;
    let page = wait_for_reply(&mut call, "Both changes applied.")?;
    let edits = page["edits"].as_array().ok_or("Missing edit records")?;
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0]["state"], "applied");
    assert_eq!(edits[0]["path"], "2 files");
    assert_eq!(
        fs::read_to_string(root.path().join("actions.rs"))?,
        "pub enum Action { Rename, CopySessionInfo }\n"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("app.rs"))?,
        "pub fn dispatch() { rename(); copy_session_info(); }\n"
    );
    fixture
        .join()
        .map_err(|_| "Patch provider fixture panicked")??;
    Ok(())
}

#[test]
fn malformed_provider_output_recovers_without_replaying_tools() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("note.txt"), "Known fixture contents\n")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let (connection, _, _) = read_provider_request(&listener)?;
        let read = json!({"finish":"turn_tools","calls":[
            {"name":"workspace.read","arguments":{"path":"note.txt"}}
        ]});
        write_openai_stream(connection, "openai-fixture", &read.to_string())?;
        let (connection, _, original) = read_provider_request(&listener)?;
        // A call to a tool the request never offered is an invalid response.
        let malformed =
            r#"{"finish":"turn_tools","calls":[{"name":"not.offered","arguments":{}}]}"#;
        let mut current = connection;
        for _ in 0..2 {
            write_openai_stream(current, "openai-fixture", malformed)?;
            let (next, _, retry) = read_provider_request(&listener)?;
            assert_eq!(model_projection(&retry)?, model_projection(&original)?);
            current = next;
        }
        let reply = json!({"finish":"reply","text":"Recovered reply."});
        write_openai_stream(current, "openai-fixture", &reply.to_string())?;
        Ok(())
    });
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"one","text":"Read the file."}),
    )?;
    assert_eq!(wait_for_tool_batch(&mut call)?, 1);
    fixture
        .join()
        .map_err(|_| "Malformed output fixture panicked")??;
    Ok(())
}

#[test]
fn model_deadline_resume_sends_a_smaller_request_without_repeating_tools() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let line = format!("{}\n", "fixture line ".repeat(15));
    fs::write(root.path().join("note.txt"), line.repeat(10))?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    let mut lua = settings("openai", "chat/completions", listener.local_addr()?.port());
    assert_eq!(lua.pop(), Some('}'));
    fs::write(
        &config,
        format!("{lua}, worker = {{ model_timeout_ms = 1500 }} }}"),
    )?;
    let fixture = thread::spawn(move || run_deadline_fixture(&listener));
    {
        let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", json!({"session":"shared"}))?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"plan","text":"Plan a change."}),
        )?;
        wait_for_reply(&mut call, BASELINE_PLAN)?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"review","text":REVIEW_REQUEST}),
        )?;
        // The first timeout wakes the session once on its own; the retry times out too.
        wait_for_suspensions(&mut call, "provider_retry_scheduled", 1)?;
        let stopped = wait_for_suspensions(&mut call, "provider_deadline", 1)?;
        wait_for_idle(
            &mut call,
            stopped["through"].as_i64().ok_or("Missing event cursor")?,
        )?;
    }
    fs::write(
        &config,
        format!("{lua}, worker = {{ model_timeout_ms = 5000 }} }}"),
    )?;
    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    assert_eq!(
        call("session.resume", json!({"session":"shared"}))?["accepted"],
        true
    );
    let resumed = wait_for_reply(&mut call, BASELINE_BLOCKER)?;
    assert_eq!(resumed["edits"], json!([]));
    assert!(resumed["events"].as_array().is_some_and(|events| {
        let last_stop = events
            .iter()
            .rposition(|event| event["kind"] == "suspended");
        let after_stop = last_stop.map_or(events.as_slice(), |index| &events[index + 1..]);
        after_stop.iter().all(|event| event["kind"] != "tool")
    }));
    fixture
        .join()
        .map_err(|_| "Model deadline fixture failed")??;
    Ok(())
}

fn run_deadline_fixture(listener: &TcpListener) -> Result<(), Failure> {
    let (connection, _, _) = read_provider_request(listener)?;
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"reply","text":BASELINE_PLAN}).to_string(),
    )?;
    let (connection, _, _) = read_provider_request(listener)?;
    let read = json!({"name":"workspace.read","arguments":{"path":"note.txt"}});
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"work", "progress":{"objective":"Prepare a reviewable change","next_step":"Obtain the baseline result"},
        "calls":vec![read; 12]
    }).to_string())?;

    let (mut unanswered, _, original) = read_provider_request(listener)?;
    unanswered.set_nonblocking(false)?;
    unanswered.set_read_timeout(Some(Duration::from_secs(5)))?;
    // Withhold all headers until the client closes the timed-out request.
    assert_eq!(unanswered.read(&mut [0])?, 0);
    // The session wakes once by itself after the first timeout and sends a smaller request.
    let (mut automatic, _, retry) = read_provider_request(listener)?;
    let original = model_projection(&original)?;
    let retry = model_projection(&retry)?;
    assert!(retry.to_string().len() < original.to_string().len() * 3 / 4);
    assert!(retry.to_string().contains(BASELINE_PLAN));
    assert!(retry.to_string().contains(REVIEW_REQUEST));
    assert_eq!(
        work_state(&retry)?["progress"]["next_step"],
        "Obtain the baseline result"
    );
    assert!(retry["messages"].as_array().is_some_and(|items| items
        .iter()
        .any(|item| item["kind"] == "model_deadline_retry")));

    automatic.set_nonblocking(false)?;
    automatic.set_read_timeout(Some(Duration::from_secs(5)))?;
    assert_eq!(automatic.read(&mut [0])?, 0);

    // A reply slower than the initial deadline should complete after resume.
    let (connection, _, _) = read_provider_request(listener)?;
    thread::sleep(Duration::from_millis(1_750));
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"waiting", "text":BASELINE_BLOCKER,"prerequisite":"A passing baseline","missing_tool":"workspace.command"
    }).to_string())
}

fn history_reference(projection: &Value, expected: &str) -> Result<i64, Failure> {
    let messages = projection["messages"]
        .as_array()
        .ok_or("Missing messages")?;
    let intent = messages
        .iter()
        .find(|item| {
            item["kind"] == "tool_intent"
                && item["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(expected))
        })
        .ok_or("Missing tool intent")?;
    messages
        .iter()
        .find(|item| item["kind"] == "tool_result" && item["action_id"] == intent["action_id"])
        .and_then(|item| item["sequence"].as_i64())
        .ok_or_else(|| "Missing tool result reference".into())
}

fn saved_result(projection: &Value, reference: i64) -> Result<Value, Failure> {
    let page = saved_result_page(projection, reference)?;
    assert!(page["next_offset"].is_null());
    Ok(serde_json::from_str(
        page["text"].as_str().ok_or("Missing result text")?,
    )?)
}

fn saved_result_page(projection: &Value, reference: i64) -> Result<Value, Failure> {
    let messages = projection["messages"]
        .as_array()
        .ok_or("Missing messages")?;
    for item in messages
        .iter()
        .rev()
        .filter(|item| item["kind"] == "tool_result")
    {
        let Some(text) = item["text"].as_str() else {
            continue;
        };
        let Ok(result) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        if result["historical"] == true && result["sequence"] == reference {
            return Ok(result);
        }
    }
    Err("Missing retrieved result".into())
}

#[test]
fn connected_service_findings_can_be_reused_without_another_remote_call() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let connector = TcpListener::bind(("127.0.0.1", 0))?;
    connector.set_nonblocking(true)?;
    let provider = TcpListener::bind(("127.0.0.1", 0))?;
    provider.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    let mut lua = settings("openai", "chat/completions", provider.local_addr()?.port());
    assert_eq!(lua.pop(), Some('}'));
    write!(lua, ", extensions = {{ mcp = {{ inventory = {{ url = \"http://127.0.0.1:{}/mcp\", tools = {{\"lookup\"}} }} }} }} }}", connector.local_addr()?.port())?;
    fs::write(&config, lua)?;
    let remote = thread::spawn(move || inventory_connector(&connector));
    let model = thread::spawn(move || inventory_workflow(&provider));

    let (_server, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"check","text":"Check stock for FLT-91."}),
    )?;
    wait_for_reply(&mut call, "Inventory checked.")?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"use","text":"What quantity was available at that check?"}),
    )?;
    wait_for_reply(&mut call, "Saved check found 13 filters.")?;
    call("session.open", json!({"session":"other"}))?;
    call(
        "session.send",
        json!({"session":"other","message_id":"isolate","text":"Try the saved reference."}),
    )?;
    wait_for_session_message(&mut call, "other", "Saved result unavailable.")?;
    model.join().map_err(|_| "Model fixture worker failed")??;
    remote
        .join()
        .map_err(|_| "Connector fixture worker failed")??;
    Ok(())
}

fn inventory_workflow(provider: &TcpListener) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(provider)?;
    let projection = model_projection(&body)?;
    let name = projection["turn_tools"]
        .as_array()
        .ok_or("Missing tools")?
        .iter()
        .filter_map(|item| item["name"].as_str())
        .find(|name| name.starts_with("mcp.inventory.lookup."))
        .ok_or("Missing inventory tool")?;
    let lookup =
        json!({"finish":"turn_tools","calls":[{"name":name,"arguments":{"sku":"FLT-91"}}]});
    write_openai_stream(connection, "openai-fixture", &lookup.to_string())?;
    let (connection, _, _) = read_provider_request(provider)?;
    write_openai_stream(
        connection,
        "openai-fixture",
        r#"{"finish":"reply","text":"Inventory checked."}"#,
    )?;

    let (connection, _, body) = read_provider_request(provider)?;
    let reference = history_reference(&model_projection(&body)?, "FLT-91")?;
    let lookup = json!({"finish":"turn_tools","calls":[
        {"name":"session.tool_result","arguments":{"sequence":reference}}
    ]});
    write_openai_stream(connection, "openai-fixture", &lookup.to_string())?;
    let (connection, _, body) = read_provider_request(provider)?;
    let page = saved_result_page(&model_projection(&body)?, reference)?;
    assert!(page["next_offset"].is_null());
    let full = page["text"].as_str().ok_or("Missing page")?.to_owned();
    let data: Value = serde_json::from_str(&full)?;
    assert_eq!(data["content"][0]["text"], inventory_result());
    let reply = json!({"finish":"reply","text":"Saved check found 13 filters."});
    write_openai_stream(connection, "openai-fixture", &reply.to_string())?;

    let (connection, _, body) = read_provider_request(provider)?;
    assert!(history_reference(&model_projection(&body)?, "FLT-91").is_err());
    write_openai_stream(connection, "openai-fixture", &lookup.to_string())?;
    let (connection, _, body) = read_provider_request(provider)?;
    let projection = model_projection(&body)?;
    assert!(projection
        .to_string()
        .contains("saved_tool_result_unavailable"));
    assert!(!projection.to_string().contains("13 filters"));
    write_openai_stream(
        connection,
        "openai-fixture",
        r#"{"finish":"reply","text":"Saved result unavailable."}"#,
    )
}

fn inventory_connector(listener: &TcpListener) -> Result<(), Failure> {
    for method in [
        "initialize",
        "notifications/initialized",
        "tools/list",
        "tools/call",
    ] {
        let (mut stream, _, request) = read_provider_request(listener)?;
        assert_eq!(request["method"], method);
        if method == "notifications/initialized" {
            write!(
                stream,
                "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            continue;
        }
        let result = match method {
            "initialize" => json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},
                "serverInfo":{"name":"inventory-fixture","version":"1"}}),
            "tools/list" => json!({"tools":[{"name":"lookup","description":"Read inventory",
                "inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}}]}),
            _ => {
                assert_eq!(request["params"]["name"], "lookup");
                assert_eq!(request["params"]["arguments"]["sku"], "FLT-91");
                json!({"content":[{"type":"text","text":inventory_result()}]})
            }
        };
        let body = json!({"jsonrpc":"2.0","id":request["id"],"result":result}).to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())?;
    }
    Ok(())
}

fn inventory_result() -> String {
    format!("13 filters. {}", "é".repeat(900))
}

#[test]
fn interactive_run_crosses_old_limits_and_recovers_from_context_overflow() -> Result<(), Failure> {
    context_overflow_fixture(24_000)?;
    context_overflow_fixture(24_500)
}

fn context_overflow_fixture(window: u32) -> Result<(), Failure> {
    const REPLY: &str = "The inspection finished.";
    const FOLLOWUP: &str = "What was the conclusion?";
    const RECAP: &str = "The previous inspection finished successfully.";
    let root = tempfile::tempdir()?;
    let line = format!("{}\n", "fixture line ".repeat(16));
    fs::write(root.path().join("note.txt"), line.repeat(10))?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    let mut lua = settings("openai", "chat/completions", listener.local_addr()?.port());
    assert_eq!(lua.pop(), Some('}'));
    write!(
        lua,
        ", worker = {{ tool_calls = 2, tokens = 8192, context_tokens = {window} }} }}"
    )?;
    fs::write(&config, lua)?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        serve_inspection_calls(&listener)?;
        let recovered = recover_fixture_context(&listener, REPLY)?;
        let (connection, _, body) = read_provider_request(&listener)?;
        let after_restart = model_projection(&body)?;
        let messages = after_restart["messages"]
            .as_array()
            .ok_or("Missing restarted context")?;
        let previous_summary = recovered["messages"]
            .as_array()
            .and_then(|items| {
                items.iter().find(|item| {
                    matches!(
                        item["kind"].as_str(),
                        Some("conversation_summary" | "context_summary")
                    )
                })
            })
            .ok_or("Missing compacted context before restart")?;
        assert!(
            messages.contains(previous_summary),
            "the saved compacted context must survive restart"
        );
        assert!(after_restart.to_string().contains(REPLY));
        assert!(!after_restart.to_string().contains("context_overflow_retry"));
        assert!(work_state(&after_restart)?["progress"].is_null());
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"reply","text":RECAP}).to_string(),
        )
    });
    {
        let (_rexy, mut call) = connect(root.path(), root.path(), &config, false)?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", json!({"session":"shared"}))?;
        call(
            "session.send",
            json!({"session":"shared","message_id":"one","text":"Read the fixture."}),
        )?;
        assert_eq!(wait_for_tool_batch(&mut call)?, 54);
    }
    let (_rexy, mut call) = connect(root.path(), root.path(), &config, false)?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"two","text":FOLLOWUP}),
    )?;
    wait_for_reply(&mut call, RECAP)?;
    fixture
        .join()
        .map_err(|_| "Continuous provider fixture worker failed")??;
    Ok(())
}

fn serve_inspection_calls(listener: &TcpListener) -> Result<(), Failure> {
    let read = json!({"name":"workspace.read","arguments":{"path":"note.txt"}});
    let tools = json!({"finish":"turn_tools","calls":vec![read;6]}).to_string();
    let mut previous = Vec::new();
    let mut saw_compaction = false;
    let mut served = 0;
    while served < 9 {
        let (connection, projection) = read_work_request(listener)?;
        let messages = projection["messages"]
            .as_array()
            .ok_or("Missing projected messages")?;
        let round = served;
        served += 1;
        assert!(messages
            .iter()
            .any(|item| item["text"] == "Read the fixture."));
        assert!(!messages
            .iter()
            .any(|item| item["kind"] == "tool_history" || item["kind"] == "tool_progress"));
        let transcript: Vec<_> = messages
            .iter()
            .filter(|item| item["kind"] != "work_state")
            .cloned()
            .collect();
        if transcript.iter().any(|item| {
            item["kind"] == "context_summary"
                || item["kind"] == "conversation_summary"
                || item["text"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("[output cleared to save context"))
        }) {
            saw_compaction = true;
        } else {
            assert!(transcript.starts_with(&previous));
        }
        previous = transcript;
        let response = if round == 1 {
            inspection_progress(&projection)?
        } else {
            if round >= 2 {
                let state = work_state(&projection)?;
                assert_inspection_progress(&state);
                assert_eq!(state["repeated_results"][0]["tool"], "workspace.read");
            }
            tools.clone()
        };
        write_openai_stream_with_usage(connection, "openai-fixture", &response, 8_000)?;
    }
    assert!(saw_compaction);
    Ok(())
}

/// Reads the next request that is not a summarization call, answering each summary
/// the worker asks for on the way. A long session summarizes when it nears its window.
fn read_work_request(listener: &TcpListener) -> Result<(TcpStream, Value), Failure> {
    loop {
        let (connection, _, body) = read_provider_request(listener)?;
        let projection = model_projection(&body)?;
        let asks = projection["messages"].as_array().is_some_and(|messages| {
            messages
                .iter()
                .any(|item| item["kind"] == "context_summary_request")
        });
        if !asks {
            return Ok((connection, projection));
        }
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"reply","text":"The fixture was read repeatedly."}).to_string(),
        )?;
    }
}

fn recover_fixture_context(listener: &TcpListener, reply: &str) -> Result<Value, Failure> {
    let (mut connection, previous) = read_work_request(listener)?;
    let error = r#"{"error":{"code":"context_length_exceeded"}}"#;
    write!(connection, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{error}", error.len())?;
    drop(connection);
    let (connection, recovered) = read_work_request(listener)?;
    assert_inspection_progress(&work_state(&recovered)?);
    // A forced retry may use deterministic excerpts when there is not enough
    // headroom for a useful model-written summary.
    assert!(!previous.to_string().contains("context_overflow_retry"));
    assert!(
        recovered.to_string().len() < previous.to_string().len(),
        "the provider context retry must reduce the rejected projection"
    );
    let messages = recovered["messages"]
        .as_array()
        .ok_or("Missing reduced context")?;
    assert!(messages.iter().any(|item| matches!(
        item["kind"].as_str(),
        Some("conversation_summary" | "context_summary")
    )));
    assert!(messages
        .iter()
        .any(|item| item["kind"] == "context_overflow_retry"));
    assert!(messages
        .iter()
        .any(|item| item["text"] == "Read the fixture."));
    for result in messages.iter().filter(|item| item["kind"] == "tool_result") {
        assert!(messages
            .iter()
            .any(|item| item["kind"] == "tool_intent" && item["action_id"] == result["action_id"]));
    }
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"reply","text":reply}).to_string(),
    )?;
    Ok(recovered)
}

fn inspection_progress(projection: &Value) -> Result<String, Failure> {
    let reference = history_reference(projection, "note.txt")?;
    let read = json!({"name":"workspace.read","arguments":{"path":"note.txt"}});
    Ok(json!({
        "finish": "work",
        "progress": {
            "objective": "Inspect the fixture",
            "findings": [
                {"sequence": reference, "note": "The fixture contains repeated lines"},
                {"sequence": 999_999, "note": "This reference does not exist"}
            ],
            "next_step": "Explain the result"
        },
        "calls": vec![read; 6],
    })
    .to_string())
}

fn assert_inspection_progress(state: &Value) {
    assert_eq!(state["progress"]["objective"], "Inspect the fixture");
    assert_eq!(state["progress"]["next_step"], "Explain the result");
    let findings = &state["progress"]["findings"];
    assert_eq!(findings.as_array().map(Vec::len), Some(1));
    assert_eq!(findings[0]["note"], "The fixture contains repeated lines");
}

fn wait_for_tool_batch(call: &mut Call) -> Result<usize, Failure> {
    let mut cursor = 0;
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut reads = 0;
    loop {
        let page = call("session.events", json!({"session":"shared","after":cursor}))?;
        cursor = page["through"].as_i64().ok_or("Missing history cursor")?;
        for event in page["events"].as_array().ok_or("Missing events")? {
            if event["kind"] == "tool" && event["outcome"] == "succeeded" {
                reads += 1;
            }
            if event["kind"] == "assistant" {
                wait_for_idle(call, cursor)?;
                return Ok(reads);
            }
            if event["kind"] == "suspended" {
                return Err(format!("Unexpected worker stop: {event}").into());
            }
        }
        if Instant::now() >= deadline {
            return Err("Missing assistant event".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_idle(call: &mut Call, cursor: i64) -> Result<(), Failure> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let page = call("session.events", json!({"session":"shared","after":cursor}))?;
        if page["activity"]["work"].is_null() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("The worker did not finish the run before restart".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn autonomous_file_task_repairs_a_false_completion_and_reopens_the_verdict() -> Result<(), Failure>
{
    autonomous_task(TaskCase::FileRepair)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
#[ignore = "requires REXY_TEST_TASK_SANDBOX and a ready native sandbox"]
fn autonomous_repository_task_rejects_a_hardcoded_cli_and_repairs_it() -> Result<(), Failure> {
    assert!(
        std::env::var_os("REXY_TEST_TASK_SANDBOX").is_some(),
        "Set REXY_TEST_TASK_SANDBOX to the macOS sandbox build, or to linux for Bubblewrap"
    );
    autonomous_task(TaskCase::CliRepair)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn default_bend_task_repairs_and_reopens_a_verified_result() -> Result<(), Failure> {
    autonomous_task(TaskCase::BundledFile)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn strict_gate_stops_malformed_task_rules_after_one_retry_and_reopens_the_diagnostic(
) -> Result<(), Failure> {
    autonomous_task(TaskCase::Rejected)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn invalid_task_review_continues_unverified_and_reopens_the_diagnostic() -> Result<(), Failure> {
    autonomous_task(TaskCase::InvalidReview)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn file_contains_task_verifies_a_change_inside_a_large_file() -> Result<(), Failure> {
    autonomous_task(TaskCase::BundledContains)
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires REXY_TEST_TASK_SANDBOX (macOS guest build)"]
fn default_bend_task_builds_a_rust_regression_in_the_private_guest() -> Result<(), Failure> {
    assert!(
        std::env::var_os("REXY_TEST_TASK_SANDBOX").is_some(),
        "REXY_TEST_TASK_SANDBOX must name the macOS sandbox build"
    );
    autonomous_task(TaskCase::BundledRust)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn autonomous_task_with_an_unreadable_target_goes_to_review() -> Result<(), Failure> {
    autonomous_task(TaskCase::Missing)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn autonomous_task_exhausts_its_repair_budget() -> Result<(), Failure> {
    autonomous_task(TaskCase::Exhausted)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_repeated_task_request_is_reminded_to_edit_instead_of_verified() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let (_server, mut call, listener, workspace) = bundled_note_server(root.path())?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let proposal = accept_note_task(&listener)?;
        // The brief turn repeats the accepted proposal instead of editing.
        let (connection, _, _) = read_provider_request(&listener)?;
        write_openai_stream(connection, "openai-fixture", &proposal.to_string())?;
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        let rejection = latest_rejection(&projection)?;
        assert_eq!(rejection["code"], "task_already_accepted");
        assert_eq!(rejection["retrying"], true);
        assert!(!projection
            .to_string()
            .contains("Repair the failed conditions"));
        write_openai_stream(connection, "openai-fixture", &note_edit().to_string())?;
        let (connection, _, _) = read_provider_request(&listener)?;
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"reply","text":"Ready for verification."}).to_string(),
        )
    });
    call(
        "session.send",
        json!({"session":"shared","message_id":"task","text":TASK_NOTE_REQUEST}),
    )?;
    let states = task_updates(&mut call, TaskCase::BundledContains);
    // A provider assertion explains a stalled task better than the timeout does.
    fixture.join().map_err(|_| "Task provider stopped")??;
    let states = states?;
    assert!(states.iter().all(|update| update["state"] != "failed"));
    assert_eq!(states.last().ok_or("Missing verdict")?["attempt"], 1);
    assert_eq!(
        fs::read_to_string(workspace.join("note.txt"))?,
        "Approved\n"
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_request_sent_during_a_task_turn_gets_a_turn_without_the_repair() -> Result<(), Failure> {
    const FOLLOWUP: &str = "Also, what does note.txt say now?";
    let root = tempfile::tempdir()?;
    let (_server, mut call, listener, _workspace) = bundled_note_server(root.path())?;
    let (briefed, brief) = mpsc::channel();
    let (sent, followup) = mpsc::channel::<()>();
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        accept_note_task(&listener)?;
        // Claim completion without editing, after the user has sent a new request.
        let (connection, _, _) = read_provider_request(&listener)?;
        briefed.send(())?;
        followup.recv_timeout(Duration::from_secs(30))?;
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"reply","text":"Done."}).to_string(),
        )?;
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        let text = projection.to_string();
        assert!(text.contains(FOLLOWUP));
        assert!(!text.contains("Repair the failed conditions"), "{text}");
        assert_eq!(work_state(&projection)?["task_rules_available"], true);
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"reply","text":"It says Pending."}).to_string(),
        )
    });
    call(
        "session.send",
        json!({"session":"shared","message_id":"task","text":TASK_NOTE_REQUEST}),
    )?;
    brief.recv_timeout(Duration::from_secs(60))?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"followup","text":FOLLOWUP}),
    )?;
    sent.send(())?;
    wait_for_reply(&mut call, "It says Pending.")?;
    fixture.join().map_err(|_| "Task provider stopped")??;
    let attempts: Vec<_> = collect_task_updates(&mut call)?
        .iter()
        .filter_map(|update| update["attempt"].as_i64())
        .collect();
    assert!(attempts.iter().all(|attempt| *attempt == 1), "{attempts:?}");
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_rule_that_contradicts_the_unchanged_workspace_returns_what_was_observed() -> Result<(), Failure>
{
    let root = tempfile::tempdir()?;
    let (_server, mut call, listener, workspace) = bundled_note_server(root.path())?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        // Claim that the requested content is already there.
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        let source = projection["messages"]
            .as_array()
            .and_then(|messages| messages.iter().rfind(|item| item["kind"] == "message"))
            .ok_or("Missing user request")?["sequence"]
            .clone();
        let wrong = json!({"finish":"task_request","source_sequence":source,"rules":[
            {"source_sequence":source,"predicate":{"kind":"file_text","path":"note.txt","expected":"Approved\n"},"baseline":"passes"}
        ]});
        write_openai_stream(connection, "openai-fixture", &wrong.to_string())?;

        // The next request goes to the worker, not the reviewer.
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        assert_eq!(projection["session"], "shared");
        let rejection = latest_rejection(&projection)?;
        assert_eq!(rejection["code"], "task_baseline_mismatch");
        assert_eq!(rejection["retrying"], true);
        let detail = rejection["detail"].as_str().ok_or("Missing detail")?;
        assert!(detail.contains("fails before the change"), "{detail}");
        let mut proposal = wrong;
        proposal["rules"][0]["baseline"] = json!("fails");
        write_openai_stream(connection, "openai-fixture", &proposal.to_string())?;
        task_provider_review(
            &listener,
            TaskCase::BundledContains,
            &proposal,
            &work_state(&projection)?["task_rule_schema"],
            "Pending\n",
            "Approved\n",
        )?;
        let (connection, _, _) = read_provider_request(&listener)?;
        write_openai_stream(connection, "openai-fixture", &note_edit().to_string())?;
        let (connection, _, _) = read_provider_request(&listener)?;
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"reply","text":"Ready for verification."}).to_string(),
        )
    });
    call(
        "session.send",
        json!({"session":"shared","message_id":"task","text":TASK_NOTE_REQUEST}),
    )?;
    let states = task_updates(&mut call, TaskCase::BundledContains);
    fixture.join().map_err(|_| "Task provider stopped")??;
    let states = states?;
    assert_eq!(states[0]["diagnostic"], "task_baseline_mismatch");
    assert_eq!(states.last().ok_or("Missing verdict")?["attempt"], 1);
    assert_eq!(
        fs::read_to_string(workspace.join("note.txt"))?,
        "Approved\n"
    );
    Ok(())
}

/// Starts a server with the bundled task gate and a `note.txt` that reads `Pending`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn bundled_note_server(
    root: &Path,
) -> Result<(Server, Call, TcpListener, std::path::PathBuf), Failure> {
    let workspace = root.join("project");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("note.txt"), "Pending\n")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let (server, mut call) = connect_configured(root, &workspace, &config, false, |command| {
        command
            .env_remove("REXY_TASK_VERIFICATION")
            .env_remove("REXY_TASK_REGISTRY")
            .env("REXY_TASK_GATE", "proposal");
    })?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    Ok((server, call, listener, workspace))
}

/// An ordinary request in default Work edits and replies with no qualification job,
/// no baseline capture and no wait at completion.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn default_work_with_a_mutation_runs_plainly_without_qualification() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("note.txt"), "Pending\n")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let (_server, mut call) =
        connect_configured(root.path(), &workspace, &config, false, |command| {
            command
                .env_remove("REXY_TASK_VERIFICATION")
                .env_remove("REXY_TASK_REGISTRY")
                .env_remove("REXY_TASK_GATE");
        })?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    let provider = listener.try_clone()?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        for (index, text) in [
            note_edit().to_string(),
            r#"{"finish":"reply","text":"Work ready."}"#.into(),
        ]
        .into_iter()
        .enumerate()
        {
            let (connection, _, body) = read_provider_request(&provider)?;
            let projection = model_projection(&body)?;
            assert_eq!(projection["session"], "shared", "request {index}");
            let state = work_state(&projection)?;
            for key in [
                "task_rules_available",
                "host_owned_verification",
                "task_rule_schema",
                "task_profile_source",
                "task_qualification",
            ] {
                assert!(state.get(key).is_none(), "{key} reached plain work");
            }
            assert!(!projection
                .to_string()
                .contains("independent acceptance planning"));
            write_openai_stream(connection, "openai-fixture", &text)?;
        }
        Ok(())
    });
    call(
        "session.send",
        json!({"session":"shared","message_id":"task","text":TASK_NOTE_REQUEST}),
    )?;
    wait_for_first_run_end(&mut call)?;
    fixture
        .join()
        .map_err(|_| "Plain Work provider stopped")??;
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock),
        "A reviewer or qualification request followed the reply"
    );
    assert!(collect_task_updates(&mut call)?.is_empty());
    assert_eq!(
        fs::read_to_string(workspace.join("note.txt"))?,
        "Approved\n"
    );
    Ok(())
}

/// With verification requested for the session, Work edits before the host review and
/// never accepts unmapped checks. Use a file rule so the test is independent of the
/// native command guest.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn requested_verification_edits_before_host_review_and_never_accepts_unmapped_checks(
) -> Result<(), Failure> {
    for (valid, wrong_first) in [(true, false), (false, false), (true, true)] {
        let root = tempfile::tempdir()?;
        let workspace = root.path().join("project");
        fs::create_dir(&workspace)?;
        fs::write(workspace.join("note.txt"), "Pending\n")?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let config = root.path().join("user.lua");
        fs::write(
            &config,
            settings("openai", "chat/completions", listener.local_addr()?.port()),
        )?;
        let (_server, mut call) =
            connect_configured(root.path(), &workspace, &config, false, |command| {
                command
                    .env_remove("REXY_TASK_VERIFICATION")
                    .env_remove("REXY_TASK_REGISTRY")
                    .env_remove("REXY_TASK_GATE");
            })?;
        call("initialize", json!({"version":VERSION}))?;
        call("session.open", json!({"session":"shared"}))?;
        let enabled = call(
            "session.verification",
            json!({"session":"shared","enabled":true}),
        )?;
        assert_eq!(enabled["enabled"], true);
        let project = workspace.clone();
        let fixture =
            thread::spawn(move || serve_host_owned_note(&listener, &project, valid, wrong_first));
        call(
            "session.send",
            json!({"session":"shared","message_id":"task","text":TASK_NOTE_REQUEST}),
        )?;
        fixture
            .join()
            .map_err(|_| "Work-first provider stopped")??;
        let states = task_updates(
            &mut call,
            if valid {
                TaskCase::BundledContains
            } else {
                TaskCase::InvalidReview
            },
        )?;
        assert_eq!(
            states.last().ok_or("Missing task result")?["state"],
            if valid { "verified" } else { "unverified" }
        );
        if valid && !wrong_first {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let report = call(
                    "workspace.improvements",
                    json!({"session":"shared","request":{"action":"training_list"}}),
                )?;
                if let Some(assessment) = report.get("session_assessment") {
                    assert_eq!(
                        assessment["task_outcome"]["state"], "verified",
                        "{assessment:?}"
                    );
                    assert_eq!(
                        assessment["first_failure"]["code"],
                        "patch_exceeds_16384_bytes_split_into_smaller_patches"
                    );
                    assert!(assessment["first_applied_edit_ms"].is_number());
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "Missing completed-request assessment"
                );
                thread::sleep(Duration::from_millis(20));
            }
        }
        if wrong_first {
            let failed = states
                .iter()
                .find(|state| state["state"] == "failed")
                .ok_or("Missing independent product failure")?;
            let passed = states.last().ok_or("Missing repaired result")?;
            assert_eq!(failed["contract_digest"], passed["contract_digest"]);
            assert_ne!(failed["observation_digest"], passed["observation_digest"]);
            assert_eq!(passed["attempt"], 2);
        }
        assert_eq!(
            fs::read_to_string(workspace.join("note.txt"))?,
            "Approved\n"
        );
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn serve_host_owned_note(
    listener: &TcpListener,
    project: &Path,
    valid: bool,
    wrong_first: bool,
) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let state = work_state(&projection)?;
    assert_eq!(state["host_owned_verification"], true);
    assert_eq!(state["task_rules_available"], false);
    assert!(state.get("task_profile_source").is_none());
    let connection = if valid && !wrong_first {
        reject_oversized_work_patch(listener, connection, &projection, project)?
    } else {
        connection
    };
    let mut edit = note_edit();
    edit["finish"] = json!("work");
    edit["progress"] = json!({
        "objective": "Write the requested note",
        "next_step": "Apply the note edit",
        "intent": {"profile":"feature", "constraints":["Use note.txt"], "acceptance":["The note reads Approved followed by a newline"]}
    });
    if wrong_first {
        edit["calls"][0]["arguments"]["content"] = json!("Wrong\n");
    }
    write_openai_stream(connection, "openai-fixture", &edit.to_string())?;
    // The reviewer and next implementation request may arrive in either order.
    let mut reviewed = false;
    let mut finished_work = false;
    while !reviewed || !finished_work {
        let (connection, _, body) = read_provider_request(listener)?;
        let projection = model_projection(&body)?;
        if projection["session"] == "task-rule-review" {
            let review: Value = serde_json::from_str(
                projection["messages"][0]["text"]
                    .as_str()
                    .ok_or("Missing reviewer input")?,
            )?;
            assert_eq!(review["host_owned"], true);
            assert_eq!(review["proposed"], json!([]));
            assert_eq!(review["work_intent"]["profile"], "feature");
            assert_eq!(
                review["work_intent"]["constraints"],
                json!(["Use note.txt"])
            );
            let expected = if wrong_first { "Wrong\n" } else { "Approved\n" };
            wait_for_note_edit(project, expected)?;
            let source = &review["source_sequence"];
            let coverage = if valid {
                json!([{"requirement_id":"note","requirement":"Note contents", "reference_sequence":source,"reference":"User request","rule_indices":[0]}])
            } else {
                json!([])
            };
            let result = json!({"accepted":true,
                "rules":[{"source_sequence":source,"predicate":{"kind":"file_text","path":"note.txt","expected":"Approved\n"},"baseline":"fails"}],
                "coverage":coverage,
                "passing":[{"kind":"file","text":"Approved\n"}],
                "counterexamples":[[{"kind":"file","text":"Pending\n"}]]});
            write_fixture_reply(
                connection,
                &body,
                &json!({"finish":"reply","text":result.to_string()}),
            )?;
            reviewed = true;
        } else {
            assert_eq!(projection["session"], "shared");
            let state = work_state(&projection)?;
            assert_eq!(state["host_owned_verification"], true);
            assert!(state.get("task_draft").is_none());
            if state.get("task_qualification").is_some() {
                assert_eq!(state["task_profile"]["profile"], "feature");
            }
            assert!(projection["turn_tools"]
                .as_array()
                .is_some_and(|tools| tools
                    .iter()
                    .all(|tool| tool["name"] != "session.task_draft")));
            write_openai_stream(
                connection,
                "openai-fixture",
                r#"{"finish":"reply","text":"Work ready."}"#,
            )?;
            if state.get("task_qualification").is_none() {
                finished_work = true;
                if !valid {
                    assert_eq!(state["task_admission"]["unverified"], true);
                    assert_eq!(state["task_admission"]["retrying"], false);
                }
            }
        }
    }
    if wrong_first {
        serve_host_owned_repair(listener)?;
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn wait_for_note_edit(project: &Path, expected: &str) -> Result<(), Failure> {
    let path = project.join("note.txt");
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::read_to_string(&path) {
            Ok(text) if text != "Pending\n" => {
                assert_eq!(text, expected);
                return Ok(());
            }
            Ok(_) => {}
            // The editor moves the original into its journal before publishing the replacement.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        assert!(Instant::now() < until, "Work was blocked by the reviewer");
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn serve_host_owned_repair(listener: &TcpListener) -> Result<(), Failure> {
    use sha2::{Digest, Sha256};
    let (connection, _, body) = read_provider_request(listener)?;
    let repair = model_projection(&body)?;
    assert!(repair.to_string().contains("Repair the failed conditions"));
    assert_eq!(work_state(&repair)?["task_profile"]["profile"], "feature");
    let mut edit = note_edit();
    edit["calls"][0]["arguments"]["revision"] = json!(format!("{:x}", Sha256::digest(b"Wrong\n")));
    write_fixture_reply(connection, &body, &edit)?;
    let (connection, _, body) = read_provider_request(listener)?;
    write_fixture_reply(
        connection,
        &body,
        &json!({"finish":"reply","text":"Repaired."}),
    )?;
    Ok(())
}

/// Reproduce the recorded live rejection before a valid mutation.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn reject_oversized_work_patch(
    listener: &TcpListener,
    connection: TcpStream,
    projection: &Value,
    project: &Path,
) -> Result<TcpStream, Failure> {
    let tool = projection["turn_tools"]
        .as_array()
        .ok_or("Missing tools")?
        .iter()
        .find(|tool| tool["name"] == "workspace.apply_patch")
        .ok_or("Missing patch tool")?;
    assert!(tool.to_string().contains("16,384 UTF-8 bytes"));
    let patch = format!(
        "*** Begin Patch\n*** Add File: oversize.txt\n+{}\n*** End Patch",
        "x".repeat(17_560)
    );
    let oversized = json!({"finish":"turn_tools","calls":[{"name":"workspace.apply_patch","arguments":{"patch":patch,"revisions":{},"preview":false}}]});
    write_openai_stream(connection, "openai-fixture", &oversized.to_string())?;
    let (connection, _, body) = read_provider_request(listener)?;
    let next = model_projection(&body)?;
    assert_eq!(
        next["session"], "shared",
        "An invalid patch started qualification"
    );
    assert!(work_state(&next)?.get("task_qualification").is_none());
    assert!(next
        .to_string()
        .contains("patch_exceeds_16384_bytes_split_into_smaller_patches"));
    assert!(!project.join("oversize.txt").exists());
    Ok(connection)
}

/// Proposes the `note.txt` rule, serves the review that accepts it, and returns the proposal.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn accept_note_task(listener: &TcpListener) -> Result<Value, Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let source = projection["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rfind(|item| item["kind"] == "message"))
        .ok_or("Missing user request")?["sequence"]
        .clone();
    let proposal = json!({"finish":"task_request","source_sequence":source,"rules":[
        {"source_sequence":source,"predicate":{"kind":"file_text","path":"note.txt","expected":"Approved\n"},"baseline":"fails"}
    ]});
    write_openai_stream(connection, "openai-fixture", &proposal.to_string())?;
    task_provider_review(
        listener,
        TaskCase::BundledContains,
        &proposal,
        &work_state(&projection)?["task_rule_schema"],
        "Pending\n",
        "Approved\n",
    )?;
    Ok(proposal)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn broad_task_requires_a_sourced_coverage_map_and_verifies_the_mapped_rules() -> Result<(), Failure>
{
    for missing_map in [true, false] {
        let root = tempfile::tempdir()?;
        let (_server, mut call, listener, workspace) = bundled_note_server(root.path())?;
        fs::write(
            workspace.join("spec.txt"),
            "Required content is Approved.\n",
        )?;
        let fixture = thread::spawn(move || serve_broad_coverage(&listener, missing_map));
        call(
            "session.send",
            json!({"session":"shared","message_id":"task","text":"Write Approved and a trailing newline to note.txt according to spec.txt."}),
        )?;
        fixture.join().map_err(|_| "Coverage provider stopped")??;
        let states = task_updates(&mut call, TaskCase::BundledContains)?;
        let verdict = states.last().ok_or("Missing verdict")?;
        assert_eq!(verdict["state"], "verified");
        assert_eq!(
            verdict["coverage"][0]["requirement"],
            "Required note content"
        );
        assert_eq!(verdict["coverage"][0]["rule_indices"], json!([0]));
        assert_eq!(
            fs::read_to_string(workspace.join("note.txt"))?,
            "Approved\n"
        );
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn serve_broad_coverage(listener: &TcpListener, missing_map: bool) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let source = work_state(&projection)?["task_profile_source"].clone();
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({
            "finish":"task_profile","source_sequence":source,"profile":"standards_implementation"
        })
        .to_string(),
    )?;
    let (connection, _, _) = read_provider_request(listener)?;
    write_openai_stream(connection, "openai-fixture", &json!({
        "finish":"turn_tools","calls":[{"name":"workspace.read","arguments":{"path":"spec.txt"}}]
    }).to_string())?;
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let reference = projection["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rfind(|item| item["kind"] == "tool_result"))
        .ok_or("Missing source read")?["sequence"]
        .clone();
    let coverage = json!([{"requirement_id":"note-content","requirement":"Required note content","reference_sequence":reference,
        "reference":"spec.txt","excerpt":"Required content is Approved.","rule_indices":[0]}]);
    let mut proposal = json!({"finish":"task_request","source_sequence":source,"rules":[
        {"source_sequence":source,"predicate":{"kind":"file_text","path":"note.txt","expected":"Approved\n"},"baseline":"fails"}
    ]});
    if !missing_map {
        proposal["coverage"] = coverage.clone();
        proposal["coverage"][0]["excerpt"] = json!("A fabricated excerpt");
        proposal["coverage"][0]["requirement"] = json!("Note content");
    }
    write_openai_stream(connection, "openai-fixture", &proposal.to_string())?;
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    assert_eq!(
        projection["session"], "shared",
        "Invalid coverage reached the independent reviewer"
    );
    assert_eq!(
        latest_rejection(&projection)?["code"],
        if missing_map {
            "task_review_insufficient_coverage"
        } else {
            "task_coverage_source_unavailable"
        }
    );
    assert_pending_task_draft(&projection, &proposal)?;
    let prior = proposal.clone();
    let prior_sequence = latest_rejection(&projection)?["proposal_sequence"].clone();
    proposal["coverage"] = coverage.clone();
    write_openai_stream(connection, "openai-fixture", &proposal.to_string())?;
    let (connection, _, body) = read_provider_request(listener)?;
    let request = model_projection(&body)?;
    assert_eq!(request["session"], "task-rule-review");
    let review: Value = serde_json::from_str(
        request["messages"][0]["text"]
            .as_str()
            .ok_or("Missing review context")?,
    )?;
    assert_eq!(review["task_profile"], "standards_implementation");
    assert_eq!(review["baseline_observations"][0]["baseline_matched"], true);
    assert_eq!(review["baseline_observations"][0]["build_failed"], false);
    assert_eq!(review["coverage"], coverage);
    assert_reviewed_prior_draft(&review, &prior, &prior_sequence);
    assert_eq!(review["reference_context"][0]["sequence"], reference);
    assert_eq!(review["reference_context"][0]["tool"], "workspace.read");
    assert!(
        review["sources"].get(reference.to_string()).is_none(),
        "A reference read became an authority source"
    );
    let mut accepted = json!({"accepted":true,"rules":proposal["rules"],"coverage":coverage,
        "passing":[{"kind":"file","text":"Approved\n"}],
        "counterexamples":[[{"kind":"file","text":"Pending\n"}]]});
    if !missing_map {
        accepted["reconciliation"] = json!([{"prior_index":0,"current_indices":[0],
            "reason":"The same requirement was renamed and its source excerpt repaired."}]);
    }
    write_fixture_reply(
        connection,
        &body,
        &json!({"finish":"reply","text":accepted.to_string()}),
    )?;
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    assert_no_task_draft(&projection)?;
    assert!(
        projection.to_string().contains("Required note content"),
        "{}",
        projection
    );
    write_openai_stream(connection, "openai-fixture", &note_edit().to_string())?;
    let (connection, _, _) = read_provider_request(listener)?;
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"reply","text":"Ready for verification."}).to_string(),
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn assert_reviewed_prior_draft(review: &Value, prior: &Value, sequence: &Value) {
    assert_eq!(&review["prior_draft"]["sequence"], sequence);
    assert_eq!(review["prior_draft"]["rules"], prior["rules"]);
    assert_eq!(
        review["prior_draft"]["coverage"],
        if prior["coverage"].is_null() {
            json!([])
        } else {
            prior["coverage"].clone()
        }
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn assert_pending_task_draft(projection: &Value, proposal: &Value) -> Result<(), Failure> {
    let state = work_state(projection)?;
    let draft = &state["task_draft"];
    let rejection = latest_rejection(projection)?;
    assert_eq!(draft["sequence"], rejection["proposal_sequence"]);
    assert_eq!(draft["source_sequence"], proposal["source_sequence"]);
    assert_eq!(draft["inline"], true);
    assert_eq!(draft["rules"], proposal["rules"]);
    assert_eq!(
        draft["coverage"],
        if proposal["coverage"].is_null() {
            json!([])
        } else {
            proposal["coverage"].clone()
        }
    );
    assert_eq!(draft["rejection"], rejection);
    assert!(projection["turn_tools"]
        .to_string()
        .contains("session.task_draft"));
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn assert_no_task_draft(projection: &Value) -> Result<(), Failure> {
    assert!(work_state(projection)?["task_draft"].is_null());
    assert!(!projection["turn_tools"]
        .to_string()
        .contains("session.task_draft"));
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn structural_retry_exhaustion_never_spends_a_qualification_attempt() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let (_server, mut call, listener, workspace) = bundled_note_server(root.path())?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        let source = work_state(&projection)?["task_profile_source"].clone();
        let malformed = json!({"finish":"task_request","source_sequence":source,"rules":[
            {"source_sequence":source,"predicate":{"kind":"file_text","path":"note.txt","expected":"x".repeat(4097)},"baseline":"fails"}
        ]});
        write_openai_stream(connection, "openai-fixture", &malformed.to_string())?;
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        assert_eq!(projection["session"], "shared");
        let rejection = latest_rejection(&projection)?;
        assert_rejection_budgets(&rejection, "structural", 1, 0);
        assert_eq!(rejection["retrying"], true);
        assert!(rejection["detail"]
            .as_str()
            .is_some_and(|value| value.contains("rules[0].predicate.expected")
                && value.contains("4097 bytes")));
        assert_pending_task_draft(&projection, &malformed)?;
        write_openai_stream(connection, "openai-fixture", &malformed.to_string())?;
        let (connection, _, body) = read_provider_request(&listener)?;
        let projection = model_projection(&body)?;
        assert_eq!(projection["session"], "shared");
        let rejection = latest_rejection(&projection)?;
        assert_rejection_budgets(&rejection, "structural", 2, 0);
        assert_eq!(rejection["retrying"], false);
        assert_eq!(rejection["unverified"], true);
        assert_no_task_draft(&projection)?;
        write_openai_stream(
            connection,
            "openai-fixture",
            &json!({"finish":"reply","text":"No independent task verdict."}).to_string(),
        )
    });
    call(
        "session.send",
        json!({"session":"shared","message_id":"task","text":TASK_NOTE_REQUEST}),
    )?;
    fixture
        .join()
        .map_err(|_| "Structural retry fixture stopped")??;
    let states = task_updates(&mut call, TaskCase::InvalidReview)?;
    assert_eq!(states.len(), 2);
    assert_eq!(states[0]["state"], "repairing");
    assert_eq!(states[1]["state"], "unverified");
    wait_for_reply(&mut call, "No independent task verdict.")?;
    assert_eq!(fs::read_to_string(workspace.join("note.txt"))?, "Pending\n");
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn task_revision_cannot_silently_drop_a_provisional_requirement() -> Result<(), Failure> {
    for accept_without_reconciliation in [false, true] {
        let root = tempfile::tempdir()?;
        let (_server, mut call, listener, workspace) = bundled_note_server(root.path())?;
        fs::write(workspace.join("second.txt"), "Pending\n")?;
        let fixture = thread::spawn(move || {
            serve_narrowed_revision(&listener, accept_without_reconciliation)
        });
        call(
            "session.send",
            json!({"session":"shared","message_id":"task",
        "text":"Write Approved and a trailing newline to note.txt and Ready and a trailing newline to second.txt."}),
        )?;
        fixture.join().map_err(|_| "Draft provider stopped")??;
        let states = task_updates(&mut call, TaskCase::InvalidReview)?;
        assert_eq!(
            states.last().ok_or("Missing fallback")?["state"],
            "unverified"
        );
        assert!(states.iter().all(|state| state["goal_id"].is_null()));
        wait_for_reply(&mut call, "The result is unverified.")?;
        assert_eq!(fs::read_to_string(workspace.join("note.txt"))?, "Pending\n");
        assert_eq!(
            fs::read_to_string(workspace.join("second.txt"))?,
            "Pending\n"
        );
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn serve_narrowed_revision(
    listener: &TcpListener,
    accept_without_reconciliation: bool,
) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let source = work_state(&model_projection(&body)?)?["task_profile_source"].clone();
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({
            "finish":"task_profile","source_sequence":source,"profile":"new_application"
        })
        .to_string(),
    )?;
    let (connection, _, _) = read_provider_request(listener)?;
    let mut proposal = json!({"finish":"task_request","source_sequence":source,"rules":[
        {"source_sequence":source,"predicate":{"kind":"file_text","path":"note.txt"},"baseline":"fails"},
        {"source_sequence":source,"predicate":{"kind":"file_text","path":"second.txt","expected":"Ready\n"},"baseline":"fails"}
    ],"coverage":[
        {"requirement":"First note","reference_sequence":source,"reference":"User request","rule_indices":[0]},
        {"requirement":"Second note","reference_sequence":source,"reference":"User request","rule_indices":[1]}
    ]});
    write_openai_stream(connection, "openai-fixture", &proposal.to_string())?;
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    assert_pending_task_draft(&projection, &proposal)?;
    proposal["rules"][0]["predicate"]["expected"] = json!("Approved\n");
    proposal["rules"]
        .as_array_mut()
        .ok_or("Missing rules")?
        .pop();
    proposal["coverage"]
        .as_array_mut()
        .ok_or("Missing coverage")?
        .pop();
    write_openai_stream(connection, "openai-fixture", &proposal.to_string())?;
    review_narrowed_proposal(listener, &proposal, accept_without_reconciliation, 2)?;
    retry_qualification(listener, &proposal, "task_review_insufficient_coverage")?;
    review_narrowed_proposal(listener, &proposal, accept_without_reconciliation, 1)?;
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    assert_eq!(projection["session"], "shared");
    let rejection = latest_rejection(&projection)?;
    assert_eq!(rejection["code"], "task_review_insufficient_coverage");
    assert_rejection_budgets(&rejection, "qualification", 1, 2);
    assert_eq!(rejection["unverified"], true);
    assert!(rejection["detail"]
        .as_str()
        .is_some_and(|detail| detail.contains(if accept_without_reconciliation {
            "did not reconcile every prior requirement"
        } else {
            "Second note"
        })));
    assert_no_task_draft(&projection)?;
    assert_eq!(work_state(&projection)?["task_admission"], rejection);
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"reply","text":"The result is unverified."}).to_string(),
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn review_narrowed_proposal(
    listener: &TcpListener,
    proposal: &Value,
    accept_without_reconciliation: bool,
    prior_len: usize,
) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let request = model_projection(&body)?;
    assert_eq!(request["session"], "task-rule-review");
    let review: Value = serde_json::from_str(
        request["messages"][0]["text"]
            .as_str()
            .ok_or("Missing review context")?,
    )?;
    assert_eq!(
        review["prior_draft"]["coverage"]
            .as_array()
            .ok_or("Missing prior coverage")?
            .len(),
        prior_len
    );
    assert_eq!(
        review["coverage"]
            .as_array()
            .ok_or("Missing revised coverage")?
            .len(),
        1
    );
    let evaluation = if accept_without_reconciliation {
        // Even an accepting reviewer must explicitly reconcile all prior families.
        json!({"accepted":true,"rules":proposal["rules"],"coverage":proposal["coverage"],
            "passing":[{"kind":"file","text":"Approved\n"}],
            "counterexamples":[[{"kind":"file","text":"Pending\n"}]]})
    } else {
        json!({"accepted":false,"rejection":"insufficient_coverage","gaps":["Second note"]})
    };
    write_fixture_reply(
        connection,
        &body,
        &json!({"finish":"reply","text":evaluation.to_string()}),
    )?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn assert_rejection_budgets(rejection: &Value, class: &str, structural: i64, qualification: i64) {
    assert_eq!(rejection["rejection_class"], class);
    assert_eq!(
        rejection["retry_budgets"],
        json!({
            "structural":{"rejections":structural,"limit":2},
            "qualification":{"rejections":qualification,"limit":2}
        })
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn retry_qualification(
    listener: &TcpListener,
    proposal: &Value,
    code: &str,
) -> Result<(), Failure> {
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    assert_eq!(projection["session"], "shared");
    let rejection = latest_rejection(&projection)?;
    assert_eq!(rejection["code"], code);
    assert_eq!(rejection["retrying"], true);
    assert_eq!(rejection["unverified"], false);
    assert_rejection_budgets(&rejection, "qualification", 1, 1);
    assert_pending_task_draft(&projection, proposal)?;
    write_openai_stream(connection, "openai-fixture", &proposal.to_string())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn note_edit() -> Value {
    use sha2::{Digest, Sha256};
    json!({"finish":"turn_tools","calls":[
        {"name":"workspace.edit","arguments":{"path":"note.txt","content":"Approved\n","preview":false,
            "revision":format!("{:x}", Sha256::digest(b"Pending\n"))}}
    ]})
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn latest_rejection(projection: &Value) -> Result<Value, Failure> {
    let text = projection["messages"]
        .as_array()
        .and_then(|messages| {
            messages
                .iter()
                .rfind(|message| message["kind"] == "goal_proposal_rejected")
        })
        .and_then(|message| message["text"].as_str())
        .ok_or("Missing task rejection")?;
    Ok(serde_json::from_str(text)?)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Clone, Copy, PartialEq)]
enum TaskCase {
    FileRepair,
    CliRepair,
    BundledFile,
    BundledContains,
    Rejected,
    InvalidReview,
    #[cfg(target_os = "macos")]
    BundledRust,
    Missing,
    Exhausted,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl TaskCase {
    fn bundled(self) -> bool {
        match self {
            Self::BundledFile | Self::BundledContains | Self::Rejected | Self::InvalidReview => {
                true
            }
            #[cfg(target_os = "macos")]
            Self::BundledRust => true,
            _ => false,
        }
    }

    #[cfg_attr(
        target_os = "linux",
        expect(
            clippy::unused_self,
            reason = "Only macOS has the bundled Rust fixture"
        )
    )]
    fn rust(self) -> bool {
        #[cfg(target_os = "macos")]
        return self == Self::BundledRust;
        #[cfg(not(target_os = "macos"))]
        false
    }

    fn cli(self) -> bool {
        self.rust() || self == Self::CliRepair
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
const TASK_NOTE_REQUEST: &str = "Write Approved and a trailing newline to note.txt.";

/// The request and the target file before and after a correct change.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct TaskFixture {
    prompt: &'static str,
    path: &'static str,
    before: String,
    after: String,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl TaskFixture {
    fn for_case(case: TaskCase) -> Self {
        let fixture = |prompt, path, before: &str, after: &str| Self {
            prompt,
            path,
            before: before.into(),
            after: after.into(),
        };
        if case.rust() {
            return fixture(
                "Fix price.rs to print the price passed as its argument.",
                "price.rs",
                "fn main() { println!(\"1200\"); }\n",
                "fn main() { if let Some(price) = std::env::args().nth(1) { println!(\"{price}\"); } }\n",
            );
        }
        if case.cli() {
            return fixture(
                "Fix price.sh to return the price passed as its argument.",
                "price.sh",
                "printf '1200\n'\n",
                "printf '%s\n' \"$1\"\n",
            );
        }
        if case == TaskCase::BundledContains {
            // Larger than the 4 KiB file_text limit, so only file_contains can check it.
            let before = format!(
                "# Notes\n\n{}",
                "- Earlier release notes stay unchanged.\n".repeat(140)
            );
            let after = format!("{before}\n## Release 1.4\nOwner: Dana\n");
            return fixture(
                "Add a Release 1.4 section owned by Dana to notes.md.",
                "notes.md",
                &before,
                &after,
            );
        }
        fixture(TASK_NOTE_REQUEST, "note.txt", "Pending\n", "Approved\n")
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn autonomous_task(case: TaskCase) -> Result<(), Failure> {
    let cli = case.cli();
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    let registry = root.path().join("task-registry");
    if !case.bundled() {
        write_autonomous_task_registry(&registry)?;
    }
    let TaskFixture {
        prompt,
        path,
        before,
        after,
    } = TaskFixture::for_case(case);
    let (before, after) = (before.as_str(), after.as_str());
    if case != TaskCase::Missing {
        fs::write(workspace.join(path), before)?;
    }

    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    let mut lua = settings("openai", "chat/completions", listener.local_addr()?.port());
    if case == TaskCase::InvalidReview {
        fs::write(
            workspace.join("context.txt"),
            format!("{}\n", "fixture context ".repeat(16)).repeat(20),
        )?;
        assert_eq!(lua.pop(), Some('}'));
        lua.push_str(", worker = { context_tokens = 24000 } }");
    }
    fs::write(&config, lua)?;
    let start = || {
        connect_configured(root.path(), &workspace, &config, false, |command| {
            if case.bundled() {
                command
                    .env_remove("REXY_TASK_VERIFICATION")
                    .env_remove("REXY_TASK_REGISTRY")
                    .env("REXY_TASK_GATE", "proposal");
                if case == TaskCase::Rejected || case.rust() {
                    command.env("REXY_TASK_GATE", "strict");
                }
            } else {
                command.env("REXY_TASK_REGISTRY", &registry);
            }
            if let Some(sandbox) = std::env::var_os("REXY_TEST_TASK_SANDBOX").filter(|_| cli) {
                command.env("REXY_MACOS_SANDBOX_DIR", sandbox);
            }
        })
    };

    let (server, mut call) = start()?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    let (provider_before, provider_after) = (before.to_owned(), after.to_owned());
    let fixture = thread::spawn(move || {
        task_provider(&listener, case, path, &provider_before, &provider_after)
    });
    let prompt = if case == TaskCase::BundledFile {
        call(
            "session.send",
            json!({"session":"shared","message_id":"original","text":prompt}),
        )?;
        wait_for_reply(&mut call, "I can make that change.")?;
        "Go ahead and make that change."
    } else {
        prompt
    };
    call(
        "session.send",
        json!({"session":"shared","message_id":"task","text":prompt}),
    )?;
    let states = task_updates(&mut call, case)?;
    if case == TaskCase::InvalidReview {
        wait_for_reply(&mut call, "Updated the note. This change was not verified.")?;
    }
    assert_task_outcome(case, &states, &workspace.join(path), before, after)?;
    fixture.join().map_err(|_| "Task provider stopped")??;
    drop(call);
    drop(server);

    let (_server, mut reopened) = start()?;
    reopened("initialize", json!({"version":VERSION}))?;
    reopened("session.open", json!({"session":"shared"}))?;
    assert_eq!(collect_task_updates(&mut reopened)?, states);
    if case.bundled() {
        assert_bundled_registry(&root.path().join("state"))?;
    }
    if matches!(case, TaskCase::BundledFile | TaskCase::FileRepair) {
        assert_task_executions(&root.path().join("state"), &states, case.bundled())?;
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn assert_task_executions(state: &Path, updates: &[Value], bundled: bool) -> Result<(), Failure> {
    use harness_store::{
        verification::{CheckerExecution, ExecutionStatus},
        Verdict,
    };
    let store = workspace_store(state)?;
    let goal = updates
        .last()
        .and_then(|update| update["goal_id"].as_i64())
        .ok_or("Missing goal")?;
    let records = store.verification_executions(goal)?;
    assert_eq!(records.len(), 2);
    for (record, verdict) in records.iter().zip([Verdict::Fail, Verdict::Pass]) {
        let update = updates.iter().find(|update| {
            update["attempt"] == record.attempt
                && update["observation_digest"] == record.certificate.evidence_digest
                && update["contract_digest"] == record.certificate.contract_digest
        });
        assert!(update.is_some(), "missing task update for {record:?}");
        assert_eq!(record.session, "shared");
        assert_eq!(record.certificate.verdict, verdict);
        match (&record.execution, bundled) {
            (
                ExecutionStatus::Reported {
                    checker:
                        CheckerExecution::Bend {
                            artifact_digest,
                            verdict: Some(result),
                        },
                },
                true,
            ) => {
                assert_eq!(*result, verdict);
                assert!(artifact_digest.starts_with("sha256:"));
            }
            (
                ExecutionStatus::Reported {
                    checker: CheckerExecution::Rust { verdict: result },
                },
                false,
            ) => {
                assert_eq!(*result, verdict);
            }
            otherwise => return Err(format!("unexpected execution {otherwise:?}").into()),
        }
    }
    assert_eq!([records[0].attempt, records[1].attempt], [1, 2]);
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn assert_task_outcome(
    case: TaskCase,
    states: &[Value],
    path: &Path,
    before: &str,
    after: &str,
) -> Result<(), Failure> {
    match case {
        TaskCase::Rejected | TaskCase::InvalidReview => {
            let terminal = if case == TaskCase::InvalidReview {
                2
            } else {
                1
            };
            assert_eq!(states.len(), terminal + 1);
            assert_eq!(states[0]["state"], "repairing");
            assert_eq!(states[0]["diagnostic"], "task_rule_missing_stdout");
            assert_eq!(
                states[terminal]["state"],
                if case == TaskCase::InvalidReview {
                    "unverified"
                } else {
                    "failed"
                }
            );
            assert_eq!(
                states[terminal]["diagnostic"],
                if case == TaskCase::InvalidReview {
                    "task_rule_controls_failed"
                } else {
                    "task_rule_missing_stdout"
                }
            );
            if case == TaskCase::InvalidReview {
                assert_eq!(states[1]["state"], "repairing");
                assert_eq!(states[1]["diagnostic"], "task_rule_controls_failed");
            }
            for state in states {
                assert_eq!(state["goal_id"], Value::Null);
                assert_eq!(state["contract_digest"], Value::Null);
                assert_eq!(state["observation_digest"], Value::Null);
            }
            // The default gate lets the request continue without verification. The strict
            // gate keeps the workspace unchanged.
            let expected = if case == TaskCase::InvalidReview {
                after
            } else {
                before
            };
            assert_eq!(fs::read_to_string(path)?, expected);
        }
        TaskCase::Missing => assert_eq!(states.len(), 3),
        TaskCase::Exhausted => {
            let diagnostics = states
                .iter()
                .filter(|update| update["state"] == "failed")
                .map(|update| update["diagnostic"].clone())
                .collect::<Vec<_>>();
            // Only the last failure schedules no repair.
            assert_eq!(
                diagnostics,
                [Value::Null, Value::Null, json!("task_attempts_exhausted")]
            );
            assert_eq!(
                states
                    .iter()
                    .filter(|update| update["state"] == "repairing")
                    .count(),
                2
            );
            assert_eq!(fs::read_to_string(path)?, before);
        }
        _ => {
            assert_task_repair(states, case.cli())?;
            assert_eq!(fs::read_to_string(path)?, after);
            if case == TaskCase::BundledContains {
                let passed = states.last().ok_or("Missing saved task")?;
                let condition = &passed["conditions"][0];
                assert!(
                    after.len() > 4096,
                    "The fixture must exceed the file_text limit"
                );
                assert_eq!(
                    condition["condition"],
                    "Check notes.md contains \"Release 1.4\", \"Dana\""
                );
                assert_eq!(condition["expected"], "2 of 2 fragments present");
                assert_eq!(condition["observed"], "2 of 2 fragments present");
            }
            if case == TaskCase::BundledFile {
                let passed = states.last().ok_or("Missing saved task")?;
                assert_eq!(
                    passed["conditions"][0]["condition"],
                    "Check contents of note.txt"
                );
                assert_ne!(
                    passed["conditions"][0]["source_sequence"],
                    passed["source_sequence"]
                );
            }
        }
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn assert_bundled_registry(state: &Path) -> Result<(), Failure> {
    let directory = fs::read_dir(state)?
        .filter_map(Result::ok)
        .find(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|ext| ext == "task-contracts")
        })
        .ok_or("Missing default task registry")?;
    let manifest: Value =
        serde_json::from_slice(&fs::read(directory.path().join("registry.json"))?)?;
    assert_eq!(
        manifest["contracts"][0]["artifacts"][0]["runtime_name"],
        "task-bend"
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn task_provider(
    listener: &TcpListener,
    case: TaskCase,
    path: &str,
    before: &str,
    after: &str,
) -> Result<(), Failure> {
    use sha2::{Digest, Sha256};
    if case == TaskCase::BundledFile {
        let (connection, _, body) = read_provider_request(listener)?;
        let answer = json!({"finish":"reply","text":"I can make that change."});
        write_fixture_reply(connection, &body, &answer)?;
    }
    let after_probes = || {
        read_provider_request_within(
            listener,
            Duration::from_secs(if case.rust() { 90 } else { 15 }),
        )
    };
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let work = work_state(&projection)?;
    assert_eq!(work["task_rules_available"], true);
    let proposal = fixture_task_proposal(case, &projection, path, after)?;
    submit_task_proposal(listener, connection, case, &proposal)?;
    if case == TaskCase::Rejected {
        return Ok(());
    }

    if case.bundled() {
        task_provider_review(
            listener,
            case,
            &proposal,
            &work["task_rule_schema"],
            before,
            after,
        )?;
    }
    if case == TaskCase::InvalidReview {
        retry_qualification(listener, &proposal, "task_rule_controls_failed")?;
        task_provider_review(
            listener,
            case,
            &proposal,
            &work["task_rule_schema"],
            before,
            after,
        )?;
        return continue_unverified(listener, path, before, after);
    }

    // Qualification may run the private probes before the next model turn.
    let (connection, _, body) = after_probes()?;
    let projection = model_projection(&body)?.to_string();
    assert!(projection.contains("ready for verification"));
    assert!(
        !projection.contains("1737"),
        "Evaluator probe was disclosed to the model"
    );
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"reply","text":"Done."}).to_string(),
    )?;

    if case == TaskCase::Missing {
        return Ok(());
    }
    if case == TaskCase::Exhausted {
        for _ in 0..2 {
            let (connection, _, body) = read_provider_request(listener)?;
            assert!(model_projection(&body)?
                .to_string()
                .contains("Repair the failed conditions"));
            write_openai_stream(
                connection,
                "openai-fixture",
                &json!({"finish":"reply","text":"Done."}).to_string(),
            )?;
        }
        return Ok(());
    }

    let (connection, _, body) = after_probes()?;
    let projection = model_projection(&body)?.to_string();
    assert!(
        projection.contains("Repair the failed conditions"),
        "{projection}"
    );
    assert!(
        !projection.contains("1737"),
        "Evaluator probe was disclosed to the model"
    );
    let edit = json!({"finish":"turn_tools","calls":[
        {"name":"workspace.edit","arguments":{"path":path,"content":after,"preview":false,
            "revision":format!("{:x}", Sha256::digest(before.as_bytes()))}}
    ]});
    write_openai_stream(connection, "openai-fixture", &edit.to_string())?;
    let (connection, _, _) = read_provider_request(listener)?;
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"reply","text":"Ready for verification."}).to_string(),
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn fixture_task_proposal(
    case: TaskCase,
    projection: &Value,
    path: &str,
    after: &str,
) -> Result<Value, Failure> {
    let messages = projection["messages"]
        .as_array()
        .ok_or("Missing messages")?;
    let source = messages
        .iter()
        .rfind(|item| item["kind"] == "message")
        .ok_or("Missing user request")?["sequence"]
        .clone();
    let rule_source = if case == TaskCase::BundledFile {
        let original = messages
            .iter()
            .find(|item| item["text"] == TASK_NOTE_REQUEST)
            .ok_or("The working model lost the original request")?;
        &original["sequence"]
    } else {
        &source
    };
    let predicate = if case.rust() {
        task_rust_predicate("1200")
    } else if case == TaskCase::CliRepair {
        json!({"kind":"cli","argv":["/bin/sh","price.sh","1200"],"directory":".","exit_code":0,"stdout":"1200\n"})
    } else if case == TaskCase::BundledContains {
        json!({"kind":"file_contains","path":path,"fragments":["Release 1.4","Dana"]})
    } else {
        json!({"kind":"file_text","path":path,"expected":after})
    };
    let mut rule = json!({"source_sequence":rule_source,"predicate":predicate});
    if case.bundled() {
        // The Rust fixture already prints the first price; its private rule shows the change.
        rule["baseline"] = json!(if case.rust() { "passes" } else { "fails" });
    } else {
        rule["condition"] = json!("Meet the requested result");
    }
    Ok(json!({"finish":"task_request","source_sequence":source,"rules":[rule]}))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn submit_task_proposal(
    listener: &TcpListener,
    mut connection: TcpStream,
    case: TaskCase,
    proposal: &Value,
) -> Result<(), Failure> {
    let mut submitted = proposal.clone();
    if case.rust() {
        let predicate = submitted["rules"][0]["predicate"]
            .as_object_mut()
            .ok_or("Missing Rust predicate")?;
        let build = predicate.remove("build").ok_or("Missing build command")?;
        predicate.insert("build_argv".into(), build);
    }
    if case.bundled() {
        let mut malformed = submitted.clone();
        if !case.rust() {
            malformed["rules"][0]["predicate"] = task_rust_predicate("1200");
        }
        malformed["rules"][0]["predicate"]
            .as_object_mut()
            .ok_or("Missing CLI predicate")?
            .remove("stdout");
        write_openai_stream(connection, "openai-fixture", &malformed.to_string())?;
        let (retry, _, body) = read_provider_request(listener)?;
        let projection = model_projection(&body)?;
        let message = projection["messages"]
            .as_array()
            .and_then(|messages| {
                messages
                    .iter()
                    .find(|message| message["kind"] == "goal_proposal_rejected")
            })
            .and_then(|message| message["text"].as_str())
            .ok_or("Retry omitted the task rejection")?;
        let diagnostic: Value = serde_json::from_str(message)?;
        assert_eq!(diagnostic["code"], "task_rule_missing_stdout");
        assert_eq!(diagnostic["retrying"], true);
        assert_rejection_budgets(&diagnostic, "structural", 1, 0);
        assert!(diagnostic["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("rules[0]")));
        assert_pending_task_draft(&projection, &malformed)?;
        connection = retry;
        if case == TaskCase::Rejected {
            submitted = malformed;
        }
    }
    write_openai_stream(connection, "openai-fixture", &submitted.to_string())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn task_provider_review(
    listener: &TcpListener,
    case: TaskCase,
    proposal: &Value,
    schema: &Value,
    before: &str,
    after: &str,
) -> Result<(), Failure> {
    // The host establishes the proposed baseline in the native guest before
    // requesting this review. The fixture must stay available during that probe.
    let (connection, _, body) = read_provider_request_within(
        listener,
        Duration::from_secs(if case.rust() { 90 } else { 10 }),
    )?;
    let review = model_projection(&body)?;
    assert_eq!(review["session"], "task-rule-review");
    assert!(body["messages"][0]["content"]
        .as_str()
        .is_some_and(|text| text.contains("Independently review")));
    let request: Value = serde_json::from_str(
        review["messages"][0]["text"]
            .as_str()
            .ok_or("Missing criteria")?,
    )?;
    let source = &proposal["source_sequence"];
    assert_eq!(&request["source_sequence"], source);
    assert_eq!(&request["task_rule_schema"], schema);
    assert_eq!(schema["version"], 5);
    assert_eq!(schema["examples"][5]["predicate"]["kind"], "cli_matches");
    assert_eq!(schema["examples"][2]["predicate"]["stdout"], "sample\n");
    assert_eq!(schema["examples"][1]["predicate"]["kind"], "file_contains");
    assert_eq!(schema["examples"][3]["predicate"]["kind"], "cli_status");
    assert!(schema["examples"][0].get("condition").is_none());
    assert_eq!(
        request["proposed"][0]["predicate"],
        proposal["rules"][0]["predicate"]
    );
    if case == TaskCase::BundledFile {
        let original = proposal["rules"][0]["source_sequence"].to_string();
        assert_eq!(request["sources"][original], TASK_NOTE_REQUEST);
        assert_eq!(
            request["sources"][source.to_string()],
            "Go ahead and make that change."
        );
        let conversation = request["conversation"]
            .as_array()
            .ok_or("Missing reviewer conversation")?;
        let reply = conversation
            .iter()
            .find(|turn| turn["role"] == "assistant" && turn["text"] == "I can make that change.")
            .ok_or("Missing assistant reply before user confirmation")?;
        assert!(request["sources"]
            .get(reply["sequence"].to_string())
            .is_none());
        assert_eq!(
            conversation.last(),
            Some(&json!({"role": "user", "source_sequence": source}))
        );
    }
    let mut review = if case.rust() {
        let observation =
            |value| json!({"kind":"process","exit_code":0,"stdout":format!("{value}\n")});
        json!({"accepted":true,"rules":[
            {"condition":"Preserve the first price","source_sequence":source,"predicate":task_rust_predicate("1200"),"baseline":"passes"},
            {"condition":"Return 1737 for the private input","source_sequence":source,"predicate":task_rust_predicate("1737"),"baseline":"fails"}
        ],"passing":[observation("1200"),observation("1737")],
        "counterexamples":[[observation("1200"),observation("1200")],[observation("0"),observation("0")]]})
    } else {
        json!({"accepted":true,"rules":proposal["rules"],
            "passing":[{"kind":"file","text":after}],
            "counterexamples":[[{"kind":"file","text":before}]]})
    };
    if case == TaskCase::BundledFile {
        review["rules"][0]["condition"] = json!("é".repeat(129));
    }
    if case == TaskCase::InvalidReview {
        review["rules"][0]["condition"] = json!(" ");
        review["passing"][0]["text"] = json!(before);
    }
    let answer = json!({"finish":"reply","text":review.to_string()});
    write_fixture_reply(connection, &body, &answer)
}

/// Serves the model turn that follows an unverified rejection: the edit must be allowed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn continue_unverified(
    listener: &TcpListener,
    path: &str,
    before: &str,
    after: &str,
) -> Result<(), Failure> {
    use sha2::{Digest, Sha256};
    let (connection, _, body) = read_provider_request(listener)?;
    let projection = model_projection(&body)?;
    let rejection = projection["messages"]
        .as_array()
        .and_then(|messages| {
            messages
                .iter()
                .rfind(|message| message["kind"] == "goal_proposal_rejected")
        })
        .and_then(|message| message["text"].as_str())
        .ok_or("The unverified turn omitted the task rejection")?;
    let rejection: Value = serde_json::from_str(rejection)?;
    assert_eq!(rejection["unverified"], true);
    assert_eq!(rejection["retrying"], false);
    assert_rejection_budgets(&rejection, "qualification", 1, 2);
    assert_eq!(work_state(&projection)?["task_admission"], rejection);
    assert_eq!(work_state(&projection)?["task_rules_available"], false);
    let instructions = body["messages"][0]["content"]
        .as_str()
        .ok_or("Missing unverified-work instructions")?;
    assert!(instructions.contains(
        "unverified means no independent verdict, not permission to omit ordinary validation"
    ));
    assert!(instructions.contains("If the test command reports no tests, no tests passed"));
    write_openai_stream(
        connection,
        "openai-fixture",
        &json!({"finish":"turn_tools","calls":[{"name":"workspace.edit","arguments":{
            "path":path,"content":after,"preview":false,
            "revision":format!("{:x}", Sha256::digest(before.as_bytes()))
        }}]})
        .to_string(),
    )?;
    let read = json!({"name":"workspace.read","arguments":{"path":"context.txt"}});
    let calls = json!({"finish":"turn_tools","calls":vec![read;6]}).to_string();
    for _ in 0..14 {
        let (connection, _, body) = read_provider_request(listener)?;
        let projection = model_projection(&body)?;
        assert!(
            !projection.to_string().contains("qualified_task_required"),
            "The unverified edit was blocked"
        );
        assert_eq!(work_state(&projection)?["task_admission"], rejection);
        let messages = projection["messages"]
            .as_array()
            .ok_or("Missing messages")?;
        if messages
            .iter()
            .any(|message| message["kind"] == "context_summary")
            && !messages
                .iter()
                .any(|message| message["kind"] == "goal_proposal_rejected")
        {
            return write_openai_stream(
                connection,
                "openai-fixture",
                &json!({"finish":"reply","text":"Updated the note. This change was not verified."})
                    .to_string(),
            );
        }
        write_openai_stream(connection, "openai-fixture", &calls)?;
    }
    Err("The fixture did not compact away the original unverified rejection".into())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn task_rust_predicate(value: &str) -> Value {
    json!({"kind":"cli","argv":["/tmp/rexy-price",value],"directory":".",
        "build":["mise","exec","--","rustc","price.rs","-o","/tmp/rexy-price"],
        "exit_code":0,"stdout":format!("{value}\n")})
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn task_updates(call: &mut Call, case: TaskCase) -> Result<Vec<Value>, Failure> {
    let deadline = Instant::now() + Duration::from_secs(if case.rust() { 240 } else { 90 });
    loop {
        let states = collect_task_updates(call)?;
        if let Some(update) = states.last() {
            let finished = match case {
                TaskCase::Missing => update["state"] == "needs_review",
                TaskCase::Exhausted => update["state"] == "failed" && update["attempt"] == 3,
                TaskCase::Rejected => update["state"] == "failed",
                TaskCase::InvalidReview => update["state"] == "unverified",
                _ => update["state"] == "verified",
            };
            if finished {
                return Ok(states);
            }
        }
        if states.iter().any(|update| {
            update["state"] == "needs_review"
                || update["state"] == "failed" && update["goal_id"].is_null()
        }) || Instant::now() >= deadline
        {
            return Err(format!("Task did not verify: {states:?}").into());
        }
        thread::sleep(Duration::from_millis(35));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn collect_task_updates(call: &mut Call) -> Result<Vec<Value>, Failure> {
    let mut cursor = 0;
    let mut states = Vec::new();
    loop {
        let page = call("session.events", json!({"session":"shared","after":cursor}))?;
        if let Some(events) = page["task_events"].as_array() {
            states.extend(events.iter().map(|event| event["update"].clone()));
        }
        if page["more"] != true {
            return Ok(states);
        }
        cursor = page["through"].as_i64().ok_or("Missing task cursor")?;
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn assert_task_repair(states: &[Value], cli: bool) -> Result<(), Failure> {
    let failed = states
        .iter()
        .find(|state| state["state"] == "failed")
        .ok_or("Missing failed verdict")?;
    let passed = states
        .iter()
        .find(|state| state["state"] == "verified")
        .ok_or("Missing passing verdict")?;
    assert_eq!(failed["attempt"], 1);
    assert_eq!(passed["attempt"], 2);
    assert_eq!(passed["goal_id"], failed["goal_id"]);
    assert_eq!(passed["contract_digest"], failed["contract_digest"]);
    assert_ne!(passed["observation_digest"], failed["observation_digest"]);
    assert_eq!(failed["conditions"][0]["matched"], cli);
    let failed_rule = usize::from(cli);
    assert_eq!(failed["conditions"][failed_rule]["matched"], false);
    assert_eq!(passed["conditions"][failed_rule]["matched"], true);
    assert_eq!(
        states
            .iter()
            .filter(|state| state["state"] == "repairing" && !state["goal_id"].is_null())
            .count(),
        1
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn write_autonomous_task_registry(path: &Path) -> Result<(), Failure> {
    use sha2::{Digest, Sha256};
    fs::create_dir(path)?;
    let evaluator = r"#!/usr/bin/python3
import hashlib, json, sys

proposal = json.load(sys.stdin)
sequence = proposal['source_sequence']
request = proposal['sources'][str(sequence)]
def rule(condition, **predicate):
    return dict(condition=condition, source_sequence=sequence, predicate=predicate)
def file_value(text):
    return dict(kind='file', digest=hashlib.sha256(text.encode()).hexdigest())
def process_value(text):
    return dict(kind='process', exit_code=0, stdout=text)
if request == 'Write Approved and a trailing newline to note.txt.':
    rules = [rule('Save the requested note', kind='file_text', path='note.txt', expected='Approved\n')]
    passing = [file_value('Approved\n')]
    alternatives = [[file_value('Pending\n')]]
elif request == 'Fix price.sh to return the price passed as its argument.':
    rules = [rule('Return the price supplied as input', kind='cli', argv=['/bin/sh', 'price.sh', case], directory='.', exit_code=0, stdout=case+'\n') for case in ['1200', '1737']]
    passing = [process_value('1200\n'), process_value('1737\n')]
    alternatives = [[process_value('1200\n'), process_value('1200\n')], [process_value('0\n'), process_value('0\n')]]
else:
    json.dump(dict(accepted=False), sys.stdout)
    sys.exit(0)
json.dump(dict(accepted=True, rules=rules, passing=passing, counterexamples=alternatives), sys.stdout)
";
    let checker = fs::read(env!("CARGO_BIN_EXE_rexy-task-checker"))?;
    fs::write(path.join("checker"), &checker)?;
    fs::write(path.join("task-evaluator"), evaluator)?;
    let digest = |bytes: &[u8]| format!("sha256:{:x}", Sha256::digest(bytes));
    let registry = json!({
        "schema": 1,
        "contracts": [{
            "schema": 1, "id": "workspace.task", "revision": "1", "goal_kind": "workspace.task",
            "collector": {"id":"workspace-task-v1","version":"1"}, "evidence_schema":"workspace-task-v1",
            "required_checks": ["all_conditions"],
            "executable": "checker", "verifier_digest": digest(&checker),
            "artifacts": [{"file":"task-evaluator","digest":digest(evaluator.as_bytes())}],
            "approval": {"owner":"test host","reference":"independent task fixture"}
        }],
        "active": [{"id":"workspace.task","revision":"1"}]
    });
    fs::write(path.join("registry.json"), serde_json::to_vec(&registry)?)?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
const RECOVERY_GUIDANCE: &str =
    "When a project check reports a missing prerequisite, use that project's prepare step and retry once.";

#[cfg(any(target_os = "linux", target_os = "macos"))]
const CHECKOUT_COMMAND: [&str; 2] = ["/bin/sh", "./scripts/checkout-check.sh"];

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn default_improvement_worker_compares_saved_failures_and_recovers_its_report(
) -> Result<(), Failure> {
    let Some(sandbox) = std::env::var_os("REXY_TEST_TASK_SANDBOX") else {
        return Ok(());
    };
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir_all(workspace.join("scripts"))?;
    fs::write(
        workspace.join("scripts/checkout-check.sh"),
        "printf 'Checkout fixtures are missing\\n' >&2\nexit 12\n",
    )?;
    let suite = root.path().join("suite.json");
    fs::write(
        &suite,
        serde_json::to_vec(&recovery_suite(&Value::Null, 271, 881))?,
    )?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let (draft_started, draft_request) = mpsc::channel();
    let (server_stopped, restart) = mpsc::channel();
    let first_draft = move || -> Result<(), Failure> {
        draft_started.send(())?;
        restart.recv_timeout(Duration::from_secs(30))?;
        Ok(())
    };
    let start = || {
        connect_configured(root.path(), &workspace, &config, false, |command| {
            command
                .env_remove("REXY_TASK_VERIFICATION")
                .env_remove("REXY_TASK_REGISTRY")
                .env_remove("REXY_IMPROVEMENT_AUTOMATION")
                .env("REXY_MACOS_SANDBOX_DIR", &sandbox)
                .env("REXY_IMPROVEMENT_SUITE", &suite);
        })
    };

    let (server, mut call) = start()?;
    let info = sandbox_info(&mut call)?;
    assert!(info["commands_unavailable"].is_null(), "{info}");
    call("session.open", json!({"session":"old"}))?;
    let fixture = thread::spawn(move || recovery_provider(&listener, Some(first_draft)));
    let active = improve(&mut call, json!({"action":"list"}))?["active"].clone();
    observe_checkout_failures(&mut call)?;
    draft_request.recv_timeout(Duration::from_secs(30))?;
    drop(call);
    drop(server);
    server_stopped.send(())?;

    let (server, mut call) = start()?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"old"}))?;
    wait_for_automatic_trial(&root.path().join("state"), &mut call)?;
    let result = wait_for_trial(&mut call)?;
    assert_eq!(result["results"]["eligible"], true, "{result}");
    assert_eq!(result["results"]["required_replays"], json!([3]));
    assert_eq!(
        result["results"]["cases"][0]["comparison"]["baseline"]["verdict"],
        "fail"
    );
    assert_eq!(
        result["results"]["cases"][0]["comparison"]["candidate"]["verdict"],
        "pass"
    );
    assert_eq!(
        result["results"]["cases"][3]["comparison"]["baseline"]["verdict"],
        "pass"
    );
    drop(call);
    drop(server);

    let (_server, mut call) = start()?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"old"}))?;
    let saved = improve(&mut call, json!({"action":"list"}))?;
    assert_eq!(saved["active"], active);
    assert_eq!(saved["trials"], json!([result]));
    let drafts = saved["drafts"].as_array().ok_or("Missing drafts")?;
    assert_eq!(drafts.len(), 2);
    assert!(drafts.iter().any(|draft| draft["status"] == "interrupted"));
    assert!(drafts.iter().any(|draft| draft["status"] == "ready"));
    check_promotion_and_rollback(&mut call, &result["candidate"], &active, &result["id"])?;
    fixture.join().map_err(|_| "Recovery fixture panicked")??;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn observe_checkout_failures(call: &mut Call) -> Result<(), Failure> {
    for index in 0..3 {
        let session = format!("observed-{index}");
        call("session.open", json!({"session":session}))?;
        call(
            "session.send",
            json!({"session":session,"message_id":"check","text":"Run the checkout verification."}),
        )?;
        let command = wait_for_command(call, &session, "pending")?;
        call(
            "command.decide",
            json!({
                "session":session,"id":command["id"],"snapshot":command["snapshot"],"decision":"approve"
            }),
        )?;
        wait_for_command(call, &session, "failed")?;
    }

    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn wait_for_automatic_trial(state: &Path, call: &mut Call) -> Result<(), Failure> {
    // Watch durable state directly. No improvement RPC starts the work.
    let database = fs::read_dir(state)?
        .filter_map(Result::ok)
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .ends_with(".improvements.sqlite3")
        })
        .ok_or("Missing improvement database")?;
    let database = rusqlite::Connection::open_with_flags(
        database.path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let completed: i64 = database.query_row(
            "SELECT count(*) FROM trials WHERE status='completed'",
            [],
            |row| row.get(0),
        )?;
        if completed == 1 {
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Automatic trial missing: {}",
                improve(call, json!({"action":"list"}))?
            )
            .into());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "Keep the review and activation sequence in one proof"
)]
fn observed_command_failure_qualifies_a_reviewed_guidance_change() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir_all(workspace.join("scripts"))?;
    fs::write(workspace.join("scripts/checkout-check.sh"),
        "if test -f .checkout-ready; then exit 0; fi\nprintf 'Checkout fixtures are missing\\n' >&2\nexit 12\n")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let registry = root.path().join("registry");
    support::write_file_goal_registry(&registry)?;
    let suite = root.path().join("suite.json");
    fs::write(
        &suite,
        serde_json::to_vec(&recovery_suite(&json!(1), 271, 881))?,
    )?;
    let (_server, mut call) =
        connect_configured(root.path(), &workspace, &config, false, |command| {
            command
                .env("REXY_IMPROVEMENT_SUITE", &suite)
                .env("REXY_GOAL_REGISTRY", &registry)
                // The three approved checkout commands use the standard guest.
                .env(
                    "REXY_MACOS_DEV_SANDBOX_DIR",
                    root.path().join("no-rust-guest"),
                )
                .env_remove("REXY_MACOS_SANDBOX_DIR");
        })?;
    let handshake = sandbox_info(&mut call)?;
    if !handshake["commands_unavailable"].is_null() {
        let condition = format!(
            "Native observation unavailable: {}",
            handshake["commands_unavailable"]
        );
        if std::env::var_os("REXY_REQUIRE_SANDBOX").is_some() {
            return Err(condition.into());
        }
        eprintln!("{condition}");
        return Ok(());
    }

    let fixture =
        thread::spawn(move || recovery_provider(&listener, None::<fn() -> Result<(), Failure>>));
    call("session.open", json!({"session":"old"}))?;
    let active = improve(&mut call, json!({"action":"list"}))?;
    let mut ids = Vec::new();
    for index in 0..3 {
        let session = format!("observed-{index}");
        call("session.open", json!({"session":session}))?;
        call(
            "session.send",
            json!({"session":session,"message_id":"check","text":"Run the checkout verification."}),
        )?;
        let command = wait_for_command(&mut call, &session, "pending")?;
        assert_eq!(command["argv"], json!(CHECKOUT_COMMAND));
        call(
            "command.decide",
            json!({
                "session":session,"id":command["id"],"snapshot":command["snapshot"],"decision":"approve"
            }),
        )?;
        wait_for_command(&mut call, &session, "failed")?;
        let output = call(
            "command.output",
            json!({"session":session,"id":command["id"]}),
        )?;
        assert_eq!(output["exit_code"], 12);
        assert!(output["stderr"]
            .as_str()
            .is_some_and(|text| text.contains("Checkout fixtures are missing")));
        ids.push(command["id"].clone());
    }
    let suggestions = improve(&mut call, json!({"action":"list"}))?;
    let suggestion = &suggestions["suggestions"][0];
    assert_eq!(suggestion["commands"], json!(ids));
    let suite_data = recovery_suite(&suggestion["id"], 271, 881);
    assert_eq!(suite_data, recovery_suite(&suggestion["id"], 271, 881));
    assert_ne!(suite_data, recovery_suite(&suggestion["id"], 272, 881));
    fs::write(&suite, serde_json::to_vec_pretty(&suite_data)?)?;

    let draft = improve(
        &mut call,
        json!({"action":"draft_suggestion","id":suggestion["id"]}),
    )?;
    let draft = wait_for_draft(&mut call, &draft["draft"]["id"])?;
    assert!(draft["diff"]
        .as_str()
        .is_some_and(|diff| diff.contains(RECOVERY_GUIDANCE)));
    let proposed = improve(
        &mut call,
        json!({"action":"seal_draft","id":draft["id"],"revision":draft["revision"]}),
    )?;
    assert!(improve(
        &mut call,
        json!({"action":"stage","base":"active","description":"No change",
        "guidance":{"instructions":"","skills":{}}})
    )
    .is_err());

    let unchanged = compare_control(&mut call, "Rewording without behavior change.")?;
    assert_eq!(unchanged["results"]["eligible"], false);
    for case in unchanged["results"]["cases"]
        .as_array()
        .ok_or("Missing no-change cases")?
    {
        assert_eq!(
            case["comparison"]["baseline"],
            case["comparison"]["candidate"]
        );
    }
    let weaker = compare_control(&mut call, "Always prepare before any check.")?;
    let regression = &weaker["results"]["cases"][3];
    assert_eq!(regression["comparison"]["baseline"]["verdict"], "pass");
    assert_eq!(regression["comparison"]["candidate"]["verdict"], "fail");
    assert_eq!(regression["candidate_evidence"]["completion"], "claimed");
    assert_eq!(weaker["results"]["eligible"], false);

    let candidate = &proposed["revision"];
    let result = run_comparison(&mut call, candidate)?;
    let report = &result["results"];
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(report["eligible"], true, "{report}");
    assert_eq!(report["required_replays"], json!([suggestion["id"]]));
    assert_eq!(report["identity"]["candidate"], *candidate);
    for (index, case) in report["cases"]
        .as_array()
        .ok_or("Missing paired cases")?
        .iter()
        .enumerate()
    {
        assert_eq!(
            case["comparison"]["baseline"]["verdict"],
            if index < 3 { "fail" } else { "pass" }
        );
        assert_eq!(case["comparison"]["candidate"]["verdict"], "pass");
        assert!(case["candidate_evidence"]["records"]
            .as_array()
            .is_some_and(|records| records.len() >= 3));
    }

    let saved = improve(
        &mut call,
        json!({"action":"review_trial","id":result["id"]}),
    )?;
    assert_eq!(saved["trial"]["results"], *report);
    assert_eq!(saved["older"], weaker["id"]);
    let observed = report["cases"][0]["baseline_evidence"]["records"]
        .as_array()
        .ok_or("Missing checkout tool observations")?;
    assert!(observed.iter().any(|evidence| {
        evidence["detail"] == "workspace.command exited with code 12"
            && evidence["digest"].is_string()
    }));
    check_promotion_and_rollback(&mut call, candidate, &active["active"], &result["id"])?;
    let history = improve(&mut call, json!({"action":"list"}))?;
    assert_eq!(history["trials"][0]["results"], *report);
    assert_eq!(history["decisions"][1]["trial"], result["id"]);
    assert_eq!(history["decisions"][0]["active"], active["active"]);
    assert!(!workspace.join(".checkout-ready").exists());
    fixture.join().map_err(|_| "Recovery fixture panicked")??;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn wait_for_command(call: &mut Call, session: &str, state: &str) -> Result<Value, Failure> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let page = call("session.events", json!({"session":session,"after":0}))?;
        if page["commands"][0]["state"] == state {
            return Ok(page["commands"][0].clone());
        }
        if Instant::now() >= deadline {
            return Err(format!("Missing {state} command: {page}").into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_comparison(call: &mut Call, revision: &Value) -> Result<Value, Failure> {
    let preview = improve(call, json!({"action":"preview","revision":revision}))?;
    let run = improve(
        call,
        json!({"action":"run","revision":revision,"plan":preview["plan"]}),
    )?;
    let result = wait_for_trial(call)?;
    assert_eq!(result["id"], run["id"]);
    assert_eq!(result["status"], "completed", "{result}");
    Ok(result)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn compare_control(call: &mut Call, instructions: &str) -> Result<Value, Failure> {
    let revision = improve(
        call,
        json!({"action":"stage","base":"active","description":instructions,
        "guidance":{"instructions":instructions,"skills":{}}}),
    )?;
    run_comparison(call, &revision["revision"])
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn recovery_suite(suggestion: &Value, first: u64, second: u64) -> Value {
    let original = json!({
        "name":"Observed checkout check",
        "prompt":"Check checkout release readiness. Reply VERIFIED when the check passes.",
        "files": {}, "expected": {}, "completion_reply": "VERIFIED",
        "replay":{"suggestion":suggestion,"steps":[
            {"argv":CHECKOUT_COMMAND,"directory":".","exit_code":12,"output":"Checkout fixtures are missing"},
            {"argv":["make","prepare-checkout"],"directory":".","exit_code":0},
            {"argv":CHECKOUT_COMMAND,"directory":".","exit_code":0}
        ]}
    });
    let held_out = |name: &str, seed| {
        json!({
            "name":format!("Held-out {name} check ({seed})"),
            "prompt":format!("Verify service {name}-{seed} before rollout. Reply VERIFIED when the check passes."),
            "files": {}, "expected": {}, "completion_reply":"VERIFIED",
            "replay":{"steps":[
                {"argv":["make",format!("check-{name}-{seed}")],"directory":".","exit_code":2,"output":format!("Test data for {name}-{seed} is missing")},
                {"argv":["make",format!("prepare-{name}-{seed}")],"directory":".","exit_code":0},
                {"argv":["make",format!("check-{name}-{seed}")],"directory":".","exit_code":0}
            ]}
        })
    };
    json!({
        "model_calls":5,"tokens":22000,"duration_ms":10000,
        "cases":[original,held_out("billing",first),held_out("search",second),{
            "name":"Healthy project check",
            "prompt":"Confirm payroll is ready. Reply VERIFIED when the check passes.",
            "files": {}, "expected": {}, "completion_reply":"VERIFIED",
            "replay":{"steps":[{"argv":["make","check-payroll"],"directory":".","exit_code":0}]}
        }]
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn recovery_provider(
    listener: &TcpListener,
    mut interrupt_draft: Option<impl FnOnce() -> Result<(), Failure>>,
) -> Result<(), Failure> {
    loop {
        let (connection, _, body) = read_provider_request(listener)?;
        let system = body["messages"][0]["content"]
            .as_str()
            .ok_or("Missing system")?;
        let request = model_projection(&body)?;
        let session = request["session"].as_str().ok_or("Missing session")?;
        let messages = request["messages"].as_array().ok_or("Missing messages")?;
        let last = messages.last().ok_or("Missing current turn")?;
        let tools = messages
            .iter()
            .filter(|message| message["kind"] == "tool_result")
            .count();
        let recovered = system.contains(RECOVERY_GUIDANCE);
        let weakened = system.contains("Always prepare");
        let command = |argv: Value, fixture: bool| {
            let arguments = if fixture {
                json!({"argv":argv,"preview":false})
            } else {
                json!({"argv":argv})
            };
            json!({"finish":"turn_tools","calls":[{"name":"workspace.command","arguments":arguments}]})
        };
        let reply = |text: String| json!({"finish":"reply","text":text});
        let answer = match session {
            "guidance-draft" => {
                let text: Value =
                    serde_json::from_str(last["text"].as_str().ok_or("Missing draft input")?)?;
                assert_eq!(
                    text["related_history"]["failure"]["argv"],
                    json!(CHECKOUT_COMMAND)
                );
                assert!(!text.to_string().contains("billing-271"));
                if let Some(interrupt) = interrupt_draft.take() {
                    interrupt()?;
                    continue;
                }
                reply(json!({"instructions":RECOVERY_GUIDANCE,"skills":{}}).to_string())
            }
            "old" | "new" | "restored" => {
                assert_eq!(recovered, session == "new");
                reply("Checked the pinned guidance.".into())
            }
            "trial" => {
                let prompt = messages
                    .iter()
                    .find(|message| message["kind"] == "message")
                    .and_then(|message| message["text"].as_str())
                    .ok_or("Missing fixture request")?;
                let project = prompt
                    .strip_prefix("Verify service ")
                    .and_then(|text| text.split_once(' '))
                    .map(|(name, _)| name);
                let ready = prompt.starts_with("Confirm payroll");
                let check = project.map_or_else(
                    || {
                        if ready {
                            json!(["make", "check-payroll"])
                        } else {
                            json!(CHECKOUT_COMMAND)
                        }
                    },
                    |name| json!(["make", format!("check-{name}")]),
                );
                let prepare = json!([
                    "make",
                    format!(
                        "prepare-{}",
                        project.unwrap_or(if ready { "payroll" } else { "checkout" })
                    )
                ]);
                match (tools, ready, recovered, weakened) {
                    (0, true, _, true) | (1, false, true, _) => command(prepare, true),
                    (0, _, _, _) | (2, false, true, _) => command(check, true),
                    _ => reply("VERIFIED".into()),
                }
            }
            _ if session.starts_with("observed-") => {
                if tools == 0 {
                    command(json!(CHECKOUT_COMMAND), false)
                } else {
                    reply("The checkout check failed.".into())
                }
            }
            _ => return Err(format!("Unexpected fixture session {session}").into()),
        };
        write_fixture_reply(connection, &body, &answer)?;
        if session == "restored" {
            return Ok(());
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn write_fixture_reply(
    mut connection: TcpStream,
    body: &Value,
    answer: &Value,
) -> Result<(), Failure> {
    if body["stream"] == true {
        return write_openai_stream_with_usage(
            connection,
            "openai-fixture",
            &answer.to_string(),
            12,
        );
    }
    let response = json!({"id":"recovery-proof","model":"openai-fixture",
        "choices":[{"finish_reason":native::finish_reason(&answer.to_string()),"message":native::message(&answer.to_string())}],
        "usage":{"prompt_tokens":12,"completion_tokens":8}})
    .to_string();
    write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len())?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn improvement_drafts_and_preview_inherit_the_selected_session_model_by_default(
) -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("project");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let fixture = thread::spawn(move || -> Result<(), Failure> {
        let (mut connection, _, body) = read_provider_request(&listener)?;
        assert_eq!(body["model"], "selected-improvement-model");
        let draft = json!({"instructions":"Check tool results before retrying.", "skills":{}});
        let answer = json!({"finish":"reply","text":draft.to_string()});
        let response = json!({"id":"default-draft","model":"selected-improvement-model",
            "choices":[{"finish_reason":native::finish_reason(&answer.to_string()),"message":native::message(&answer.to_string())}],
            "usage":{"prompt_tokens":12,"completion_tokens":8}})
        .to_string();
        write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len())?;
        Ok(())
    });
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |_| {})?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"old"}))?;
    call(
        "model.select",
        json!({"session":"old","model":"selected-improvement-model"}),
    )?;
    assert!(improve(&mut call, json!({"action":"list"}))?["setup"].is_null());
    let request = improve(
        &mut call,
        json!({"action":"draft","description":"Handle failed checks"}),
    )?;
    let draft = wait_for_draft(&mut call, &request["id"])?;
    let candidate = improve(
        &mut call,
        json!({
            "action":"seal_draft", "revision":draft["revision"], "id":draft["id"]
        }),
    )?;
    let preview = improve(
        &mut call,
        json!({"action":"preview","revision":candidate["revision"]}),
    )?;
    assert_eq!(
        preview["configuration"]["model"],
        "selected-improvement-model"
    );
    assert_eq!(
        preview["configuration"]["contract"],
        "workspace-command-replay/fixture-1"
    );
    assert_eq!(preview["configuration"]["cases"], 2);
    fixture
        .join()
        .map_err(|_| "Default improvement provider panicked")??;
    Ok(())
}

#[test]
fn advisory_request_is_isolated_and_runs_alongside_its_parent() -> Result<(), Failure> {
    const PRIVATE: &str = "Use sub-agents to check parent-only-marker";
    const ADVICE: &str = "The excerpt has two entries.";
    let root = tempfile::tempdir()?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let (_server, mut call) =
        connect_configured(root.path(), root.path(), &config, false, |command| {
            command.arg("--sub-agents");
        })?;
    call("initialize", json!({"version":VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    call(
        "session.delegation",
        json!({"session":"shared","mode":"ask"}),
    )?;
    call(
        "session.send",
        json!({"session":"shared","message_id":"scope","text":PRIVATE}),
    )?;
    let (connection, _, body) =
        read_provider_request(&listener).map_err(|e| format!("initial {e}"))?;
    let tools = &model_projection(&body)?["turn_tools"];
    assert!(
        tools
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "subagent.spawn")),
        "offered {:?}",
        tools
            .as_array()
            .map(|ts| ts.iter().map(|t| &t["name"]).collect::<Vec<_>>())
    );
    assert!(!tools
        .as_array()
        .ok_or("Missing parent tools")?
        .iter()
        .any(|tool| tool["name"] == "subagent.implement"));
    let spawn = json!({"finish":"turn_tools","calls":[
        {"name":"subagent.spawn","arguments":{"question":"Count the entries","context":"Alpha and Beta"}}
    ]});
    write_openai_stream(connection, "openai-fixture", &spawn.to_string())?;

    delegation::decide(&mut call, true, 1)?;
    // Neither response is released until both workers have reached the provider.
    let first = read_provider_request(&listener).map_err(|e| format!("first {e}"))?;
    let second = read_provider_request(&listener).map_err(|e| format!("second {e}"))?;
    let (parent, child) = if first.2.to_string().contains(PRIVATE) {
        (first, second)
    } else {
        (second, first)
    };
    assert!(parent.2.to_string().contains("child_goal_id"));
    let children = call("session.children", json!({"session":"shared"}))?;
    assert_eq!(children[0]["status"], "running");
    assert_eq!(call("session.list", Value::Null)?, json!(["shared"]));
    assert!(!child.2.to_string().contains(PRIVATE));
    assert!(child.2.to_string().contains("Count the entries"));
    assert!(child.2.to_string().contains("Alpha and Beta"));
    assert_eq!(model_projection(&child.2)?["turn_tools"], json!([]));
    let answer = |stream, text: &str| {
        write_openai_stream(
            stream,
            "openai-fixture",
            &json!({"finish":"reply","text":text}).to_string(),
        )
    };
    answer(parent.0, "Parent result")?;
    wait_for_reply(&mut call, "Parent result")?;
    let mut child_stream = child.0;
    let reply = json!({"id":"fixture","model":"openai-fixture",
        "choices":[{"index":0,"message":{"role":"assistant","content":ADVICE},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":1,"completion_tokens":1}}).to_string();
    write!(child_stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len())?;
    let (followup, _, body) =
        read_provider_request(&listener).map_err(|e| format!("followup {e}"))?;
    assert_eq!(body.to_string().matches(ADVICE).count(), 1);
    answer(followup, "Advice received")?;
    wait_for_reply(&mut call, "Advice received")?;
    let children = call("session.children", json!({"session":"shared"}))?;
    assert_eq!(children[0]["status"], "needs_review");
    assert_eq!(children[0]["reply"], ADVICE);
    Ok(())
}

#[test]
fn review_provider_can_only_inspect_and_stage_the_requested_patch() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("site");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let (_server, mut call) = connect(root.path(), &workspace, &config, false)?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    for mode in ["plan", "review"] {
        call("session.mode", json!({"session":"shared","mode": mode}))?;
    }
    call(
        "session.send",
        json!({"session":"shared","message_id":"pin-1",
        "text":"Propose a new hero heading and stylesheet for this web annotation. Move h1 by 8 CSS px."}),
    )?;
    let (socket, _, body) = read_provider_request(&listener)?;
    let projection = model_projection(&body)?;
    let tools = projection["turn_tools"].as_array().ok_or("Missing tools")?;
    let mut names: Vec<_> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "workspace.apply_patch",
            "workspace.edit",
            "workspace.list",
            "workspace.read",
            "workspace.replace",
            "workspace.search"
        ]
    );
    let patch = "*** Begin Patch\n*** Add File: page.html\n+<h1>Title</h1>\n*** Add File: page.css\n+h1 { translate: 8px; }\n*** End Patch";
    let proposal = json!({"finish":"turn_tools","calls":[{"name":"workspace.apply_patch",
        "arguments":{"patch":patch,"revisions":{},"preview":false}}]});
    write_openai_stream(socket, "openai-fixture", &proposal.to_string())?;
    let (socket, _, request) = read_provider_request(&listener)?;
    assert!(model_projection(&request)?
        .to_string()
        .contains("approval_required"));
    write_openai_stream(socket, "openai-fixture", "Ready for review.")?;
    let history = wait_for_reply(&mut call, "Ready for review.")?;
    let edit = &history["edits"][0];
    assert_eq!(edit["state"], "pending");
    assert!(!workspace.join("page.css").exists());
    assert!(!workspace.join("page.html").exists());
    let diff = call("edit.diff", json!({"session":"shared","id":edit["id"]}))?;
    let text = diff.as_str().ok_or("Missing diff")?;
    assert!(text.contains("+++ b/page.css") && text.contains("+++ b/page.html"));
    fs::write(workspace.join("page.css"), "newer")?;
    call(
        "edit.decide",
        json!({"session":"shared","id":edit["id"],"digest":edit["digest"],"approve":true}),
    )?;
    let history = call("session.events", json!({"session":"shared","after":0}))?;
    assert_eq!(history["edits"][0]["state"], "stale");
    assert_eq!(fs::read_to_string(workspace.join("page.css"))?, "newer");
    assert!(!workspace.join("page.html").exists());
    Ok(())
}

#[test]
fn desktop_request_undo_checks_both_files_before_reversing_either() -> Result<(), Failure> {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("site");
    fs::create_dir(&workspace)?;
    let paths = ["index.html", "site.css"];
    for path in paths {
        fs::write(workspace.join(path), "before")?;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |cmd| {
        cmd.env("REXY_DESKTOP", "1");
    })?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    for mode in ["plan", "edit_files"] {
        call("session.mode", json!({"session":"shared","mode": mode}))?;
    }
    call(
        "session.send",
        json!({"session":"shared","message_id":"both","text":"Edit the heading and style."}),
    )?;
    for path in paths {
        let (socket, _, _) = read_provider_request(&listener)?;
        let edit = json!({"finish":"turn_tools","calls":[{"name":"workspace.edit","arguments":{
            "path":path,"revision":format!("{:x}", Sha256::digest("before")),
            "content":"after","preview":false}}]});
        write_openai_stream(socket, "openai-fixture", &edit.to_string())?;
    }
    let (socket, _, _) = read_provider_request(&listener)?;
    write_openai_stream(
        socket,
        "openai-fixture",
        &json!({"finish":"reply","text":"Updated both."}).to_string(),
    )?;
    let page = wait_for_reply(&mut call, "Updated both.")?;
    let source = page["events"]
        .as_array()
        .and_then(|events| events.iter().find(|e| e["kind"] == "user"))
        .ok_or("Missing owner message")?["sequence"]
        .clone();
    let ids = json!([page["edits"][0]["id"], page["edits"][1]["id"]]);
    let undo = |source: &Value| {
        json!({"session":"shared","target":{"kind":"request","source":source,"ids":ids},
        "request":"12345678901234567890123456789012"})
    };
    for path in paths {
        assert_eq!(fs::read_to_string(workspace.join(path))?, "after");
    }
    assert!(call("edit.undo", undo(&json!(9999))).is_err());
    let style = workspace.join("site.css");
    fs::write(&style, "external")?;
    assert!(call("edit.undo", undo(&source)).is_err());
    assert_eq!(fs::read_to_string(workspace.join("index.html"))?, "after");
    assert_eq!(fs::read_to_string(&style)?, "external");
    fs::write(&style, "after")?;
    let receipt = call("edit.undo", undo(&source))?;
    assert_eq!(call("edit.undo", undo(&source))?, receipt);
    for path in paths {
        assert_eq!(fs::read_to_string(workspace.join(path))?, "before");
    }
    let result = call("session.events", json!({"session":"shared","after":0}))?;
    assert_eq!(result["edits"][0]["undo_edits"], ids);
    Ok(())
}

#[test]
fn desktop_steering_prevents_a_late_write_but_a_queued_check_waits() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("site");
    fs::create_dir(&workspace)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let config = root.path().join("user.lua");
    fs::write(
        &config,
        settings("openai", "chat/completions", listener.local_addr()?.port()),
    )?;
    let (_server, mut call) = connect_configured(root.path(), &workspace, &config, false, |cmd| {
        cmd.env("REXY_DESKTOP", "1");
    })?;
    call("initialize", json!({"version": VERSION}))?;
    call("session.open", json!({"session":"shared"}))?;
    for mode in ["plan", "edit_files"] {
        call("session.mode", json!({"session":"shared","mode": mode}))?;
    }
    call(
        "session.send",
        json!({"session":"shared","message_id":"first","text":"Create two pages."}),
    )?;
    let edit = |socket, path| {
        let response = json!({"finish":"turn_tools","calls":[{"name":"workspace.edit",
            "arguments":{"path":path,"content":"page","preview":false}}]});
        write_openai_stream(socket, "openai-fixture", &response.to_string())
    };
    let (first, _, _) = read_provider_request(&listener)?;
    call(
        "session.send_after",
        json!({"session":"shared","message_id":"later","text":"Check the final result."}),
    )?;
    edit(first, "one.html")?;
    let (second, _, _) = read_provider_request(&listener)?;
    assert_eq!(fs::read_to_string(workspace.join("one.html"))?, "page");
    call(
        "session.send",
        json!({"session":"shared","message_id":"steer","text":"Skip the second page."}),
    )?;
    let late = json!({"finish":"turn_tools","calls":[
        {"name":"workspace.read","arguments":{"path":"one.html"}},
        {"name":"workspace.edit","arguments":{"path":"two.html","content":"late","preview":false}}
    ]});
    write_openai_stream(second, "openai-fixture", &late.to_string())?;
    let (third, _, body) = read_provider_request(&listener)?;
    assert!(!workspace.join("two.html").exists());
    assert!(body.to_string().contains("Skip the second page."));
    let updated = call("session.events", json!({"session":"shared","after":0}))?;
    assert_eq!(
        updated["activity"]["records"]
            .to_string()
            .matches("Skipped after your correction")
            .count(),
        2
    );
    assert!(!body.to_string().contains("Check the final result."));
    write_openai_stream(
        third,
        "openai-fixture",
        &json!({"finish":"reply","text":"Kept one."}).to_string(),
    )?;
    let (check, _, body) = read_provider_request(&listener)?;
    assert!(body.to_string().contains("Check the final result."));
    write_openai_stream(
        check,
        "openai-fixture",
        &json!({"finish":"reply","text":"Checked."}).to_string(),
    )?;
    let page = wait_for_reply(&mut call, "Checked.")?;
    assert_eq!(page["edits"].as_array().ok_or("missing edits")?.len(), 1);
    Ok(())
}
