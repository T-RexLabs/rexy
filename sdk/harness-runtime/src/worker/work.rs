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

// A saved decision can lead to one new question. Preserve that transition
// for existing sessions without granting credit for another plan.
pub(super) fn reopens_investigation(
    request: &Request,
    previous: &WorkProgress,
    progress: &WorkProgress,
) -> bool {
    let (Some(before), Some(next)) = (&previous.focus, &progress.focus) else {
        return false;
    };
    if before.task != next.task
        || before.decision.trim().is_empty()
        || !before.question.trim().is_empty()
        || next.question.trim().is_empty()
    {
        return false;
    }
    let Some(state) = crate::model::work_state(request) else {
        return false;
    };
    let step = &state["continuation"];
    state["host"]["workspace_mode"] == "work"
        && step["task"] == next.task
        && step["memory"]["phase"] == "implement"
        && step["memory"]["question"] == ""
}

pub(super) struct WorkState {
    pub(super) message: Message,
    pub(super) stalled: bool,
    pub(super) rebuild_from: Option<i64>,
    pub(super) keep: Vec<i64>,
}

#[derive(Serialize)]
struct State<'a> {
    goal_proposals_available: bool,
    #[serde(flatten)]
    goals: super::roadmap::Context<'a>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    planning_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_rules_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_owned_verification: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_rule_schema: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_profile_source: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_profile: Option<TaskProfileSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_intent: Option<crate::model::WorkIntent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_admission: Option<AdmissionDecision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_draft: Option<TaskDraft>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_qualification: Option<QualificationProjection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<WorkProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    waiting: Option<Waiting>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    repeated_results: Vec<RepeatedResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_discovery: Option<ToolDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<serde_json::Value>,
}

impl State<'_> {
    fn project(self, window: u32, current: Option<i64>) -> Result<WorkState, Error> {
        let stalled = self
            .goals
            .continuation
            .as_ref()
            .is_some_and(|step| step.stalled);
        let focus = self.goals.continuation.as_ref();
        let rebuild_from = focus.and_then(|step| step.rebuild_from);
        let keep = focus
            .map(super::roadmap::Continuation::protected_results)
            .unwrap_or_default();
        Ok(WorkState {
            rebuild_from,
            keep,
            message: note(0, WORK_STATE, &self.encode(window, current)?),
            stalled,
        })
    }

    fn encode(mut self, window: u32, current: Option<i64>) -> Result<String, Error> {
        if self.goals.continuation.is_some() {
            // The latest unscoped notes can refer to another task or stale file.
            self.progress = None;
        }
        let full = serde_json::to_string(&self)?;
        let Some(goal) = self.goals.roadmap else {
            return Ok(full);
        };
        // A long review can appear three times in a request. First remove
        // redundant projections. The completion check always reads the ledger.
        let budget = (window as usize).min(128 * 1024);
        if full.len() <= budget {
            return Ok(full);
        }
        if let Some(progress) = &mut self.progress {
            if progress.intent == self.task_intent {
                progress.intent = None;
            }
        }
        if current == Some(goal.last_request) {
            if let Some(intent) = &mut self.task_intent {
                intent.review = None;
            }
        }
        let reduced = serde_json::to_string(&self)?;
        if reduced.len() <= budget {
            return Ok(reduced);
        }
        self.goals.roadmap = None;
        let mut state = serde_json::to_value(self)?;
        state["roadmap"] = goal.preview(budget / 2)?;
        Ok(serde_json::to_string(&state)?)
    }
}

/// Extension tools that exist in this session but are not offered yet.
#[derive(Serialize)]
struct ToolDiscovery {
    deferred_tools: usize,
    find_with: &'static str,
}

impl ToolDiscovery {
    fn of(request: &Request) -> Option<Self> {
        let deferred_tools = request
            .turn_tools
            .iter()
            .filter(|tool| tool.deferred)
            .count();
        (deferred_tools > 0).then_some(Self {
            deferred_tools,
            find_with: "tool_search",
        })
    }
}

#[derive(Serialize)]
struct QualificationProjection {
    #[serde(flatten)]
    pending: harness_store::TaskQualification,
    rules: Option<serde_json::Value>,
    coverage: Vec<CoverageItem>,
    bytes: usize,
    inline: bool,
}

