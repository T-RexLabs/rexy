use super::{conversation::note, Error, Run};
use crate::{
    gateway::SAVED_TOOL_RESULT,
    model::{Content, Message, Request, Response, WorkProgress},
};
use serde::Serialize;

pub(super) const WORK_STATE: &str = "work_state";

#[derive(Serialize)]
struct State {
    goal_proposals_available: bool,
    task_rules_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_rule_schema: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<WorkProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    waiting: Option<Waiting>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    repeated_results: Vec<RepeatedResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<serde_json::Value>,
}

#[derive(Serialize)]
struct Waiting {
    prerequisite: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_available_now: Option<bool>,
}

#[derive(Serialize)]
struct RepeatedResult {
    tool: String,
    prior_result_sequence: i64,
}

impl Run<'_, '_> {
    pub(super) fn work_state(&self, request: &Request) -> Result<Message, Error> {
        let progress = self.saved_progress()?;
        let waiting = self.saved_prerequisite(request)?;
        let repeated_results = self.repeated_results()?;
        let state = State {
            goal_proposals_available: self.finalizer.is_some(),
            task_rules_available: self
                .finalizer
                .as_deref()
                .is_some_and(super::Finalizer::task_rules_available),
            task_rule_schema: self
                .finalizer
                .as_deref()
                .and_then(super::Finalizer::task_rule_schema),
            progress,
            waiting,
            repeated_results,
            host: self.gateway.host_status(self.store, self.lease.session()),
        };
        Ok(note(0, WORK_STATE, &serde_json::to_string(&state)?))
    }

    fn saved_progress(&self) -> Result<Option<WorkProgress>, Error> {
        let session = self.lease.session();
        let Some((sequence, bytes)) = self.store.model_work_response(session, "work")? else {
            return Ok(None);
        };
        let response = serde_json::from_slice::<Response>(&bytes)?;
        let Content::Work { mut progress, .. } = response.content else {
            return Err(Error::Protocol);
        };
        progress.objective = short(&progress.objective);
        progress.next_step = short(&progress.next_step);
        progress.findings.truncate(8);
        let mut findings: Vec<crate::model::Finding> = Vec::new();
        for mut finding in std::mem::take(&mut progress.findings) {
            if finding.sequence < sequence
                && !findings
                    .iter()
                    .any(|saved| saved.sequence == finding.sequence)
                && self
                    .store
                    .tool_result_page(session, SAVED_TOOL_RESULT.name, finding.sequence, 0, 0)?
                    .is_some()
            {
                finding.note = short(&finding.note);
                findings.push(finding);
            }
        }
        progress.findings = findings;
        Ok(Some(progress))
    }

    fn saved_prerequisite(&self, request: &Request) -> Result<Option<Waiting>, Error> {
        let Some((_, bytes)) = self
            .store
            .model_work_response(self.lease.session(), "waiting")?
        else {
            return Ok(None);
        };
        let response = serde_json::from_slice::<Response>(&bytes)?;
        let Content::Waiting {
            prerequisite,
            missing_tool,
            ..
        } = response.content
        else {
            return Err(Error::Protocol);
        };
        let tool_available_now = missing_tool.as_ref().map(|tool| {
            request
                .turn_tools
                .iter()
                .any(|definition| definition.name == *tool)
                || request
                    .tools
                    .iter()
                    .any(|definition| definition.name == *tool)
        });
        Ok(Some(Waiting {
            prerequisite: short(&prerequisite),
            tool: missing_tool.as_deref().map(short),
            tool_available_now,
        }))
    }

    fn repeated_results(&self) -> Result<Vec<RepeatedResult>, Error> {
        Ok(self
            .store
            .repeated_tool_results(self.lease.session(), SAVED_TOOL_RESULT.name)?
            .into_iter()
            .map(|(tool, prior_result_sequence)| RepeatedResult {
                tool,
                prior_result_sequence,
            })
            .collect())
    }
}

fn short(value: &str) -> String {
    value.chars().take(240).collect()
}
