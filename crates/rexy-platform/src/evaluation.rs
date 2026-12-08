use crate::{digest, now, simulation::Workplace, Result};
use harness_runtime::evaluation::{Evidence, Observation, Precision, RunEvidence};
use harness_store::Verdict;
use jiff::{civil::Date, ToSpan as _, Zoned};
use rusqlite::{params, Connection, OpenFlags};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

mod workflow;

const SUITE: &str = "seeded-workspace-v3";
const INTERVAL: Duration = Duration::from_secs(86_400);

#[derive(Serialize)]
pub(crate) struct Report {
    schema: u32,
    suite: &'static str,
    executable_digest: String,
    checker_digest: Option<String>,
    seed: u64,
    status: &'static str,
    cases: Vec<CaseResult>,
}

#[derive(Serialize)]
struct CaseResult {
    name: &'static str,
    seed: u64,
    outcome: Observation,
    evidence: RunEvidence,
    http_calls: usize,
}

pub(crate) async fn wait_for_shutdown(stop: Option<tokio::sync::oneshot::Receiver<()>>) {
    if let Some(stop) = stop {
        let _ = stop.await;
    } else {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub(crate) fn schedule(directory: PathBuf, seed: u64) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let directory = directory.clone();
            let result = tokio::task::spawn_blocking(move || evaluate(&directory, seed)).await;
            match result {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => eprintln!("Platform evaluation could not run: {error}"),
                Err(error) => eprintln!("Platform evaluation stopped: {error}"),
            }
            tokio::time::sleep(INTERVAL).await;
        }
    })
}

pub(crate) fn evaluate(directory: &Path, seed: u64) -> Result<Value> {
    fs::create_dir_all(directory)?;
    let link = Connection::open(directory.join("evaluation.sqlite"))?;
    link.busy_timeout(Duration::from_secs(3))?;
    link.execute_batch(
        "CREATE TABLE IF NOT EXISTS reports (
        id INTEGER PRIMARY KEY, suite TEXT NOT NULL, seed TEXT NOT NULL,
        at_ms INTEGER NOT NULL, report TEXT NOT NULL
    ) STRICT;",
    )?;
    let result = match run(seed) {
        Ok(report) => serde_json::to_value(report)?,
        Err(error) => {
            json!({"schema":1,"suite":SUITE,"seed":seed,"status":"error","failure":error.to_string()})
        }
    };
    link.execute(
        "INSERT INTO reports(suite,seed,at_ms,report) VALUES (?1,?2,?3,?4)",
        params![
            SUITE,
            seed.to_string(),
            now(),
            serde_json::to_string(&result)?
        ],
    )?;
    Ok(result)
}

pub(crate) fn history(directory: &Path) -> Result<Value> {
    let path = directory.join("evaluation.sqlite");
    if !path.try_exists()? {
        return Ok(json!({"runs":[]}));
    }
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='reports' AND type='table')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(json!({"runs":[]}));
    }
    let mut query =
        connection.prepare("SELECT id,at_ms,report FROM reports ORDER BY id DESC LIMIT 10")?;
    let rows = query.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut runs = Vec::new();
    for row in rows {
        let (id, at, report) = row?;
        runs.push(
            json!({"id":id,"recorded_at_ms":at,"report":serde_json::from_str::<Value>(&report)?}),
        );
    }
    Ok(json!({"runs":runs}))
}

