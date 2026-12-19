//! Quality-review boundary for substantial ordinary work, independent of goals.

use super::{Error, Run, Step};
use crate::{
    gateway::SAVED_TOOL_RESULT,
    model::{task_profile::TaskProfile, work_review::Disposition, Content, Response, WorkProgress},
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
        // A deep route must still satisfy the current request's own review.
        let mut problem = None;
        if let Some(source) = self.route_source.filter(|_| self.route_requires_plan) {
            if let Some(change) = self.store.latest_development_result(session, source)? {
                problem = self
                    .review_problem(source, change, self.latest_progress()?)?
                    .map(|detail| (source, detail));
            }
        }
        let mut progress = None;
        if work {
            if let Some((source, message)) = self.store.latest_user_message(session)? {
                if let Some((remaining, snapshot)) = self.open_roadmap(source, &message)? {
                    progress = Some(snapshot);
                    if let Some((_, detail)) = &mut problem {
                        detail.push(' ');
                        detail.push_str(&remaining);
                    } else {
                        problem = Some((source, remaining));
                    }
                }
            }
        }
        let Some((source, detail)) = problem else {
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

    /// Return the first repair needed, without projecting any cited payload.
    fn review_problem(
        &self,
        source: i64,
        change: i64,
        latest: Option<(i64, WorkProgress)>,
    ) -> Result<Option<String>, Error> {
        const PLAN: &str = "Use update_plan with the full original intent and acceptance outcomes.";
        const COVERAGE: &str = "Use update_plan with one coverage entry per acceptance index, an observation or gap note, and saved tool_result sequences for checked entries.";
        let Some((sequence, progress)) = latest else {
            return Ok(Some(PLAN.into()));
        };
        if sequence <= change {
            return Ok(Some(format!(
                "Review must follow the latest development result #{change}. {COVERAGE}"
            )));
        }
        let Some(intent) = progress.intent else {
            return Ok(Some(PLAN.into()));
        };
        let Some(initial) = self.store.initial_work_plan(self.lease.session(), source)? else {
            return Ok(Some(PLAN.into()));
        };
        let initial: Response = serde_json::from_slice(&initial)?;
        let Content::Work { progress, .. } = initial.content else {
            return Ok(Some(PLAN.into()));
        };
        let Some(original) = progress.intent else {
            return Ok(Some(PLAN.into()));
        };
        if !original
            .acceptance
            .iter()
            .all(|outcome| intent.acceptance.contains(outcome))
        {
            return Ok(Some(PLAN.into()));
        }
        let Some(review) = intent.review else {
            return Ok(Some(COVERAGE.into()));
        };
        if !review.covers(intent.acceptance.len()) {
            return Ok(Some(COVERAGE.into()));
        }
        let session = self.lease.session();
        for entry in review.coverage {
            for evidence in entry.evidence {
                let result = observation(self.store, session, source, sequence, evidence)?;
                if let Some(reason) = result.problem(entry.status) {
                    return Ok(Some(format!(
                        "Invalid evidence #{evidence} ({reason}) for requirement {}. Use update_plan to cite an eligible saved tool_result after source #{source} and before the review, or mark the requirement unchecked without evidence and explain the gap.",
                        entry.requirement
                    )));
                }
            }
        }
        Ok(None)
    }
}

pub(super) enum Observation {
    Success,
    Unsuccessful(&'static str),
    Invalid(String),
}

impl Observation {
    pub(super) fn problem(&self, status: Option<Disposition>) -> Option<&str> {
        match self {
            Self::Invalid(reason) => Some(reason),
            Self::Unsuccessful(reason) if status == Some(Disposition::Done) => Some(reason),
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
        let succeeded =
            output.is_some_and(|(bytes, clipped)| !clipped && command_succeeded(&bytes));
        if !succeeded {
            return Ok(Observation::Unsuccessful("command lacks a successful exit"));
        }
    }
    Ok(Observation::Success)
}

fn command_succeeded(bytes: &[u8]) -> bool {
    #[derive(serde::Deserialize)]
    struct Command {
        state: String,
        output: Exit,
    }
    #[derive(serde::Deserialize)]
    struct Exit {
        exit_code: i32,
    }
    serde_json::from_slice::<Command>(bytes)
        .is_ok_and(|command| command.state == "succeeded" && command.output.exit_code == 0)
}
