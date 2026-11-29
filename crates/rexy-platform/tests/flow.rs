//! Exercise the offline platform over real loopback HTTP.
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead as _, BufReader},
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
    origin: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(directory: &Path) -> Result<Self> {
        let child = Command::new(HOST)
            .arg("--state")
            .arg(directory)
            .args(["serve", "--port", "0", "--offline", "--seed", "42"])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut server = Self {
            child,
            origin: String::new(),
        };
        let stdout = server.child.stdout.take().ok_or("No startup output")?;
        for line in BufReader::new(stdout).lines() {
            let line = line?;
            if let Some(origin) = line.strip_prefix("Rexy Platform is listening at ") {
                origin.clone_into(&mut server.origin);
                return Ok(server);
            }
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
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (code, receipt) =
                self.request("GET", &format!("/activity/{key}"), &[], &Value::Null)?;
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
fn meeting_opens_while_typing_and_only_explicit_booking_reserves_a_slot() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let preview = server.draft("meeting", 1, "I want to book a meeting", None)?;
    assert_eq!(preview["card"]["type"], "meeting");
    assert_eq!(preview["card"]["slots"].as_array().map(Vec::len), Some(3));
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
    assert_eq!(preview["card"]["slots"].as_array().map(Vec::len), Some(2));
    assert_eq!(server.get("/activity")?, json!([]));

    fixture.fault("mon-0930", "lose_ack")?;
    let selected = json!({"id":"meeting","person":"jan-core","slot":"mon-0930"});
    let receipt = server.send("POST", "/book", &selected, 202)?;
    let committed = server.wait(job(&receipt)?, "completed")?;
    assert_eq!(committed["proofs"][0]["effect"]["slot"], "mon-0930");
    let repeat = server.send("POST", "/book", &selected, 202)?;
    assert_eq!(receipt["key"], repeat["key"]);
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
fn errors_preview_scopes_sources_and_runs_rexy_when_opted_in() -> Result {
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
    let next = server.draft(
        "errors",
        3,
        "What's causing all the errors in production?",
        None,
    )?;
    let first = job(&next["run"])?;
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
    assert_eq!(job(&repeat["run"])?, first);
    server.send(
        "POST",
        "/draft",
        &json!({"id":"errors","revision":3,"text":"meeting"}),
        409,
    )?;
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