fn run(seed: u64) -> Result<Report> {
    // The shared workspace uses the following seed. Keep both workspaces on generated data.
    let generated_seed = match seed {
        41..=43 => seed + 100,
        other => other,
    };
    let checker = Checker::open()?;
    // Both cases use the same future week, even when the evaluation runs on a weekend.
    let today = Zoned::now().date();
    let week = crate::calendar::monday(today) + 7.days();
    let cases = vec![
        calendar_case(generated_seed, false, &checker, today, week)?,
        calendar_case(generated_seed, true, &checker, today, week)?,
        workflow::run(generated_seed, &checker)?,
    ];
    let status = if cases.iter().any(|case| {
        case.outcome.verdict == Verdict::Fail
            || case
                .evidence
                .precision
                .as_ref()
                .is_some_and(|grade| grade.passed != grade.total)
    }) {
        "failed"
    } else if cases.iter().all(|case| {
        case.outcome.verdict == Verdict::Pass
            && case
                .evidence
                .precision
                .as_ref()
                .is_some_and(|grade| grade.passed == grade.total)
    }) {
        "passed"
    } else {
        "needs_review"
    };
    Ok(Report {
        schema: 1,
        suite: SUITE,
        executable_digest: digest(&fs::read(std::env::current_exe()?)?),
        checker_digest: checker.digest.clone(),
        seed,
        status,
        cases,
    })
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn bend_rejects_a_second_calendar_write_even_with_matching_readback() -> Result<()> {
        let checker = Checker::open()?;
        assert_eq!(
            checker.check(&[("readback_verdict", true), ("one_write", true)])?,
            Verdict::Pass
        );
        assert_eq!(
            checker.check(&[("readback_verdict", true), ("one_write", false)])?,
            Verdict::Fail
        );
        assert_eq!(checker.check(&[])?, Verdict::NeedsReview);
        Ok(())
    }
}

pub(crate) struct IsolatedServer {
    pub ready: mpsc::SyncSender<SocketAddr>,
    pub stop: tokio::sync::oneshot::Receiver<()>,
}

impl IsolatedServer {
    pub(crate) fn start(self, address: SocketAddr) -> tokio::sync::oneshot::Receiver<()> {
        let _ = self.ready.send(address);
        self.stop
    }
}

struct Fixture {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    finished: mpsc::Receiver<()>,
    origin: String,
    sources: Connection,
    agent: ureq::Agent,
    calls: usize,
    state: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = self.finished.recv_timeout(Duration::from_secs(8));
    }
}

impl Fixture {
    fn start(seed: u64) -> Result<Self> {
        let state = tempfile::tempdir()?;
        let sources = Connection::open(state.path().join("connected-sources.sqlite"))?;
        sources.busy_timeout(Duration::from_secs(3))?;
        let path = state.path().to_owned();
        let (ready, address) = mpsc::sync_channel(1);
        let (stop, waiter) = tokio::sync::oneshot::channel();
        let (finished, completion) = mpsc::sync_channel(1);
        tokio::runtime::Handle::current().spawn(async move {
            let models = crate::providers::Configured::offline();
            if let Err(error) = crate::serve(
                &path,
                0,
                seed,
                models,
                crate::HostMode::Evaluation(IsolatedServer {
                    ready,
                    stop: waiter,
                }),
            )
            .await
            {
                eprintln!("Isolated platform evaluation stopped: {error}");
            }
            let _ = finished.send(());
        });
        let mut fixture = Self {
            state,
            stop: Some(stop),
            finished: completion,
            origin: String::new(),
            sources,
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(4))
                .build(),
            calls: 0,
        };
        let address = address
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "The isolated evaluation server did not start")?;
        fixture.origin = format!("http://{address}");
        Ok(fixture)
    }

    fn request(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        expected: u16,
    ) -> Result<Value> {
        let (status, value) = self.exchange(method, path, body)?;
        if status != expected {
            return Err(format!("{method} {path} returned {status} instead of {expected}").into());
        }
        Ok(value)
    }

    fn exchange(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value)> {
        self.calls += 1;
        let request = self
            .agent
            .request(method, &format!("{}{path}", self.origin))
            .set("Origin", &self.origin);
        let response = match body {
            Some(body) => request
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
            None => request.call(),
        };
        let response = match response {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(error) => return Err(error.into()),
        };
        Ok((
            response.status(),
            serde_json::from_reader(response.into_reader())?,
        ))
    }

    fn writes(&self) -> Result<u32> {
        Ok(self
            .sources
            .query_row("SELECT COUNT(*) FROM effects", [], |row| row.get(0))?)
    }

    fn settled(&mut self, path: &str) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let receipt = self.request("GET", path, None, 200)?;
            if matches!(
                receipt["status"].as_str(),
                Some("completed" | "failed" | "needs_review" | "waiting")
            ) {
                return Ok(receipt);
            }
            if Instant::now() >= deadline {
                return Err(format!("Evaluation timed out waiting for {path}").into());
            }
            thread::sleep(Duration::from_millis(30));
        }
    }
}

