//! Exercise the offline platform over real loopback HTTP.
use jiff::{
    civil::{Date, Weekday},
    ToSpan as _, Zoned,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead as _, BufReader},
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
const HOST: &str = env!("CARGO_BIN_EXE_rexy-platform");

struct Fixture {
    _temporary: tempfile::TempDir,
    directory: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let temporary = tempfile::tempdir()?;
        let directory = temporary.path().join("platform");
        Ok(Self {
            _temporary: temporary,
            directory,
        })
    }

    fn start(&self) -> Result<Server> {
        let server = Server::start(&self.directory)?;
        server.get("/settings")?;
        Ok(server)
    }

    fn fault(&self, target: &str, mode: &str) -> Result {
        let db = Connection::open(self.directory.join("connected-sources.sqlite"))?;
        db.execute("INSERT INTO faults VALUES (?1,?2)", params![target, mode])?;
        Ok(())
    }

    fn api_key(&self) -> Result<String> {
        let credentials: Value = serde_json::from_slice(&fs::read(
            self.directory.join("connected-credentials.json"),
        )?)?;
        Ok(credentials["api"]
            .as_str()
            .ok_or("Missing API credential")?
            .to_owned())
    }
}

struct Server {
    child: Child,
    temporary: tempfile::TempDir,
    origin: String,
    startup: Vec<String>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(directory: &Path) -> Result<Self> {
        Self::start_seeded(directory, "42")
    }

    fn start_seeded(directory: &Path, seed: &str) -> Result<Self> {
        Self::spawn(Command::new(HOST).arg("--state").arg(directory).args([
            "serve",
            "--port",
            "0",
            "--offline",
            "--seed",
            seed,
        ]))
    }

    fn spawn(command: &mut Command) -> Result<Self> {
        // The parent removes checker binaries and evaluation databases after
        // killing and reaping the server, even if an evaluation was active.
        let temporary = tempfile::tempdir()?;
        let child = command
            .env("TMPDIR", temporary.path())
            .env("TEMP", temporary.path())
            .env("TMP", temporary.path())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut server = Self {
            child,
            temporary,
            origin: String::new(),
            startup: Vec::new(),
        };
        let stdout = server.child.stdout.take().ok_or("No startup output")?;
        for line in BufReader::new(stdout).lines() {
            let line = line?;
            if let Some(origin) = line.strip_prefix("Rexy Platform is listening at ") {
                origin.clone_into(&mut server.origin);
                return Ok(server);
            }
            server.startup.push(line);
        }
        Err("No listening address".into())
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        input: &Value,
    ) -> Result<(u16, Value)> {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(4))
            .build();
        let mut request = agent.request(method, &format!("{}{path}", self.origin));
        for (name, value) in headers {
            request = request.set(name, value);
        }
        let response = if input.is_null() {
            request.call()
        } else {
            request
                .set("Content-Type", "application/json")
                .send_string(&input.to_string())
        };
        let response = match response {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(error) => return Err(error.into()),
        };
        let status = response.status();
        let output = if status == 204 {
            Value::Null
        } else {
            serde_json::from_reader(response.into_reader())?
        };
        Ok((status, output))
    }

    fn get(&self, path: &str) -> Result<Value> {
        let (status, output) = self.request("GET", path, &[], &Value::Null)?;
        assert_eq!(status, 200, "{output}");
        Ok(output)
    }

    fn ready(&self) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (code, response) = self.request("GET", "/readyz", &[], &Value::Null)?;
            if code == 200 {
                return Ok(response);
            }
            assert_eq!(code, 503, "{response}");
            assert_eq!(response["status"], "not_ready");
            assert!(Instant::now() < deadline, "Not ready: {response}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn send(&self, method: &str, path: &str, input: &Value, expected: u16) -> Result<Value> {
        let (status, output) = self.request(method, path, &[("Origin", &self.origin)], input)?;
        assert_eq!(status, expected, "{path}: {output}");
        Ok(output)
    }

    fn draft(&self, id: &str, revision: u32, text: &str, attendee: Option<&str>) -> Result<Value> {
        self.send(
            "POST",
            "/draft",
            &json!({"id":id,"revision":revision,"text":text,"attendee":attendee}),
            200,
        )
    }

    fn wait(&self, key: &str, status: &str) -> Result<Value> {
        self.wait_in("", key, status)
    }

    fn wait_in(&self, workspace: &str, key: &str, status: &str) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let path = format!("{workspace}/activity/{key}");
            let (code, receipt) = self.request("GET", &path, &[], &Value::Null)?;
            assert!(code == 200 || code == 404, "{receipt}");
            if code == 200 && receipt["status"] == status {
                return Ok(receipt);
            }
            assert!(
                Instant::now() < deadline,
                "Expected {status}, got {receipt}"
            );
            thread::sleep(Duration::from_millis(30));
        }
    }

    fn policy(&self, rsvp: bool, investigate: bool, notification: &str) -> Result {
        self.send(
            "PUT",
            "/settings",
            &json!({
                "auto_rsvp":rsvp,"auto_investigate":investigate,"notification":notification,
            }),
            200,
        )?;
        Ok(())
    }
}

fn job(value: &Value) -> Result<&str> {
    Ok(value["key"].as_str().ok_or("Missing receipt key")?)
}

#[test]
fn demo_uses_disposable_fixtures_with_provider_credentials_and_a_busy_port() -> Result {
    let workspace = tempfile::tempdir()?;
    let existing = workspace.path().join("rexy-platform-state");
    fs::create_dir(&existing)?;
    let marker = existing.join("github-connection.json");
    fs::write(&marker, "not a connection")?;
    let busy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = busy.local_addr()?.port().to_string();
    let server = Server::spawn(
        Command::new(HOST)
            .current_dir(workspace.path())
            .env("PLATFORM_STATE", &existing)
            .env("PLATFORM_PORT", &port)
            .env("REMOTE_DRAFTS", "1")
            .env("OPENAI_API_KEY", "synthetic-demo-credential")
            .env("OPENAI_BASE_URL", "invalid gateway placeholder")
            .env("OPENAI_DECISIONS_URL", "invalid gateway placeholder")
            .args(["demo", "--seed", "101"]),
    )?;
    assert_ne!(server.origin, format!("http://127.0.0.1:{port}"));
    let summary = server.startup.join("\n");
    let path = server
        .startup
        .iter()
        .find_map(|line| line.strip_prefix("State directory: "))
        .ok_or("Missing state path")?;
    assert!(Path::new(path).is_absolute());
    let state_parent = server.temporary.path().to_owned();
    assert!(Path::new(path).starts_with(&state_parent));
    assert!(summary.contains("fixtures (seed 101)"));
    assert!(summary.contains("GitHub CI: Personal fixtures; Checkout Engineering fixtures"));
    assert!(summary.contains("Models: chat local fixture; routing local rules"));
    assert!(summary.contains("Draft refinement: local"));
    assert!(summary.contains("Sign-in: not required"));
    assert!(!summary.contains("synthetic-demo-credential"));
    assert_eq!(server.ready()?["status"], "ready");
    assert_eq!(
        server
            .request(
                "GET",
                "/readyz",
                &[("Host", "example.invalid")],
                &Value::Null
            )?
            .0,
        403
    );
    let browse = server.draft("demo", 1, "Find documents", None)?;
    assert!(browse["card"]["documents"]
        .as_array()
        .is_some_and(|documents| !documents.is_empty()));
    assert_eq!(fs::read_to_string(marker)?, "not a connection");
    assert_eq!(fs::read_dir(existing)?.count(), 1);
    drop(server);
    assert!(!state_parent.try_exists()?);
    Ok(())
}

#[test]
fn startup_errors_explain_how_to_recover_from_a_busy_port_and_locked_state() -> Result {
    let fixture = Fixture::new()?;
    let busy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let failed = Command::new(HOST)
        .arg("--state")
        .arg(&fixture.directory)
        .args([
            "serve",
            "--offline",
            "--port",
            &busy.local_addr()?.port().to_string(),
        ])
        .output()?;
    assert!(!failed.status.success());
    let message = String::from_utf8(failed.stderr)?;
    assert!(message.contains("already in use"));
    assert!(message.contains("serve --port 0"));
    assert!(!fixture.directory.join("connected.sqlite").exists());

    let server = fixture.start()?;
    assert_eq!(server.ready()?["status"], "ready");
    for args in [
        &["serve", "--offline", "--port", "0"][..],
        &["doctor", "--offline"],
    ] {
        let failed = Command::new(HOST)
            .arg("--state")
            .arg(&fixture.directory)
            .args(args)
            .output()?;
        assert!(!failed.status.success());
        let message = String::from_utf8(failed.stderr)?;
        assert!(message.contains("state is already in use"));
        assert!(message.contains("Stop the other instance or choose a different --state"));
    }
    Ok(())
}

#[test]
fn platform_doctor_is_read_only_and_validates_local_configuration() -> Result {
    let fixture = Fixture::new()?;
    let doctor = |args: &[&str]| {
        Command::new(HOST)
            .arg("--state")
            .arg(&fixture.directory)
            .arg("doctor")
            .args(args)
            .env("OPENAI_API_KEY", "invalid credential")
            .output()
    };
    let fresh = doctor(&["--offline"])?;
    assert!(fresh.status.success());
    assert!(!fixture.directory.exists());

    let invalid = doctor(&["--dev"])?;
    assert!(!invalid.status.success());
    let error = String::from_utf8(invalid.stderr)?;
    assert!(error.contains("OPENAI_API_KEY"));
    assert!(!error.contains("invalid credential"));
    assert!(!fixture.directory.exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::create_dir(&fixture.directory)?;
        let config = fixture.directory.join("github-connection.json");
        fs::write(&config, "{}")?;
        fs::set_permissions(&fixture.directory, fs::Permissions::from_mode(0o755))?;
        let unsafe_directory = doctor(&["--offline"])?;
        assert!(!unsafe_directory.status.success());
        assert!(String::from_utf8(unsafe_directory.stderr)?.contains("owner-only"));
        fs::set_permissions(&fixture.directory, fs::Permissions::from_mode(0o700))?;
        let invalid_connector = doctor(&["--offline"])?;
        assert!(!invalid_connector.status.success());
        assert!(
            String::from_utf8(invalid_connector.stdout)?.contains("GitHub CI (Personal): degraded")
        );
        assert_eq!(fs::read_dir(&fixture.directory)?.count(), 1);
        assert_eq!(fs::read_to_string(config)?, "{}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn custom_gateway_handles_chat_and_only_explicitly_configured_decisions() -> Result {
    use axum::{routing::post, Router};
    use std::sync::{atomic::AtomicBool, Arc};
    let decision_called = Arc::new(AtomicBool::new(false));
    let gateway = Router::new()
        .route("/openai/v1/responses", post(gateway_chat))
        .route("/classify", post(gateway_decision))
        .with_state(Arc::clone(&decision_called));
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, gateway).await });

    let workspace = tempfile::tempdir()?;
    fs::write(
        workspace.path().join(".env"),
        "OPENAI_API_KEY=synthetic-gateway-credential\nOPENAI_BASE_URL=https://unused.example/v1\n",
    )?;
    let command = |state: &str| {
        let mut command = Command::new(HOST);
        command
            .current_dir(workspace.path())
            .env_remove("OPENAI_API_KEY")
            .env_remove("OPENAI_DECISIONS_URL")
            .env("OPENAI_BASE_URL", format!("http://{address}/openai/v1/"))
            .args(["--state", state, "serve", "--dev", "--port", "0"])
            .args(["--chat-model", "gateway-chat"]);
        command
    };

    let local = Server::spawn(&mut command("local-routing"))?;
    let settings = local.get("/settings")?;
    assert_eq!(settings["responses"], true);
    assert_eq!(settings["decisions"], false);
    assert_eq!(settings["remote_drafts"], false);
    let browse = local.send(
        "POST",
        "/chat",
        &json!({"id":"browse","text":"Find documents"}),
        200,
    )?;
    assert!(browse["card"]["documents"].is_array());
    assert_gateway_reply(&local, "Say hello")?;

    let remote = Server::spawn(
        command("remote-routing")
            .env("OPENAI_DECISIONS_URL", format!("http://{address}/classify"))
            .args(["--decision-model", "gateway-decisions", "--remote-drafts"]),
    )?;
    let settings = remote.get("/settings")?;
    assert_eq!(settings["decisions"], true);
    assert_eq!(settings["remote_drafts"], true);
    // The Decisions fixture declines the card, so this reaches Responses instead.
    assert_gateway_reply(&remote, "Find documents")?;
    assert!(decision_called.load(std::sync::atomic::Ordering::Acquire));
    Ok(())
}

