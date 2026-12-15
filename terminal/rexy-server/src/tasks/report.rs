use super::collect::Measured;
use crate::app::{rpc_error, store_error};
use harness_runtime::worker::Error;
use harness_store::{
    verification::{Certificate, Evidence, EvidenceBody},
    Event, EventKind, Store, Verdict,
};
use rexy_protocol::{
    EventItem, RemoteError, TaskCondition, TaskRequirement, TaskState, TaskUpdate,
};
use rexy_server::task_rules::{Baseline, Measurements, Rule, Task, Value, CONTRACT};
use std::fmt::Write as _;

pub(crate) fn project(
    store: &Store,
    session: &str,
    event: &Event,
) -> Result<Option<EventItem>, RemoteError> {
    if event.kind == EventKind::TaskQualificationStarted {
        return qualification_started(store, event);
    }
    if event.kind == EventKind::GoalProposalRejected {
        return rejected(store, event);
    }
    let goal_id = if event.kind == EventKind::Request {
        let Some(request) = event.message_id.as_deref().and_then(|id| id.parse().ok()) else {
            return Ok(None);
        };
        store
            .goal_for_request(session, request)
            .map_err(|error| store_error(&error))?
    } else {
        event.goal_id
    };
    let Some(id) = goal_id else {
        return Ok(None);
    };
    let Some(goal) = store
        .goal(id)
        .map_err(|error| store_error(&error))?
        .filter(|goal| goal.contract_id == CONTRACT)
    else {
        return Ok(None);
    };
    let payload = store
        .goal_request(id)
        .map_err(|error| store_error(&error))?;
    let task: Task = serde_json::from_slice(&payload).map_err(|_| invalid_result())?;
    let mut update = TaskUpdate {
        goal_id: Some(id),
        source_sequence: task.source_sequence,
        attempt: None,
        state: TaskState::Working,
        conditions: Vec::new(),
        source_revision: None,
        observation_digest: None,
        contract_digest: Some(goal.contract_digest),
        diagnostic: None,
        diagnostic_detail: None,
        coverage: public_coverage(&task),
    };

    let mut measurements = None;
    match event.kind {
        EventKind::Request => update.attempt = Some(1),
        EventKind::GoalRetry => {
            update.state = TaskState::Repairing;
            update.attempt = event.message_id.as_deref().and_then(retry_attempt);
        }
        EventKind::EvidenceCollected => update.state = TaskState::Checking,
        EventKind::Verification | EventKind::VerificationError => {
            let certificate: Certificate = decode(store, &event.payload_digest)?;
            update.state = match certificate.verdict {
                Verdict::Pass => TaskState::Verified,
                Verdict::Fail => TaskState::Failed,
                Verdict::NeedsReview => TaskState::NeedsReview,
            };
            update.attempt = store
                .attempts(id)
                .map_err(|_| invalid_result())?
                .into_iter()
                .find(|attempt| attempt.verification.as_ref() == Some(&certificate))
                .map(|attempt| attempt.number);
            let exhausted = matches!(update.state, TaskState::Failed)
                && update
                    .attempt
                    .is_some_and(|attempt| attempt >= super::MAX_ATTEMPTS);
            // A final failure schedules no repair, so the client must say the task stopped.
            update.diagnostic = certificate
                .diagnostic
                .or_else(|| exhausted.then(|| "task_attempts_exhausted".to_owned()));
            let observed: Evidence = decode(store, &certificate.evidence_digest)?;
            update.observation_digest = Some(certificate.evidence_digest);
            if let EvidenceBody::Observed { observation } = observed.body {
                update.source_revision = Some(observation.source_revision);
                measurements = serde_json::from_value::<Measurements>(serde_json::Value::Object(
                    observation.observations,
                ))
                .ok();
            }
        }
        _ => return Ok(None),
    }

    for (index, rule) in task.rules.into_iter().enumerate() {
        let expected = rule.predicate.expected();
        let actual = measurements
            .as_ref()
            .and_then(|values| values.observed.get(index));
        update.conditions.push(TaskCondition {
            condition: safe_text(&rule.condition),
            source_sequence: rule.source_sequence,
            expected: display(&expected),
            observed: actual.map(display),
            matched: actual.map(|actual| *actual == expected),
        });
    }
    Ok(Some(EventItem::Task {
        update: Box::new(update),
    }))
}

fn public_coverage(task: &Task) -> Vec<TaskRequirement> {
    task.coverage
        .iter()
        .map(|item| TaskRequirement {
            requirement_id: item.requirement_id.clone(),
            requirement: safe_text(&item.requirement),
            reference_sequence: item.reference_sequence,
            reference: safe_text(&item.reference),
            rule_indices: item.rule_indices.clone(),
        })
        .collect()
}

fn qualification_started(store: &Store, event: &Event) -> Result<Option<EventItem>, RemoteError> {
    let value: serde_json::Value = decode(store, &event.payload_digest)?;
    let Some(source_sequence) = value["source_sequence"].as_i64() else {
        return Ok(None);
    };
    Ok(Some(EventItem::Task {
        update: Box::new(TaskUpdate {
            goal_id: None,
            source_sequence,
            attempt: None,
            state: TaskState::Working,
            conditions: Vec::new(),
            source_revision: value["baseline_revision"].as_str().map(str::to_owned),
            observation_digest: None,
            contract_digest: None,
            diagnostic: Some("task_qualification_pending".into()),
            diagnostic_detail: None,
            coverage: Vec::new(),
        }),
    }))
}

