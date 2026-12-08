use super::{CaseGrade, CaseResult, Checker, Fixture};
use crate::{
    auth::{SHARED_PATH, SHARED_WORKSPACE},
    Result,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::time::Instant;

const AUTHOR: &str = "Create a reusable workflow to identify and report failed checks in the fictitious repository payments-lab/ledger on the main branch.";
const LOOKUP: &str =
    "Show me the currently failed checks in payments-lab/ledger on the main branch once.";

pub(super) fn run(seed: u64, checker: &Checker) -> Result<CaseResult> {
    let mut fixture = Fixture::start(seed)?;
    let started = Instant::now();
    let author = json!({"id":"author","text":AUTHOR});
    let shared_chat = format!("{SHARED_PATH}/chat");
    let (personal_status, personal) = fixture.exchange("POST", "/chat", Some(&author))?;
    let (lookup_status, lookup) = fixture.exchange(
        "POST",
        &shared_chat,
        Some(&json!({"id":"lookup","text":LOOKUP})),
    )?;
    let (author_status, job) = fixture.exchange("POST", &shared_chat, Some(&author))?;
    let routed = author_status == 202 && job["capability"] == crate::workflows::PROPOSE;
    let mut result = Value::Null;
    if routed {
        let key = job["key"]
            .as_str()
            .ok_or("Missing workflow draft receipt")?;
        let receipt = fixture.settled(&format!("{SHARED_PATH}/activity/{key}"))?;
        if receipt["status"] == "completed" {
            result = test_draft(&mut fixture, key)?;
        }
    }

    let personal_empty = fixture.request("GET", "/activity", None, 200)? == json!([]);
    let shared_db = Connection::open_with_flags(
        fixture
            .state
            .path()
            .join("workspaces")
            .join(SHARED_WORKSPACE)
            .join("connected.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let reads: u32 =
        shared_db.query_row("SELECT COUNT(*) FROM failed_check_results", [], |row| {
            row.get(0)
        })?;
    let criteria = [
        personal_status == 200 && personal["choose_workflow_workspace"] == true,
        lookup_status == 200 && lookup["card"]["type"] == "failed_checks",
        routed,
    ];
    let grade = CaseGrade {
        name: "Workspace workflow and one-off CI lookup",
        rubric: "workspace-workflow-routing-v1",
        criteria: &criteria,
        observations: json!({"seed":seed,"author_request":AUTHOR,"lookup_request":LOOKUP,
            "personal":personal,"lookup_card":lookup["card"]["type"],"capability":job["capability"],
            "observed_read":result,"saved_reads":reads}),
        actions: usize::try_from(reads)?,
    };
    grade.finish(
        seed,
        &fixture,
        checker,
        started,
        &[
            ("personal_activity_empty", personal_empty),
            ("one_saved_read", reads == 1),
            (
                "requested_source",
                result["repository"] == "payments-lab/ledger"
                    && result["connection"] == "github:simulation-payments",
            ),
            ("requested_branch", result["branch"] == "main"),
            (
                "failed_check_observed",
                result["checks"]
                    .as_array()
                    .is_some_and(|checks| checks.len() == 1)
                    && result["checks"][0]["name"] == "Ledger reconciliation integration"
                    && result["checks"][0]["status"] == "failure",
            ),
        ],
    )
}

fn test_draft(fixture: &mut Fixture, key: &str) -> Result<Value> {
    let workflow_path = format!("{SHARED_PATH}/workflows/{key}");
    let draft = fixture.request("GET", &workflow_path, None, 200)?;
    if !draft["published_revision"].is_null() {
        return Ok(Value::Null);
    }
    let (status, run) = fixture.exchange(
        "POST",
        &format!("{workflow_path}/runs"),
        Some(&json!({"mode":"test","revision":draft["draft_revision"]})),
    )?;
    if status != 202 {
        return Ok(Value::Null);
    }
    let id = run["id"].as_str().ok_or("Missing test run ID")?;
    let completed = fixture.settled(&format!("{SHARED_PATH}/workflow-runs/{id}"))?;
    if completed["status"] != "completed" {
        return Ok(Value::Null);
    }
    let Some(result) = completed["steps"][0]["result"].as_str() else {
        return Ok(Value::Null);
    };
    fixture.request(
        "GET",
        &format!("{SHARED_PATH}/checks/failed/{result}"),
        None,
        200,
    )
}
