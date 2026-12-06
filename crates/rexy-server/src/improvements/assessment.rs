//! Derive learning inputs from the completed request's actual durable trajectory.
//! No model call, new goal, or promotion occurs here.

use super::trajectory::Trajectory;
use crate::Failure;
use harness_store::{Event, EventKind, Store};
use rexy_protocol::EventItem;
use serde_json::{json, Value};

const MAX_EVENTS: u32 = 4096;

/// Assess the most recent user request only after its run reaches a boundary.
/// The observed result remains separate from the run status and any model claim.
pub(crate) fn completed(store: &Store, session: &str) -> Result<Option<Value>, Failure> {
    let Some((source, request)) = store.latest_user_message(session)? else {
        return Ok(None);
    };
    let events = store.events_page(session, source - 1, MAX_EVENTS + 1)?;
    if events.len() > MAX_EVENTS as usize {
        return Ok(None);
    }
    let Some(start) = events.first().filter(|event| event.sequence == source) else {
        return Ok(None);
    };
    let Some(end) = events
        .iter()
        .rev()
        .find(|event| matches!(event.kind, EventKind::RunStarted | EventKind::RunEnded))
        .filter(|event| event.kind == EventKind::RunEnded)
    else {
        return Ok(None);
    };
    let mut summary = Summary::new(start.at_ms);
    for event in &events {
        if event.sequence > end.sequence {
            break;
        }
        summary.observe(store, session, source, start.at_ms, event)?;
    }
    let terminal: Value = serde_json::from_slice(&store.payload(&end.payload_digest)?)?;
    let settle_ms = end.at_ms.saturating_sub(start.at_ms);
    let mut assessment = json!({
        "session": session,
        "source_sequence": source,
        "request_excerpt": String::from_utf8_lossy(&request).chars().take(512).collect::<String>(),
        "end_sequence": end.sequence,
        "run_status": terminal["status"],
        "elapsed_ms": settle_ms,
        "slowest_model_response_ms": summary.slowest_model,
        "tool_results": summary.tool_results,
        "first_failure": summary.first_failure,
        "task_outcome": summary.task_outcome,
        "note": "Recorded facts, not an independent quality grade. A succeeded run is not proof of a verified task.",
    });
    if let Value::Object(fields) = &mut assessment {
        summary.trajectory.write_into(fields, settle_ms);
    }
    Ok(Some(assessment))
}

struct Summary {
    trajectory: Trajectory,
    model_input: Option<i64>,
    slowest_model: Option<i64>,
    tool_results: u64,
    first_failure: Option<Value>,
    task_outcome: Option<Value>,
}

impl Summary {
    fn new(start_ms: i64) -> Self {
        Self {
            trajectory: Trajectory::starting_at(start_ms),
            model_input: None,
            slowest_model: None,
            tool_results: 0,
            first_failure: None,
            task_outcome: None,
        }
    }

    fn observe(
        &mut self,
        store: &Store,
        session: &str,
        source: i64,
        start_ms: i64,
        event: &Event,
    ) -> Result<(), Failure> {
        self.trajectory
            .observe(event.kind, event.at_ms, &trajectory_payload(store, event)?);
        match event.kind {
            EventKind::ModelInput => self.model_input = Some(event.at_ms),
            EventKind::ModelOutput => {
                if let Some(start) = self.model_input.take() {
                    let elapsed = event.at_ms.saturating_sub(start);
                    self.slowest_model = Some(
                        self.slowest_model
                            .map_or(elapsed, |prior| prior.max(elapsed)),
                    );
                }
            }
            EventKind::ToolResult => {
                self.tool_results += 1;
                let value = payload(store, event)?;
                if value["state"] == "failed" {
                    self.failure(
                        event,
                        start_ms,
                        "action",
                        value["code"].as_str().unwrap_or("tool_failed"),
                    );
                }
            }
            EventKind::ToolRejected => {
                let value = payload(store, event)?;
                self.failure(
                    event,
                    start_ms,
                    "tool_contract_or_authority",
                    value["code"].as_str().unwrap_or("tool_rejected"),
                );
            }
            EventKind::GoalProposalRejected => {
                let value = payload(store, event)?;
                if value["source_sequence"] == source {
                    self.failure(
                        event,
                        start_ms,
                        "qualification",
                        value["code"].as_str().unwrap_or("qualification_rejected"),
                    );
                }
            }
            EventKind::Verification | EventKind::VerificationError => {
                let value = payload(store, event)?;
                if value["verdict"] == "fail" || event.kind == EventKind::VerificationError {
                    self.failure(
                        event,
                        start_ms,
                        "verification",
                        value["diagnostic"]
                            .as_str()
                            .unwrap_or("independent_check_failed"),
                    );
                }
            }
            _ => {}
        }
        if matches!(
            event.kind,
            EventKind::Request
                | EventKind::GoalProposalRejected
                | EventKind::GoalRetry
                | EventKind::Verification
                | EventKind::VerificationError
        ) {
            if let Some(EventItem::Task { update }) =
                crate::tasks::project(store, session, event).map_err(|error| error.message)?
            {
                if update.source_sequence == source {
                    self.task_outcome = Some(json!({
                        "state": update.state,
                        "goal_id": update.goal_id,
                        "attempt": update.attempt,
                        "contract_digest": update.contract_digest,
                        "observation_digest": update.observation_digest,
                        "diagnostic": update.diagnostic,
                    }));
                }
            }
        }
        Ok(())
    }

    fn failure(&mut self, event: &Event, start_ms: i64, boundary: &str, code: &str) {
        if self.first_failure.is_none() {
            self.first_failure = Some(json!({
                "sequence": event.sequence,
                "elapsed_ms": event.at_ms.saturating_sub(start_ms),
                "boundary": boundary,
                "code": code.chars().take(160).collect::<String>(),
                "payload_digest": event.payload_digest,
            }));
        }
    }
}

fn payload(store: &Store, event: &Event) -> Result<Value, Failure> {
    // Some non-task adapters return plain text rather than JSON.
    Ok(serde_json::from_slice(&store.payload(&event.payload_digest)?).unwrap_or(Value::Null))
}

/// The payload as the trajectory reads it: a suspension stores its reason as plain text.
fn trajectory_payload(store: &Store, event: &Event) -> Result<Value, Failure> {
    match event.kind {
        EventKind::RunSuspended => Ok(Value::String(
            String::from_utf8_lossy(&store.payload(&event.payload_digest)?).into_owned(),
        )),
        EventKind::ModelOutput | EventKind::ToolResult => payload(store, event),
        _ => Ok(Value::Null),
    }
}
