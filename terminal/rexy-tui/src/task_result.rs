use rexy_protocol::{TaskState, TaskUpdate};
use std::fmt::Write as _;

pub(crate) const DETAILS_LINK: &str = "Task details · Ctrl+P";

#[derive(Default)]
pub(crate) struct History {
    updates: Vec<(i64, TaskUpdate)>,
}

impl History {
    pub(crate) fn record(&mut self, sequence: i64, update: TaskUpdate) {
        let position = self.updates.partition_point(|(at, _)| *at < sequence);
        self.updates.insert(position, (sequence, update));
    }

    pub(crate) fn update_at(&self, through: i64) -> Option<(i64, &TaskUpdate)> {
        self.updates
            .iter()
            .rev()
            .find(|(sequence, _)| *sequence <= through)
            .map(|(sequence, update)| (*sequence, update))
    }

    pub(crate) fn details(&self) -> String {
        let Some((_, latest)) = self.updates.last() else {
            return "No task results.".into();
        };
        let mut text = format!("Task #{} · {}\n", latest.source_sequence, label(latest));
        if let Some(digest) = &latest.contract_digest {
            let _ = writeln!(text, "Contract {digest}");
        }
        for (_, update) in &self.updates {
            if matches!(update.state, TaskState::Checking) {
                continue;
            }
            let _ = writeln!(text, "\n{}", label(update));
            if let Some(revision) = &update.source_revision {
                let _ = writeln!(text, "Source revision {revision}");
            }
            if let Some(digest) = &update.observation_digest {
                let _ = writeln!(text, "Observation {digest}");
            }
            if let Some(diagnostic) = &update.diagnostic {
                let _ = writeln!(text, "{}", diagnostic.replace('_', " "));
            }
            if let Some(detail) = &update.diagnostic_detail {
                let _ = writeln!(text, "{detail}");
            }
            for requirement in &update.coverage {
                let checks = requirement
                    .rule_indices
                    .iter()
                    .map(|index| index.saturating_add(1).to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(
                    text,
                    "Requirement · {} · source #{} ({}) · checks {checks}",
                    requirement.requirement, requirement.reference_sequence, requirement.reference
                );
            }
            for (index, condition) in update.conditions.iter().enumerate() {
                let verdict = match (update.state, condition.matched) {
                    (_, Some(true)) => "Pass",
                    (_, Some(false)) => "Fail",
                    (TaskState::Working | TaskState::Checking | TaskState::Repairing, None) => {
                        "Planned"
                    }
                    (_, None) => "No observation",
                };
                let _ = writeln!(
                    text,
                    "Check {} · {verdict} · {} · source #{}\n  Expected {}",
                    index + 1,
                    condition.condition,
                    condition.source_sequence,
                    condition.expected
                );
                if let Some(observed) = &condition.observed {
                    let _ = writeln!(text, "  Observed {observed}");
                }
            }
        }
        text
    }
}

pub(crate) fn stopped_before_verification(update: &TaskUpdate) -> bool {
    update.goal_id.is_none() && matches!(update.state, TaskState::Failed | TaskState::NeedsReview)
}

pub(crate) fn transcript_text(update: &TaskUpdate) -> String {
    let status = if matches!(update.state, TaskState::Verified) {
        let passed = update
            .conditions
            .iter()
            .filter(|condition| condition.matched == Some(true))
            .count();
        match passed {
            0 => "Verified".into(),
            1 => "Verified · 1 check passed".into(),
            _ => format!("Verified · {passed} checks passed"),
        }
    } else {
        label(update)
    };
    let mut text = format!("Task #{} · {status}", update.source_sequence);
    if stopped_before_verification(update) {
        let _ = write!(text, "\n{}", stop_reason(update.diagnostic.as_deref()));
    } else if matches!(update.state, TaskState::Unverified) {
        let _ = write!(
            text,
            "\n{} Rexy continued without verification.",
            stop_reason(update.diagnostic.as_deref())
        );
    } else if update.diagnostic.as_deref() == Some("task_attempts_exhausted") {
        let _ = write!(
            text,
            "\nRexy stopped after the last repair attempt. The changes are still in the workspace for review."
        );
    } else if matches!(update.state, TaskState::NeedsReview) {
        let reason = match update.diagnostic.as_deref() {
            Some("task_request_superseded") => "A newer request replaced this task.",
            Some("task_action_outcome_unknown") => {
                "Rexy could not confirm the result of a workspace action."
            }
            Some("task_sandbox_unavailable") => {
                "The sandbox for the command checks is unavailable."
            }
            _ => "The checks did not establish the result.",
        };
        let _ = write!(text, "\n{reason}");
    }
    text
}

fn label(update: &TaskUpdate) -> String {
    if update.diagnostic.as_deref() == Some("task_qualification_pending") {
        return "Preparing independent checks".into();
    }
    if stopped_before_verification(update) {
        return "Stopped before verification".into();
    }
    if update.goal_id.is_none() && matches!(update.state, TaskState::Repairing) {
        return "Retrying task checks".into();
    }
    let state = match update.state {
        TaskState::Working => "Working",
        TaskState::Checking => "Verifying changes",
        TaskState::Repairing => "Repairing",
        TaskState::Verified => "Verified",
        TaskState::Failed => "Failed",
        TaskState::NeedsReview => "Could not verify",
        TaskState::Unverified => "Unverified",
    };
    update.attempt.map_or_else(
        || state.into(),
        |attempt| format!("{state} · attempt {attempt}"),
    )
}

fn stop_reason(diagnostic: Option<&str>) -> &'static str {
    match diagnostic {
        Some("task_rule_missing_argv") => "The proposed command check was missing its command.",
        Some("task_rule_missing_directory") => {
            "The proposed command check was missing its working directory."
        }
        Some("task_rule_missing_exit_code") => {
            "The proposed command check was missing its expected exit code."
        }
        Some("task_rule_missing_stdout") => {
            "The proposed command check was missing its expected output."
        }
        Some("task_rule_missing_stdout_patterns") => {
            "The proposed command check was missing its output patterns."
        }
        Some("task_rule_missing_baseline") => {
            "A proposed check did not say whether it should pass before the change."
        }
        Some("task_baseline_mismatch") => {
            "A proposed check gave the wrong result on the workspace before the change."
        }
        Some("task_change_unchecked") => "No proposed check would show the requested change.",
        Some("task_condition_invalid") => "A task check description was blank or too long.",
        Some("invalid_task_evaluation" | "task_review_invalid_rules") => {
            "The task reviewer returned an invalid check plan."
        }
        Some("task_requirements_need_review") => {
            "The task reviewer could not establish checks for the requested outcome."
        }
        Some("task_review_insufficient_coverage") => {
            "The proposed checks did not demonstrate the requested outcome."
        }
        Some("task_coverage_scope_changed") => {
            "The revised proposal omitted requirement families from the previous draft."
        }
        Some("task_coverage_source_unavailable") => {
            "A coverage reference did not match a saved source."
        }
        Some("task_coverage_context_limit") => {
            "The review plan exceeded its supported context limit."
        }
        Some("task_already_unverified") => {
            "The request had already continued without verification."
        }
        Some("task_probe_invalid" | "task_review_probe_invalid") => {
            "An inline verification probe could not be parsed."
        }
        Some("task_baseline_lost") => "The original pre-change baseline is unavailable.",
        Some("task_review_probe_unavailable") => {
            "The reviewer could not measure the requested outcome with the available checks."
        }
        Some("task_rule_controls_failed") => {
            "The reviewed checks did not distinguish a passing result from a failing result."
        }
        Some("task_sandbox_unavailable" | "task_probe_environment_unavailable") => {
            "The sandbox for the proposed command checks is unavailable."
        }
        Some("task_evaluator_unavailable") => {
            "The reviewer for the proposed checks is unavailable."
        }
        _ => "Rexy could not prepare the task checks.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_distinguish_planned_checks_from_missing_observations() -> serde_json::Result<()> {
        let mut history = History::default();
        let condition = serde_json::json!({
            "condition": "Read a record", "source_sequence": 2, "expected": "record"
        });
        let planned = serde_json::from_value(serde_json::json!({
            "goal_id": 1, "source_sequence": 2, "attempt": 1,
            "state": "working", "conditions": [condition.clone()]
        }))?;
        history.record(3, planned);
        let blocked = serde_json::from_value(serde_json::json!({
            "goal_id": 1, "source_sequence": 2, "attempt": 1,
            "state": "needs_review", "conditions": [condition],
            "diagnostic": "task_sandbox_unavailable"
        }))?;
        history.record(4, blocked);

        let details = history.details();
        assert!(details.contains("Check 1 · Planned · Read a record"));
        assert!(details.contains("Check 1 · No observation · Read a record"));
        Ok(())
    }