fn rejected(store: &Store, event: &Event) -> Result<Option<EventItem>, RemoteError> {
    let value: serde_json::Value = decode(store, &event.payload_digest)?;
    if value["task_rules"] != true {
        return Ok(None);
    }
    let Some(source_sequence) = value["source_sequence"].as_i64() else {
        return Ok(None);
    };
    let update = TaskUpdate {
        goal_id: None,
        source_sequence,
        attempt: None,
        state: if value["retrying"] == true {
            TaskState::Repairing
        } else if value["unverified"] == true {
            TaskState::Unverified
        } else {
            TaskState::Failed
        },
        conditions: Vec::new(),
        source_revision: None,
        observation_digest: None,
        contract_digest: None,
        diagnostic: value["code"].as_str().map(safe_text),
        diagnostic_detail: value["detail"]
            .as_str()
            .map(|detail| safe_text(truncate(detail, 1600))),
        coverage: Vec::new(),
    };
    Ok(Some(EventItem::Task {
        update: Box::new(update),
    }))
}

fn retry_attempt(id: &str) -> Option<i64> {
    id.strip_prefix("retry:")?.rsplit_once(':')?.1.parse().ok()
}

fn decode<T: serde::de::DeserializeOwned>(store: &Store, digest: &str) -> Result<T, RemoteError> {
    let bytes = store.payload(digest).map_err(|error| store_error(&error))?;
    serde_json::from_slice(&bytes).map_err(|_| invalid_result())
}

fn invalid_result() -> RemoteError {
    rpc_error(-32603, "Invalid saved task result")
}

pub(super) fn repair_reason(store: &Store, certificate: &Certificate) -> Result<String, Error> {
    let task: Task = serde_json::from_slice(&store.goal_request(certificate.goal_id)?)?;
    let observation: Evidence =
        serde_json::from_slice(&store.payload(&certificate.evidence_digest)?)?;
    let mut report = "Repair the failed conditions using the original request.".to_owned();
    if let EvidenceBody::Observed { observation } = observation.body {
        let values: Measurements =
            serde_json::from_value(serde_json::Value::Object(observation.observations))?;
        let mut private_failed = Vec::new();
        for (index, (rule, actual)) in task.rules.iter().zip(&values.observed).enumerate() {
            if rule.predicate.expected() != *actual {
                if task.private_rules.contains(&index) {
                    private_failed.push(index);
                    continue;
                }
                let condition = safe_text(&rule.condition);
                let observed = display(actual);
                let _ = write!(report, "\n{condition}. Observed: {observed}");
            }
        }
        if !private_failed.is_empty() {
            report.push_str("\nAn independent check failed. Check whether the implementation generalizes beyond the examples in the request.");
            let families: Vec<_> = task
                .coverage
                .iter()
                .filter(|item| {
                    item.rule_indices
                        .iter()
                        .any(|index| private_failed.contains(index))
                })
                .map(|item| safe_text(&item.requirement))
                .collect();
            if !families.is_empty() {
                let _ = write!(
                    report,
                    "\nAffected requirement families: {}.",
                    families.join("; ")
                );
            }
        }
    }
    Ok(truncate(&report, 1500).into())
}

/// Explains to the proposing model why a rule disagrees with its baseline.
pub(super) fn baseline_mismatch(rule: &Rule, baseline: Baseline, now: &Measured) -> String {
    let expectation = match baseline {
        Baseline::Fails => {
            "should fail before the change, but it already passes, so it cannot show the change"
        }
        Baseline::Passes => "should already pass, but it fails before the change",
    };
    let mut text = format!(
        "{}: {expectation}. Observed before the change: {}",
        rule.condition,
        display(&now.value)
    );
    if !now.diagnostic.is_empty() {
        let _ = write!(text, ". Output tail: {:?}", safe_text(&now.diagnostic));
    }
    truncate(&text, 900).into()
}

fn display(value: &Value) -> String {
    match value {
        Value::File { digest } => format!("SHA-256 {digest}"),
        Value::Process {
            exit_code,
            stdout,
            stderr,
        } => {
            let shown = format!(
                "Exit {exit_code}, stdout {:?}",
                truncate(&safe_text(stdout), 384)
            );
            match stderr {
                Some(stderr) => format!("{shown}, stderr {:?}", truncate(&safe_text(stderr), 384)),
                None => shown,
            }
        }
        Value::Fragments { found } => {
            let present = found.iter().filter(|found| **found).count();
            format!("{present} of {} fragments present", found.len())
        }
        Value::Status { exit_code } => format!("Exit {exit_code}"),
        Value::Matches { exit_code, matched } => {
            let present = matched.iter().filter(|matched| **matched).count();
            format!(
                "Exit {exit_code}, {present} of {} patterns matched",
                matched.len()
            )
        }
        Value::BuildFailed { diagnostic } => format!("Build failed · {}", safe_text(diagnostic)),
    }
}

fn truncate(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn safe_text(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\r' | '\t'))
        .collect()
}