impl QualificationProjection {
    fn project(
        store: &harness_store::Store,
        session: &str,
        pending: harness_store::TaskQualification,
        cap: usize,
    ) -> Result<Self, Error> {
        if pending.host_owned {
            return Ok(Self {
                pending,
                rules: None,
                coverage: Vec::new(),
                bytes: 0,
                inline: true,
            });
        }
        let bytes = store.event_payload(session, pending.proposal_sequence)?;
        let response: Response = serde_json::from_slice(&bytes)?;
        let Content::TaskRequest {
            rules, coverage, ..
        } = response.content
        else {
            return Err(Error::Protocol);
        };
        Ok(Self {
            pending,
            rules: (bytes.len() <= cap).then_some(rules),
            coverage,
            bytes: bytes.len(),
            inline: bytes.len() <= cap,
        })
    }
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
    pub(super) fn preceding_plan(
        &self,
        turn: &harness_store::ModelTurn,
    ) -> Result<Option<WorkProgress>, Error> {
        let Some(sequence) = self
            .store
            .preceding_handled_output(self.lease.session(), turn)?
        else {
            return Ok(None);
        };
        let response: Response = self.read_record(sequence)?;
        let Content::Work { calls, progress } = response.content else {
            return Ok(None);
        };
        Ok((calls.is_empty()
            && progress
                .intent
                .as_ref()
                .is_none_or(|intent| intent.review.is_none()))
        .then_some(progress))
    }

    fn saved_admission(&self, current: Option<i64>) -> Result<Option<AdmissionDecision>, Error> {
        let Some(source) = current else {
            return Ok(None);
        };
        self.store
            .task_admission_decision(self.lease.session(), source)?
            .map(|bytes| AdmissionDecision::project(&bytes))
            .transpose()
            .map_err(Into::into)
    }

    fn proposal_support(&self) -> bool {
        self.finalizer
            .as_deref()
            .is_some_and(super::Finalizer::accepts_goal_proposals)
    }

    pub(super) fn work_state(
        &mut self,
        request: &Request,
        through: i64,
    ) -> Result<WorkState, Error> {
        let waiting = self.saved_prerequisite(request)?;
        let repeated_results = self.repeated_results()?;
        let owner = self
            .store
            .latest_user_message_through(self.lease.session(), through)?;
        let current = owner.as_ref().map(|(sequence, _)| *sequence);
        let progress = self.saved_progress(current)?;
        // Without a finalizer the request is plain work: no verification state reaches the model.
        let verifying = self.finalizer.is_some();
        let host_owned_verification = self
            .finalizer
            .as_deref()
            .is_some_and(super::Finalizer::host_owned_verification);
        let host = self.gateway.host_status(self.store, self.lease.session());
        let restricted = host.as_ref().is_some_and(|status| {
            matches!(
                status["workspace_mode"].as_str(),
                Some("read_only" | "plan")
            )
        });
        let task_profile_source = if verifying
            && !host_owned_verification
            && !restricted
            && request
                .turn_tools
                .iter()
                .any(|tool| tool.name.starts_with("workspace."))
        {
            current
        } else {
            None
        };
        let planning_required = !restricted && !verifying && self.requires_work_plan(current);
        let task_intent = if host_owned_verification || !verifying {
            match current {
                Some(source) => self.saved_work_intent(source)?,
                None => None,
            }
        } else {
            None
        };
        let task_profile = if host_owned_verification || !verifying {
            current
                .zip(task_intent.as_ref())
                .map(|(source, intent)| TaskProfileSelection::new(source, intent.profile))
        } else {
            match task_profile_source {
                Some(source) => self.saved_task_profile(source)?,
                None => None,
            }
        };
        let task_admission = self.saved_admission(current)?;
        let task_qualification = self.qualification_projection(current)?;
        let task_rules_available = !restricted
            && task_admission.is_none()
            && task_qualification.is_none()
            && self
                .finalizer
                .as_deref()
                .is_some_and(super::Finalizer::task_rules_available);
        let task_draft = self.saved_draft(current.filter(|_| task_rules_available))?;
        let window = self.context_window();
        let executing = !verifying
            && !request.turn_tools.is_empty()
            && host
                .as_ref()
                .is_some_and(|status| status["workspace_mode"] == "work");
        let state = State {
            goal_proposals_available: !restricted && self.proposal_support(),
            planning_required,
            task_rules_available: verifying.then_some(task_rules_available),
            host_owned_verification: verifying.then_some(host_owned_verification),
            task_rule_schema: self
                .finalizer
                .as_deref()
                .and_then(super::Finalizer::task_rule_schema),
            task_profile_source,
            task_profile,
            task_intent,
            task_admission,
            task_draft,
            task_qualification,
            progress,
            waiting,
            tool_discovery: ToolDiscovery::of(request),
            host,
            // Reading a saved plan is independent of permission to carry it out.
            goals: match owner {
                Some((source, message)) => self.roadmap_context(
                    &message,
                    executing.then_some(source),
                    repeated_results
                        .iter()
                        .map(|result| result.prior_result_sequence)
                        .max(),
                    &request.turn_tools,
                )?,
                None => super::roadmap::Context::default(),
            },
            repeated_results,
        };
        state.project(window, current)
    }