async fn gateway_chat(
    headers: axum::http::HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> ([(axum::http::HeaderName, &'static str); 1], String) {
    assert_eq!(
        headers["authorization"],
        "Bearer synthetic-gateway-credential"
    );
    assert_eq!(body["model"], "gateway-chat");
    assert_eq!(body["stream"], true);
    assert!(body.get("text").is_none());
    assert_eq!(body["input"][0]["role"], "user");
    let completed = json!({"type":"response.completed","response":{
        "id":"gateway-reply","model":"gateway-chat","status":"completed",
        "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Reply from the custom gateway"}]}],
        "usage":{"input_tokens":8,"output_tokens":4}
    }});
    (
        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
        format!("data: {completed}\n\n"),
    )
}

async fn gateway_decision(
    axum::extract::State(called): axum::extract::State<
        std::sync::Arc<std::sync::atomic::AtomicBool>,
    >,
    headers: axum::http::HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> axum::Json<Value> {
    assert_eq!(
        headers["authorization"],
        "Bearer synthetic-gateway-credential"
    );
    assert_eq!(body["model"], "gateway-decisions");
    assert_eq!(body["input"], "Find documents");
    called.store(true, std::sync::atomic::Ordering::Release);
    axum::Json(json!({"answers":[{"name":"route","type":"refusal"}]}))
}

fn assert_gateway_reply(server: &Server, text: &str) -> Result {
    let chat = server.send("POST", "/chat", &json!({"id":"fixture","text":text}), 202)?;
    let key = job(&chat)?;
    server.wait(key, "completed")?;
    let work = server.get(&format!("/work/{key}"))?;
    assert!(work["findings_html"]
        .as_str()
        .is_some_and(|html| html.contains("Reply from the custom gateway")));
    Ok(())
}

#[test]
fn gateway_settings_reject_an_implicit_public_endpoint() -> Result {
    let workspace = tempfile::tempdir()?;
    let dotenv = workspace.path().join(".env");
    fs::write(
        &dotenv,
        "OPENAI_BASE_URL='https://gateway.example/openai/v1' # literal\n",
    )?;
    let doctor = || {
        let mut doctor = Command::new(HOST);
        doctor
            .current_dir(workspace.path())
            .env_remove("OPENAI_API_KEY")
            .env_remove("OPENAI_BASE_URL")
            .env_remove("OPENAI_DECISIONS_URL")
            .args(["doctor", "--dev"]);
        doctor
    };
    let missing_key = doctor().output()?;
    assert!(!missing_key.status.success());
    assert!(String::from_utf8(missing_key.stderr)?.contains("OPENAI_API_KEY"));

    let missing_decisions = doctor()
        .env("OPENAI_API_KEY", "synthetic-gateway-credential")
        .arg("--remote-drafts")
        .output()?;
    assert!(!missing_decisions.status.success());
    assert!(String::from_utf8(missing_decisions.stderr)?.contains("OPENAI_DECISIONS_URL"));

    fs::write(
        &dotenv,
        "OPENAI_DECISIONS_URL=https://gateway.example/classify\n",
    )?;
    let decisions_only = doctor()
        .env("OPENAI_API_KEY", "synthetic-gateway-credential")
        .output()?;
    assert!(decisions_only.status.success());
    let summary = String::from_utf8(decisions_only.stdout)?;
    assert!(summary.contains("chat local fixture; routing custom Decisions endpoint"));

    let invalid = doctor()
        .env(
            "OPENAI_BASE_URL",
            "https://gateway.example/v1?key=synthetic-private",
        )
        .output()?;
    assert!(!invalid.status.success());
    let diagnostic = String::from_utf8(invalid.stderr)?;
    assert!(diagnostic.contains("OPENAI_BASE_URL"));
    assert!(!diagnostic.contains("synthetic-private"));
    Ok(())
}

#[test]
fn home_reopens_started_discussions_and_skips_previews_across_workspaces() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let shared = "/w/checkout";
    let directory = server.get("/workspaces")?;
    assert_eq!(directory["workspaces"][1]["path"], shared);
    let page = ureq::get(&format!("{}{shared}", server.origin))
        .call()?
        .into_string()?;
    assert!(page.contains("Recent discussions"));

    let preview = server.draft("preview", 1, "I want to book a meeting with Jan", None)?;
    assert_eq!(preview["card"]["type"], "meeting");
    server.draft("preview", 2, "", None)?;
    assert_eq!(server.get("/discussions")?, json!([]));
    assert_eq!(server.get(&format!("{shared}/discussions"))?, json!([]));

    let chat = server.send(
        "POST",
        "/chat",
        &json!({"id":"personal","text":"Personal conversation"}),
        202,
    )?;
    let personal_key = job(&chat)?;
    server.wait(personal_key, "completed")?;
    let home = server.get("/discussions")?;
    assert_eq!(
        home,
        json!([{"key":personal_key,"title":"Personal conversation","status":"completed"}])
    );
    let discussion = server.get(&format!("/work/{personal_key}"))?;
    assert_eq!(discussion["request"], "Personal conversation");
    assert!(discussion["findings_html"].is_string());
    assert_eq!(discussion["can_follow_up"], true);

    let message = json!({"id":"follow-up","text":"Tell me more"});
    server.send(
        "POST",
        &format!("/work/{personal_key}/messages"),
        &message,
        202,
    )?;
    server.wait(personal_key, "completed")?;
    assert_eq!(
        server.get(&format!("/work/{personal_key}"))?["messages"][0]["text"],
        "Tell me more"
    );
    assert_eq!(server.get("/discussions")?, home);

    let (status, _) = server.request(
        "GET",
        &format!("{shared}/work/{personal_key}"),
        &[],
        &Value::Null,
    )?;
    assert_eq!(status, 404);
    server.send(
        "POST",
        &format!("{shared}/work/{personal_key}/messages"),
        &message,
        404,
    )?;
    let shared_chat = server.send(
        "POST",
        &format!("{shared}/chat"),
        &json!({"id":"shared","text":"Shared conversation"}),
        202,
    )?;
    server.wait_in(shared, job(&shared_chat)?, "completed")?;
    assert_eq!(server.get("/discussions")?, home);
    let shared_home = server.get(&format!("{shared}/discussions"))?;
    assert_eq!(shared_home[0]["title"], "Shared conversation");
    drop(server);

    let server = fixture.start()?;
    assert_eq!(server.get("/discussions")?, home);
    assert_eq!(server.get(&format!("{shared}/discussions"))?, shared_home);
    assert_eq!(
        server.get(&format!("/work/{personal_key}"))?["request"],
        "Personal conversation"
    );

    let memberships = Connection::open(fixture.directory.join("connected.sqlite"))?;
    memberships.execute(
        "UPDATE workspace_memberships SET active=0 WHERE workspace='checkout' AND actor='local:owner'",
        [],
    )?;
    let shared_work = format!("{shared}/work/{}", job(&shared_chat)?);
    assert_eq!(
        server.get("/workspaces")?["workspaces"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    let (status, _) = server.request("GET", &shared_work, &[], &Value::Null)?;
    assert_eq!(status, 403);
    server.send("POST", &format!("{shared_work}/messages"), &message, 403)?;
    drop(server);

    let server = fixture.start()?;
    let (status, _) = server.request("GET", &shared_work, &[], &Value::Null)?;
    assert_eq!(status, 403, "Restart must retain revoked membership");
    Ok(())
}

#[test]
fn failed_check_reads_and_saved_results_require_the_same_active_workspace_grant() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let shared = "/w/checkout";
    let personal = server.get("/connections")?;
    let team = server.get(&format!("{shared}/connections"))?;
    assert_eq!(personal["identity"], "delegated_user");
    assert_eq!(team["identity"], "installation");
    assert_eq!(team["operation"], personal["operation"]);
    let preview = server.draft("ci-preview", 1, "Show me failed checks", None)?;
    assert_eq!(preview["card"]["type"], "failed_checks");
    assert_eq!(
        preview["card"]["resources"][0]["repository"],
        "personal-lab/rexy"
    );
    assert_eq!(server.get("/discussions")?, json!([]));

    let personal_request = json!({"repository":"personal-lab/rexy"});
    let shared_request = json!({"repository":"checkout/api","branch":"release"});
    server.send("POST", "/checks/failed", &shared_request, 403)?;
    let personal_result = server.send("POST", "/checks/failed", &personal_request, 200)?;
    assert_eq!(personal_result["checks"][0]["name"], "Rust tests");
    let path = format!("{shared}/checks/failed");
    server.send("POST", &path, &personal_request, 403)?;
    let report = server.send("POST", &path, &shared_request, 200)?;
    assert_eq!(report["checks"][0]["branch"], "release");
    let id = report["id"].as_str().ok_or("Missing report ID")?;
    let link = format!("{path}/{id}");
    assert_eq!(server.get(&link)?, report);
    let (status, _) = server.request("GET", &format!("/checks/failed/{id}"), &[], &Value::Null)?;
    assert_eq!(status, 404);

    let grant = format!("{shared}/connections/github/grant");
    server.send(
        "PUT",
        &grant,
        &json!({"repository":"checkout/api","active":false}),
        200,
    )?;
    server.send("POST", &path, &shared_request, 403)?;
    assert_eq!(server.request("GET", &link, &[], &Value::Null)?.0, 404);
    drop(server);

    let server = fixture.start()?;
    server.send("POST", &path, &shared_request, 403)?;
    server.send(
        "PUT",
        &grant,
        &json!({"repository":"checkout/api","active":true}),
        200,
    )?;
    assert_eq!(server.request("GET", &link, &[], &Value::Null)?.0, 404);
    server.send("POST", &path, &shared_request, 200)?;
    Ok(())
}

fn with_unavailable_github() -> Result<Fixture> {
    let fixture = Fixture::new()?;
    fs::create_dir_all(&fixture.directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&fixture.directory, fs::Permissions::from_mode(0o700))?;
    }
    fs::write(
        fixture.directory.join("github-connection.json"),
        r#"{"token_env":"REXY_TEST_INTENTIONALLY_UNSET_GITHUB_TOKEN_831","user_id":7,"repositories":{"checkout/api":10}}"#,
    )?;
    Ok(fixture)
}

#[test]
fn readiness_stays_available_when_a_provisioned_connector_is_unavailable() -> Result {
    let fixture = with_unavailable_github()?;
    let server = Server::start(&fixture.directory)?;
    let ready = server.ready()?;
    assert_eq!(ready["status"], "degraded");
    assert_eq!(
        ready["workers_ready"],
        json!({"personal":true,"checkout":true})
    );
    assert_eq!(
        ready["github_ci_degraded"],
        json!({"personal":true,"checkout":false})
    );
    assert!(server
        .startup
        .iter()
        .any(|line| line.contains("Sign-in: required")));
    Ok(())
}

/// Requests every local `src`/`href` on a page without a session; each must load.
fn assert_page_assets_are_public(origin: &str, page: &str) -> Result {
    let references = ["src=\"", "href=\""]
        .iter()
        .flat_map(|attribute| page.split(attribute).skip(1))
        .filter_map(|rest| rest.split('"').next())
        .filter(|path| path.starts_with('/') && !path.starts_with("//"))
        .collect::<Vec<_>>();
    for reference in references {
        let status = match ureq::get(&format!("{origin}{reference}")).call() {
            Ok(response) => response.status(),
            Err(ureq::Error::Status(code, _)) => code,
            Err(error) => return Err(error.into()),
        };
        assert_eq!(status, 200, "sign-in page asset {reference}");
    }
    Ok(())
}

