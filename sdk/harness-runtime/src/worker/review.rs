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
        // A voluntary review can identify unfinished work even when Auto
        // chose a route that does not require a plan.
        let latest = self.latest_progress()?;
        if let Some((sequence, progress)) = &latest {
            if let Some((source, detail)) = self.open_review(*sequence, progress)? {
                return self.repair_reply(turn, source, &detail);
            }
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
        let Some(detail) = self.review_problem(source, change, latest)? else {
            return Ok(None);
        };
        self.repair_reply(turn, source, &detail)
    }

    fn open_review(
        &self,
        sequence: i64,
        progress: &WorkProgress,
    ) -> Result<Option<(i64, String)>, Error> {
        let Some(intent) = &progress.intent else {
            return Ok(None);
        };
        if progress.next_step.trim().is_empty()
            || !intent.has_plan()
            || matches!(intent.profile, TaskProfile::Research | TaskProfile::Review)
        {
            return Ok(None);
        }
        let Some(gap) = intent
            .review
            .as_ref()
            .and_then(|review| review.coverage.iter().find(|item| !item.checked))
        else {
            return Ok(None);
        };
        // A steering message replaces the earlier work request.
        let session = self.lease.session();
        let Some((source, _)) = self.store.latest_user_message(session)? else {
            return Ok(None);
        };
        if sequence <= source {
            return Ok(None);
        }
        if !self
            .gateway
            .host_status(self.store, session)
            .is_some_and(|host| host["workspace_mode"] == "work")
        {
            return Ok(None);
        }
        Ok(Some((source, format!(
            "Requirement {} is unchecked and next_step is still open. Continue the authorized work, then refresh update_plan coverage. Reuse saved results for steps already performed. If no authorized action remains, leave next_step empty, explain each blocker in coverage and report it. Do not mark an unchecked item checked to finish.",
            gap.requirement
        ))))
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
