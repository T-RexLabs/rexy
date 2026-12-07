//! Quality-review boundary for substantial ordinary work, independent of goals.

use super::{Error, Run, Step};
use crate::{
    gateway::SAVED_TOOL_RESULT,
    model::{Content, Response},
};
use harness_store::ModelTurn;

impl Run<'_, '_> {
    /// Allows the reply only after a current structural and coverage review.
    /// An incomplete review gets one repair, without a formal task verdict.
    pub(super) fn review_reply(&mut self, turn: &ModelTurn) -> Result<Option<Step>, Error> {
        if self.finalizer.is_some() || !self.route_requires_plan {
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
        // A description of responsibilities alone cannot establish that the
        // model inspected the final artifact. Require current source evidence.
        for read in &review.source_reads {
            if *read <= change || *read >= sequence {
                return Ok(false);
            }
            let Some(page) = self.store.tool_result_page(
                self.lease.session(),
                SAVED_TOOL_RESULT.name,
                *read,
                0,
                24 * 1024,
            )?
            else {
                return Ok(false);
            };
            if page.tool != "workspace.read" || page.state != "succeeded" {
                return Ok(false);
            }
            let Ok(output) = serde_json::from_slice::<serde_json::Value>(&page.bytes) else {
                return Ok(false);
            };
            if output["revision"].as_str().is_none_or(str::is_empty) {
                return Ok(false);
            }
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