#[test]
fn provisioned_connections_require_operator_sign_in_even_when_disconnected() -> Result {
    let fixture = with_unavailable_github()?;
    let server = Server::start(&fixture.directory)?;
    let origin = &server.origin;
    let page = ureq::get(&format!("{origin}/operator"))
        .call()?
        .into_string()?;
    assert!(page.contains("Operator key"));
    assert!(page.contains("/appearance.js"));
    assert_page_assets_are_public(origin, &page)?;
    for workspace in ["", "/w/checkout"] {
        let module = ureq::get(&format!("{origin}{workspace}/ui.js")).call()?;
        assert_eq!(module.header("Content-Type"), Some("text/javascript"));
        assert!(module.into_string()?.contains("export function modal("));
        let pages = ureq::get(&format!("{origin}{workspace}/workspace-pages.js")).call()?;
        assert_eq!(pages.header("Content-Type"), Some("text/javascript"));
        assert!(pages
            .into_string()?
            .contains("export function activityPage("));
        let mark = ureq::get(&format!("{origin}{workspace}/t-rex-mark.svg")).call()?;
        assert_eq!(mark.header("Content-Type"), Some("image/svg+xml"));
    }
    assert_eq!(
        server.request("GET", "/connections", &[], &Value::Null)?.0,
        401
    );
    assert_eq!(
        server
            .request("GET", "/w/checkout/connections", &[], &Value::Null)?
            .0,
        401
    );
    server.send(
        "POST",
        "/checks/failed",
        &json!({"repository":"checkout/api"}),
        401,
    )?;
    server.send(
        "PUT",
        "/connections/github/grant",
        &json!({"repository":"checkout/api","active":true}),
        401,
    )?;

    let key = fs::read_to_string(fixture.directory.join("operator-key"))?;
    let response = server.send("POST", "/operator/login", &json!({"key":key.trim()}), 200)?;
    let session = response["session"]
        .as_str()
        .ok_or("Missing operator session")?;
    let headers = [("X-Rexy-Operator", session), ("Origin", origin)];
    let cookie = format!("rexy_operator={session}");
    assert_eq!(
        server
            .request("GET", "/connections", &[("Cookie", &cookie)], &Value::Null)?
            .0,
        401
    );
    let (status, view) = server.request("GET", "/connections", &headers, &Value::Null)?;
    assert_eq!(status, 200);
    assert_eq!(view["fixture"], false);
    assert_eq!(view["available"], false);
    assert_eq!(
        server
            .request("GET", "/w/checkout/settings", &headers, &Value::Null)?
            .0,
        200
    );
    assert_eq!(
        server
            .request("POST", "/operator/logout", &headers, &Value::Null)?
            .0,
        204
    );
    assert_eq!(
        server
            .request("GET", "/connections", &headers, &Value::Null)?
            .0,
        401
    );
    drop(server);

    fs::remove_file(fixture.directory.join("github-connection.json"))?;
    let reopened = Server::start(&fixture.directory)?;
    assert_eq!(
        reopened
            .request("GET", "/connections", &[], &Value::Null)?
            .0,
        401
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn provisioned_connections_require_private_state_directory_permissions() -> Result {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::new()?;
    fs::create_dir_all(&fixture.directory)?;
    fs::set_permissions(&fixture.directory, fs::Permissions::from_mode(0o755))?;
    fs::write(fixture.directory.join("github-connection.json"), "{}")?;
    let output = Command::new(HOST)
        .arg("--state")
        .arg(&fixture.directory)
        .args(["serve", "--port", "0", "--offline"])
        .output()?;
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("owner-only state directory permissions")
    );
    Ok(())
}

#[test]
fn rexys_workflow_draft_can_be_edited_and_tested_without_changing_the_published_run() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let text = "Draft a workflow to summarize failed checks on branch main.";
    let proposal = server.send(
        "POST",
        "/workflows/propose",
        &json!({"id":"summary","text":text}),
        202,
    )?;
    let key = job(&proposal)?;
    server.wait(key, "completed")?;
    let discussion = server.get(&format!("/work/{key}"))?;
    assert_eq!(discussion["request"], text);
    assert_eq!(discussion["workflow"]["id"], key);
    let path = format!("/workflows/{key}");
    let published = format!("{path}/publish");
    let runs = format!("{path}/runs");
    let draft = server.get(&path)?;
    assert_eq!(draft["definition"]["steps"][0]["action"]["branch"], "main");
    assert_eq!(draft["draft_revision"], 1);
    server.send(
        "POST",
        &runs,
        &json!({"mode":"published","revision":1}),
        400,
    )?;
    server.send("POST", &published, &json!({"revision":1}), 200)?;
    let mut edited = draft["definition"].clone();
    edited["steps"][0]["action"]["branch"] = json!("unreleased");
    let edited = server.send(
        "PUT",
        &path,
        &json!({"revision":1,"definition":edited}),
        200,
    )?;
    assert_eq!(edited["draft_revision"], 2);
    assert_eq!(edited["published_revision"], 1);
    server.send("POST", &published, &json!({"revision":1}), 409)?;
    server.send("POST", &runs, &json!({"mode":"test","revision":1}), 409)?;
    server.send(
        "POST",
        &runs,
        &json!({"mode":"published","revision":2}),
        409,
    )?;
    let draft_run = server.send("POST", &runs, &json!({"mode":"test","revision":2}), 202)?;
    let live = server.send(
        "POST",
        &runs,
        &json!({"mode":"published","revision":1}),
        202,
    )?;
    for queued in [&draft_run, &live] {
        assert_eq!(queued["status"], "queued");
        assert_eq!(queued["steps"], json!([]));
        assert!(queued["created"].as_i64().is_some_and(|value| value > 0));
    }
    let tested = workflow_done(&server, &draft_run)?;
    let executed = workflow_done(&server, &live)?;
    assert_eq!(tested["revision"], 2);
    assert_eq!(tested["steps"][1]["branch"], "clear");
    assert_eq!(executed["revision"], 1);
    assert_eq!(executed["steps"][1]["branch"], "summary");
    let result = executed["steps"][2]["result"]
        .as_str()
        .ok_or("Missing summary result")?;
    assert_eq!(
        server.get(&format!("/checks/failed/{result}"))?["checks"][0]["name"],
        "Rust tests"
    );

    drop(server);
    let id = live["id"].as_str().ok_or("Missing workflow run ID")?;
    let checkpoint = Connection::open(fixture.directory.join("connected.sqlite"))?;
    // Restore the database at the boundary after the first committed read.
    checkpoint.execute(
        "DELETE FROM workflow_steps WHERE run=?1 AND step<>'checks'",
        [id],
    )?;
    checkpoint.execute(
        "UPDATE workflow_runs SET status='running',next='review' WHERE id=?1",
        [id],
    )?;
    let count_before: u32 =
        checkpoint.query_row("SELECT COUNT(*) FROM failed_check_results", [], |row| {
            row.get(0)
        })?;
    drop(checkpoint);
    let server = fixture.start()?;
    assert_eq!(workflow_done(&server, &live)?, executed);
    let checkpoint = Connection::open(fixture.directory.join("connected.sqlite"))?;
    let count_after: u32 =
        checkpoint.query_row("SELECT COUNT(*) FROM failed_check_results", [], |row| {
            row.get(0)
        })?;
    assert_eq!(
        count_before, count_after,
        "Resume must reuse the committed read"
    );
    assert_eq!(server.get(&path)?["published_revision"], 1);
    Ok(())
}

fn workflow_done(server: &Server, run: &Value) -> Result<Value> {
    workflow_status(server, "", run, "completed")
}

fn workflow_status(server: &Server, workspace: &str, run: &Value, status: &str) -> Result<Value> {
    let id = run["id"].as_str().ok_or("Missing workflow run ID")?;
    let path = format!("{workspace}/workflow-runs/{id}");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let result = server.get(&path)?;
        if result["status"] == status {
            return Ok(result);
        }
        assert!(
            result["status"] != "needs_review" && Instant::now() < deadline,
            "{result}"
        );
        thread::sleep(Duration::from_millis(30));
    }
}

const SHARED_WORKSPACE_PATH: &str = "/w/checkout";

struct NotificationFixture {
    key: String,
    secret: String,
    source: Connection,
    state: Connection,
}

impl NotificationFixture {
    fn draft(fixture: &Fixture, server: &Server) -> Result<Self> {
        let workspace = fixture.directory.join("workspaces/checkout");
        let text = "Draft a workflow for failed checks on branch release. Use a webhook and notify Slack after approval.";
        let proposal = server.send(
            "POST",
            &format!("{SHARED_WORKSPACE_PATH}/workflows/propose"),
            &json!({"id":"notification","text":text}),
            202,
        )?;
        let key = job(&proposal)?;
        server.wait_in(SHARED_WORKSPACE_PATH, key, "completed")?;
        let credential: Value =
            serde_json::from_slice(&fs::read(workspace.join("connected-credentials.json"))?)?;
        let secret = credential["webhook"]
            .as_str()
            .ok_or("Missing fixture signing key")?;
        Ok(Self {
            key: key.to_owned(),
            secret: secret.to_owned(),
            source: Connection::open(workspace.join("connected-sources.sqlite"))?,
            state: Connection::open(workspace.join("connected.sqlite"))?,
        })
    }

    fn workflow(&self) -> String {
        format!("{SHARED_WORKSPACE_PATH}/workflows/{}", self.key)
    }

    fn hook(&self) -> String {
        format!("{SHARED_WORKSPACE_PATH}/hooks/workflow/{}", self.key)
    }

    fn event(&self) -> Value {
        json!({"id": "check-44", "workflow": self.key, "payload": {"branch": "ignored"}})
    }

    fn send(&self, server: &Server, path: &str, event: &Value) -> Result<(u16, Value)> {
        use hmac::{Hmac, Mac as _};
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(self.secret.as_bytes())?;
        mac.update(event.to_string().as_bytes());
        let signature = hex::encode(mac.finalize().into_bytes());
        server.request("POST", path, &[("x-rexy-signature", &signature)], event)
    }

    fn writes(&self) -> Result<u32> {
        Ok(self
            .source
            .query_row("SELECT COUNT(*) FROM notifications", [], |row| row.get(0))?)
    }

    fn publish(&self, server: &Server) -> Result {
        server.send(
            "PUT",
            &format!("{SHARED_WORKSPACE_PATH}/settings"),
            &json!({
                "auto_rsvp": true, "auto_investigate": false, "notification": "mock_channel",
            }),
            200,
        )?;
        let published = server.send(
            "POST",
            &format!("{}/publish", self.workflow()),
            &json!({"revision":1}),
            200,
        )?;
        assert_eq!(published["published_trigger"], "webhook");
        Ok(())
    }

    fn crash_after_delivery(&self, server: Server, run: &Value) -> Result<Value> {
        let id = run["id"].as_str().ok_or("Missing webhook run ID")?;
        let approval = format!("{SHARED_WORKSPACE_PATH}/workflow-runs/{id}/approve");
        self.source
            .execute("INSERT INTO faults VALUES ('mock-channel','hold_ack')", [])?;
        server.send("POST", &approval, &json!({"step":"approve"}), 204)?;
        let deadline = Instant::now() + Duration::from_secs(4);
        while self.writes()? == 0 {
            assert!(
                Instant::now() < deadline,
                "The destination did not accept the notification"
            );
            thread::sleep(Duration::from_millis(15));
        }
        let (input, proof): (String, Option<String>) = self.state.query_row(
            "SELECT input,proof FROM workflow_notification_intents WHERE run=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert!(proof.is_none(), "Crash before Rexy records the proof");
        drop(server);
        Ok(serde_json::from_str(&input)?)
    }

    fn restore_committed_approval(&self, id: &str) -> Result {
        let changed = self.state.execute(
            "UPDATE workflow_approvals SET approved=requested,actor='local:owner' WHERE run=?1",
            [id],
        )?;
        assert_eq!(changed, 1);
        Ok(())
    }
}

#[test]
fn signed_workflow_binds_each_delivery_to_the_published_graph() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let notification = NotificationFixture::draft(&fixture, &server)?;
    let key = &notification.key;
    let shared = SHARED_WORKSPACE_PATH;
    let runs = format!("{}/runs", notification.workflow());
    let publish = format!("{}/publish", notification.workflow());
    let hook = notification.hook();
    let delivery = notification.event();
    assert_eq!(server.request("POST", &hook, &[], &delivery)?.0, 403);
    assert_eq!(
        notification
            .send(&server, &format!("/hooks/workflow/{key}"), &delivery)?
            .0,
        403
    );
    assert_eq!(
        notification
            .send(
                &server,
                &format!("{shared}/hooks/workflow/another"),
                &delivery
            )?
            .0,
        403
    );
    assert_eq!(notification.send(&server, &hook, &delivery)?.0, 400);
    server.send("POST", &publish, &json!({"revision":1}), 400)?;
    let tested = server.send("POST", &runs, &json!({"mode":"test","revision":1}), 202)?;
    let tested = workflow_status(&server, shared, &tested, "completed")?;
    assert_eq!(
        tested["steps"][3]["detail"],
        "Notification simulated. Nothing was sent."
    );
    assert_eq!(notification.writes()?, 0);
    notification.publish(&server)?;
    server.send(
        "POST",
        &runs,
        &json!({"mode":"published","revision":1}),
        400,
    )?;

