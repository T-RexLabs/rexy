//! Quality-review boundary for substantial ordinary work, independent of goals.

use super::{Error, Run, Step};
use crate::{
    gateway::SAVED_TOOL_RESULT,
    model::{task_profile::TaskProfile, Content, Response, WorkProgress},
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
            .filter(|plan| plan.goal_change.is_none())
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
        // Keep the original deep-route evidence checks. Ordinary Work also
        // tracks open outcomes independently of the most recent progress note.
        if self.route_requires_plan {
            if let Some(source) = self.route_source {
                if let Some(change) = self.store.latest_development_result(session, source)? {
                    if let Some(detail) =
                        self.review_problem(source, change, self.latest_progress()?)?
                    {
                        return self.repair_reply(turn, source, &detail);
                    }
                }
            }
        }
        if self
            .gateway
            .host_status(self.store, session)
            .is_some_and(|host| host["workspace_mode"] == "work")
        {
            if let Some((source, message)) = self.store.latest_user_message(session)? {
                if let Some(detail) = self.open_roadmap(source, &message)? {
                    return self.repair_reply(turn, source, &detail);
                }
            }
        }
        Ok(None)
    }

    fn repair_reply(
        &mut self,
        turn: &ModelTurn,
        source: i64,
        detail: &str,
    ) -> Result<Option<Step>, Error> {
        let retry = self.store.reject_work_reply_with_detail(
            &self.lease,
            turn.input_sequence,
            source,
            detail,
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