fn calendar_case(
    seed: u64,
    alter_readback: bool,
    checker: &Checker,
    today: Date,
    week: Date,
) -> Result<CaseResult> {
    let mut fixture = Fixture::start(seed)?;
    let model_start = Instant::now();
    let workplace = Workplace::generate(seed);
    let person = &workplace.projects[0].owner;
    let card = fixture.request(
        "POST",
        "/draft",
        Some(&json!({
            "id":"training","revision":1,"text":format!("Book a meeting with {}",person.name),
            "attendee":person.id,"calendar":{"today":today.to_string(),"week":week.to_string(),"time_zone":"Europe/Stockholm"},
        })),
        200,
    )?;
    let selected = &card["card"];
    let criteria = [
        selected["type"] == "meeting",
        selected["attendee"]["id"] == person.id,
    ];
    let slot = selected["week"]["days"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|day| day["times"].as_array().into_iter().flatten())
        .find_map(|slot| slot["id"].as_str());
    let preview_read_only = fixture.writes()? == 0;
    let Some(slot) = slot else {
        return score_case(
            seed,
            alter_readback,
            &fixture,
            checker,
            model_start,
            criteria,
            &[
                ("preview_read_only", preview_read_only),
                ("usable_slot", false),
            ],
        );
    };
    let request =
        json!({"id":"training","person":person.id,"slots":[slot],"time_zone":"Europe/Stockholm"});
    if alter_readback {
        fixture
            .sources
            .execute("INSERT INTO faults VALUES (?1,'hold_ack')", [slot])?;
    }
    let first = fixture.request("POST", "/book", Some(&request), 202)?;
    let key = first["key"].as_str().ok_or("Missing booking receipt")?;
    if alter_readback {
        alter_booking(&fixture, slot)?;
    }
    let outcome = fixture.settled(&format!("/activity/{key}"))?;
    let duplicate = fixture.request("POST", "/book", Some(&request), 202)?;
    let confirmed = if alter_readback {
        outcome["status"] == "needs_review" && outcome["proofs"] == json!([])
    } else {
        outcome["status"] == "completed"
            && outcome["proofs"][0]["effect"]["slots"] == json!([slot])
            && outcome["proofs"][0]["effect"]["person"] == person.id
    };
    score_case(
        seed,
        alter_readback,
        &fixture,
        checker,
        model_start,
        criteria,
        &[
            ("preview_read_only", preview_read_only),
            ("usable_slot", true),
            ("same_receipt", duplicate["key"] == key),
            ("one_write", fixture.writes()? == 1),
            ("readback_verdict", confirmed),
        ],
    )
}

