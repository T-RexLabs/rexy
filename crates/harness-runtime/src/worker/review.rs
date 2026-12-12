//! Quality-review boundary for substantial ordinary work, independent of goals.

use super::{Error, Run, Step};
use crate::{
    gateway::SAVED_TOOL_RESULT,
    model::{task_profile::TaskProfile, Content, Response},
};
use harness_store::ModelTurn;

impl Run<'_, '_> {
    /// Allows the reply only after current planned-outcome coverage.
    /// An incomplete review gets one repair, without a formal task verdict.
    pub(super) fn review_reply(&mut self, turn: &ModelTurn) -> Result<Option<Step>, Error> {
        if self.finalizer.is_some() {
            return Ok(None);
        }
        let session = self.lease.session();
        if self
            .preceding_plan(turn)?
            .and_then(|plan| plan.intent)
            .is_some_and(|intent| {
                intent.has_plan()
                    && !matches!(intent.profile, TaskProfile::Research | TaskProfile::Review)
            })
            && self
                .gateway
                .host_status(self.store, session)
                .is_some_and(|host| host["workspace_mode"] == "work")
            && self
                .store
                .recheck_unstarted_plan(&self.lease, turn, (self.clock)())?
        {
            return Ok(Some(Step::Continue));
        }
        if !self.route_requires_plan {
            return Ok(None);
        }
        let Some(source) = self.route_source else {
            return Ok(None);
        };
        let Some(change) = self
            .store
            .latest_development_result(self.lease.session(), source)?
        else {
            return Ok(None);
        };
        let Some(detail) = self.review_problem(source, change)? else {
            return Ok(None);
        };
        let retry = self.store.reject_work_reply_with_detail(
            &self.lease,
            turn.input_sequence,
            source,
            &detail,
            (self.clock)(),
        )?;
        Ok(Some(if retry {
            Step::Continue
        } else {
            Step::Stop("work_review_required")
        }))
    }

    /// Return the first repair needed, without projecting any cited payload.
    fn review_problem(&self, source: i64, change: i64) -> Result<Option<String>, Error> {
        const PLAN: &str = "Use update_plan with the full original intent and acceptance outcomes.";
        const COVERAGE: &str = "Use update_plan with one coverage entry per acceptance index, an observation or gap note, and saved tool_result sequences for checked entries.";
        let Some((sequence, bytes)) = self
            .store
            .model_work_response(self.lease.session(), "work")?
        else {
            return Ok(Some(PLAN.into()));
        };
        if sequence <= change {
            return Ok(Some(format!(
                "Review must follow the latest development result #{change}. {COVERAGE}"
            )));
        }
        let response: Response = serde_json::from_slice(&bytes)?;
        let Content::Work { progress, .. } = response.content else {
            return Ok(Some(PLAN.into()));
        };
        let Some(intent) = progress.intent.map(crate::model::WorkIntent::bounded) else {
            return Ok(Some(PLAN.into()));
        };
        let Some(initial) = self.store.initial_work_plan(self.lease.session(), source)? else {
            return Ok(Some(PLAN.into()));
        };
        let initial: Response = serde_json::from_slice(&initial)?;
        let Content::Work { progress, .. } = initial.content else {
            return Ok(Some(PLAN.into()));
        };
        let Some(original) = progress.intent.map(crate::model::WorkIntent::bounded) else {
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
                if evidence > source
                    && evidence < sequence
                    && self
                        .store
                        .tool_result_page(session, SAVED_TOOL_RESULT.name, evidence, 0, 0)?
                        .is_some()
                {
                    continue;
                }
                let kind = self.store.event_kind(session, evidence)?;
                return Ok(Some(format!(
                    "Invalid evidence #{evidence} ({}) for requirement {}. Use update_plan to cite an eligible saved tool_result after source #{source} and before the review, or mark the requirement unchecked without evidence and explain the gap.",
                    kind.as_deref().unwrap_or("not found"), entry.requirement
                )));
            }
        }
        Ok(None)
    }
}