    let accepted = notification.send(&server, &hook, &delivery)?;
    assert_eq!(accepted.0, 202);
    let receipt = &accepted.1;
    assert_eq!(receipt.as_object().map(serde_json::Map::len), Some(1));
    assert_eq!(notification.send(&server, &hook, &delivery)?, accepted);
    let mut changed_delivery = delivery.clone();
    changed_delivery["payload"]["branch"] = json!("different");
    assert_eq!(notification.send(&server, &hook, &changed_delivery)?.0, 409);
    let waiting = workflow_status(&server, shared, receipt, "waiting")?;
    assert_eq!(waiting["waiting_step"], "approve");
    assert_eq!(notification.writes()?, 0);
    assert_eq!(server.get(&runs)?.as_array().map(Vec::len), Some(2));
    Ok(())
}

#[test]
fn signed_workflow_recovers_one_shared_write_after_process_loss() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let notification = NotificationFixture::draft(&fixture, &server)?;
    notification.publish(&server)?;
    let hook = notification.hook();
    let delivery = notification.event();
    let accepted = notification.send(&server, &hook, &delivery)?;
    assert_eq!(accepted.0, 202);
    let receipt = &accepted.1;
    workflow_status(&server, SHARED_WORKSPACE_PATH, receipt, "waiting")?;
    let runs = format!("{}/runs", notification.workflow());
    let id = receipt["id"].as_str().ok_or("Missing webhook run ID")?;
    let approval = format!("{SHARED_WORKSPACE_PATH}/workflow-runs/{id}/approve");
    server.send("POST", &approval, &json!({"step":"wrong"}), 409)?;
    let action = notification.crash_after_delivery(server, receipt)?;
    assert_eq!(
        action["effect"]["message"],
        "checkout/api: 1 failed checks."
    );
    let reopened = fixture.start()?;
    let completed = workflow_status(&reopened, SHARED_WORKSPACE_PATH, receipt, "completed")?;
    assert!(completed["steps"][3]["proof"]
        .as_str()
        .is_some_and(|reference| reference.contains(action["id"].as_str().unwrap_or_default())));
    let actual: String =
        notification
            .source
            .query_row("SELECT action FROM notifications", [], |row| row.get(0))?;
    assert_eq!(action["id"], actual);
    assert_eq!(notification.writes()?, 1);
    assert_eq!(notification.send(&reopened, &hook, &delivery)?, accepted);
    assert_eq!(reopened.get(&runs)?.as_array().map(Vec::len), Some(1));
    reopened.send("POST", &approval, &json!({"step":"approve"}), 204)?;

    Ok(())
}

#[test]
fn revoked_access_after_an_accepted_notification_keeps_its_reconciled_outcome() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let notification = NotificationFixture::draft(&fixture, &server)?;
    notification.publish(&server)?;
    let (code, receipt) =
        notification.send(&server, &notification.hook(), &notification.event())?;
    assert_eq!(code, 202);
    let waiting = workflow_status(&server, SHARED_WORKSPACE_PATH, &receipt, "waiting")?;
    let action = notification.crash_after_delivery(server, &waiting)?;
    notification.state.execute(
        "UPDATE connection_grants SET active=0,revision=revision+1 WHERE resource='checkout/api'",
        [],
    )?;
    let reopened = fixture.start()?;
    let checked = workflow_status(&reopened, SHARED_WORKSPACE_PATH, &receipt, "needs_review")?;
    assert_eq!(checked["steps"], json!([]));
    assert!(checked["detail"]
        .as_str()
        .is_some_and(|detail| detail.contains("destination confirmed")));
    let id = checked["id"].as_str().ok_or("Missing run ID")?;
    let proof: String = notification.state.query_row(
        "SELECT proof FROM workflow_notification_intents WHERE run=?1",
        [id],
        |row| row.get(0),
    )?;
    assert_eq!(
        serde_json::from_str::<Value>(&proof)?["action_id"],
        action["id"]
    );
    assert_eq!(notification.writes()?, 1);
    Ok(())
}

#[test]
fn workspace_removal_before_resume_blocks_an_approved_notification() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let notification = NotificationFixture::draft(&fixture, &server)?;
    notification.publish(&server)?;
    let (code, receipt) =
        notification.send(&server, &notification.hook(), &notification.event())?;
    assert_eq!(code, 202);
    let waiting = workflow_status(&server, SHARED_WORKSPACE_PATH, &receipt, "waiting")?;
    let id = waiting["id"].as_str().ok_or("Missing run ID")?;
    drop(server);

    // Restore the boundary after an approval was committed and before the worker resumed.
    notification.restore_committed_approval(id)?;
    let members = Connection::open(fixture.directory.join("connected.sqlite"))?;
    members.execute(
        "UPDATE workspace_memberships SET active=0 WHERE workspace='checkout' AND actor='local:owner'", [],
    )?;
    let reopened = fixture.start()?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let status: String = notification.state.query_row(
            "SELECT status FROM workflow_runs WHERE id=?1",
            [id],
            |row| row.get(0),
        )?;
        if status == "needs_review" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Expected needs_review after membership was removed, got {status}"
        );
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(notification.writes()?, 0);
    assert_eq!(
        reopened
            .request(
                "GET",
                &format!("{SHARED_WORKSPACE_PATH}/workflow-runs/{id}"),
                &[],
                &Value::Null
            )?
            .0,
        403
    );
    Ok(())
}

#[test]
fn grant_revoked_during_readback_blocks_a_new_delivery_attempt() -> Result {
    use sha2::{Digest as _, Sha256};
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let notification = NotificationFixture::draft(&fixture, &server)?;
    notification.publish(&server)?;
    let (code, receipt) =
        notification.send(&server, &notification.hook(), &notification.event())?;
    assert_eq!(code, 202);
    let waiting = workflow_status(&server, SHARED_WORKSPACE_PATH, &receipt, "waiting")?;
    let id = waiting["id"].as_str().ok_or("Missing run ID")?;
    drop(server);

    // Restore a committed attempt that stopped before it reached the destination.
    notification.restore_committed_approval(id)?;
    let action_id = format!(
        "workflow-{:x}",
        Sha256::digest(format!("{id}/notify").as_bytes())
    );
    notification.state.execute(
        "INSERT INTO workflow_notification_intents(run,step,input) VALUES (?1,'notify',?2)",
        params![id, json!({
            "id": action_id,
            "effect":{"type":"notify","destination":"mock-channel","message":"checkout/api: 1 failed checks."}
        }).to_string()],
    )?;
    notification.source.execute(
        "INSERT INTO faults VALUES ('workflow-receipt','hold_receipt')",
        [],
    )?;
    let reopened = fixture.start()?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let mode: String = notification.source.query_row(
            "SELECT mode FROM faults WHERE target='workflow-receipt'",
            [],
            |row| row.get(0),
        )?;
        if mode == "receipt_held" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Rexy did not start reading the earlier outcome"
        );
        thread::sleep(Duration::from_millis(15));
    }
    let grant = format!("{SHARED_WORKSPACE_PATH}/connections/github/grant");
    reopened.send(
        "PUT",
        &grant,
        &json!({"repository":"checkout/api","active":false}),
        200,
    )?;
    let blocked = workflow_status(&reopened, SHARED_WORKSPACE_PATH, &receipt, "needs_review")?;
    assert!(blocked["detail"]
        .as_str()
        .is_some_and(|detail| detail.contains("might already have received")));
    assert_eq!(notification.writes()?, 0);
    Ok(())
}

#[test]
fn a_revoked_grant_stops_a_waiting_workflow_even_after_regrant() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let notification = NotificationFixture::draft(&fixture, &server)?;
    notification.publish(&server)?;
    let scheduled = notification.send(&server, &notification.hook(), &notification.event())?;
    assert_eq!(scheduled.0, 202);
    let pending = workflow_status(&server, SHARED_WORKSPACE_PATH, &scheduled.1, "waiting")?;
    let pending_id = pending["id"].as_str().ok_or("Missing pending ID")?;
    let grant = format!("{SHARED_WORKSPACE_PATH}/connections/github/grant");
    server.send(
        "PUT",
        &grant,
        &json!({"repository":"checkout/api","active":false}),
        200,
    )?;
    workflow_status(&server, SHARED_WORKSPACE_PATH, &scheduled.1, "needs_review")?;
    server.send(
        "PUT",
        &grant,
        &json!({"repository":"checkout/api","active":true}),
        200,
    )?;
    server.send(
        "POST",
        &format!("{SHARED_WORKSPACE_PATH}/workflow-runs/{pending_id}/approve"),
        &json!({"step":"approve"}),
        409,
    )?;
    assert_eq!(notification.writes()?, 0);
    Ok(())
}

