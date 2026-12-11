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
        if self.review_is_current(source, change)? {
            return Ok(None);
        }
        let retry = self.store.reject_work_reply(
            &self.lease,
            turn.input_sequence,
            source,
            (self.clock)(),
        )?;
        Ok(Some(if retry {
            Step::Continue
        } else {
            Step::Stop("work_review_required")
        }))
    }

    fn review_is_current(&self, source: i64, change: i64) -> Result<bool, Error> {
        let Some((sequence, bytes)) = self
            .store
            .model_work_response(self.lease.session(), "work")?
        else {
            return Ok(false);
        };
        if sequence <= change {
            return Ok(false);
        }
        let response: Response = serde_json::from_slice(&bytes)?;
        let Content::Work { progress, .. } = response.content else {
            return Ok(false);
        };
        let Some(intent) = progress.intent.map(crate::model::WorkIntent::bounded) else {
            return Ok(false);
        };
        let Some(initial) = self.store.initial_work_plan(self.lease.session(), source)? else {
            return Ok(false);
        };
        let initial: Response = serde_json::from_slice(&initial)?;
        let Content::Work { progress, .. } = initial.content else {
            return Ok(false);
        };
        let Some(original) = progress.intent.map(crate::model::WorkIntent::bounded) else {
            return Ok(false);
        };
        if !original
            .acceptance
            .iter()
            .all(|outcome| intent.acceptance.contains(outcome))
        {
            return Ok(false);
        }
        let Some(review) = intent.review else {
            return Ok(false);
        };
        if !review.covers(intent.acceptance.len()) {
            return Ok(false);
        }
        for evidence in review.coverage.iter().flat_map(|entry| &entry.evidence) {
            if *evidence <= source
                || *evidence >= sequence
                || self
                    .store
                    .tool_result_page(
                        self.lease.session(),
                        SAVED_TOOL_RESULT.name,
                        *evidence,
                        0,
                        0,
                    )?
                    .is_none()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
