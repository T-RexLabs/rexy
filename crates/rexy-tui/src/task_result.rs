use rexy_protocol::{TaskState, TaskUpdate};
use std::fmt::Write as _;

#[derive(Default)]
pub(crate) struct History {
    pub(crate) line: Option<usize>,
    updates: Vec<TaskUpdate>,
}

impl History {
    pub(crate) fn record(&mut self, update: TaskUpdate) -> String {
        let result = format!("Task #{} · {}", update.source_sequence, label(&update));
        self.updates.push(update);
        result
    }

    pub(crate) fn details(&self) -> String {
        let Some(latest) = self.updates.last() else {
            return "No task results.".into();
        };
        let mut text = format!("Task #{} · {}\n", latest.source_sequence, label(latest));
        if let Some(digest) = &latest.contract_digest {
            let _ = writeln!(text, "Contract {digest}");
        }
        for update in &self.updates {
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
            for condition in &update.conditions {
                let verdict = match condition.matched {
                    Some(true) => "Pass",
                    Some(false) => "Fail",
                    None => "Required",
                };
                let _ = writeln!(
                    text,
                    "{verdict} · {} · source #{}\n  Expected {}",
                    condition.condition, condition.source_sequence, condition.expected
                );
                if let Some(observed) = &condition.observed {
                    let _ = writeln!(text, "  Observed {observed}");
                }
            }
        }
        text
    }
}

fn label(update: &TaskUpdate) -> String {
    let state = match update.state {
        TaskState::Working => "Working",
        TaskState::Checking => "Checking",
        TaskState::Repairing => "Repairing",
        TaskState::Verified => "Verified",
        TaskState::Failed => "Failed",
        TaskState::NeedsReview => "Needs review",
    };
    update.attempt.map_or_else(
        || state.into(),
        |attempt| format!("{state} · attempt {attempt}"),
    )
}