#[test]
fn meeting_opens_while_typing_and_only_explicit_booking_reserves_a_slot() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let preview = server.draft("meeting", 1, "I want to book a meeting", None)?;
    assert_eq!(preview["card"]["type"], "meeting");
    assert_eq!(
        preview["card"]["week"]["days"].as_array().map(Vec::len),
        Some(7)
    );
    let preview = server.draft("meeting", 2, "I want to book a meeting with Jan", None)?;
    assert_eq!(preview["card"]["people"].as_array().map(Vec::len), Some(2));
    assert!(preview["card"]["attendee"].is_null());
    let preview = server.draft(
        "meeting",
        3,
        "I want to book a meeting with Jan",
        Some("jan-core"),
    )?;
    assert_eq!(preview["card"]["attendee"]["name"], "Jan Lind");
    assert_eq!(
        preview["card"]["week"]["days"].as_array().map(Vec::len),
        Some(7)
    );
    assert_eq!(server.get("/activity")?, json!([]));

    fixture.fault("mon-0930", "lose_ack")?;
    let selected = json!({"id":"meeting","person":"jan-core","slot":"mon-0930"});
    let receipt = server.send("POST", "/book", &selected, 202)?;
    let committed = server.wait(job(&receipt)?, "completed")?;
    assert_eq!(committed["proofs"][0]["effect"]["slot"], "mon-0930");
    let repeat = server.send("POST", "/book", &selected, 202)?;
    assert_eq!(receipt["key"], repeat["key"]);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let execution = {
        let saved = booking_execution(&fixture, job(&receipt)?)?;
        assert_eq!(saved["reports"].as_array().map(Vec::len), Some(1));
        let report = &saved["reports"][0];
        assert_eq!(report["normal_outcome"], "confirmed");
        assert_eq!(report["contract"], "calendar-booking-shadow-v1");
        assert_eq!(report["execution"]["state"], "bend");
        assert_eq!(report["execution"]["verdict"], "pass");
        assert_eq!(report["action_id"], committed["proofs"][0]["action_id"]);
        assert!(report["accepted_observation_digest"].is_string());
        assert_eq!(
            report["accepted_observation_digest"],
            report["replay_observation_digest"]
        );
        saved
    };
    let stale = server.send(
        "POST",
        "/book",
        &json!({"id":"other","person":"jan-core","slot":"mon-0930"}),
        202,
    )?;
    assert_eq!(server.wait(job(&stale)?, "failed")?["proofs"], json!([]));

    drop(server);
    let server = fixture.start()?;
    assert_eq!(
        server.get(&format!("/activity/{}", job(&receipt)?))?,
        committed
    );
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        assert_eq!(booking_execution(&fixture, job(&receipt)?)?, execution);
        let rejected = booking_execution(&fixture, job(&stale)?)?;
        assert_eq!(rejected["reports"][0]["normal_outcome"], "failed");
        assert_eq!(
            rejected["reports"][0]["execution"]["state"],
            "no_confirmed_observation"
        );
        let target = Connection::open(fixture.directory.join("connected-sources.sqlite"))?;
        let writes: i64 = target.query_row("SELECT count(*) FROM slots", [], |row| row.get(0))?;
        assert_eq!(writes, 1);
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn booking_execution(fixture: &Fixture, booking: &str) -> Result<Value> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let output = Command::new(HOST)
            .arg("--state")
            .arg(&fixture.directory)
            .args(["booking-verification", "--booking", booking])
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let history: Value = serde_json::from_slice(&output.stdout)?;
        if let Some(state) = history["reports"][0]["execution"]["state"].as_str() {
            if state != "queued" {
                return Ok(history);
            }
        }
        if Instant::now() >= deadline {
            return Err("Missing booking verification result".into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn drafts_resolve_relative_dates_and_suggest_available_lunch_times() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let today = Zoned::now().date();
    let offset = today.weekday().until(Weekday::Thursday);
    let thursday = today + (if offset == 0 { 7 } else { offset }).days();
    let read = |revision, text, attendee| {
        server.send(
            "POST",
            "/draft",
            &json!({"id":"dates","revision":revision,"text":text,"attendee":attendee,
                "calendar":{"today":today.to_string(),"time_zone":"Europe/Stockholm"}
            }),
            200,
        )
    };
    let preview = read(1, "I want to book a meeting with Jan next thursday", None)?;
    assert_eq!(
        preview["card"]["week"]["requested_day"],
        thursday.to_string()
    );
    assert_eq!(preview["card"]["week"]["time_zone"], "Europe/Stockholm");
    assert_eq!(preview["card"]["name"], "jan");
    assert_eq!(preview["card"]["people"].as_array().map(Vec::len), Some(2));
    assert!(preview["card"]["attendee"].is_null());

    let preview = read(2, "book lunch with jan next week", Some("jan-design"))?;
    let next_monday = today - today.weekday().to_monday_zero_offset().days() + 7.days();
    assert_eq!(preview["card"]["week"]["start"], next_monday.to_string());
    assert_eq!(preview["card"]["attendee"]["name"], "Jan Berg");
    assert_eq!(preview["card"]["time_hint"]["period"], "lunch");
    let days = &preview["card"]["week"]["days"];
    assert_eq!(days[1]["suggested_times"][0]["time"], "12:00");
    assert_eq!(days[1]["suggested_times"][0]["end"], "13:00");
    assert_eq!(days[3]["suggested_times"], json!([]));
    assert_eq!(server.get("/activity")?, json!([]));
    Ok(())
}

#[test]
fn christmas_eve_draft_resolves_the_date_team_and_lunch_window() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let today = Zoned::now().date();
    let eve = Date::new(today.year(), 12, 24)?;
    let eve = if eve < today {
        eve.with().year(today.year() + 1).build()?
    } else {
        eve
    };
    let preview = server.draft(
        "holiday",
        1,
        "I want to book a meeting with Jan from design around lunch at christmas eve",
        None,
    )?;
    let card = &preview["card"];
    assert_eq!(card["week"]["requested_day"], eve.to_string());
    assert_eq!(card["attendee"]["id"], "jan-design");
    assert_eq!(card["people"].as_array().map(Vec::len), Some(1));
    assert_eq!(card["time_hint"]["start"], "12:00");
    assert_eq!(card["time_hint"]["end"], "13:00");
    if eve.weekday() == Weekday::Thursday {
        assert_eq!(card["proposed_slots"][0]["id"], format!("{eve}-1230-1330"));
    }

    let preview = server.draft(
        "holiday",
        2,
        "Book a meeting with Jan from design around lunch next Thursday",
        None,
    )?;
    let proposed = &preview["card"]["proposed_slots"][0];
    assert_eq!(proposed["time"], "12:30");
    assert_eq!(proposed["end"], "13:30");

    let preview = server.draft(
        "holiday",
        3,
        "Book a meeting with Jan from Core Services around lunch next Thursday",
        None,
    )?;
    let proposed = &preview["card"]["proposed_slots"][0];
    assert_eq!(preview["card"]["attendee"]["id"], "jan-core");
    assert_eq!(proposed["time"], "12:00");
    assert_eq!(proposed["end"], "13:00");

    let preview = server.draft(
        "holiday",
        4,
        "Book a meeting with Jan from design at 12:00 next Thursday",
        None,
    )?;
    assert_eq!(preview["card"]["proposed_slots"], json!([]));
    assert_eq!(server.get("/activity")?, json!([]));
    Ok(())
}

#[test]
fn approximate_lunch_and_learn_opens_the_target_week_and_can_use_own_calendar() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let text = "let's book a lunch and learn event in about two weeks";
    let draft = server.draft("two-weeks", 1, text, None)?;
    let card = &draft["card"];
    let today = Zoned::now().date();
    let monday = today - today.weekday().to_monday_zero_offset().days();
    assert_eq!(card["week"]["start"], (monday + 14.days()).to_string());
    assert_eq!(card["week"]["requested_days"], json!([]));
    assert_eq!(card["personal_only"], true);
    assert!(card["attendee"].is_null());
    let days = card["week"]["days"].as_array().ok_or("No days")?;
    let slot = days
        .iter()
        .find_map(|day| day["suggested_times"][0]["id"].as_str())
        .ok_or("No lunch time")?;
    assert!(slot.ends_with("-1200-1300"));
    assert_eq!(server.get("/activity")?, json!([]));

    let booking = server.send(
        "POST",
        "/book",
        &json!({
            "id":"personal","slots":[slot],"time_zone":"Europe/Stockholm","kind":"lunch",
        }),
        202,
    )?;
    let booking = server.wait(job(&booking)?, "completed")?;
    let proof = &booking["proofs"][0];
    assert_eq!(proof["effect"]["person"], "calendar-owner");
    assert_eq!(proof["effect"]["slots"], json!([slot]));
    assert_eq!(proof["description"], "Calendar event booked for 1 day");

    let unfinished = server.draft("two-weeks", 2, &format!("{text} with"), None)?;
    assert_eq!(unfinished["card"]["personal_only"], false);
    Ok(())
}

#[test]
fn repeat_standup_uses_calendar_history_and_an_explicit_interval_takes_priority() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let repeat = server.draft(
        "repeat",
        1,
        "book another stand-up with Jan Lind next week on Tuesday",
        None,
    )?;
    let card = &repeat["card"];
    assert_eq!(card["kind"], "stand_up");
    assert_eq!(card["time_hint"]["start"], "09:15");
    assert_eq!(card["time_hint"]["end"], "09:30");
    assert_eq!(card["time_hint"]["source"], "previous");
    assert_eq!(card["proposed_slots"][0]["time"], "09:15");

    let revised = server.draft(
        "repeat",
        2,
        "book another stand-up with Jan Lind next week on Tuesday from 10:00 to 10:15",
        None,
    )?;
    assert_eq!(revised["card"]["proposed_slots"][0]["time"], "10:00");
    assert_eq!(revised["card"]["proposed_slots"][0]["end"], "10:15");
    assert!(revised["card"]["time_hint"]["source"].is_null());

    let evening = server.draft(
        "repeat",
        3,
        "book an afterwork with Jan Lind next week on Friday",
        None,
    )?;
    assert_eq!(evening["card"]["proposed_slots"][0]["time"], "17:00");
    assert_eq!(evening["card"]["proposed_slots"][0]["end"], "18:00");
    Ok(())
}

#[test]
fn multi_day_draft_yields_a_bookable_interval_and_blocks_overlapping_bookings() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let draft = server.draft(
        "timed",
        1,
        "book an event with Jan Lind next week from Tuesday through Thursday at 14:00–15:15",
        None,
    )?;
    let card = &draft["card"];
    assert_eq!(card["week"]["book_each_date"], true);
    assert_eq!(
        card["week"]["requested_days"].as_array().map(Vec::len),
        Some(3)
    );
    let slots = card["proposed_slots"]
        .as_array()
        .ok_or("No proposed slots")?;
    assert_eq!(slots.len(), 3);
    let days: Vec<_> = slots.iter().map(|slot| &slot["id"]).collect();
    assert!(slots
        .iter()
        .all(|slot| slot["time"] == "14:00" && slot["end"] == "15:15"));
    let receipt = json!({ "attendee": "Jan Lind", "times": slots });
    let response = server.send(
        "POST",
        "/book",
        &json!({
            "id":"timed","person":"jan-core","slots":days,"time_zone":"Europe/Stockholm","receipt":receipt,
        }),
        202,
    )?;
    let proof = server.wait(job(&response)?, "completed")?;
    assert_eq!(proof["proofs"][0]["effect"]["slots"], json!(days));
    drop(server);
    let server = fixture.start()?;
    let saved = server.get(&format!("/activity/{}", job(&response)?))?;
    assert_eq!(saved["plan"]["booking"], receipt);
    assert_eq!(saved["proofs"], proof["proofs"]);

    let day = slots[0]["date"].as_str().ok_or("No date")?;
    let overlap = server.send("POST","/book",&json!({
        "id":"overlap","person":"jan-core","slots":[format!("{day}-1500-1600")],"time_zone":"Europe/Stockholm",
    }),202)?;
    assert_eq!(server.wait(job(&overlap)?, "failed")?["proofs"], json!([]));
    let adjacent = server.send("POST","/book",&json!({
        "id":"adjacent","person":"jan-core","slots":[format!("{day}-1515-1600")],"time_zone":"Europe/Stockholm",
    }),202)?;
    server.wait(job(&adjacent)?, "completed")?;
    Ok(())
}

#[test]
fn calendar_alternative_dates_are_options_for_one_booking() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let draft = server.draft(
        "alternatives",
        1,
        "book a meeting with Jan Berg next week on Tuesday or Thursday at 13:00",
        None,
    )?;
    let week = &draft["card"]["week"];
    assert_eq!(week["requested_days"].as_array().map(Vec::len), Some(2));
    assert_eq!(week["book_each_date"], false);
    let ordinary = server.draft(
        "ordinary",
        1,
        "book a meeting with Jan Berg next week",
        None,
    )?;
    let slots = ordinary["card"]["week"]["days"]
        .as_array()
        .ok_or("Missing calendar days")?;
    let first = slots
        .iter()
        .find_map(|day| day["times"].as_array()?.first())
        .ok_or("Missing time")?;
    assert!(first["end"].is_string());
    Ok(())
}

#[test]
fn multi_day_booking_is_one_confirmed_event_and_rejects_partial_writes() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let preview = server.draft(
        "span",
        1,
        "book an all-day event with Jan Lind next week",
        None,
    )?;
    let options = &preview["card"]["week"]["days"];
    let tue = options[1]["all_day"]
        .as_str()
        .ok_or("Tuesday unavailable")?;
    let thu = options[3]["all_day"]
        .as_str()
        .ok_or("Thursday unavailable")?;
    let fri = options[4]["all_day"].as_str().ok_or("Friday unavailable")?;
    let book = |id, slots| {
        server.send(
            "POST",
            "/book",
            &json!({"id":id,"person":"jan-core","slots":slots,"time_zone":"Europe/Stockholm"}),
            202,
        )
    };
    let first = book("two-days", [thu, fri])?;
    let first = server.wait(job(&first)?, "completed")?;
    let proof = &first["proofs"][0];
    assert_eq!(first["proofs"].as_array().map(Vec::len), Some(1));
    assert_eq!(proof["effect"]["slots"], json!([thu, fri]));
    assert_eq!(proof["effect"]["time_zone"], "Europe/Stockholm");
    let repeat = book("two-days", [fri, thu])?;
    assert_eq!(job(&first)?, job(&repeat)?);

    let second = book("stale-span", [tue, thu])?;
    let second = server.wait(job(&second)?, "failed")?;
    assert_eq!(second["proofs"], json!([]));
    let db = Connection::open(fixture.directory.join("connected-sources.sqlite"))?;
    let writes: i64 = db.query_row("SELECT count(*) FROM slots", [], |row| row.get(0))?;
    assert_eq!(writes, 2);
    let still_free = server.draft(
        "span",
        2,
        "book an all-day event with Jan Lind next week",
        None,
    )?;
    assert_eq!(still_free["card"]["week"]["days"][1]["all_day"], tue);
    assert!(still_free["card"]["week"]["days"][3]["all_day"].is_null());
    assert_eq!(still_free["card"]["week"]["days"][3]["times"], json!([]));
    Ok(())
}

