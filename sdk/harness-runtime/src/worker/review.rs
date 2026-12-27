//! Quality-review boundary for substantial ordinary work, independent of goals.

use super::{Error, Run, Step};
use crate::{
    gateway::SAVED_TOOL_RESULT,
    model::{task_profile::TaskProfile, work_review::Disposition},
};
use harness_store::ModelTurn;

impl Run<'_, '_> {
    /// A draft is visible before a reply can be reviewed. Hold it when
    /// the current request has planned work, including replay after restart.
    pub(super) fn hold_review_draft(&self, request: &crate::model::Request) -> bool {
        if self.finalizer.is_some() || self.on_draft.is_none() {
            return false;
        }
        self.route_requires_plan
            || request
                .messages
                .iter()
                .rev()
                .find(|message| message.kind == super::work::WORK_STATE)
                .is_some_and(|message| {
                    serde_json::from_str::<serde_json::Value>(&message.text).map_or(true, |state| {
                        state["roadmap"].is_object() || state["task_intent"].is_object()
                    })
                })
    }

    /// Allows the reply only after current planned-outcome coverage.
    /// Further repairs require progress on the initially open work.
    pub(super) fn review_reply(&mut self, turn: &ModelTurn) -> Result<Option<Step>, Error> {
        if self.finalizer.is_some() {
            return Ok(None);
        }
        let session = self.lease.session();
        let work = self
            .gateway
            .host_status(self.store, session)
            .is_some_and(|host| host["workspace_mode"] == "work");
        if work
            && self
                .preceding_plan(turn)?
                .filter(|plan| plan.goal_change.is_none())
                .and_then(|plan| plan.intent)
                .is_some_and(|intent| {
                    intent.has_plan()
                        && !matches!(intent.profile, TaskProfile::Research | TaskProfile::Review)
                })
            && self
                .store
                .recheck_unstarted_plan(&self.lease, turn, (self.clock)())?
        {
            return Ok(Some(Step::Continue));
        }
        let Some((source, message)) = self.store.latest_user_message(session)? else {
            return Ok(None);
        };
        let change = if self.route_requires_plan && self.route_source == Some(source) {
            self.store.latest_development_result(session, source)?
        } else {
            None
        };
        if !work && change.is_none() {
            return Ok(None);
        }
        let Some((detail, progress)) = self.review_roadmap(source, &message, change)? else {
            return Ok(None);
        };
        let retry = self.store.reject_work_reply_with_progress(
            &self.lease,
            turn.input_sequence,
            source,
            &detail,
            progress,
            (self.clock)(),
        )?;
        Ok(Some(if retry {
            Step::Continue
        } else {
            Step::Stop("work_review_required")
        }))
    }
}

pub(super) enum Observation {
    Success,
    Command(Option<Checkout>),
    Unsuccessful(&'static str),
    Invalid(String),
}

impl Observation {
    pub(super) fn problem(&self, status: Disposition) -> Option<&str> {
        match self {
            Self::Invalid(reason) => Some(reason),
            Self::Unsuccessful(reason) if status == Disposition::Done => Some(reason),
            _ => None,
        }
    }
}

/// Check the original immutable result. A history lookup is only a hint to
/// the model and cannot substitute for an observation in the allowed interval.
pub(super) fn observation(
    store: &harness_store::Store,
    session: &str,
    source: i64,
    review: i64,
    reference: i64,
) -> Result<Observation, Error> {
    let lookup = SAVED_TOOL_RESULT.name;
    if reference <= source || reference >= review {
        let kind = store
            .event_kind(session, reference)?
            .unwrap_or_else(|| "not found".into());
        return Ok(Observation::Invalid(format!(
            "{kind} outside #{source}..#{review}"
        )));
    }
    let Some(result) = store.tool_result_page(session, lookup, reference, 0, 0)? else {
        if let Some(original) = store.lookup_target(session, lookup, reference)? {
            if original > source
                && original < reference
                && store
                    .tool_result_page(session, lookup, original, 0, 0)?
                    .is_some()
            {
                return Ok(Observation::Invalid(format!(
                    "lookup, check original #{original}"
                )));
            }
        }
        let kind = store
            .event_kind(session, reference)?
            .unwrap_or_else(|| "not found".into());
        return Ok(Observation::Invalid(format!("ineligible {kind}")));
    };
    if result.state != "succeeded" {
        return Ok(Observation::Unsuccessful("tool did not succeed"));
    }
    if matches!(
        result.tool.as_str(),
        "workspace.command" | "workspace.command_result" | "workspace.command_stop"
    ) {
        // Dispatch can succeed while the process fails, awaits approval or
        // is still running. Missing or malformed output proves no success.
        let output = store.recorded_tool_output(
            session,
            reference,
            u32::try_from(super::MAX_RECORD_BYTES).unwrap_or(u32::MAX),
        )?;
        return Ok(output
            .and_then(|(bytes, clipped)| (!clipped).then_some(bytes))
            .and_then(|bytes| successful_command(&bytes))
            .unwrap_or(Observation::Unsuccessful("command lacks a successful exit")));
    }
    Ok(Observation::Success)
}

/// Host observations about the checkout at command execution. A claim in
/// stdout or in the model's completion note cannot establish this relationship.
#[derive(serde::Deserialize)]
pub(super) struct Checkout {
    created: Option<String>,
    checked: Option<String>,
    operation: Option<String>,
    head: String,
    at_ms: i64,
}

pub(super) fn missing_check(outcome: &str, checkouts: &[Checkout]) -> Option<&'static str> {
    let words = outcome.to_ascii_lowercase().replace('-', " ");
    if ![
        "fresh checkout",
        "clean checkout",
        "fresh clone",
        "clean clone",
    ]
    .iter()
    .any(|phrase| words.contains(phrase))
    {
        return None;
    }
    let requires = |forms: &[&str]| {
        words
            .split(|c: char| !c.is_ascii_alphabetic())
            .any(|word| forms.contains(&word))
    };
    let build = requires(&["build", "builds", "building", "compile", "compiles"]);
    let test = requires(&["test", "tests", "testing"]);
    let verified = checkouts.iter().any(|setup| {
        let Some(directory) = setup.created.as_ref().filter(|d| !d.is_empty()) else {
            return false;
        };
        let checks: Vec<_> = checkouts
            .iter()
            .filter(|check| {
                check.checked.as_ref() == Some(directory)
                    && !setup.head.is_empty()
                    && check.head == setup.head
                    && check.at_ms >= setup.at_ms
            })
            .filter_map(|check| check.operation.as_deref())
            .collect();
        !checks.is_empty()
            && (!build || checks.contains(&"build"))
            && (!test || checks.contains(&"test"))
    });
    (!verified).then_some("Cite the successful local clone and each requested direct build or test there at the same commit. Report any missing check separately.")
}

fn successful_command(bytes: &[u8]) -> Option<Observation> {
    #[derive(serde::Deserialize)]
    struct Command {
        state: String,
        output: Exit,
        checkout: Option<Checkout>,
    }
    #[derive(serde::Deserialize)]
    struct Exit {
        exit_code: i32,
    }
    let command = serde_json::from_slice::<Command>(bytes).ok()?;
    (command.state == "succeeded" && command.output.exit_code == 0)
        .then_some(Observation::Command(command.checkout))
}