    fn saved_draft(&self, source: Option<i64>) -> Result<Option<TaskDraft>, Error> {
        let Some(source) = source else {
            return Ok(None);
        };
        let inline_limit = (self.context_window() as usize / 2).min(12_000);
        self.store
            .pending_task_draft(self.lease.session(), source)?
            .map(|draft| TaskDraft::project(&draft, inline_limit))
            .transpose()
    }

    /// The route is tied to the current user request and does not widen tool authority.
    fn requires_work_plan(&self, current: Option<i64>) -> bool {
        self.route_requires_plan && current.is_some() && current == self.route_source
    }

    /// Refuse the first edit of substantial plain work until an advisory plan
    /// is recorded, including one proposed alongside this tool call.
    pub(super) fn planning_allows(
        &self,
        proposal: &crate::model::TurnProposal,
        output: i64,
    ) -> Result<bool, Error> {
        if self.finalizer.is_some()
            || !matches!(
                proposal.name.as_str(),
                "workspace.edit"
                    | "workspace.apply_patch"
                    | "workspace.replace"
                    | "workspace.command"
            )
        {
            return Ok(true);
        }
        let current = self
            .store
            .latest_user_message(self.lease.session())?
            .map(|(sequence, _)| sequence);
        if !self.requires_work_plan(current) {
            return Ok(true);
        }
        let response: Response = self.read_record(output)?;
        if let Content::Work { progress, .. } = response.content {
            if let Some(intent) = progress.intent {
                return Ok(intent.bounded().has_plan());
            }
        }
        Ok(match current {
            Some(source) => self
                .saved_work_intent(source)?
                .is_some_and(|intent| intent.has_plan()),
            None => false,
        })
    }

    fn qualification_projection(
        &self,
        source: Option<i64>,
    ) -> Result<Option<QualificationProjection>, Error> {
        let result = match source {
            Some(source) => self
                .store
                .pending_task_qualification(self.lease.session(), source)?
                .map(|pending| {
                    QualificationProjection::project(
                        self.store,
                        self.lease.session(),
                        pending,
                        (self.context_window() as usize / 2).min(12_000),
                    )
                })
                .transpose()?,
            None => None,
        };
        Ok(result)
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

    pub(super) fn saved_work_intent(
        &self,
        source: i64,
    ) -> Result<Option<crate::model::WorkIntent>, Error> {
        let Some(bytes) = self.store.model_work_intent(self.lease.session(), source)? else {
            return Ok(None);
        };
        let response: Response = serde_json::from_slice(&bytes)?;
        let Content::Work { progress, .. } = response.content else {
            return Err(Error::Protocol);
        };
        Ok(progress.intent.map(crate::model::WorkIntent::bounded))
    }

    /// Fetch the same handled plan for projection and pre-reply review.
    pub(super) fn latest_progress(&self) -> Result<Option<(i64, WorkProgress)>, Error> {
        let session = self.lease.session();
        let Some((sequence, bytes)) = self.store.model_work_response(session, "work")? else {
            return Ok(None);
        };
        let response = serde_json::from_slice::<Response>(&bytes)?;
        let Content::Work { progress, .. } = response.content else {
            return Err(Error::Protocol);
        };
        Ok(Some((sequence, progress)))
    }

    fn saved_progress(&self, source: Option<i64>) -> Result<Option<WorkProgress>, Error> {
        let session = self.lease.session();
        let Some((sequence, mut progress)) = self.latest_progress()? else {
            return Ok(None);
        };
        progress.focus = None;
        progress.objective = short(&progress.objective);
        progress.next_step = short(&progress.next_step);
        // Steering is new authority. Retain findings, not the old intent.
        progress.intent = if source.is_some_and(|source| source > sequence) {
            progress.goal_change = None;
            progress.goal_source = None;
            None
        } else {
            progress.intent.map(crate::model::WorkIntent::bounded)
        };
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
                .any(|definition| definition.name == *tool && !definition.deferred)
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