#[test]
fn calendar_conflict_dispatches_and_reports_each_confirmed_response() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let receipt = server.send("POST", "/demo/conflict", &json!({}), 202)?;
    let result = server.wait(job(&receipt)?, "completed")?;
    assert_eq!(result["proofs"][0]["effect"]["response"], "tentative");
    assert_eq!(result["proofs"][1]["effect"]["response"], "accepted");
    let repeat = server.send("POST", "/demo/conflict", &json!({}), 202)?;
    assert_eq!(server.wait(job(&repeat)?, "ignored")?["proofs"], json!([]));
    Ok(())
}

#[test]
fn partial_calendar_outcome_remains_visible_after_restart() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    server.policy(false, false, "start_page")?;
    fixture.fault("stakeholder", "deny")?;
    let receipt = server.send("POST", "/demo/conflict", &json!({}), 202)?;
    let id = job(&receipt)?;
    let pending = server.wait(id, "needs_confirmation")?;
    assert_eq!(pending["proofs"], json!([]));
    server.send(
        "POST",
        &format!("/activity/{id}/confirm"),
        &Value::Null,
        200,
    )?;
    let partial = server.wait(id, "needs_review")?;
    assert_eq!(partial["proofs"].as_array().map(Vec::len), Some(1));
    assert!(partial["detail"]
        .as_str()
        .is_some_and(|detail| detail.contains("stakeholder")));
    drop(server);
    let restarted = fixture.start()?;
    assert_eq!(restarted.get(&format!("/activity/{id}"))?, partial);
    restarted.send(
        "POST",
        &format!("/activity/{id}/confirm"),
        &Value::Null,
        409,
    )?;
    Ok(())
}

#[test]
fn errors_preview_scopes_sources_and_submission_runs_rexy_when_opted_in() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let preview = server.draft("errors", 1, "What's causing all the errors?", None)?;
    assert_eq!(preview["card"]["type"], "investigation");
    assert!(preview["card"]["scope"].is_null());
    let preview = server.draft(
        "errors",
        2,
        "What's causing all the errors in production?",
        None,
    )?;
    assert_eq!(preview["card"]["scope"]["team"], "Core Services");
    assert_eq!(preview["card"]["sources"][0]["environment"], "production");
    assert!(preview["run"].is_null());
    let wrong_team = json!({"id":"wrong","scope":{"team":"Design","environment":"production","services":["gateway"]}});
    server.send("POST", "/investigate", &wrong_team, 403)?;
    server.policy(true, true, "start_page")?;
    let text = "What's causing all the errors in production?";
    let next = server.draft("errors", 3, text, None)?;
    assert_eq!(next["card"]["type"], "investigation");
    assert!(server
        .get("/discussions")?
        .as_array()
        .is_some_and(Vec::is_empty));
    let request = json!({"id":"errors","text":text});
    let next = server.send("POST", "/chat", &request, 202)?;
    let first = job(&next)?;
    let result = server.wait(first, "completed")?;
    assert!(result["detail"]
        .as_str()
        .is_some_and(|text| text.contains("mock://loki/production/gateway/recent")));
    let repeat = server.draft(
        "errors",
        4,
        "What's causing all the errors in production now?",
        None,
    )?;
    assert_eq!(repeat["card"]["type"], "investigation");
    assert_eq!(job(&server.send("POST", "/chat", &request, 202)?)?, first);
    server.send(
        "POST",
        "/chat",
        &json!({"id":"errors","text":"Different request"}),
        409,
    )?;
    server.send(
        "POST",
        "/draft",
        &json!({"id":"errors","revision":3,"text":"meeting"}),
        409,
    )?;
    Ok(())
}

#[test]
fn work_view_shows_a_committed_read_before_results_and_follow_up_uses_same_run() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    fixture.fault("read-production-gateway", "hold_read")?;
    let request = "What’s causing the errors in production?";
    let receipt = server.send(
        "POST",
        "/investigate",
        &json!({
            "id":"work-view",
            "request":request,
            "scope":{"team":"Core Services","services":["gateway"],"environment":"production"},
        }),
        202,
    )?;
    let id = job(&receipt)?;
    let path = format!("/work/{id}");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let view = server.get(&path)?;
        assert_eq!(view["request"], request);
        let state = view["steps"].as_array().ok_or("Missing progress")?;
        if state
            .last()
            .is_some_and(|step| step["kind"] == "reading_sources")
        {
            assert_eq!(view["job"]["status"], "running");
            assert!(state
                .last()
                .is_some_and(|step| step["sources"] == json!([])));
            break;
        }
        assert!(Instant::now() < deadline, "Missing active read in {view}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let send = |id, text, code| {
        server.send(
            "POST",
            &format!("{path}/messages"),
            &json!({"id":id,"text":text}),
            code,
        )
    };
    send("early", "Check again", 409)?;
    server.wait(id, "completed")?;

    let followup = "Check gateway again";
    let reply = send("follow-1", followup, 202)?;
    assert_eq!(job(&reply)?, id);
    send("follow-1", followup, 202)?;
    send("follow-1", "Different request", 409)?;
    server.wait(id, "completed")?;
    let view = server.get(&path)?;
    let rendered = view["findings_html"]
        .as_str()
        .ok_or("Missing formatted findings")?;
    assert!(rendered.contains("<strong>gateway</strong>"));
    assert!(rendered.contains("<ul>"));
    assert!(rendered.contains(r##"href="#investigation-source-0""##));
    assert!(!rendered.contains("mock://"));
    assert!(!rendered.contains("**gateway**"));
    assert_eq!(view["messages"].as_array().map(Vec::len), Some(1));
    assert_eq!(view["messages"][0]["text"], followup);
    assert_eq!(view["messages"][0]["reply"]["status"], "completed");
    assert_eq!(
        view["messages"][0]["reply"]["sources"][0]["service"],
        "gateway"
    );
    let steps = view["steps"].as_array().ok_or("Missing progress")?;
    let checked: Vec<_> = steps
        .iter()
        .filter(|step| step["kind"] == "sources_checked")
        .collect();
    assert_eq!(checked.len(), 2);
    assert_eq!(checked[1]["sources"][0]["service"], "gateway");
    assert_eq!(checked[1]["sources"][0]["environment"], "production");
    assert!(steps
        .windows(2)
        .all(|steps| steps[0]["sequence"].as_i64() < steps[1]["sequence"].as_i64()));
    assert!(steps.iter().any(|step| step["kind"] == "run_ended"));
    assert!(steps.windows(2).any(
        |steps| steps[0]["kind"] == "sources_checked" && steps[1]["kind"] == "model_requested"
    ));
    assert_eq!(server.get("/activity")?.as_array().map(Vec::len), Some(1));
    drop(server);
    let restarted = fixture.start()?;
    assert_eq!(restarted.get(&path)?, view);
    Ok(())
}

#[test]
fn conversation_keeps_findings_after_a_plain_reply_and_a_failed_refresh() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let receipt = server.send(
        "POST",
        "/investigate",
        &json!({
            "id":"conversation",
            "request":"What’s causing all the errors in production?",
            "scope":{"team":"Core Services","services":["gateway"],"environment":"production"},
        }),
        202,
    )?;
    let id = job(&receipt)?;
    let path = format!("/work/{id}");
    let initial = server.wait(id, "completed")?;
    let report = server.get(&path)?;
    let send = |id, text| {
        server.send(
            "POST",
            &format!("{path}/messages"),
            &json!({"id":id,"text":text}),
            202,
        )
    };

    fixture.fault("read-production-gateway", "deny")?;
    send("thanks", "Thank you!")?;
    let completed = server.wait(id, "completed")?;
    let conversation = server.get(&path)?;
    assert_eq!(completed["detail"], initial["detail"]);
    assert_eq!(conversation["findings_html"], report["findings_html"]);
    assert_eq!(conversation["findings_sources"], report["findings_sources"]);
    let reply = &conversation["messages"][0]["reply"];
    assert_eq!(reply["status"], "completed");
    assert_eq!(reply["sources"], json!([]));
    assert_eq!(reply["html"], "<p>You’re welcome.</p>\n");

    send("refresh", "Check gateway again")?;
    server.wait(id, "completed")?;
    let refreshed = server.get(&path)?;
    assert_eq!(refreshed["findings_html"], report["findings_html"]);
    assert_eq!(refreshed["findings_sources"], report["findings_sources"]);
    assert_eq!(refreshed["messages"][0], conversation["messages"][0]);
    assert_eq!(refreshed["messages"][1]["reply"]["status"], "needs_review");
    assert_eq!(refreshed["can_follow_up"], true);
    drop(server);
    let restarted = fixture.start()?;
    assert_eq!(restarted.get(&path)?, refreshed);
    Ok(())
}

#[test]
fn conversation_keeps_chat_checklists_and_report_revisions_distinct() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let request = json!({
        "id":"output-conversation",
        "request":"What’s causing all the errors in production?",
        "scope":{"team":"Core Services","services":["gateway"],"environment":"production"},
    });
    let receipt = server.send("POST", "/investigate", &request, 202)?;
    let id = job(&receipt)?;
    let path = format!("/work/{id}");
    server.wait(id, "completed")?;
    let initial = server.get(&path)?;
    let follow_up = |turn, text| -> Result<Value> {
        server.send(
            "POST",
            &format!("{path}/messages"),
            &json!({"id":turn,"text":text}),
            202,
        )?;
        server.wait(id, "completed")?;
        server.get(&path)
    };

    let plain = follow_up("advice", "What can we do to fix it?")?;
    assert!(plain["messages"][0]["reply"]["output"].is_null());
    assert!(plain["messages"][0]["reply"]["html"]
        .as_str()
        .is_some_and(|html| html.contains("upstream logs")));

    let checklist = follow_up("steps", "Make that a remediation checklist.")?;
    let reply = &checklist["messages"][1]["reply"];
    assert_eq!(reply["output"], "checklist");
    assert!(reply["html"]
        .as_str()
        .is_some_and(|html| html.contains("type=\"checkbox\"")));

    let updated = follow_up("refresh", "Recheck Gateway and update the report.")?;
    let revision = &updated["messages"][2]["reply"];
    assert_eq!(revision["output"], "investigation_revision");
    assert!(revision["at"].as_i64().is_some());
    assert_eq!(revision["sources"][0]["service"], "gateway");
    assert_eq!(updated["findings_html"], initial["findings_html"]);
    assert_eq!(updated["findings_sources"], initial["findings_sources"]);

    fixture.fault("read-production-gateway", "deny")?;
    let failed = follow_up("failed-refresh", "Recheck Gateway and update the report.")?;
    assert_eq!(failed["messages"][3]["reply"]["status"], "needs_review");
    assert!(failed["messages"][3]["reply"]["output"].is_null());
    assert_eq!(failed["messages"][2]["reply"], *revision);
    assert_eq!(failed["findings_html"], initial["findings_html"]);
    drop(server);
    assert_eq!(fixture.start()?.get(&path)?, failed);
    Ok(())
}

#[test]
fn old_overwritten_findings_are_recovered_from_the_initial_run() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let receipt = server.send(
        "POST",
        "/investigate",
        &json!({
            "id":"legacy-conversation",
            "scope":{"team":"Core Services","services":["gateway"],"environment":"production"},
        }),
        202,
    )?;
    let id = job(&receipt)?;
    let path = format!("/work/{id}");
    server.wait(id, "completed")?;
    let report = server.get(&path)?;
    server.send(
        "POST",
        &format!("{path}/messages"),
        &json!({"id":"follow-1","text":"Thanks"}),
        202,
    )?;
    server.wait(id, "completed")?;
    drop(server);
    // Match the state left by a worker that wrote a follow-up outcome over its report.
    let db = Connection::open(fixture.directory.join("connected.sqlite"))?;
    db.execute("DELETE FROM investigation_replies WHERE job=?1", [id])?;
    db.execute("UPDATE jobs SET status='needs_review',detail='Rexy could not confirm current sources.',sources='[]' WHERE key=?1", [id])?;
    drop(db);
    let restarted = fixture.start()?;
    let view = restarted.get(&path)?;
    assert_eq!(view["findings_html"], report["findings_html"]);
    assert_eq!(view["findings_sources"], report["findings_sources"]);
    assert_eq!(
        view["messages"][0]["reply"]["html"],
        "<p>You’re welcome.</p>\n"
    );
    assert_eq!(view["can_follow_up"], true);
    restarted.send(
        "POST",
        &format!("{path}/messages"),
        &json!({"id":"follow-2","text":"Thank you"}),
        202,
    )?;
    restarted.wait(id, "completed")?;
    assert_eq!(
        restarted.get(&path)?["findings_html"],
        report["findings_html"]
    );
    Ok(())
}