    #[test]
    fn details_show_requirement_mapping_and_review_gap() -> serde_json::Result<()> {
        let mut history = History::default();
        let unverified: TaskUpdate = serde_json::from_value(serde_json::json!({
            "goal_id":null,"source_sequence":2,"state":"unverified","conditions":[],
            "diagnostic":"task_review_probe_unavailable",
            "diagnostic_detail":"Missing capability: local fixture."
        }))?;
        history.record(3, unverified);
        let verified: TaskUpdate = serde_json::from_value(serde_json::json!({
            "goal_id":4,"source_sequence":5,"state":"verified","attempt":1,"conditions":[],
            "coverage":[{"requirement":"Read a record","reference_sequence":7,"reference":"Spec §1","rule_indices":[0,1]}]
        }))?;
        history.record(8, verified);
        let details = history.details();
        assert!(details.contains("Missing capability: local fixture."));
        assert!(details.contains("Requirement · Read a record · source #7 (Spec §1) · checks 1, 2"));
        Ok(())
    }

    #[test]
    fn an_unconfirmed_action_reports_why_verification_stopped() -> serde_json::Result<()> {
        let update = serde_json::from_value(serde_json::json!({
            "goal_id": 1,
            "source_sequence": 2,
            "attempt": 1,
            "state": "needs_review",
            "conditions": [],
            "diagnostic": "task_action_outcome_unknown"
        }))?;
        assert_eq!(
            transcript_text(&update),
            "Task #2 · Could not verify · attempt 1\nRexy could not confirm the result of a workspace action."
        );
        Ok(())
    }

    #[test]
    fn only_the_final_failed_attempt_reports_that_rexy_stopped() -> serde_json::Result<()> {
        let failed = |attempt: i64, diagnostic: Option<&str>| {
            serde_json::from_value::<TaskUpdate>(serde_json::json!({
                "goal_id": 1,
                "source_sequence": 2,
                "attempt": attempt,
                "state": "failed",
                "conditions": [],
                "diagnostic": diagnostic
            }))
        };
        assert_eq!(
            transcript_text(&failed(3, Some("task_attempts_exhausted"))?),
            "Task #2 · Failed · attempt 3\nRexy stopped after the last repair attempt. The changes are still in the workspace for review."
        );
        assert_eq!(
            transcript_text(&failed(1, None)?),
            "Task #2 · Failed · attempt 1"
        );
        Ok(())
    }
}
