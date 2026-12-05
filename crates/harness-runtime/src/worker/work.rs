use super::{conversation::note, Error, Run};
use crate::{
    gateway::SAVED_TOOL_RESULT,
    model::{
        task_profile::{CoverageItem, TaskProfileSelection},
        Content, Message, Request, Response, WorkProgress,
    },
};
use serde::{Deserialize, Serialize};

pub(super) const WORK_STATE: &str = "work_state";

#[derive(Serialize)]
struct State {
    goal_proposals_available: bool,
    task_rules_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_rule_schema: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_profile_source: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_profile: Option<TaskProfileSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_admission: Option<AdmissionDecision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_draft: Option<TaskDraft>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<WorkProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    waiting: Option<Waiting>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    repeated_results: Vec<RepeatedResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<serde_json::Value>,
}

/// An unapproved prior proposal. Large drafts have an exact saved-result reference.
#[derive(Serialize)]
struct TaskDraft {
    source_sequence: i64,
    sequence: i64,
    rejection: AdmissionDecision,
    bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    rules: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage: Option<Vec<CoverageItem>>,
    inline: bool,
}

impl TaskDraft {
    fn project(draft: &harness_store::PendingTaskDraft, cap: usize) -> Result<Self, Error> {
        let response: Response = serde_json::from_slice(&draft.response)?;
        let Content::TaskRequest {
            source_sequence,
            rules,
            coverage,
        } = response.content
        else {
            return Err(Error::Protocol);
        };
        let inline = draft.response.len() <= cap;
        Ok(Self {
            source_sequence,
            sequence: draft.sequence,
            rejection: AdmissionDecision::project(&draft.rejection)?,
            bytes: draft.response.len(),
            rules: inline.then_some(rules),
            coverage: inline.then_some(coverage),
            inline,
        })
    }
}

/// Bounded projection of an already recorded terminal qualification decision.
#[derive(Deserialize, Serialize)]
struct AdmissionDecision {
    source_sequence: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proposal_sequence: Option<i64>,
    code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rejection_class: Option<super::RejectionClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_budgets: Option<super::AdmissionBudgets>,
    task_rules: bool,
    retrying: bool,
    unverified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

impl AdmissionDecision {
    fn project(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let mut decision: Self = serde_json::from_slice(bytes)?;
        decision.detail = decision
            .detail
            .map(|detail| detail.chars().take(1600).collect());
        Ok(decision)
    }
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
        let current = self
            .store
            .latest_user_message(self.lease.session())?
            .map(|(sequence, _)| sequence);
        let task_profile_source = if request
            .turn_tools
            .iter()
            .any(|tool| tool.name.starts_with("workspace."))
        {
            current
        } else {
            None
        };
        let task_profile = match task_profile_source {
            Some(source) => self.saved_task_profile(source)?,
            None => None,
        };
        let task_admission = match current {
            Some(source) => self
                .store
                .task_admission_decision(self.lease.session(), source)?
                .map(|bytes| AdmissionDecision::project(&bytes))
                .transpose()?,
            None => None,
        };
        let task_rules_available = task_admission.is_none()
            && self
                .finalizer
                .as_deref()
                .is_some_and(super::Finalizer::task_rules_available);
        let task_draft = match current {
            Some(source) if task_rules_available => {
                let inline_limit = (self.context_window() as usize / 2).min(12_000);
                self.store
                    .pending_task_draft(self.lease.session(), source)?
                    .map(|draft| TaskDraft::project(&draft, inline_limit))
                    .transpose()?
            }
            _ => None,
        };
        let state = State {
            goal_proposals_available: self.finalizer.is_some(),
            task_rules_available,
            task_rule_schema: self
                .finalizer
                .as_deref()
                .and_then(super::Finalizer::task_rule_schema),
            task_profile_source,
            task_profile,
            task_admission,
            task_draft,
            progress,
            waiting,
            repeated_results,
            host: self.gateway.host_status(self.store, self.lease.session()),
        };
        Ok(note(0, WORK_STATE, &serde_json::to_string(&state)?))
    }

    /// Loads only a handled profile selection for the current user request.
    pub(super) fn saved_task_profile(
        &self,
        source: i64,
    ) -> Result<Option<TaskProfileSelection>, Error> {
        let Some(bytes) = self
            .store
            .model_task_profile(self.lease.session(), source)?
        else {
            return Ok(None);
        };
        let response = serde_json::from_slice::<Response>(&bytes)?;
        let Content::TaskProfile {
            source_sequence,
            profile,
        } = response.content
        else {
            return Err(Error::Protocol);
        };
        Ok((source_sequence == source).then(|| TaskProfileSelection::new(source, profile)))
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