#[test]
fn work_view_preserves_a_background_trigger_and_can_stop_a_read() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    fixture.fault("read-staging-gateway", "hold_read")?;
    let receipt = server.send("POST", "/demo/sustained", &json!({}), 202)?;
    let id = job(&receipt)?;
    server.wait(id, "needs_confirmation")?;
    let path = format!("/work/{id}");
    let view = server.get(&path)?;
    assert_eq!(view["trigger"]["type"], "latency_alert");
    assert_eq!(view["trigger"]["environment"], "staging");
    assert!(view["trigger_at"].as_i64().is_some_and(|value| value > 0));
    assert_eq!(view["steps"], json!([]));
    server.send(
        "POST",
        &format!("/activity/{id}/confirm"),
        &Value::Null,
        200,
    )?;
    server.wait(id, "running")?;
    server.send("POST", &format!("/activity/{id}/stop"), &Value::Null, 200)?;
    server.wait(id, "stopped")?;
    assert_eq!(server.get(&path)?["job"]["status"], "stopped");
    Ok(())
}

#[test]
fn alerts_recheck_sources_and_route_recovered_sustained_and_unknown_signals() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    server.policy(true, true, "mock_channel")?;
    let recovered = server.send("POST", "/demo/recovered", &json!({}), 202)?;
    let recovered = server.wait(job(&recovered)?, "ignored")?;
    assert_eq!(recovered["plan"]["sources"][0]["recovered"], true);
    assert_eq!(recovered["proofs"], json!([]));

    let sustained = server.send("POST", "/demo/sustained", &json!({}), 202)?;
    let result = server.wait(job(&sustained)?, "completed")?;
    assert_eq!(result["proofs"][0]["effect"]["destination"], "mock-channel");
    assert!(result["detail"]
        .as_str()
        .is_some_and(|detail| detail.contains("staging")));
    let duplicate = server.send("POST", "/demo/sustained", &json!({}), 202)?;
    server.wait(job(&duplicate)?, "linked")?;
    let unknown = server.send("POST", "/demo/uncertain", &json!({}), 202)?;
    assert!(server.wait(job(&unknown)?, "needs_review")?["plan"]["investigation"].is_null());
    Ok(())
}

#[test]
fn presentation_prep_previews_the_person_and_date_without_booking() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let text = "let's prep a presentation with Jen next week on thursday";
    let today = Zoned::now().date();
    let next_thursday = today - today.weekday().to_monday_zero_offset().days() + 10.days();
    let preview = server.send(
        "POST",
        "/draft",
        &json!({
            "id": "presentation-prep", "revision": 1, "text": text,
            "calendar": {"today": today.to_string(), "time_zone": "Europe/Stockholm"},
        }),
        200,
    )?;
    assert_eq!(preview["capability"], "calendar.availability");
    assert_eq!(
        preview["card"]["week"]["requested_day"],
        next_thursday.to_string()
    );
    assert_eq!(preview["card"]["name"], "jen");
    assert!(preview["card"]["attendee"].is_null());
    assert_eq!(preview["card"]["people"], json!([]));
    assert_eq!(server.get("/activity")?, json!([]));

    let known = server.draft(
        "presentation-prep-jan",
        1,
        "Let's prep for a presentation with Jan next week on thursday.",
        Some("jan-design"),
    )?;
    assert_eq!(known["card"]["attendee"]["name"], "Jan Berg");
    let deadline = server.draft(
        "presentation-deadline",
        1,
        "Let's prep a presentation with Jen by Thursday.",
        None,
    )?;
    assert!(deadline["card"].is_null());

    let submitted = server.send(
        "POST",
        "/chat",
        &json!({"id":"presentation-prep","text":text}),
        202,
    )?;
    assert_eq!(submitted["capability"], "chat.respond");

    let lookup = server.draft(
        "presentation-lookup",
        1,
        "Find a presentation to prepare for Thursday",
        None,
    )?;
    assert_eq!(lookup["card"]["type"], "presentations");
    Ok(())
}

#[test]
fn presentation_sender_and_preference_use_preview_feedback() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let search = server.draft("slides", 1, "I'm looking for a presentation", None)?;
    assert_eq!(search["card"]["documents"][0]["title"], "Release readiness");
    assert_eq!(
        search["card"]["documents"].as_array().map(Vec::len),
        Some(3)
    );
    let filtered = server.draft(
        "slides",
        2,
        "I'm looking for a presentation sent by Mark",
        None,
    )?;
    assert_eq!(filtered["card"]["sender"]["name"], "Mark Olsen");
    assert_eq!(
        filtered["card"]["documents"].as_array().map(Vec::len),
        Some(2)
    );

    for index in 0..3 {
        let draft = format!("choice-{index}");
        let text = "a meeting and a presentation";
        assert_eq!(
            server.draft(&draft, 1, text, None)?["capability"],
            "calendar.availability"
        );
        server.send(
            "POST",
            "/feedback",
            &json!({"draft":draft,"revision":1,"kind":"correct","capability":"documents.find"}),
            204,
        )?;
    }
    assert_eq!(
        server.get("/settings")?["preferences"][0]["status"],
        "suggested"
    );
    assert_eq!(
        server.draft("different", 1, "meeting and a presentation", None)?["capability"],
        "calendar.availability"
    );
    server.send(
        "PUT",
        "/preferences/documents.find",
        &json!({"action":"accept","label":"Show shared slides first"}),
        204,
    )?;
    assert_eq!(
        server.draft("different", 2, "meeting and a presentation", None)?["capability"],
        "documents.find"
    );
    server.send(
        "PUT",
        "/preferences/documents.find",
        &json!({"action":"remove"}),
        204,
    )?;
    assert_eq!(
        server.draft("different", 3, "meeting and a presentation", None)?["capability"],
        "calendar.availability"
    );
    Ok(())
}

#[test]
fn document_search_finds_more_than_presentations_and_retains_source_identity() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let browse = server.draft("document-browser", 1, "Find documents", None)?;
    let kinds: std::collections::BTreeSet<_> = browse["card"]["documents"]
        .as_array()
        .ok_or("Missing documents")?
        .iter()
        .filter_map(|doc| doc["kind"].as_str())
        .collect();
    assert_eq!(
        kinds,
        ["document", "presentation", "spreadsheet"]
            .into_iter()
            .collect()
    );
    let matched = server.draft(
        "document-browser",
        2,
        "Find the latest launch brief shared by Maya",
        None,
    )?;
    let docs = matched["card"]["documents"]
        .as_array()
        .ok_or("Missing documents")?;
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["title"], "Checkout launch brief");
    assert_eq!(docs[0]["reference"], "mock://documents/launch-brief-42");
    let denied_match = server.draft(
        "document-browser",
        3,
        "Find the launch brief shared by Mark",
        None,
    )?;
    assert_eq!(denied_match["card"]["documents"], json!([]));
    assert_eq!(server.get("/discussions")?, json!([]));
    Ok(())
}

#[test]
fn a_meeting_brief_uses_the_selected_event_and_reopens_after_restart() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let text = "Prepare me for my first meeting tomorrow";
    let preview = server.draft("meeting-brief", 1, text, None)?;
    assert_eq!(preview["capability"], "calendar.prepare_brief");
    let card = &preview["card"];
    let events = card["events"].as_array().ok_or("Missing events")?;
    assert_eq!(events.len(), 2);
    assert_eq!(server.get("/discussions")?, json!([]));
    let mut request = json!({"id":"meeting-brief","text":text,"event":events[1]["id"],"date":card["date"],"time_zone":card["time_zone"]});
    let receipt = server.send("POST", "/meeting-brief", &request, 202)?;
    let id = job(&receipt)?;
    server.wait(id, "completed")?;
    let path = format!("/work/{id}");
    let view = server.get(&path)?;
    let brief = &view["brief"];
    assert_eq!(view["request"], text);
    assert_eq!(brief["event"]["title"], "Checkout design review");
    assert_eq!(brief["documents"].as_array().map(Vec::len), Some(2));
    assert_eq!(brief["documents"][1]["title"], "Design review notes");
    assert_eq!(brief["notes"].as_array().map(Vec::len), Some(1));
    assert_eq!(server.get("/discussions")?[0]["title"], text);
    assert_eq!(
        server.send("POST", "/meeting-brief", &request, 202)?["key"],
        id
    );
    request["event"] = events[0]["id"].clone();
    server.send("POST", "/meeting-brief", &request, 409)?;
    request["id"] = json!("stale-meeting");
    request["event"] = json!("missing-event");
    let stale = server.send("POST", "/meeting-brief", &request, 202)?;
    server.wait(job(&stale)?, "needs_review")?;
    assert!(server.get(&format!("/work/{}", job(&stale)?))?["brief"].is_null());
    assert_eq!(
        server
            .request("GET", &format!("/w/checkout{path}"), &[], &Value::Null)?
            .0,
        404
    );
    drop(server);
    assert_eq!(fixture.start()?.get(&path)?["brief"], *brief);
    Ok(())
}

#[test]
fn machine_api_and_signed_webhook_have_separate_stable_receipts() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let token = format!("Bearer {}", fixture.api_key()?);
    let event = json!({"id":"alert-1","event":{"type":"latency_alert","service":"search","environment":"staging"}});
    let (status, _) = server.request("POST", "/events", &[], &event)?;
    assert_eq!(status, 403);
    let (status, receipt) =
        server.request("POST", "/events", &[("Authorization", &token)], &event)?;
    assert_eq!(status, 202);
    server.wait(job(&receipt)?, "ignored")?;
    let (status, replay) =
        server.request("POST", "/events", &[("Authorization", &token)], &event)?;
    assert_eq!(status, 202);
    assert_eq!(job(&replay)?, job(&receipt)?);
    let mut changed = event.clone();
    changed["event"]["service"] = json!("gateway");
    let (status, _) = server.request("POST", "/events", &[("Authorization", &token)], &changed)?;
    assert_eq!(status, 409);
    let (status, _) = server.request(
        "POST",
        "/hooks/fixture",
        &[("X-Rexy-Signature", "bad")],
        &event,
    )?;
    assert_eq!(status, 403);
    let timer = json!({"event":event["event"],"interval_seconds":5});
    let (status, _) = server.request(
        "PUT",
        "/schedules/latency",
        &[("Authorization", &token)],
        &timer,
    )?;
    assert_eq!(status, 204);
    let state = Connection::open(fixture.directory.join("connected.sqlite"))?;
    state.execute("UPDATE schedules SET next_due=1 WHERE key='latency'", [])?;
    server.wait("schedule-latency-1", "ignored")?;
    Ok(())
}

#[test]
fn restart_after_a_source_write_recovers_the_pending_proof() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    fixture.fault("tue-1400", "hold_ack")?;
    let receipt = server.send(
        "POST",
        "/book",
        &json!({"id":"interrupted","person":"jan-core","slot":"tue-1400"}),
        202,
    )?;
    let source = source_after_write(&fixture)?;
    let state = Connection::open(fixture.directory.join("connected.sqlite"))?;
    let pending: String =
        state.query_row("SELECT state FROM effect_results", [], |row| row.get(0))?;
    assert_eq!(pending, "pending");
    drop(server);

    let reopened = fixture.start()?;
    let result = reopened.wait(job(&receipt)?, "completed")?;
    assert_eq!(result["proofs"][0]["effect"]["slot"], "tue-1400");
    let written: i64 = source.query_row("SELECT count(*) FROM effects", [], |row| row.get(0))?;
    assert_eq!(written, 1);
    Ok(())
}

fn source_after_write(fixture: &Fixture) -> Result<Connection> {
    let source = Connection::open(fixture.directory.join("connected-sources.sqlite"))?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let written: i64 =
            source.query_row("SELECT count(*) FROM effects", [], |row| row.get(0))?;
        if written == 1 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "The source did not receive the operation"
        );
        thread::sleep(Duration::from_millis(20));
    }
    Ok(source)
}

