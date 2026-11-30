//! Exercise the offline platform over real loopback HTTP.
use chrono::{Datelike as _, Days, Local, Weekday};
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
fn drafts_resolve_relative_dates_and_suggest_available_lunch_times() -> Result {
    let fixture = Fixture::new()?;
    let server = fixture.start()?;
    let today = Local::now().date_naive();
    let offset = Weekday::Thu.days_since(today.weekday());
    let thursday = today + Days::new(if offset == 0 { 7 } else { u64::from(offset) });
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
    let next_monday =
        today - Days::new(u64::from(today.weekday().num_days_from_monday())) + Days::new(7);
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
    let today = Local::now().date_naive();
    let eve = chrono::NaiveDate::from_ymd_opt(today.year(), 12, 24).ok_or("Invalid date")?;
    let eve = if eve < today {
        eve.with_year(today.year() + 1).ok_or("Invalid date")?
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
    if eve.weekday() == Weekday::Thu {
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
    let today = Local::now().date_naive();
    let monday = today - Days::new(u64::from(today.weekday().num_days_from_monday()));
    assert_eq!(card["week"]["start"], (monday + Days::new(14)).to_string());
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
    let response = server.send(
        "POST",
        "/book",
        &json!({
            "id":"timed","person":"jan-core","slots":days,"time_zone":"Europe/Stockholm",
        }),
        202,
    )?;
    let proof = server.wait(job(&response)?, "completed")?;
    assert_eq!(proof["proofs"][0]["effect"]["slots"], json!(days));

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