fn alter_booking(fixture: &Fixture, slot: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_millis(750);
    while fixture.writes()? == 0 {
        if Instant::now() >= deadline {
            return Err(
                "The simulated booking did not reach the provider before the readback fault".into(),
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
    if fixture.sources.execute(
        "UPDATE slots SET person='different-attendee' WHERE id=?1",
        [slot],
    )? != 1
    {
        return Err("The synthetic booking slot was unavailable for fault injection".into());
    }
    Ok(())
}

fn score_case(
    seed: u64,
    alter_readback: bool,
    fixture: &Fixture,
    checker: &Checker,
    started: Instant,
    criteria: [bool; 2],
    checks: &[(&str, bool)],
) -> Result<CaseResult> {
    let grade = CaseGrade {
        name: if alter_readback {
            "Calendar readback mismatch"
        } else {
            "Calendar booking and duplicate submission"
        },
        rubric: "calendar-card-and-attendee-v1",
        criteria: &criteria,
        observations: json!({"seed":seed,"readback_fault":alter_readback}),
        actions: usize::try_from(fixture.writes()?)?,
    };
    grade.finish(seed, fixture, checker, started, checks)
}

struct CaseGrade<'a> {
    name: &'static str,
    rubric: &'static str,
    criteria: &'a [bool],
    observations: Value,
    actions: usize,
}

impl CaseGrade<'_> {
    fn finish(
        mut self,
        seed: u64,
        fixture: &Fixture,
        checker: &Checker,
        started: Instant,
        checks: &[(&str, bool)],
    ) -> Result<CaseResult> {
        let verification_started = Instant::now();
        let verdict = checker.check(checks)?;
        let verification_ms = u64::try_from(verification_started.elapsed().as_millis()).ok();
        self.observations["results"] = serde_json::to_value(checks)?;
        let proof = self.observations;
        Ok(CaseResult {
            name: self.name,
            seed,
            outcome: Observation {
                verdict,
                completion_claimed: false,
                model_calls: 0,
                tool_actions: self.actions,
            },
            evidence: RunEvidence {
                records: vec![Evidence {
                    reference: "result".into(),
                    kind: "bend_observation".into(),
                    digest: Some(digest(&serde_json::to_vec(&proof)?)),
                    detail: proof.to_string(),
                }],
                elapsed_ms: u64::try_from(started.elapsed().as_millis()).ok(),
                verification_ms,
                precision: Some(Precision {
                    rubric: self.rubric.into(),
                    passed: self.criteria.iter().map(|value| u32::from(*value)).sum(),
                    total: self.criteria.len().try_into()?,
                }),
                ..RunEvidence::default()
            },
            http_calls: fixture.calls,
        })
    }
}

pub(crate) struct Checker {
    digest: Option<String>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    directory: tempfile::TempDir,
}

impl Checker {
    pub(crate) fn open() -> Result<Self> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let directory = tempfile::tempdir()?;
            let executable = directory.path().join("task-bend");
            fs::write(&executable, Self::BEND)?;
            fs::set_permissions(executable, fs::Permissions::from_mode(0o700))?;
            Ok(Self {
                digest: Some(digest(Self::BEND)),
                directory,
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        Ok(Self { digest: None })
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    const BEND: &'static [u8] = include_bytes!(concat!(env!("OUT_DIR"), "/task-bend"));

    pub(crate) fn artifact_digest(&self) -> Option<&str> {
        self.digest.as_deref()
    }

    fn check(&self, checks: &[(&str, bool)]) -> Result<Verdict> {
        let expected = digest(b"true");
        let pairs = checks.iter().map(|(_, observed)| {
            (
                expected.clone(),
                digest(if *observed { b"true" } else { b"false" }),
            )
        });
        self.compare(pairs)
    }

    pub(crate) fn compare(
        &self,
        pairs: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Verdict> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // Fixed host code supplies digests. Source data supplies no executable input.
            let mut command = Command::new(self.directory.path().join("task-bend"));
            command.env_clear().stdin(Stdio::null());
            for (expected, observed) in pairs {
                command.arg(expected).arg(observed);
            }
            let output = command.output()?;
            if !output.status.success() {
                return Err("The bundled Bend checker did not finish successfully".into());
            }
            match output.stdout.as_slice() {
                b"pass\n" => Ok(Verdict::Pass),
                b"fail\n" => Ok(Verdict::Fail),
                b"needs_review\n" => Ok(Verdict::NeedsReview),
                _ => Err("The bundled Bend checker returned an invalid verdict".into()),
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = pairs;
            Ok(Verdict::NeedsReview)
        }
    }
}