#[test]
fn a_write_acknowledgement_without_matching_target_state_requires_review() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    fixture.fault("tue-1400", "hold_ack")?;
    let receipt = server.send(
        "POST",
        "/book",
        &json!({"id":"mismatch","person":"jan-core","slot":"tue-1400"}),
        202,
    )?;
    let source = source_after_write(&fixture)?;
    source.execute(
        "UPDATE slots SET person='jan-design' WHERE id='tue-1400'",
        [],
    )?;
    let id = job(&receipt)?;
    let result = server.wait(id, "needs_review")?;
    assert_eq!(result["proofs"], json!([]));
    server.send("POST", &format!("/activity/{id}/retry"), &Value::Null, 200)?;
    server.wait(id, "needs_review")?;
    let written: i64 = source.query_row("SELECT count(*) FROM effects", [], |row| row.get(0))?;
    assert_eq!(written, 1);
    Ok(())
}

#[test]
fn workflow_requests_suppress_one_off_previews_and_replay_the_saved_route() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let mut request = json!({"id":"build","text":"Could you automate reporting failed CI checks on branch main?","revision":1});
    let preview = server.send("POST", "/draft", &request, 200)?;
    assert!(preview["card"].is_null());
    assert_eq!(preview["refine"], false);
    assert_eq!(server.get("/activity")?, json!([]));
    let path = format!("{SHARED_WORKSPACE_PATH}/chat");
    let draft = server.send("POST", &path, &request, 202)?;
    assert_eq!(draft["capability"], "workflow.propose");
    assert_eq!(
        server.send("POST", &path, &request, 202)?["key"],
        draft["key"]
    );
    request["text"] = json!("Show failed checks once");
    server.send("POST", &path, &request, 409)?;
    request["id"] = json!("one-off");
    assert_eq!(
        server.send("POST", &path, &request, 200)?["card"]["type"],
        "failed_checks"
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn scheduled_evaluation_runs_real_requests_against_isolated_seeded_sources() -> Result {
    let fixture = Fixture::new()?;
    let server = Server::start_seeded(&fixture.directory, "101")?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let report = loop {
        let history = server.get("/evaluation")?;
        if history["runs"][0]["report"].is_object() {
            break history["runs"][0]["report"].clone();
        }
        assert!(
            Instant::now() < deadline,
            "Missing scheduled evaluation: {history}"
        );
        thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(report["status"], "passed", "{report}");
    assert_eq!(report["seed"], 101);
    assert_eq!(report["suite"], "seeded-workspace-v3");
    let cases = report["cases"]
        .as_array()
        .ok_or("Missing evaluation cases")?;
    let [booking, mismatch, workflow] = cases.as_slice() else {
        return Err("Missing calendar or workflow case".into());
    };
    for (index, case) in [booking, mismatch].into_iter().enumerate() {
        assert_eq!(case["outcome"]["verdict"], "pass", "{case}");
        assert_eq!(case["outcome"]["tool_actions"], 1);
        assert_eq!(case["evidence"]["precision"]["passed"], 2);
        assert!(case["evidence"]["verification_ms"].is_u64());
        let proof: Value = serde_json::from_str(
            case["evidence"]["records"][0]["detail"]
                .as_str()
                .ok_or("Missing observation")?,
        )?;
        assert_eq!(proof["readback_fault"], index == 1);
        assert_eq!(proof["results"][4], json!(["readback_verdict", true]));
    }
    assert_eq!(workflow["outcome"]["verdict"], "pass");
    assert_eq!(workflow["outcome"]["tool_actions"], 1);
    assert_eq!(
        workflow["evidence"]["precision"],
        json!({
            "rubric":"workspace-workflow-routing-v1","passed":3,"total":3
        })
    );
    assert!(report["checker_digest"].is_string());
    assert_eq!(server.get("/activity")?, json!([]));
    let sources = Connection::open(fixture.directory.join("connected-sources.sqlite"))?;
    let writes: i64 = sources.query_row("SELECT COUNT(*) FROM effects", [], |row| row.get(0))?;
    assert_eq!(writes, 0);
    Ok(())
}

#[test]
fn shared_workspace_reviews_and_reverses_a_seeded_routing_change() -> Result {
    let fixture = Fixture::new()?;
    let path = "/w/checkout/improvements";
    let draft = |server: &Server, workspace: &str, id: &str| {
        server.send(
            "POST",
            &format!("{workspace}/draft"),
            &json!({
                "id": id, "revision": 1, "text":"Find the checkout meeting notes"
            }),
            200,
        )
    };

    let first = fixture.start()?;
    assert_eq!(
        draft(&first, "/w/checkout", "baseline")?["capability"],
        "calendar.availability"
    );
    let (status, _) = first.request("GET", "/improvements", &[], &Value::Null)?;
    assert_eq!(status, 403);
    let initial = first.get(path)?;
    assert_eq!(initial["trials"], json!([]));
    let compare = json!({"action":"compare","generation":0});
    let (status, _) = first.request("POST", path, &[], &compare)?;
    assert_eq!(status, 403);
    let compared = first.send("POST", path, &compare, 200)?;
    let trial = &compared["trials"][0];
    let report = &trial["report"];
    assert_eq!(report["eligible"], true, "{report}");
    assert_eq!(report["identity"]["generation"], 0);
    assert_eq!(
        report["cases"][0]["comparison"]["baseline"]["verdict"],
        "fail"
    );
    assert_eq!(
        report["cases"][0]["comparison"]["candidate"]["verdict"],
        "pass"
    );
    assert_eq!(
        report["cases"][5]["comparison"]["candidate"]["verdict"],
        "pass"
    );
    let activate = json!({"action":"activate","generation":0,"trial":trial["id"]});
    assert_eq!(
        first.send("POST", path, &activate, 200)?["active"],
        "document-lookup-v1"
    );
    assert_eq!(
        draft(&first, "/w/checkout", "candidate")?["capability"],
        "documents.find"
    );
    assert_eq!(
        draft(&first, "", "personal")?["capability"],
        "calendar.availability"
    );
    drop(first);

    let reopened = fixture.start()?;
    assert_eq!(reopened.get(path)?["decisions"][0]["trial"], trial["id"]);
    assert_eq!(
        draft(&reopened, "/w/checkout", "reopened")?["capability"],
        "documents.find"
    );
    reopened.send("POST", path, &activate, 409)?;
    let reverted = reopened.send(
        "POST",
        path,
        &json!({"action":"rollback","generation":1}),
        200,
    )?;
    assert_eq!(reverted["active"], "first-match-v1");
    assert_eq!(
        draft(&reopened, "/w/checkout", "restored")?["capability"],
        "calendar.availability"
    );
    reopened.send(
        "POST",
        path,
        &json!({"action":"activate","generation":2,"trial":trial["id"]}),
        409,
    )?;
    Ok(())
}

#[test]
fn investigation_uses_normalized_observations_and_refreshes_the_simulated_window() -> Result {
    let fixture = Fixture::new()?;
    let server = Server::start_seeded(&fixture.directory, "101")?;
    let sources = Connection::open(
        fixture
            .directory
            .join("workspaces/checkout/connected-sources.sqlite"),
    )?;
    let time = 1_796_123_600_000_i64;
    sources.execute("INSERT INTO simulation_clock VALUES (1,?1)", [time])?;
    let receipt = server.send("POST", "/w/checkout/investigate", &json!({
        "id":"grounded-investigation",
        "request":"What’s causing all the errors in production?",
        "scope":{"team":"Core Services","services":["gateway","search"],"environment":"production"},
    }), 202)?;
    let id = job(&receipt)?;
    server.wait_in("/w/checkout", id, "completed")?;
    let path = format!("/w/checkout/work/{id}");
    let first = server.get(&path)?;
    assert!(
        first["findings_html"]
            .as_str()
            .is_some_and(|html| html.contains("requests failed")),
        "{first}"
    );
    let records = first["findings_sources"]
        .as_array()
        .ok_or("Missing service measurements")?;
    assert_eq!(records.len(), 2);
    let evidence = &records[0]["evidence"];
    assert_eq!(evidence[0]["value"]["type"], "requests");
    assert_eq!(evidence[1]["value"]["type"], "logs");
    assert_eq!(evidence[0]["kind"], "simulation");
    assert_ne!(evidence[0]["detail"], evidence[1]["detail"]);
    assert_eq!(evidence[0]["connection"], "workplace-simulation");
    let follow_up = |turn, text| -> Result<Value> {
        server.send(
            "POST",
            &format!("{path}/messages"),
            &json!({"id":turn,"text":text}),
            202,
        )?;
        server.wait_in("/w/checkout", id, "completed")?;
        server.get(&path)
    };
    let actions = follow_up("next", "what can we do about it?")?;
    let action_text = actions["messages"][0]["reply"]["html"]
        .as_str()
        .ok_or("Missing recommendations")?;
    assert!(
        action_text.contains("upstream logs") && action_text.contains("release timeline"),
        "{actions}"
    );
    let procedure = follow_up("procedure", "how would I do that?")?;
    assert_eq!(procedure["messages"][1]["text"], "how would I do that?");
    assert!(procedure["messages"][1]["reply"]["output"].is_null());
    assert_eq!(procedure["findings_html"], first["findings_html"]);
    assert_eq!(procedure["messages"][0]["reply"]["html"], action_text);
    let procedure = procedure["messages"][1]["reply"]["html"]
        .as_str()
        .ok_or("Missing procedure")?;
    assert!(
        procedure.contains("Divide failed requests by total requests"),
        "{procedure}"
    );
    assert_ne!(procedure, action_text);
    let explanation = follow_up("explain", "explain these errors")?;
    let explanation = explanation["messages"][2]["reply"]["html"]
        .as_str()
        .ok_or("Missing explanation")?;
    assert!(
        explanation.contains("why the dependency failed"),
        "{explanation}"
    );
    assert_ne!(action_text, explanation);
    sources.execute(
        "UPDATE simulation_clock SET at=?1 WHERE id=1",
        [time + 900_000],
    )?;
    let refreshed = follow_up("refresh", "Refresh the investigation report")?;
    assert_eq!(refreshed["findings_sources"], first["findings_sources"]);
    let latest = &refreshed["messages"][3]["reply"];
    assert_eq!(latest["output"], "investigation_revision", "{refreshed}");
    assert_ne!(latest["sources"][0]["revision"], records[0]["revision"]);
    assert_ne!(
        latest["sources"][0]["evidence"][0]["observed_at"],
        evidence[0]["observed_at"]
    );
    assert_ne!(
        latest["sources"][0]["evidence"][0]["value"],
        evidence[0]["value"]
    );
    Ok(())
}

#[test]
fn multiple_simulated_ci_accounts_use_the_same_resource_and_read_controls() -> Result {
    let fixture = Fixture::new()?;
    let server = Server::start_seeded(&fixture.directory, "101")?;
    let scope = "/w/checkout";
    let view = server.get(&format!("{scope}/connections"))?;
    let resources = view["resources"].as_array().ok_or("Missing repositories")?;
    assert_eq!(resources.len(), 3, "{view}");
    let read = format!("{scope}/checks/failed");
    for account in ["simulation-payments", "simulation-observability"] {
        let connection = format!("github:{account}");
        let resource = resources
            .iter()
            .find(|row| row["connection"] == connection)
            .ok_or("Missing account")?;
        assert_eq!(resource["simulation"], true);
        let report = server.send(
            "POST",
            &read,
            &json!({"repository":resource["repository"], "branch":"main", "connection":connection}),
            200,
        )?;
        assert_eq!(report["connection"], connection);
        assert_eq!(
            report["checks"].as_array().ok_or("Missing checks")?.len(),
            1
        );
        assert_eq!(report["checks"][0]["branch"], "main");
        let denied = server.send(
            "POST",
            &read,
            &json!({"repository":resource["repository"], "connection":"github"}),
            403,
        )?;
        assert!(denied.is_object());
        let grant = format!("{scope}/connections/github/grant");
        server.send(
            "PUT",
            &grant,
            &json!({"repository":resource["repository"],"connection":connection,"active":false}),
            200,
        )?;
        server.send(
            "POST",
            &read,
            &json!({"repository":resource["repository"]}),
            403,
        )?;
        let link = format!("{read}/{}", report["id"].as_str().ok_or("Missing report")?);
        assert_eq!(server.request("GET", &link, &[], &Value::Null)?.0, 404);
    }
    Ok(())
}
