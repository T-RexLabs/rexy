//! Qualifies task rules under a trusted policy and drives verification and repair.

mod admission;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod bundled;
mod collect;
pub(crate) mod fixture;
mod qualification;
mod report;

pub(crate) use report::project;

use crate::{app::ACTOR, now_ms, workspace, workspace::Workspace, Failure};
use harness_runtime::{
    model::{
        task_profile::{CoverageItem, TaskProfile},
        Content, Request, Response, TurnProposal, WorkIntent,
    },
    worker::{
        Error, Finalizer, Rejection, RejectionClass, TaskDisposition, TaskProposal,
        TASK_ALREADY_ACCEPTED,
    },
};
use harness_store::{
    verification::{Coordinator, Registry},
    ContractPin, GoalStatus, Lease, Retry, Store, Submission, TaskQualification, Verdict,
};
use rexy_server::task_rules::{
    compile_output_pattern, Baseline, Measurements, Predicate, Rule, Task, Value, CHECK, CONTRACT,
    SCHEMA,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

const EVALUATOR: &str = "task-evaluator";
const MAX_ATTEMPTS: i64 = 3;
const MAX_RULES: usize = 8;
const MAX_REVIEW_BYTES: usize = 65_536;
const MAX_VALUE: usize = 4096;
const MAX_RULE_ARG_BYTES: usize = 1600;
const MAX_RULE_ARG_COUNT: usize = 32;
const MAX_FRAGMENTS: usize = 8;
/// Explains a rule set that could not be measured before the change.
const BASELINE_UNAVAILABLE: &str = "Rexy could not measure every rule in the independent verification environment. A successful host command does not show that its executable or dependencies are available there. Use the tools provided by the verification sandbox, or report the verification limitation.";
/// Qualification rejections after which work may continue unverified.
pub(crate) const UNVERIFIED_AFTER_REJECTIONS: i64 = 2;

pub(crate) struct Tasks {
    registry: Arc<Registry>,
    workspace: Arc<Workspace>,
    readiness: Arc<crate::sandbox::Readiness>,
    bundled: bool,
    strict: bool,
    host_owned: bool,
    stopping: Arc<AtomicBool>,
    qualifications: qualification::Qualifications,
    interactive_review: Option<Duration>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    profile: Option<crate::config::ModelProfile>,
}

impl Tasks {
    pub(crate) fn open(
        workspace: Arc<Workspace>,
        readiness: Arc<crate::sandbox::Readiness>,
        stopping: Arc<AtomicBool>,
        database: &Path,
        profile: Option<crate::config::ModelProfile>,
        model_timeout_ms: Option<std::num::NonZeroU32>,
    ) -> Result<Option<Self>, Failure> {
        let configured = std::env::var_os("REXY_TASK_REGISTRY");
        let registry = if let Some(path) = &configured {
            if !cfg!(unix) {
                return Err("Task verification is unavailable on this platform".into());
            }
            let path = Path::new(path);
            if !path.is_absolute() || path.canonicalize()?.starts_with(workspace.path()) {
                return Err("Use an absolute task registry path outside the workspace".into());
            }
            Registry::open(path)?
        } else {
            if profile.is_none()
                || std::env::var_os("REXY_TASK_VERIFICATION").is_some_and(|value| value == "off")
            {
                return Ok(None);
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                bundled::open(database, &workspace)?
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                let _ = database;
                return Ok(None);
            }
        };
        let host_owned = configured.is_none()
            && !std::env::var_os("REXY_TASK_GATE")
                .is_some_and(|value| value == "strict" || value == "proposal");
        let tasks = Self {
            registry: Arc::new(registry),
            workspace,
            readiness,
            bundled: configured.is_none(),
            strict: std::env::var_os("REXY_TASK_GATE").is_some_and(|value| value == "strict"),
            host_owned,
            interactive_review: model_timeout_ms
                .filter(|_| host_owned)
                .map(|ms| Duration::from_millis(u64::from(ms.get()))),
            stopping,
            qualifications: qualification::Qualifications::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            profile: profile.filter(|_| configured.is_none()),
        };
        tasks.contract()?;
        Ok(Some(tasks))
    }

    fn contract(&self) -> Result<(ContractPin<'_>, &str), &'static str> {
        let (pin, contract) = self.registry.checked_contract(CONTRACT, None)?;
        if contract.goal_kind.as_str() != CONTRACT
            || contract.collector.id != SCHEMA
            || contract.collector.version != "1"
            || contract.evidence_schema != SCHEMA
            || contract.required_checks != [CHECK]
        {
            return Err("invalid_task_contract");
        }
        let evaluator = contract
            .artifacts
            .iter()
            .find(|artifact| {
                artifact.runtime_name.as_deref().unwrap_or(&artifact.file) == EVALUATOR
            })
            .ok_or("task_evaluator_unavailable")?;
        Ok((pin, &evaluator.digest))
    }

    fn prepare_qualification(
        &self,
        store: &Store,
        lease: &Lease,
        draft: &TaskProposal<'_>,
    ) -> Result<Result<QualificationInput, Rejection>, Error> {
        let sequence = draft.source_sequence;
        let Some((latest, request)) = store.latest_user_message(lease.session())? else {
            return Ok(Err("task_request_unavailable".into()));
        };
        if sequence != latest {
            return Ok(Err("task_request_superseded".into()));
        }
        let profile = store
            .model_task_profile(lease.session(), sequence)?
            .map(|bytes| serde_json::from_slice::<Response>(&bytes))
            .transpose()?
            .and_then(|response| match response.content {
                Content::TaskProfile { profile, .. } => Some(profile),
                _ => None,
            });
        let coverage_required = self.bundled && profile.is_some_and(TaskProfile::requires_coverage);
        let coverage = if self.bundled { draft.coverage } else { &[] };
        let PreparedProposal {
            proposed,
            sources,
            references,
            prior_draft,
        } = match self.prepare_proposal(store, lease.session(), draft, &request, coverage_required)
        {
            Ok(prepared) => prepared,
            Err(rejection) => return Ok(Err(rejection)),
        };
        let context = if self.bundled { draft.messages } else { &[] };

        let verification_environment = context
            .iter()
            .rev()
            .find(|message| message.kind == "work_state")
            .and_then(|message| serde_json::from_str::<serde_json::Value>(&message.text).ok())
            .and_then(|state| {
                state
                    .get("host")
                    .and_then(|host| host.get("verification"))
                    .cloned()
            });
        let conversation = self
            .bundled
            .then(|| admission::conversation(latest, context, &sources));
        Ok(Ok(QualificationInput {
            source_sequence: latest,
            host_owned: false,
            proposed,
            sources,
            references,
            prior_draft,
            profile,
            intent: None,
            coverage: coverage.to_vec(),
            conversation,
            verification_environment,
        }))
    }

    /// Qualifies owned preparation data without access to the live session store.
    fn qualify_prepared(
        &self,
        input: QualificationInput,
        deadline_ms: i64,
        mut baseline: Option<&mut collect::Baseline>,
    ) -> Result<Qualified, Rejection> {
        let QualificationInput {
            source_sequence,
            host_owned,
            proposed,
            sources,
            references,
            prior_draft,
            profile,
            intent,
            coverage,
            conversation,
            verification_environment,
        } = input;
        let baseline_observations =
            self.baseline_observations(&proposed, deadline_ms, baseline.as_deref_mut())?;
        let revision = baseline
            .as_deref()
            .map(collect::Baseline::revision)
            .map(str::to_owned);
        let mut context = ReviewContext {
            baseline_files: baseline
                .as_deref()
                .filter(|b| host_owned && !b.files.sha256.is_empty())
                .map(|b| json!(b.files)),
            host_owned,
            conversation: conversation.as_deref(),
            profile,
            intent: intent.as_ref(),
            coverage: &coverage,
            references: &references,
            prior_draft: prior_draft.as_ref(),
            verification_environment: verification_environment.as_ref(),
            baseline_observations: &baseline_observations,
            baseline_revision: revision.as_deref(),
            host_retry: None,
        };
        let (pin, evaluator_digest) = self.contract()?;
        let review = |context: &ReviewContext<'_>| {
            let input = context.encode(source_sequence, &sources, &proposed, self.bundled)?;
            self.review_rules(pin, input, deadline_ms)
        };
        let mut check = |response: &Evaluation, context: &ReviewContext<'_>| {
            self.validate_review(response, context, &sources)?;
            if self.bundled && (host_owned || !context.coverage.is_empty()) {
                self.hold_mapped_baselines(
                    &response.rules,
                    &proposed,
                    baseline_deadline(self.interactive_review, deadline_ms, now_ms()),
                    baseline.as_deref_mut(),
                )?;
            }
            Ok::<_, Rejection>(())
        };
        let first = review(&context)?;
        let (response, host_retry) = match check(&first, &context) {
            Ok(()) => (first, None),
            Err(error) if self.bundled && host_owned && repairable_review(error.code) => {
                // Both structural errors and measured probe failures share one
                // private retry. A repair must retain every original requirement.
                let retry = first.private_retry(&error);
                context.host_retry = Some(&retry);
                context.coverage = &first.coverage;
                let repaired = review(&context)?;
                check(&repaired, &context).map_err(public_review_error)?;
                (repaired, Some(error.code))
            }
            Err(error) if error.code == "task_review_invalid_rules" => {
                return Err(public_review_error(error));
            }
            Err(error) => return Err(error),
        };

        let probe_policy = self.probe_policy(&response.rules)?;
        let private_rules = if self.bundled {
            private_rules(&proposed, &response.rules)
        } else {
            Vec::new()
        };
        let mut qualified = Qualified {
            public_rules: proposed,
            host_owned,
            host_retry,
            task: Task {
                source_sequence,
                rules: response.rules,
                evaluator_digest: evaluator_digest.into(),
                probe_policy,
                private_rules,
                coverage: if coverage.is_empty() && !host_owned {
                    Vec::new()
                } else {
                    response.coverage
                },
            },
            contract_digest: pin.digest.into(),
        };
        if self.bundled && !host_owned && qualified.task.coverage.is_empty() {
            self.hold_private_baseline(&mut qualified.task, deadline_ms, baseline)?;
        }
        Ok(qualified)
    }

    /// Report only the matched baseline and build status of each public proposal.
    fn baseline_observations(
        &self,
        proposed: &[Rule],
        deadline_ms: i64,
        baseline: Option<&mut collect::Baseline>,
    ) -> Result<Vec<serde_json::Value>, Rejection> {
        if !self.bundled {
            return Ok(Vec::new());
        }
        let measured = self.measure_before_change(proposed, deadline_ms, true, baseline)?;
        proposed_baseline(proposed, &measured)?;
        Ok(measured
            .iter()
            .enumerate()
            .map(|(index, now)| {
                json!({
                    "rule_index": index,
                    "baseline_matched": true,
                    "build_failed": matches!(now.value, Value::BuildFailed { .. }),
                })
            })
            .collect())
    }

    /// Validates the supplied rule drafts, source references and coverage shape.
    fn prepare_proposal(
        &self,
        store: &Store,
        session: &str,
        draft: &TaskProposal<'_>,
        request: &[u8],
        coverage_required: bool,
    ) -> Result<PreparedProposal, Rejection> {
        let sequence = draft.source_sequence;
        let proposal = draft.rules;
        let coverage = if self.bundled { draft.coverage } else { &[] };
        let proposed = decode_rules(proposal, sequence, self.bundled)?;
        validate_rules_detailed(
            &proposed,
            self.readiness.can_offer_commands(),
            !self.bundled,
        )?;
        if coverage_required || !coverage.is_empty() {
            admission::validate_coverage(coverage, proposed.len())
                .map_err(Rejection::structural)?;
        }
        let prior_draft = if self.bundled {
            prior_proposal(store, session, sequence)?
        } else {
            None
        };
        let context = if self.bundled { draft.messages } else { &[] };
        let mut sources = admission::sources(sequence, request, context);
        for rule in &proposed {
            let key = rule.source_sequence.to_string();
            if let serde_json::map::Entry::Vacant(entry) = sources.entry(key) {
                entry.insert(
                    saved_source(store, session, sequence, rule.source_sequence)
                        .map_err(|code| Rejection::from(code).structural())?,
                );
            }
        }
        let proposed = if self.bundled && coverage.is_empty() {
            keep_sourced(proposed, &sources)?
        } else {
            if self.bundled {
                fragments_sourced(&proposed, &sources)?;
            }
            proposed
        };
        let references =
            admission::coverage_references(store, session, sequence, coverage, &sources)
                .map_err(Rejection::structural)?;
        Ok(PreparedProposal {
            proposed,
            sources,
            references,
            prior_draft,
        })
    }

    /// Measures `rules` on the unchanged workspace, one value per rule.
    fn measure_before_change(
        &self,
        rules: &[Rule],
        deadline_ms: i64,
        public: bool,
        baseline: Option<&mut collect::Baseline>,
    ) -> Result<Vec<collect::Measured>, Rejection> {
        if rules.is_empty() {
            return Ok(Vec::new());
        }
        let task = Task {
            source_sequence: 0,
            rules: rules.to_vec(),
            evaluator_digest: String::new(),
            probe_policy: self.probe_policy(rules)?,
            private_rules: Vec::new(),
            coverage: Vec::new(),
        };
        let collector = collect::TaskCollector {
            workspace: &self.workspace,
            readiness: Some(&self.readiness),
            review: None,
            stopping: &self.stopping,
            deadline_ms,
        };
        let measured = match baseline {
            Some(baseline) => collector.baseline_on(&task, baseline),
            None => collector.baseline(&task),
        };
        measured.map_err(|error| Rejection {
            class: if public && error.code == "task_probe_invalid" {
                RejectionClass::Structural
            } else {
                RejectionClass::Qualification
            },
            code: if !public && error.code == "task_probe_invalid" { "task_review_probe_invalid" } else { error.code },
            detail: Some(if !public && error.code == "task_probe_invalid" {
                "The independent reviewer returned an invalid inline probe, which could not be parsed before the build. This is a reviewer error, not an application failure. Retain the public checks and request qualification again.".into()
            } else if public {
                error.detail.map_or_else(
                    || BASELINE_UNAVAILABLE.to_owned(),
                    |detail| format!("{BASELINE_UNAVAILABLE}\n{detail}"),
                )
            } else {
                BASELINE_UNAVAILABLE.into()
            }),
        })
    }

    /// Drops reviewer rules that disagree with their baseline, then requires a
    /// rule that shows the change.
    ///
    /// The model cannot see or repair a private rule, so a mismatch there is the
    /// reviewer's mistake and the rule goes rather than the proposal.
    fn hold_private_baseline(
        &self,
        task: &mut Task,
        deadline_ms: i64,
        baseline: Option<&mut collect::Baseline>,
    ) -> Result<(), Rejection> {
        let private: Vec<Rule> = task
            .private_rules
            .iter()
            .filter_map(|index| task.rules.get(*index).cloned())
            .collect();
        let measured = self.measure_before_change(&private, deadline_ms, false, baseline)?;
        drop_private_mismatches(task, &measured);
        shows_change(&task.rules)
    }

    /// Re-measures new or changed reviewer checks for a mapped task without silently
    /// dropping any coverage. Exact checks already measured on the proposal are reused.
    fn hold_mapped_baselines(
        &self,
        rules: &[Rule],
        proposed: &[Rule],
        deadline_ms: i64,
        baseline: Option<&mut collect::Baseline>,
    ) -> Result<(), Rejection> {
        let changed: Vec<Rule> = rules
            .iter()
            .filter(|rule| {
                !proposed.iter().any(|original| {
                    original.predicate == rule.predicate && original.baseline == rule.baseline
                })
            })
            .cloned()
            .collect();
        let observed = self.measure_before_change(&changed, deadline_ms, false, baseline)?;
        if self.host_owned {
            check_probe_errors(&changed, &observed)?;
        }
        if changed.len() != observed.len()
            || changed
                .iter()
                .zip(&observed)
                .any(|(rule, measured)| !holds_baseline(rule, measured))
        {
            return Err(Rejection {
                class: RejectionClass::Qualification,
                code: "task_review_probe_unavailable",
                detail: Some("A new or changed reviewer check disagreed with its measured baseline. The full requirement mapping cannot be retained. Revise public behavior checks without guessing private probes.".into()),
            });
        }
        shows_change(rules)
    }

    fn validate_review(
        &self,
        response: &Evaluation,
        context: &ReviewContext<'_>,
        sources: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), Rejection> {
        if !response.accepted {
            return Err("task_requirements_need_review".into());
        }
        // Only a sourced, fully mapped plan can supply identities for a retry.
        if response
            .rules
            .iter()
            .any(|rule| !sources.contains_key(&rule.source_sequence.to_string()))
        {
            return Err("task_rule_source_unavailable".into());
        }
        if self.bundled {
            fragments_sourced(&response.rules, sources)?;
        }
        context.validate_coverage(response, sources)?;
        validate_rules_detailed(
            &response.rules,
            self.readiness.can_offer_commands(),
            !self.bundled,
        )
        .map_err(|error| {
            let code = match error.code {
                "invalid_task_predicate" | "task_rule_count" => "task_review_invalid_rules",
                code => code,
            };
            // There is only one repair. Identify the first problem in each
            // bounded rule so the reviewer can correct them together.
            let detail = if context.host_owned && error.code == "invalid_task_predicate" {
                let problems = response
                    .rules
                    .iter()
                    .enumerate()
                    .filter_map(|(i, rule)| predicate_diagnostic(i, &rule.predicate))
                    .collect::<Vec<_>>();
                Some(problems.join("\n"))
            } else {
                error.detail
            };
            Rejection {
                code,
                detail,
                class: RejectionClass::Qualification,
            }
        })?;
        if let Some(previous) = context.prior_draft {
            admission::validate_reconciliation(
                &previous.coverage,
                context.coverage,
                &response.reconciliation,
            )?;
        } else if !response.reconciliation.is_empty() {
            return Err(Rejection {
                code: "task_review_invalid_rules",
                detail: Some("Omit reconciliation when there is no prior draft.".into()),
                class: RejectionClass::Qualification,
            });
        }
        qualify_controls(response)?;
        if self.bundled && context.host_owned {
            isolated_controls(response)?;
        }
        Ok(())
    }

    fn probe_policy(&self, rules: &[Rule]) -> Result<Option<String>, &'static str> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if self.profile.is_some() && rules.iter().any(|rule| rule.predicate.needs_probe()) {
            return self.readiness.task_probe_policy(true).map(Some);
        }
        let _ = rules;
        Ok(None)
    }

    pub(crate) fn bundled_probes(&self) -> bool {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        return self.profile.is_some();
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        false
    }

    fn review_rules(
        &self,
        pin: ContractPin<'_>,
        input: Vec<u8>,
        deadline_ms: i64,
    ) -> Result<Evaluation, Rejection> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(profile) = &self.profile {
            if self.stopping.load(Ordering::Relaxed) {
                return Err("task_time_limit".into());
            }
            let timeout = match self.interactive_review {
                Some(timeout) => timeout,
                None => remaining(deadline_ms, 60)?,
            };
            return bundled::evaluate(profile, input, timeout);
        }
        let output = self
            .registry
            .evaluate(pin, EVALUATOR, input, remaining(deadline_ms, 20)?)?;
        Ok(serde_json::from_slice(&output).map_err(|_| "invalid_task_evaluation")?)
    }

    fn submit_qualified(
        store: &mut Store,
        lease: &Lease,
        source_sequence: i64,
        qualified: &Qualified,
    ) -> Result<(), Error> {
        let key = task_key(lease.session(), source_sequence);
        let conditions: Vec<_> = qualified
            .task
            .rules
            .iter()
            .enumerate()
            .filter(|(index, _)| !qualified.task.private_rules.contains(index))
            .map(|(_, rule)| &rule.condition)
            .collect();
        let mut brief = json!({
            "task": "Make the change the user requested now, with workspace tools. Reply when it is ready for verification.",
            "source_sequence": source_sequence,
            "conditions": conditions,
        });
        if qualified.host_owned {
            brief["qualification"] = json!({
                "owner": "host",
                "attempts": if qualified.host_retry.is_some() { 2 } else { 1 },
                "first_failure": qualified.host_retry,
            });
        }
        // Evaluator-only rules stay hidden, but the model must know they exist so an
        // empty list does not read as nothing to do.
        if !qualified.task.coverage.is_empty() {
            brief["requirements"] = json!(qualified
                .task
                .coverage
                .iter()
                .map(|item| &item.requirement)
                .collect::<Vec<_>>());
        }
        // The model authored these checks; retaining them never reveals reviewer inputs.
        let public = serde_json::to_value(&qualified.public_rules)?;
        if public.to_string().len() <= 12_000 {
            brief["public_checks"] = public;
        } else {
            brief["public_checks"] = json!(qualified
                .public_rules
                .iter()
                .map(|rule| &rule.condition)
                .collect::<Vec<_>>());
        }
        let private_checks = qualified.task.private_rules.len();
        if private_checks > 0 {
            brief["private_checks"] = private_checks.into();
        }
        let brief = serde_json::to_vec(&brief)?;
        let payload = serde_json::to_vec(&qualified.task)?;
        let request = Submission {
            actor: ACTOR,
            session: lease.session(),
            source: "rexy-task",
            idempotency_key: &key,
            kind: harness_store::GoalKind::new(CONTRACT),
            contract: ContractPin {
                id: CONTRACT,
                digest: &qualified.contract_digest,
            },
            payload: &payload,
        };
        store.submit_with_owner_brief(lease, &request, &brief, source_sequence, now_ms())?;
        Ok(())
    }

    /// Captures the baseline before authorizing any implementation edits and starts
    /// an isolated qualification job with no session/database access.
    fn start_background(
        &mut self,
        session: &str,
        source: i64,
        proposal_sequence: i64,
        previous: Option<&TaskQualification>,
        input: QualificationInput,
        deadline_ms: i64,
    ) -> Result<TaskDisposition, Rejection> {
        let lane = self.qualifications.prepare(session, source, previous, || {
            let names = if self.bundled && input.host_owned {
                input
                    .sources
                    .get(&source.to_string())
                    .and_then(serde_json::Value::as_str)
                    .map(admission::named_paths)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            collect::Baseline::capture(&self.workspace, &names, &|| {
                self.stopping.load(Ordering::Relaxed) || now_ms() >= deadline_ms
            })
        })?;
        let stop = Arc::new(AtomicBool::new(false));
        let engine = Self {
            registry: self.registry.clone(),
            workspace: self.workspace.clone(),
            readiness: self.readiness.clone(),
            bundled: self.bundled,
            strict: self.strict,
            host_owned: self.host_owned,
            interactive_review: self.interactive_review,
            stopping: stop.clone(),
            qualifications: qualification::Qualifications::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            profile: self.profile.clone(),
        };
        lane.start(proposal_sequence, stop, move |baseline| {
            engine.qualify_prepared(input, deadline_ms, Some(baseline))
        })
    }

    fn finish_tasks(
        &self,
        store: &mut Store,
        lease: &Lease,
        clock: &dyn Fn() -> i64,
        deadline_ms: i64,
        uncertain: bool,
    ) -> Result<bool, Error> {
        let session = lease.session();
        let source = store
            .latest_user_message(session)?
            .map(|(sequence, _)| sequence);
        let waiting = store
            .model_work_response(session, "waiting")?
            .map(|(sequence, _)| sequence);
        for id in store.session_goals(session)? {
            let Some(goal) = store.goal(id)?.filter(|goal| goal.contract_id == CONTRACT) else {
                continue;
            };
            if !matches!(
                goal.status,
                GoalStatus::Queued
                    | GoalStatus::Running
                    | GoalStatus::AwaitingVerification
                    | GoalStatus::Failed
            ) {
                continue;
            }
            let task: Task = serde_json::from_slice(&store.goal_request(id)?)?;
            let review = if source != Some(task.source_sequence) {
                Some("task_request_superseded")
            } else if uncertain || store.unsettled_turn_actions(session, task.source_sequence)? {
                Some("task_action_outcome_unknown")
            } else if !self.readiness.can_offer_commands()
                && task.rules.iter().any(|rule| rule.predicate.needs_probe())
            {
                Some("task_sandbox_unavailable")
            } else {
                None
            };
            if review.is_none() && waiting.is_some_and(|sequence| sequence > task.source_sequence) {
                continue;
            }
            if goal.status != GoalStatus::Failed {
                let Ok(timeout) = remaining(deadline_ms, 20) else {
                    return Ok(false);
                };
                let mut collector = collect::TaskCollector {
                    workspace: &self.workspace,
                    readiness: Some(&self.readiness),
                    review,
                    stopping: &self.stopping,
                    deadline_ms,
                };
                Coordinator::new(&self.registry, timeout).verify(
                    store,
                    lease,
                    id,
                    &mut collector,
                    clock,
                )?;
            }
            if review.is_none() && goal.attempt < MAX_ATTEMPTS {
                if self.stopping.load(Ordering::Relaxed) {
                    return Ok(false);
                }
                // A waiting user message replaces this task, so it gets the next turn.
                if store.worker_pause_requested(session)? || store.user_message_pending(session)? {
                    continue;
                }
                repair(store, lease, id, goal.attempt, clock())?;
            }
        }
        Ok(true)
    }
}

/// Decodes each draft independently so an invalid field identifies its rule position.
fn decode_rules(
    proposal: &serde_json::Value,
    source: i64,
    bundled: bool,
) -> Result<Vec<Rule>, Rejection> {
    let value = if bundled {
        admission::with_defaults(proposal, source)
    } else {
        proposal.clone()
    };
    let drafts = value.as_array().ok_or_else(|| Rejection {
        class: RejectionClass::Structural,
        code: "invalid_task_rules",
        detail: Some("rules must be an array of rule drafts.".into()),
    })?;
    if drafts.is_empty() || drafts.len() > MAX_RULES {
        return Err(rule_count_rejection(drafts.len()));
    }
    drafts
        .iter()
        .enumerate()
        .map(|(index, draft)| {
            let decoded = if bundled {
                serde_json::from_value::<admission::RuleDraft>(draft.clone()).map(Rule::from)
            } else {
                serde_json::from_value::<Rule>(draft.clone())
            };
            decoded.map_err(|error| Rejection {
                class: RejectionClass::Structural,
                code: rule_format_diagnostic(&error),
                detail: Some(format!(
                    "rules[{index}]: {}",
                    error.to_string().chars().take(480).collect::<String>()
                )),
            })
        })
        .collect()
}

fn rule_format_diagnostic(error: &serde_json::Error) -> &'static str {
    match error.to_string().as_str() {
        "missing field `argv`" => "task_rule_missing_argv",
        "missing field `directory`" => "task_rule_missing_directory",
        "missing field `exit_code`" => "task_rule_missing_exit_code",
        "missing field `stdout`" => "task_rule_missing_stdout",
        "missing field `stdout_patterns`" => "task_rule_missing_stdout_patterns",
        "missing field `baseline`" => "task_rule_missing_baseline",
        _ => "invalid_task_rules",
    }
}

fn rule_count_rejection(count: usize) -> Rejection {
    Rejection {
        class: RejectionClass::Structural,
        code: "task_rule_count",
        detail: Some(format!(
            "Provide between one and {MAX_RULES} rules; got {count}."
        )),
    }
}

/// Explains the first invalid pattern using its exact position and the bounded engine.
fn pattern_diagnostic(rule_index: usize, patterns: &[String]) -> Option<String> {
    let path = format!("rules[{rule_index}].predicate.stdout_patterns");
    if patterns.is_empty() || patterns.len() > MAX_FRAGMENTS {
        return Some(format!("{path}: cli_matches requires one to {MAX_FRAGMENTS} non-empty, valid regular expressions; got {}. an empty array is not a check.", patterns.len()));
    }
    if patterns.iter().map(String::len).sum::<usize>() > MAX_VALUE {
        return Some(format!(
            "{path}: the combined pattern text exceeds {MAX_VALUE} bytes."
        ));
    }
    for (index, pattern) in patterns.iter().enumerate() {
        if pattern.is_empty() {
            return Some(format!("{path}[{index}]: an empty pattern is not a check."));
        }
        if let Err(error) = compile_output_pattern(pattern) {
            let diagnostic: String = error.to_string().chars().take(640).collect();
            return Some(format!("{path}[{index}]: {diagnostic}"));
        }
    }
    None
}

impl Finalizer for Tasks {
    fn enabled_for(&self, store: &Store, session: &str) -> bool {
        // A goal admitted while verification was requested keeps its finalizer,
        // so switching the preference off cannot strand that goal.
        crate::mode::writable(store, session)
            && (!self.host_owned
                || crate::mode::verification_requested(store, session)
                || store
                    .runnable_goals(session)
                    .is_ok_and(|goals| !goals.is_empty()))
    }

    fn task_rules_available(&self) -> bool {
        !self.host_owned
    }

    fn host_owned_verification(&self) -> bool {
        self.host_owned
    }

    fn start_work_qualification(
        &mut self,
        store: &Store,
        lease: &Lease,
        request: &Request,
        proposal: &TurnProposal,
        output_sequence: i64,
        deadline_ms: i64,
    ) -> Result<Option<Result<TaskDisposition, Rejection>>, Error> {
        if !self.host_owned
            || !crate::mode::writable(store, lease.session())
            || !potential_mutation(proposal, self.workspace.path())
        {
            return Ok(None);
        }
        let Some((source, message)) = store.latest_user_message(lease.session())? else {
            return Ok(None);
        };
        if store
            .goal_for_key(ACTOR, &task_key(lease.session(), source))?
            .is_some()
            || store
                .task_admission_decision(lease.session(), source)?
                .is_some()
            || store
                .latest_task_qualification(lease.session(), source)?
                .is_some()
        {
            return Ok(None);
        }
        let sources = admission::sources(source, &message, &request.messages);
        let conversation = admission::conversation(source, &request.messages, &sources);
        // Only successful saved reads before the first potential write are evidence.
        // Do not pass the worker's plans or arbitrary tool output to the reviewer.
        let references = request
            .messages
            .iter()
            .rev()
            .filter(|message| message.sequence > source && !message.truncated)
            .filter_map(|message| {
                let page = store
                    .tool_result_page(
                        lease.session(),
                        "session.tool_result",
                        message.sequence,
                        0,
                        4096,
                    )
                    .ok()
                    .flatten()?;
                if page.state != "succeeded"
                    || !matches!(page.tool.as_str(), "workspace.read" | "web.fetch")
                {
                    return None;
                }
                let value: serde_json::Value = serde_json::from_slice(&page.bytes).ok()?;
                Some(json!({"sequence":message.sequence,"tool":page.tool,
                    "text":value["text"].as_str()?,
                    "truncated":value["truncated"] == true || !value["next"].is_null()}))
            })
            .take(4)
            .collect();
        // This is the actual saved work response, not a new model request.
        // Interpretations assist the reviewer but do not authorize scope.
        let intent = work_intent(store, lease.session(), source, output_sequence)?;
        let input = QualificationInput {
            source_sequence: source,
            host_owned: true,
            proposed: Vec::new(),
            sources,
            references,
            prior_draft: None,
            profile: intent.as_ref().map(|intent| intent.profile),
            intent,
            coverage: Vec::new(),
            conversation: Some(conversation),
            verification_environment: Some(
                self.readiness.host_status(false)["verification"].clone(),
            ),
        };
        Ok(Some(self.start_background(
            lease.session(),
            source,
            output_sequence,
            None,
            input,
            deadline_ms,
        )))
    }

    fn task_rule_schema(&self) -> Option<serde_json::Value> {
        (!self.host_owned).then(|| admission::schema(self.bundled))
    }

    fn unverified_after_rejections(&self) -> Option<i64> {
        (!self.strict).then_some(UNVERIFIED_AFTER_REJECTIONS)
    }

    fn start_task_qualification(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        proposal: &TaskProposal<'_>,
        proposal_sequence: i64,
        deadline_ms: i64,
    ) -> Result<Result<TaskDisposition, Rejection>, Error> {
        if !crate::mode::writable(store, lease.session()) {
            return Ok(Err("task_mode_requires_work".into()));
        }
        let source = proposal.source_sequence;
        let key = task_key(lease.session(), source);
        if let Some(id) = store.goal_for_key(ACTOR, &key)? {
            return Ok(if store.goal_brief_delivered(id)? {
                Err(TASK_ALREADY_ACCEPTED.into())
            } else {
                Ok(TaskDisposition::Admitted)
            });
        }
        if store
            .task_admission_decision(lease.session(), source)?
            .is_some()
        {
            return Ok(Err("task_already_unverified".into()));
        }
        let input = match self.prepare_qualification(store, lease, proposal)? {
            Ok(input) => input,
            Err(rejection) => return Ok(Err(rejection)),
        };
        let previous = store.latest_task_qualification(lease.session(), source)?;
        if previous.is_some() && (self.strict || !self.bundled) {
            return Ok(Err(lost_baseline()));
        }
        let probes = input
            .proposed
            .iter()
            .any(|rule| rule.predicate.needs_probe());
        if self.bundled && !self.strict && (probes || previous.is_some()) {
            return Ok(self.start_background(
                lease.session(),
                source,
                proposal_sequence,
                previous.as_ref(),
                input,
                deadline_ms,
            ));
        }

        // Strict and inexpensive file-only qualification retain the synchronous gate.
        let mut baseline = if probes && self.bundled {
            match collect::Baseline::capture(&self.workspace, &[], &|| {
                self.stopping.load(Ordering::Relaxed) || now_ms() >= deadline_ms
            }) {
                Ok(baseline) => Some(baseline),
                Err(code) => return Ok(Err(code.into())),
            }
        } else {
            None
        };
        let qualified = match self.qualify_prepared(input, deadline_ms, baseline.as_mut()) {
            Ok(qualified) => qualified,
            Err(rejection) => return Ok(Err(rejection)),
        };
        Self::submit_qualified(store, lease, source, &qualified)?;
        Ok(Ok(TaskDisposition::Admitted))
    }

    fn poll_task_qualification(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        pending: &TaskQualification,
        wait: bool,
        deadline_ms: i64,
    ) -> Result<Option<Result<(), Rejection>>, Error> {
        let decision = self.qualifications.poll(
            lease.session(),
            pending,
            wait,
            deadline_ms,
            &self.stopping,
            || {
                Ok(store.worker_pause_requested(lease.session())?
                    || store.user_message_pending(lease.session())?)
            },
        )?;
        let Some(decision) = decision else {
            return Ok(None);
        };
        match decision {
            Ok(qualified) => {
                Self::submit_qualified(store, lease, pending.source_sequence, &qualified)?;
                self.qualifications.release(lease.session());
                Ok(Some(Ok(())))
            }
            Err(rejection) => Ok(Some(Err(rejection))),
        }
    }

    fn allow_turn_tool(
        &self,
        store: &Store,
        session: &str,
        proposal: &TurnProposal,
    ) -> Result<bool, Error> {
        let writes = if self.host_owned {
            potential_mutation(proposal, self.workspace.path())
        } else {
            match proposal.name.as_str() {
                "workspace.edit" | "workspace.replace" | "workspace.apply_patch" => {
                    proposal.arguments["preview"] != true
                }
                "external.replace" => true,
                "workspace.command" => proposal
                    .arguments
                    .get("outputs")
                    .is_some_and(|outputs| !outputs.as_array().is_some_and(Vec::is_empty)),
                _ => false,
            }
        };
        if !writes {
            return Ok(true);
        }
        let Some((sequence, _)) = store.latest_user_message(session)? else {
            return Ok(false);
        };
        let Some(id) = store.goal_for_key(ACTOR, &task_key(session, sequence))? else {
            // When the checks could not be qualified, the request proceeds as unverified
            // work instead of blocking every change. The rejection events record why.
            return Ok(!self.strict
                && (store.task_admission_decision(session, sequence)?.is_some()
                    || store
                        .latest_task_qualification(session, sequence)?
                        .is_some()));
        };
        Ok(store
            .goal(id)?
            .is_some_and(|goal| matches!(goal.status, GoalStatus::Queued | GoalStatus::Running)))
    }

    fn finish(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        clock: &dyn Fn() -> i64,
        deadline_ms: i64,
    ) -> Result<bool, Error> {
        let result = self.finish_tasks(store, lease, clock, deadline_ms, false);
        self.qualifications.release(lease.session());
        result
    }

    fn review_uncertain(&mut self, store: &mut Store, lease: &Lease) -> Result<(), Error> {
        self.finish_tasks(store, lease, &now_ms, now_ms() + 1000, true)?;
        Ok(())
    }
}

/// Conservative so a live command cannot change the baseline before it is captured.
/// This is a verification trigger, not a command authorization decision.
fn potential_mutation(proposal: &TurnProposal, workspace: &Path) -> bool {
    match proposal.name.as_str() {
        "workspace.edit" | "workspace.replace" | "workspace.apply_patch" | "external.replace" => {
            true
        }
        "workspace.command" => {
            if proposal.arguments["verification"] == true && proposal.arguments["preview"] != true {
                return false;
            }
            if proposal.arguments["outputs"]
                .as_array()
                .is_some_and(|outputs| !outputs.is_empty())
            {
                return true;
            }
            // Known direct inventory commands do not start an acceptance plan.
            // Opaque, wrapped, named-check and other commands remain conservative.
            let Some(argv) = proposal.arguments["argv"].as_array().and_then(|argv| {
                argv.iter()
                    .map(|word| word.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            }) else {
                return true;
            };
            let simple = rexy_server::permissions::scan::Simple {
                argv,
                redirects: Vec::new(),
            };
            let place = rexy_server::permissions::risk::Place {
                workspace,
                directory: workspace,
            };
            !(rexy_server::permissions::risk::read_only(&simple)
                && rexy_server::permissions::risk::concern(&simple, place, false).is_none())
        }
        _ => false,
    }
}

/// The triggering response or the latest handled work response can supply intent.
/// A previous user's interpretation is not carried across a new request.
fn work_intent(
    store: &Store,
    session: &str,
    source: i64,
    output: i64,
) -> Result<Option<WorkIntent>, Error> {
    let response: Response = serde_json::from_slice(&store.event_payload(session, output)?)?;
    if let Content::Work { progress, .. } = response.content {
        if let Some(intent) = progress.intent {
            return Ok(Some(intent.bounded()));
        }
    }
    let Some(bytes) = store.model_work_intent(session, source)? else {
        return Ok(None);
    };
    let response: Response = serde_json::from_slice(&bytes)?;
    Ok(match response.content {
        Content::Work { progress, .. } => progress.intent.map(WorkIntent::bounded),
        _ => None,
    })
}

struct QualificationInput {
    source_sequence: i64,
    host_owned: bool,
    proposed: Vec<Rule>,
    sources: serde_json::Map<String, serde_json::Value>,
    references: Vec<serde_json::Value>,
    prior_draft: Option<PriorDraft>,
    profile: Option<TaskProfile>,
    intent: Option<WorkIntent>,
    coverage: Vec<CoverageItem>,
    conversation: Option<Vec<serde_json::Value>>,
    verification_environment: Option<serde_json::Value>,
}

fn lost_baseline() -> Rejection {
    Rejection {
        code: "task_baseline_lost",
        class: RejectionClass::Qualification,
        detail: Some("The original pre-change baseline is no longer available. Rexy cannot qualify this request against the modified workspace. Continue without an independent verdict; a new request can establish a new baseline.".into()),
    }
}

struct PreparedProposal {
    proposed: Vec<Rule>,
    sources: serde_json::Map<String, serde_json::Value>,
    references: Vec<serde_json::Value>,
    prior_draft: Option<PriorDraft>,
}

/// A saved, unapproved proposal. Its descriptions and references are context, not authority.
#[derive(Serialize)]
struct PriorDraft {
    sequence: i64,
    coverage: Vec<CoverageItem>,
    rules: Option<serde_json::Value>,
    rules_omitted: bool,
    rejection: serde_json::Value,
}

fn prior_proposal(
    store: &Store,
    session: &str,
    source: i64,
) -> Result<Option<PriorDraft>, Rejection> {
    let Some(saved) = store
        .pending_task_draft(session, source)
        .map_err(|_| "task_draft_unavailable")?
    else {
        return Ok(None);
    };
    let response: Response =
        serde_json::from_slice(&saved.response).map_err(|_| "task_draft_unavailable")?;
    let Content::TaskRequest {
        rules, coverage, ..
    } = response.content
    else {
        return Err("task_draft_unavailable".into());
    };
    let rules_omitted = saved.response.len() > 12_000;
    let rejection =
        serde_json::from_slice(&saved.rejection).map_err(|_| "task_draft_unavailable")?;
    Ok(Some(PriorDraft {
        sequence: saved.sequence,
        coverage,
        rules: (!rules_omitted).then_some(rules),
        rules_omitted,
        rejection,
    }))
}

struct ReviewContext<'a> {
    baseline_files: Option<serde_json::Value>,
    host_owned: bool,
    conversation: Option<&'a [serde_json::Value]>,
    profile: Option<TaskProfile>,
    intent: Option<&'a WorkIntent>,
    coverage: &'a [CoverageItem],
    references: &'a [serde_json::Value],
    prior_draft: Option<&'a PriorDraft>,
    verification_environment: Option<&'a serde_json::Value>,
    baseline_observations: &'a [serde_json::Value],
    baseline_revision: Option<&'a str>,
    host_retry: Option<&'a serde_json::Value>,
}

impl ReviewContext<'_> {
    fn encode(
        &self,
        sequence: i64,
        sources: &serde_json::Map<String, serde_json::Value>,
        proposed: &[Rule],
        bundled: bool,
    ) -> Result<Vec<u8>, Rejection> {
        let mut request = self.input(sequence, sources, proposed, bundled);
        let mut input = serde_json::to_vec(&request).map_err(|_| "invalid_task_rules")?;
        // A malformed draft can itself exceed the review budget. Preserve
        // the diagnostic, original mapping and baseline before the draft text.
        if input.len() > MAX_REVIEW_BYTES && self.host_retry.is_some() {
            let retry = request["host_retry"]
                .as_object_mut()
                .ok_or("invalid_task_rules")?;
            retry.remove("rules");
            retry.insert("rules_omitted".into(), json!(true));
            input = serde_json::to_vec(&request).map_err(|_| "invalid_task_rules")?;
        }
        // Optional evidence must never displace a required source or coverage item.
        if input.len() > MAX_REVIEW_BYTES && self.baseline_files.is_some() {
            request
                .as_object_mut()
                .ok_or("invalid_task_rules")?
                .remove("baseline_files");
            input = serde_json::to_vec(&request).map_err(|_| "invalid_task_rules")?;
        }
        Ok(input)
    }

    fn input(
        &self,
        sequence: i64,
        sources: &serde_json::Map<String, serde_json::Value>,
        proposed: &[Rule],
        bundled: bool,
    ) -> serde_json::Value {
        let mut input = json!({
            "schema": 1,
            "source_sequence": sequence,
            "sources": sources,
            "proposed": proposed,
        });
        if bundled {
            input["task_rule_schema"] = admission::schema(true);
            input["host_owned"] = json!(self.host_owned);
            input["conversation"] = json!(self.conversation.unwrap_or_default());
            if let Some(profile) = self.profile {
                input["task_profile"] = json!(profile);
            }
            if let Some(intent) = self.intent {
                input["work_intent"] = json!(intent);
            }
            if let Some(environment) = self.verification_environment {
                input["verification_environment"] = environment.clone();
            }
            input["baseline_observations"] = json!(self.baseline_observations);
            if let Some(revision) = self.baseline_revision {
                input["baseline_revision"] = json!(revision);
            }
            if let Some(previous) = self.prior_draft {
                input["prior_draft"] = json!(previous);
            }
            if let Some(retry) = self.host_retry {
                input["host_retry"] = retry.clone();
            }
            if self.host_owned {
                input["reference_context"] = json!(self.references);
                input["probe_guidance"] = json!(format!(
                    "Keep each inline probe well below the {MAX_RULE_ARG_BYTES}-byte argv limit. Aim for half the limit. Separate independent observations, such as computing results and checking the interpretation, into different rules. Map every requirement and update the controls for all rules. Confirm the types returned by existing APIs before parsing their output. An uncaught TypeError in a probe is ambiguous."
                ));
                if let Some(files) = &self.baseline_files {
                    input["baseline_files"] = files.clone();
                    input["baseline_files"]["scope"] = json!("SHA-256 of exact pre-change bytes for named files at baseline_revision. Only staged files are in scope. These hashes do not establish the final state. For requested preservation, a cli rule with baseline passes can print the file's SHA-256 with python3 -I -c and hashlib and compare exact stdout including the newline. Check requested results independently against the data.");
                }
            }
            if !self.coverage.is_empty() {
                input["coverage"] = json!(self.coverage);
                input["reference_context"] = json!(self.references);
            }
        }
        input
    }

    fn validate_coverage(
        &self,
        response: &Evaluation,
        sources: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), Rejection> {
        if self.host_owned {
            if self.coverage.is_empty() {
                admission::validate_coverage(&response.coverage, response.rules.len())?;
            } else {
                admission::reviewed_coverage(
                    self.coverage,
                    &response.coverage,
                    response.rules.len(),
                )?;
            }
            for item in &response.coverage {
                let user = sources
                    .get(&item.reference_sequence.to_string())
                    .and_then(|value| value.as_str().or_else(|| value["excerpt"].as_str()));
                let reference = self
                    .references
                    .iter()
                    .find(|value| value["sequence"] == item.reference_sequence)
                    .and_then(|value| value["text"].as_str());
                if !user.is_some_and(|text| {
                    item.excerpt
                        .as_ref()
                        .is_none_or(|excerpt| text.contains(excerpt))
                }) && !reference.is_some_and(|text| {
                    item.excerpt
                        .as_ref()
                        .is_some_and(|excerpt| text.contains(excerpt))
                }) {
                    return Err("task_coverage_source_unavailable".into());
                }
            }
        } else if !self.coverage.is_empty() {
            admission::reviewed_coverage(self.coverage, &response.coverage, response.rules.len())?;
        }
        Ok(())
    }
}

fn repairable_review(code: &str) -> bool {
    matches!(
        code,
        "task_review_invalid_rules"
            | "task_rule_controls_failed"
            | "task_review_probe_invalid"
            | "task_review_probe_unavailable"
            | "task_change_unchecked"
    )
}

/// An inline check can crash on a valid return value before it tests anything.
/// Ask the planner to disambiguate this failure before admitting private rules.
/// Never put program output in the review request.
fn check_probe_errors(rules: &[Rule], measured: &[collect::Measured]) -> Result<(), Rejection> {
    let mut ambiguous = Vec::new();
    for (index, (rule, result)) in rules.iter().zip(measured).enumerate() {
        if rule.baseline != Some(Baseline::Fails)
            || !matches!(
                rule.predicate,
                Predicate::Cli { exit_code: 0, .. } | Predicate::CliMatches { exit_code: 0, .. }
            )
        {
            continue;
        }
        let stderr = match result.value {
            Value::Process { exit_code: 1, .. } => result.diagnostic.as_str(),
            Value::Matches { exit_code: 1, .. } => result
                .diagnostic
                .split_once("\nstderr: ")
                .map_or("", |(_, tail)| tail),
            _ => continue,
        };
        if stderr.contains("File \"<string>\", line ")
            && stderr
                .lines()
                .last()
                .is_some_and(|s| s.starts_with("TypeError:"))
        {
            ambiguous.push(index);
        }
    }
    if ambiguous.is_empty() {
        return Ok(());
    }
    Err(Rejection {
        class: RejectionClass::Qualification,
        code: "task_review_probe_invalid",
        detail: Some(format!("Inline checks at indices {ambiguous:?} raised TypeError on the baseline. Verify the API types and the probe's own conversions. If the exception is the requested defect, test it explicitly. Keep all required assertions.")),
    })
}

/// Diagnostics can contain a private pattern or other reviewer-only data.
fn public_review_error(mut error: Rejection) -> Rejection {
    if matches!(
        error.code,
        "task_review_invalid_rules" | "task_review_probe_invalid"
    ) {
        error.detail = None;
    }
    error
}

struct Qualified {
    public_rules: Vec<Rule>,
    host_owned: bool,
    host_retry: Option<&'static str>,
    task: Task,
    contract_digest: String,
}

/// Reports whether a rule's result before the change matches its baseline.
fn holds_baseline(rule: &Rule, now: &collect::Measured) -> bool {
    rule.baseline.is_none_or(|baseline| {
        let passes_now = rule.predicate.expected() == now.value;
        passes_now == (baseline == Baseline::Passes)
    })
}

/// Rejects proposed rules whose result before the change contradicts their
/// baseline, showing the model what each one observed.
fn proposed_baseline(rules: &[Rule], measured: &[collect::Measured]) -> Result<(), Rejection> {
    let mismatches: Vec<_> = rules
        .iter()
        .zip(measured)
        .filter(|(rule, now)| !holds_baseline(rule, now))
        .filter_map(|(rule, now)| {
            rule.baseline
                .map(|baseline| report::baseline_mismatch(rule, baseline, now))
        })
        .collect();
    if mismatches.is_empty() {
        Ok(())
    } else {
        Err(Rejection {
            class: RejectionClass::Qualification,
            code: "task_baseline_mismatch",
            detail: Some(mismatches.join("\n")),
        })
    }
}

/// Requires a rule that fails before the change, so verification can show it.
fn shows_change(rules: &[Rule]) -> Result<(), Rejection> {
    if rules
        .iter()
        .any(|rule| rule.baseline == Some(Baseline::Fails))
    {
        Ok(())
    } else {
        Err("task_change_unchecked".into())
    }
}

/// Removes private rules that disagree with their baseline and renumbers the
/// remaining private positions. `measured` follows `task.private_rules` order.
fn drop_private_mismatches(task: &mut Task, measured: &[collect::Measured]) {
    let dropped: Vec<usize> = task
        .private_rules
        .iter()
        .zip(measured)
        .filter(|(index, now)| {
            task.rules
                .get(**index)
                .is_some_and(|rule| !holds_baseline(rule, now))
        })
        .map(|(index, _)| *index)
        .collect();
    if dropped.is_empty() {
        return;
    }
    let private = std::mem::take(&mut task.private_rules);
    let mut rules = Vec::with_capacity(task.rules.len());
    for (index, rule) in std::mem::take(&mut task.rules).into_iter().enumerate() {
        if dropped.contains(&index) {
            continue;
        }
        if private.contains(&index) {
            task.private_rules.push(rules.len());
        }
        rules.push(rule);
    }
    task.rules = rules;
}

/// Positions of reviewer rules that probe something the worker did not
/// propose. A reviewer's refinement of a proposed probe, such as patterns in
/// place of exact stdout, reveals no new input, so it stays visible and the
/// worker can repair against it.
fn private_rules(proposed: &[Rule], accepted: &[Rule]) -> Vec<usize> {
    accepted
        .iter()
        .enumerate()
        .filter_map(|(index, rule)| {
            (!proposed
                .iter()
                .any(|original| probe(&original.predicate) == probe(&rule.predicate)))
            .then_some(index)
        })
        .collect()
}

/// What a rule runs or reads, without what it expects.
#[derive(PartialEq)]
enum Probe<'a> {
    File(&'a str),
    Command {
        argv: &'a [String],
        directory: &'a str,
        build: &'a [String],
        stdin: Option<&'a str>,
    },
}

fn probe(predicate: &Predicate) -> Probe<'_> {
    match predicate {
        Predicate::FileText { path, .. } | Predicate::FileContains { path, .. } => {
            Probe::File(path)
        }
        Predicate::Cli {
            argv,
            directory,
            build,
            stdin,
            ..
        }
        | Predicate::CliStatus {
            argv,
            directory,
            build,
            stdin,
            ..
        }
        | Predicate::CliMatches {
            argv,
            directory,
            build,
            stdin,
            ..
        } => Probe::Command {
            argv,
            directory,
            build,
            stdin: stdin.as_deref(),
        },
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evaluation {
    accepted: bool,
    #[serde(default)]
    rules: Vec<Rule>,
    #[serde(default)]
    passing: Vec<Value>,
    #[serde(default)]
    counterexamples: Vec<Vec<Value>>,
    #[serde(default)]
    coverage: Vec<CoverageItem>,
    #[serde(default)]
    reconciliation: Vec<admission::Reconciliation>,
}

impl Evaluation {
    /// Return the rejected draft to its author, without the synthetic samples.
    fn private_retry(&self, error: &Rejection) -> serde_json::Value {
        json!({
            "code": error.code,
            "detail": error.detail,
            "rules": self.rules,
            "coverage": self.coverage,
        })
    }
}

/// Checks the reviewer's synthetic controls. A failure names the first rule
/// and control at fault, but no values, since the reviewer's rules can be private.
fn qualify_controls(evaluation: &Evaluation) -> Result<(), Rejection> {
    let failed = |detail: String| Rejection {
        class: RejectionClass::Qualification,
        code: "task_rule_controls_failed",
        detail: Some(detail),
    };
    let kind = |index: usize| {
        evaluation
            .rules
            .get(index)
            .map_or("unknown", |rule| predicate_kind(&rule.predicate))
    };
    let expected: Vec<_> = evaluation
        .rules
        .iter()
        .map(|rule| rule.predicate.expected())
        .collect();
    let pair = |index: usize, observed: &Value| {
        Measurements {
            expected: vec![expected[index].clone()],
            observed: vec![observed.clone()],
        }
        .matches()
    };
    let complete = |sample: &[Value]| sample.len() == expected.len();
    if !complete(&evaluation.passing) {
        return Err(failed(format!(
            "The passing array has {} values for {} rules.",
            evaluation.passing.len(),
            expected.len()
        )));
    }
    for (index, observed) in evaluation.passing.iter().enumerate() {
        match pair(index, observed) {
            Some(true) => {}
            Some(false) => {
                return Err(failed(format!(
                    "The passing value for rule {} ({}) does not satisfy it.",
                    index + 1,
                    kind(index)
                )))
            }
            None => {
                return Err(failed(format!(
                    "The passing value for rule {} ({}) has the wrong kind.",
                    index + 1,
                    kind(index)
                )))
            }
        }
    }
    if evaluation.counterexamples.is_empty() || evaluation.counterexamples.len() > MAX_RULES {
        return Err(failed(format!(
            "Give between 1 and {MAX_RULES} counterexamples."
        )));
    }
    for (number, sample) in evaluation.counterexamples.iter().enumerate() {
        if !complete(sample) {
            return Err(failed(format!(
                "Counterexample {} has {} values for {} rules.",
                number + 1,
                sample.len(),
                expected.len()
            )));
        }
        if let Some(index) = (0..sample.len()).find(|index| pair(*index, &sample[*index]).is_none())
        {
            return Err(failed(format!(
                "Counterexample {} gives rule {} ({}) a value of the wrong kind.",
                number + 1,
                index + 1,
                kind(index)
            )));
        }
        if (0..sample.len()).all(|index| pair(index, &sample[index]) == Some(true)) {
            return Err(failed(format!(
                "Counterexample {} satisfies every rule.",
                number + 1
            )));
        }
    }
    if let Some(index) = (0..expected.len()).find(|index| {
        !evaluation
            .counterexamples
            .iter()
            .any(|sample| pair(*index, &sample[*index]) == Some(false))
    }) {
        return Err(failed(format!(
            "No counterexample fails rule {} ({}).",
            index + 1,
            kind(index)
        )));
    }
    Ok(())
}

/// After shape and type validation, require a witness for each rule in isolation.
/// An unrelated failure must not mask a passing result at the challenged position.
fn isolated_controls(evaluation: &Evaluation) -> Result<(), Rejection> {
    for (index, passing) in evaluation.passing.iter().enumerate() {
        let isolated = evaluation.counterexamples.iter().any(|sample| {
            sample.len() == evaluation.passing.len()
                && sample[..index] == evaluation.passing[..index]
                && sample[index + 1..] == evaluation.passing[index + 1..]
                && challenges_value(passing, &sample[index])
        });
        if !isolated {
            return Err(Rejection {
                class: RejectionClass::Qualification,
                code: "task_rule_controls_failed",
                detail: Some(format!(
                    "Change only rule {} in a counterexample. For cli and cli_matches, keep the expected exit code and change the checked output. A failed build cannot demonstrate the rule.",
                    index + 1
                )),
            });
        }
    }
    Ok(())
}

fn challenges_value(passing: &Value, sample: &Value) -> bool {
    match (passing, sample) {
        (Value::Process { exit_code: a, .. }, Value::Process { exit_code: b, .. })
        | (Value::Matches { exit_code: a, .. }, Value::Matches { exit_code: b, .. }) => {
            a == b && passing != sample
        }
        (_, Value::BuildFailed { .. }) => false,
        _ => passing != sample,
    }
}

fn predicate_kind(predicate: &Predicate) -> &'static str {
    match predicate {
        Predicate::FileText { .. } => "file_text",
        Predicate::Cli { .. } => "cli",
        Predicate::FileContains { .. } => "file_contains",
        Predicate::CliStatus { .. } => "cli_status",
        Predicate::CliMatches { .. } => "cli_matches",
    }
}

fn saved_source(
    store: &Store,
    session: &str,
    request: i64,
    sequence: i64,
) -> Result<serde_json::Value, &'static str> {
    if sequence <= request {
        return Err("task_rule_source_unavailable");
    }
    let source = store
        .tool_result_page(session, "session.tool_result", sequence, 0, 4096)
        .map_err(|_| "task_rule_source_unavailable")?
        .filter(|page| page.tool == "workspace.read" && page.state == "succeeded")
        .ok_or("task_rule_source_unavailable")?;
    let end = source.bytes.len();
    Ok(json!({
        "excerpt": String::from_utf8_lossy(&source.bytes),
        "truncated": usize::try_from(source.size).is_ok_and(|size| end < size),
    }))
}

/// Requires every `file_contains` fragment in the reviewer's rules to occur in
/// its rule's source.
///
/// A fragment for code that nobody has written yet fails correct changes and
/// cannot be repaired, because reviewer rules stay hidden from the model.
fn fragments_sourced(
    rules: &[Rule],
    sources: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), &'static str> {
    for rule in rules {
        let Predicate::FileContains { fragments, .. } = &rule.predicate else {
            continue;
        };
        let source =
            source_text(sources, rule.source_sequence).ok_or("task_rule_source_unavailable")?;
        if !fragments.iter().all(|fragment| occurs(source, fragment)) {
            return Err("task_fragment_unsourced");
        }
    }
    Ok(())
}

/// Keeps the worker's fragments that occur in their rule's source.
///
/// Models over-specify with predicted code, so admission narrows a
/// `file_contains` rule to its sourced fragments and drops a rule left empty.
/// The proposal fails only when no rule remains.
fn keep_sourced(
    rules: Vec<Rule>,
    sources: &serde_json::Map<String, serde_json::Value>,
) -> Result<Vec<Rule>, &'static str> {
    let mut kept = Vec::with_capacity(rules.len());
    for mut rule in rules {
        if let Predicate::FileContains { fragments, .. } = &mut rule.predicate {
            let source =
                source_text(sources, rule.source_sequence).ok_or("task_rule_source_unavailable")?;
            fragments.retain(|fragment| occurs(source, fragment));
            if fragments.is_empty() {
                continue;
            }
            rule.condition = admission::caption(&rule.predicate);
        }
        kept.push(rule);
    }
    if kept.is_empty() {
        return Err("task_fragment_unsourced");
    }
    Ok(kept)
}

fn source_text(
    sources: &serde_json::Map<String, serde_json::Value>,
    sequence: i64,
) -> Option<&str> {
    let source = sources.get(&sequence.to_string())?;
    source.as_str().or_else(|| source["excerpt"].as_str())
}

/// A read source holds JSON text, so a fragment may also match in escaped form.
fn occurs(source: &str, fragment: &str) -> bool {
    source.contains(fragment)
        || serde_json::to_string(fragment)
            .is_ok_and(|quoted| source.contains(&quoted[1..quoted.len() - 1]))
}

/// Reviewer diagnostics must not disclose private predicates to the work model.
#[cfg(test)]
fn validate_rules(
    rules: &[Rule],
    sandbox: bool,
    legacy_description: bool,
) -> Result<(), &'static str> {
    validate_rules_detailed(rules, sandbox, legacy_description).map_err(|rejection| rejection.code)
}

/// Validates public draft fields without running a probe, returning the first exact error.
fn validate_rules_detailed(
    rules: &[Rule],
    sandbox: bool,
    legacy_description: bool,
) -> Result<(), Rejection> {
    if rules.is_empty() || rules.len() > MAX_RULES {
        return Err(rule_count_rejection(rules.len()));
    }
    for (index, rule) in rules.iter().enumerate() {
        if legacy_description && !admission::valid_legacy_description(rule) {
            return Err(Rejection {
                class: RejectionClass::Structural,
                code: "task_condition_invalid",
                detail: Some(format!(
                    "rules[{index}].condition: provide a nonblank bounded description."
                )),
            });
        }
        if !sandbox
            && matches!(
                rule.predicate,
                Predicate::Cli { .. } | Predicate::CliStatus { .. } | Predicate::CliMatches { .. }
            )
        {
            return Err(Rejection {
                class: RejectionClass::Qualification,
                code: "task_sandbox_unavailable",
                detail: Some(format!("rules[{index}].predicate: CLI checks require the independent verification sandbox.")),
            });
        }
        if let Some(detail) = predicate_diagnostic(index, &rule.predicate) {
            return Err(Rejection {
                class: RejectionClass::Structural,
                code: "invalid_task_predicate",
                detail: Some(detail),
            });
        }
    }
    Ok(())
}

fn predicate_diagnostic(index: usize, predicate: &Predicate) -> Option<String> {
    let path = format!("rules[{index}].predicate");
    match predicate {
        Predicate::FileText {
            path: file,
            expected,
        } => file_diagnostic(&path, file)
            .or_else(|| size_diagnostic(&format!("{path}.expected"), expected)),
        Predicate::FileContains {
            path: file,
            fragments,
        } => file_diagnostic(&path, file).or_else(|| fragment_diagnostic(&path, fragments)),
        Predicate::Cli {
            argv,
            directory,
            build,
            exit_code,
            stdout,
            stderr,
            stdin,
        } => command_diagnostic(&path, argv, directory, build, *exit_code, stdin.as_deref())
            .or_else(|| size_diagnostic(&format!("{path}.stdout"), stdout))
            .or_else(|| {
                stderr
                    .as_ref()
                    .and_then(|text| size_diagnostic(&format!("{path}.stderr"), text))
            }),
        Predicate::CliStatus {
            argv,
            directory,
            build,
            exit_code,
            stdin,
        } => command_diagnostic(&path, argv, directory, build, *exit_code, stdin.as_deref()),
        Predicate::CliMatches {
            argv,
            directory,
            build,
            exit_code,
            stdout_patterns,
            stdin,
        } => command_diagnostic(&path, argv, directory, build, *exit_code, stdin.as_deref())
            .or_else(|| pattern_diagnostic(index, stdout_patterns)),
    }
}

fn file_diagnostic(path: &str, file: &str) -> Option<String> {
    (!workspace::valid_path(file))
        .then(|| format!("{path}.path: use a valid workspace-relative file path."))
}

fn fragment_diagnostic(path: &str, fragments: &[String]) -> Option<String> {
    let path = format!("{path}.fragments");
    if fragments.is_empty() || fragments.len() > MAX_FRAGMENTS {
        return Some(format!(
            "{path}: provide one to {MAX_FRAGMENTS} nonblank fragments; got {}.",
            fragments.len()
        ));
    }
    if let Some(index) = fragments
        .iter()
        .position(|fragment| fragment.trim().is_empty())
    {
        return Some(format!("{path}[{index}]: fragment must not be blank."));
    }
    let bytes: usize = fragments.iter().map(String::len).sum();
    (bytes > MAX_VALUE)
        .then(|| format!("{path}: combined text is {bytes} bytes; limit is {MAX_VALUE} bytes."))
}

fn size_diagnostic(path: &str, text: &str) -> Option<String> {
    (text.len() > MAX_VALUE).then(|| {
        format!(
            "{path}: text is {} bytes; limit is {MAX_VALUE} bytes.",
            text.len()
        )
    })
}

fn command_diagnostic(
    path: &str,
    argv: &[String],
    directory: &str,
    build: &[String],
    exit_code: i32,
    stdin: Option<&str>,
) -> Option<String> {
    if let Some(detail) = argv_diagnostic(&format!("{path}.argv"), argv) {
        return Some(detail);
    }
    if !build.is_empty() {
        if let Some(detail) = argv_diagnostic(&format!("{path}.build"), build) {
            return Some(detail);
        }
    }
    if directory != "." && !workspace::valid_path(directory) {
        return Some(format!(
            "{path}.directory: use . or a valid workspace-relative path."
        ));
    }
    if !(0..=255).contains(&exit_code) || matches!(exit_code, 125..=127) {
        return Some(format!(
            "{path}.exit_code: {exit_code} is invalid; use 0–255 except reserved values 125–127."
        ));
    }
    if !valid_input(stdin) {
        let text = stdin.unwrap_or_default();
        return size_diagnostic(&format!("{path}.stdin"), text)
            .or_else(|| Some(format!("{path}.stdin: input must not contain a NUL byte.")));
    }
    None
}

fn argv_diagnostic(path: &str, argv: &[String]) -> Option<String> {
    if argv.first().is_none_or(String::is_empty) {
        return Some(format!(
            "{path}: provide a nonempty executable as the first argument."
        ));
    }
    if argv.len() > MAX_RULE_ARG_COUNT {
        return Some(format!(
            "{path}: {} arguments; limit is {MAX_RULE_ARG_COUNT}.",
            argv.len()
        ));
    }
    let bytes: usize = argv.iter().map(String::len).sum();
    if bytes > MAX_RULE_ARG_BYTES {
        return Some(format!("{path}: arguments total {bytes} bytes; limit is {MAX_RULE_ARG_BYTES} bytes. Shorten this check or split related behavior across bounded rules."));
    }
    argv.iter()
        .position(|arg| arg.contains('\0'))
        .map(|index| format!("{path}[{index}]: argument must not contain a NUL byte."))
}

/// Probe input travels as a process argument, so it must fit and contain no NUL.
fn valid_input(stdin: Option<&str>) -> bool {
    stdin.is_none_or(|stdin| stdin.len() <= MAX_VALUE && !stdin.contains('\0'))
}

/// An interactive review runs outside the worker lease. Its model call must
/// not consume the time needed to measure the plan. Preserve longer guest
/// deadlines and never extend a fixed-budget or synchronous run.
fn baseline_deadline(interactive: Option<Duration>, deadline: i64, now: i64) -> i64 {
    if interactive.is_none() {
        return deadline;
    }
    let probe_ms = harness_runtime::worker::Limits::default().duration_ms;
    deadline.max(now.saturating_add(i64::from(probe_ms)))
}

fn remaining(deadline: i64, max_seconds: u64) -> Result<Duration, &'static str> {
    let remaining = u64::try_from(deadline.saturating_sub(now_ms())).unwrap_or_default();
    if remaining == 0 {
        return Err("task_time_limit");
    }
    Ok(Duration::from_millis(remaining).min(Duration::from_secs(max_seconds)))
}

/// Task admission settles the proposal turn before the work itself is done.
/// Only the delivered, runnable task for this source can extend its review context.
pub(crate) fn active_source(
    store: &Store,
    session: &str,
    sequence: i64,
) -> Result<bool, harness_store::Error> {
    let Some(id) = store.goal_for_key(ACTOR, &task_key(session, sequence))? else {
        return Ok(false);
    };
    Ok(store.goal_brief_delivered(id)? && store.runnable_goals(session)?.contains(&id))
}

fn task_key(session: &str, sequence: i64) -> String {
    format!("task:{session}:{sequence}")
}

fn repair(store: &mut Store, lease: &Lease, id: i64, attempt: i64, now: i64) -> Result<(), Error> {
    let Some(certificate) = store
        .verification(id)?
        .filter(|certificate| certificate.verdict == Verdict::Fail)
    else {
        return Ok(());
    };
    let reason = report::repair_reason(store, &certificate)?;
    match store.repair_goal(
        lease,
        &Retry {
            goal_id: id,
            actor: ACTOR,
            key: &format!("task-repair-{attempt}"),
            reason: &reason,
            confirmed_uncertain_effects: false,
        },
        attempt,
        now,
    ) {
        Ok(_)
        | Err(
            harness_store::Error::RetryBusy
            | harness_store::Error::RetryUncertain
            | harness_store::Error::GoalInactive,
        ) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_baseline_checks_have_time_after_a_slow_interactive_review() {
        let interactive = Some(Duration::from_secs(120));
        let now = 92_000;
        assert_eq!(baseline_deadline(interactive, 60_000, now), now + 60_000);
        assert_eq!(baseline_deadline(interactive, 600_000, now), 600_000);
        assert_eq!(baseline_deadline(None, 60_000, now), 60_000);
    }

    #[test]
    fn a_crashing_inline_probe_cannot_establish_the_requested_change() {
        let mut rule = blocks_rule(&["valid"]);
        rule.baseline = Some(Baseline::Fails);
        let mut result = collect::Measured {
            value: Value::Matches { exit_code: 1, matched: vec![false] },
            diagnostic: "stdout: \nstderr: Traceback (most recent call last):\n  File \"<string>\", line 7, in <module>\nTypeError: private value\n".into(),
        };
        let check = |value: &collect::Measured| {
            check_probe_errors(std::slice::from_ref(&rule), std::slice::from_ref(value))
        };
        let rejected = check(&result)
            .err()
            .unwrap_or_else(|| Rejection::from("unexpected_pass"));
        assert_eq!(rejected.code, "task_review_probe_invalid");
        assert!(rejected
            .detail
            .as_ref()
            .is_some_and(|s| s.contains("[0]") && !s.contains("private value")));
        assert!(public_review_error(rejected).detail.is_none());
        result.diagnostic = result.diagnostic.replace("TypeError:", "AssertionError:");
        assert!(check(&result).is_ok());
        result.diagnostic = "stdout: TypeError: example".into();
        assert!(check(&result).is_ok());
    }

    #[test]
    fn work_qualification_triggers_only_on_potential_mutation() {
        let mutation = |name: &str, arguments| {
            potential_mutation(
                &TurnProposal {
                    name: name.into(),
                    arguments,
                },
                Path::new("/workspace"),
            )
        };
        assert!(!mutation("workspace.read", json!({"path":"note.txt"})));
        assert!(!mutation(
            "workspace.command",
            json!({"argv":["go","version"],"preview":false})
        ));
        assert!(!mutation(
            "workspace.command",
            json!({"argv":["go","test","./..."],"verification":true,"preview":false})
        ));
        assert!(mutation(
            "workspace.command",
            json!({"argv":["go","fmt","./..."],"preview":false})
        ));
        assert!(mutation(
            "workspace.command",
            json!({"argv":["cat","note.txt"],"outputs":["copy.txt"],"preview":false})
        ));
        assert!(mutation(
            "workspace.edit",
            json!({"path":"note.txt","preview":true})
        ));
    }

    #[test]
    fn qualification_rejects_a_counterexample_that_the_rule_would_pass() {
        let process = |stdout: &str| Value::Process {
            exit_code: 0,
            stdout: stdout.into(),
            stderr: None,
        };
        let mut evaluation = Evaluation {
            accepted: true,
            rules: vec![Rule {
                condition: "Return the price from the selected source".into(),
                source_sequence: 2,
                predicate: Predicate::Cli {
                    argv: vec!["./price".into(), "A17".into()],
                    directory: ".".into(),
                    build: Vec::new(),
                    exit_code: 0,
                    stdout: "1200\n".into(),
                    stderr: None,
                    stdin: None,
                },
                baseline: None,
            }],
            passing: vec![process("1200\n")],
            counterexamples: vec![vec![process("1200\n")]],
            coverage: Vec::new(),
            reconciliation: Vec::new(),
        };
        assert!(matches!(
            qualify_controls(&evaluation),
            Err(Rejection { code: "task_rule_controls_failed", detail: Some(detail), .. })
                if detail == "Counterexample 1 satisfies every rule."
        ));
        evaluation.passing[0] = process("1450\n");
        assert!(matches!(
            qualify_controls(&evaluation),
            Err(Rejection { detail: Some(detail), .. })
                if detail == "The passing value for rule 1 (cli) does not satisfy it."
        ));
        evaluation.passing[0] = process("1200\n");
        evaluation.counterexamples[0][0] = Value::Status { exit_code: 1 };
        assert!(matches!(
            qualify_controls(&evaluation),
            Err(Rejection { detail: Some(detail), .. })
                if detail == "Counterexample 1 gives rule 1 (cli) a value of the wrong kind."
        ));
        evaluation.counterexamples[0][0] = process("1450\n");
        assert_eq!(qualify_controls(&evaluation), Ok(()));
    }

    #[test]
    fn a_bad_exit_or_a_failed_build_does_not_challenge_output() {
        let process = |exit_code, stdout: &str| Value::Process {
            exit_code,
            stdout: stdout.into(),
            stderr: None,
        };
        let good = process(0, "approved");
        assert!(challenges_value(&good, &process(0, "pending")));
        assert!(!challenges_value(&good, &process(1, "pending")));
        let build = Value::BuildFailed {
            diagnostic: "no executable".into(),
        };
        assert!(!challenges_value(&good, &build));
        assert!(!challenges_value(&Value::Status { exit_code: 0 }, &build));
    }

    #[test]
    fn controls_must_distinguish_the_result_from_its_interpretation() {
        use rexy_server::task_rules::patterns_matched;

        let number = Value::Status { exit_code: 0 };
        let wrong = Value::Status { exit_code: 1 };
        let direction = |code, text| patterns_matched(code, text, &["rose".into()]);
        let rose = direction(0, "share rose");
        let fell = direction(0, "share fell");
        let mut plan = Evaluation {
            accepted: true,
            rules: vec![rule(status(0)), blocks_rule(&["rose"])],
            passing: vec![number.clone(), rose.clone()],
            counterexamples: vec![vec![wrong.clone(), fell.clone()]],
            coverage: Vec::new(),
            reconciliation: Vec::new(),
        };
        assert_eq!(qualify_controls(&plan), Ok(()));
        assert!(isolated_controls(&plan).is_err());
        plan.counterexamples = vec![
            vec![wrong, rose],
            vec![number.clone(), direction(1, "share fell")],
        ];
        assert_eq!(qualify_controls(&plan), Ok(()));
        assert!(isolated_controls(&plan).is_err());
        plan.counterexamples[1] = vec![number, fell];
        assert_eq!(qualify_controls(&plan), Ok(()));
        assert_eq!(isolated_controls(&plan), Ok(()));
    }

    fn blocks_rule(patterns: &[&str]) -> Rule {
        rule(Predicate::CliMatches {
            argv: ["env", "PYTHONPATH=src", "python3", "-m", "outline"]
                .map(String::from)
                .to_vec(),
            directory: ".".into(),
            build: Vec::new(),
            exit_code: 0,
            stdout_patterns: patterns
                .iter()
                .map(|pattern| (*pattern).to_owned())
                .collect(),
            stdin: None,
        })
    }

    /// Run 10's `preserve_blocks` request left the separator around inline
    /// text open. Exact stdout failed a correct implementation three times; a
    /// pattern for the stated property passes it and still fails fused blocks.
    #[test]
    fn an_output_pattern_accepts_open_formatting_and_rejects_fused_blocks() {
        let required = [r"Hello\s*\n\s*World", r"Para\s*\n\s*One\s*\n\s*Two"];
        let Predicate::CliMatches {
            stdout_patterns, ..
        } = blocks_rule(&required).predicate
        else {
            unreachable!()
        };
        let expected = Value::Matches {
            exit_code: 0,
            matched: vec![true, true],
        };
        let observe = |stdout| task_rules_matched(stdout, &stdout_patterns);
        assert_eq!(
            observe("Hello\nWorld\nAgain\n!\nTop\nx\nPara\nOne\nTwo\n"),
            expected
        );
        assert_eq!(
            observe("Hello\n\nWorld Again !\nTop x\n\nPara\nOne\nTwo\n"),
            expected
        );
        assert_ne!(
            observe("Hello\nWorld\nAgain\n!\nTop\nxPara One\nTwo\n"),
            expected
        );

        let exact = Value::Process {
            exit_code: 0,
            stdout: "Hello\nWorld\nAgain !\n".into(),
            stderr: None,
        };
        let correct = Value::Process {
            exit_code: 0,
            stdout: "Hello\nWorld\nAgain\n!\n".into(),
            stderr: None,
        };
        assert_ne!(exact, correct);
    }

    fn task_rules_matched(stdout: &str, patterns: &[String]) -> Value {
        rexy_server::task_rules::patterns_matched(0, stdout, patterns)
    }

    #[test]
    fn output_patterns_must_compile_within_bounds() {
        assert_eq!(
            validate_rules(&[blocks_rule(&[r"a\s*\n\s*b"])], true, false),
            Ok(())
        );
        for invalid in [&[][..], &["("][..], &[""][..], &[r"\w{1000}{1000}"][..]] {
            assert_eq!(
                validate_rules(&[blocks_rule(invalid)], true, false),
                Err("invalid_task_predicate"),
                "{invalid:?}"
            );
        }
        assert_eq!(
            validate_rules(&[blocks_rule(&["a"])], false, false),
            Err("task_sandbox_unavailable")
        );
        let rejected = validate_rules_detailed(&[blocks_rule(&[])], true, false)
            .err()
            .unwrap_or_else(|| Rejection::from("unexpected_pass"));
        assert!(rejected
            .detail
            .is_some_and(|detail| detail.contains("empty array is not a check")));
    }

    #[test]
    fn pattern_rejection_points_to_the_exact_invalid_rule_and_parser_error() {
        let rules = [blocks_rule(&["valid"]), blocks_rule(&[r"\A[^\s]+\s*\Z"])];
        let rejected = validate_rules_detailed(&rules, true, false)
            .err()
            .unwrap_or_else(|| Rejection::from("unexpected_pass"));
        let detail = rejected.detail.unwrap_or_default();
        assert!(
            detail.contains("rules[1].predicate.stdout_patterns[0]"),
            "{detail}"
        );
        assert!(detail.contains("unrecognized escape sequence"), "{detail}");
    }

    #[test]
    fn oversized_irc_argument_reports_rule_position_actual_bytes_and_bound(
    ) -> Result<(), &'static str> {
        let mut invalid = blocks_rule(&["valid"]);
        let Predicate::CliMatches { argv, .. } = &mut invalid.predicate else {
            return Err("test rule kind");
        };
        *argv = vec!["python3".into(), "-c".into(), "x".repeat(1699)];
        let rules = [blocks_rule(&["valid"]), invalid];
        let rejection = validate_rules_detailed(&rules, true, false).err();
        assert!(matches!(rejection, Some(Rejection {
            class: RejectionClass::Structural,
            code: "invalid_task_predicate",
            detail: Some(detail),
        }) if detail.contains("rules[1].predicate.argv")
            && detail.contains("1708 bytes") && detail.contains("1600 bytes")));
        Ok(())
    }

    #[test]
    fn predicate_diagnostics_preserve_existing_validation_bounds() {
        let path = "rules[0].predicate";
        assert!(argv_diagnostic("argv", &["p".into(), "x".repeat(1599)]).is_none());
        assert!(argv_diagnostic("argv", &["p".into(), "é".repeat(800)]).is_some());
        assert!(argv_diagnostic("argv", &[]).is_some());
        assert!(argv_diagnostic("argv", &["p".into(), "x\0".into()]).is_some());
        assert!(file_diagnostic(path, "../outside").is_some());
        assert!(fragment_diagnostic(path, &[" ".into()]).is_some());
        assert!(command_diagnostic(path, &["p".into()], ".", &[], 126, None)
            .is_some_and(|detail| detail.contains("exit_code")));
        assert!(command_diagnostic(
            path,
            &["p".into()],
            ".",
            &["p".into(), "x".repeat(1600)],
            0,
            None
        )
        .is_some_and(|detail| detail.contains(".build")));
        assert!(
            command_diagnostic(path, &["p".into()], ".", &[], 0, Some("x\0"))
                .is_some_and(|detail| detail.contains(".stdin"))
        );
    }

    #[test]
    fn a_pattern_rule_compares_only_with_its_own_kind_or_a_failed_build() {
        let matches = |matched: bool| Value::Matches {
            exit_code: 0,
            matched: vec![matched],
        };
        let compare = |observed| {
            Measurements {
                expected: vec![matches(true)],
                observed: vec![observed],
            }
            .matches()
        };
        assert_eq!(compare(matches(true)), Some(true));
        assert_eq!(compare(matches(false)), Some(false));
        assert_eq!(
            compare(Value::BuildFailed {
                diagnostic: "error".into()
            }),
            Some(false)
        );
        assert_eq!(compare(Value::Status { exit_code: 0 }), None);
    }

    fn rule(predicate: Predicate) -> Rule {
        Rule {
            condition: "Meet the request".into(),
            source_sequence: 2,
            predicate,
            baseline: None,
        }
    }

    fn contains(fragments: &[&str]) -> Predicate {
        Predicate::FileContains {
            path: "src/lib.rs".into(),
            fragments: fragments.iter().map(|text| (*text).to_owned()).collect(),
        }
    }

    fn status(exit_code: i32) -> Predicate {
        Predicate::CliStatus {
            argv: vec!["cargo".into(), "test".into()],
            directory: ".".into(),
            build: Vec::new(),
            exit_code,
            stdin: None,
        }
    }

    #[test]
    fn fragments_must_occur_in_their_source() {
        let rule = |source_sequence, fragment: &str| Rule {
            condition: String::new(),
            source_sequence,
            predicate: Predicate::FileContains {
                path: "src/cli.py".into(),
                fragments: vec![fragment.into()],
            },
            baseline: None,
        };
        let sources = json!({
            "2": "Add a --limit N option to the CLI.",
            "5": {"excerpt": r#"{"text":"12: parser.add_argument(\"--first\")"}"#, "truncated": false}
        });
        let sources = sources.as_object().cloned().unwrap_or_default();
        assert_eq!(fragments_sourced(&[rule(2, "--limit N")], &sources), Ok(()));
        assert_eq!(
            fragments_sourced(&[rule(5, r#"add_argument("--first")"#)], &sources),
            Ok(())
        );
        assert_eq!(
            fragments_sourced(
                &[rule(2, "limit = 1 if args.first else args.limit")],
                &sources
            ),
            Err("task_fragment_unsourced")
        );
        assert_eq!(
            fragments_sourced(&[rule(9, "--limit")], &sources),
            Err("task_rule_source_unavailable")
        );

        let mut over_specified = rule(2, "--limit N");
        if let Predicate::FileContains { fragments, .. } = &mut over_specified.predicate {
            fragments.push("args.limit = 1".into());
        }
        let kept = keep_sourced(
            vec![over_specified, rule(2, "nodes[: args.limit]")],
            &sources,
        );
        assert!(matches!(
            kept.as_deref(),
            Ok([Rule {
                condition,
                predicate: Predicate::FileContains { fragments, .. },
                ..
            }]) if fragments == &["--limit N"] && condition == "Check src/cli.py contains \"--limit N\""
        ));
        assert_eq!(
            keep_sourced(vec![rule(2, "args.limit = 1")], &sources).err(),
            Some("task_fragment_unsourced")
        );
    }

    fn measured(value: Value, diagnostic: &str) -> collect::Measured {
        collect::Measured {
            value,
            diagnostic: diagnostic.into(),
        }
    }

    fn task(rules: Vec<Rule>, private_rules: Vec<usize>) -> Task {
        Task {
            source_sequence: 2,
            rules,
            evaluator_digest: String::new(),
            probe_policy: None,
            private_rules,
            coverage: Vec::new(),
        }
    }

    fn with_baseline(predicate: Predicate, baseline: Baseline) -> Rule {
        Rule {
            baseline: Some(baseline),
            ..rule(predicate)
        }
    }

    #[test]
    fn a_proposed_rule_must_match_its_baseline_on_the_unchanged_workspace() {
        let heading = || with_baseline(contains(&["## Command line"]), Baseline::Fails);
        let suite = || with_baseline(status(0), Baseline::Passes);
        let found = |found: bool| Value::Fragments { found: vec![found] };

        // The change is missing and the suite passes.
        assert_eq!(
            proposed_baseline(
                &[heading(), suite()],
                &[
                    measured(found(false), ""),
                    measured(Value::Status { exit_code: 0 }, "")
                ]
            ),
            Ok(())
        );

        // A heading that is already there cannot show the change.
        let present = proposed_baseline(&[heading()], &[measured(found(true), "")]);
        assert!(
            matches!(&present, Err(Rejection { code: "task_baseline_mismatch", detail: Some(detail), .. })
                if detail.contains("already passes")),
            "{present:?}"
        );

        // A suite command that cannot start shows its output to the model.
        let broken = proposed_baseline(
            &[heading(), suite()],
            &[
                measured(found(false), ""),
                measured(
                    Value::Status { exit_code: 1 },
                    "ModuleNotFoundError: No module named 'justhtml'",
                ),
            ],
        );
        assert!(
            matches!(&broken, Err(Rejection { code: "task_baseline_mismatch", detail: Some(detail), .. })
                if detail.contains("fails before the change") && detail.contains("ModuleNotFoundError")),
            "{broken:?}"
        );
    }

    #[test]
    fn process_values_without_stderr_keep_their_earlier_encoding() -> serde_json::Result<()> {
        // The checker hashes the encoded value, so earlier certificates must not change.
        let value = Value::Process {
            exit_code: 0,
            stdout: "1200\n".into(),
            stderr: None,
        };
        assert_eq!(
            serde_json::to_value(&value)?,
            json!({"kind":"process","exit_code":0,"stdout":"1200\n"})
        );
        Ok(())
    }

    #[test]
    fn rule_input_must_be_bounded_text_without_nul() {
        assert!(valid_input(None));
        assert!(valid_input(Some("<p>a</p>\n")));
        assert!(!valid_input(Some("a\0b")));
        assert!(!valid_input(Some(&"x".repeat(MAX_VALUE + 1))));
    }

    #[test]
    fn a_task_needs_a_rule_that_shows_the_change() {
        let suite = with_baseline(status(0), Baseline::Passes);
        assert_eq!(
            shows_change(std::slice::from_ref(&suite)),
            Err("task_change_unchecked".into())
        );
        let heading = with_baseline(contains(&["## Command line"]), Baseline::Fails);
        assert_eq!(shows_change(&[suite, heading]), Ok(()));
    }

    #[test]
    fn a_reviewer_refinement_of_a_proposed_probe_stays_visible() {
        let exact = rule(Predicate::Cli {
            argv: vec!["./outline".into()],
            directory: ".".into(),
            build: Vec::new(),
            exit_code: 0,
            stdout: "First inner\nSecond\n".into(),
            stderr: None,
            stdin: Some("<p>First<span> inner</span></p>".into()),
        });
        let refined = rule(Predicate::CliMatches {
            argv: vec!["./outline".into()],
            directory: ".".into(),
            build: Vec::new(),
            exit_code: 0,
            stdout_patterns: vec![r"First inner\s*\n\s*Second".into()],
            stdin: Some("<p>First<span> inner</span></p>".into()),
        });
        let mut varied = refined.clone();
        if let Predicate::CliMatches { stdin, .. } = &mut varied.predicate {
            *stdin = Some("<li>Alpha</li><li>Beta</li>".into());
        }
        assert_eq!(
            private_rules(
                std::slice::from_ref(&exact),
                &[exact.clone(), refined, varied]
            ),
            [2]
        );
    }

    #[test]
    fn a_private_rule_that_misses_its_baseline_is_dropped() {
        let visible = with_baseline(contains(&["--limit"]), Baseline::Fails);
        let dropped = with_baseline(status(0), Baseline::Passes);
        let kept = with_baseline(contains(&["--first"]), Baseline::Passes);
        let mut checked = task(vec![visible, dropped, kept], vec![1, 2]);
        // Measurements follow the private rule order: positions 1 and 2.
        drop_private_mismatches(
            &mut checked,
            &[
                measured(Value::Status { exit_code: 1 }, ""),
                measured(Value::Fragments { found: vec![true] }, ""),
            ],
        );
        assert_eq!(checked.rules.len(), 2);
        assert_eq!(checked.private_rules, [1]);
        assert_eq!(checked.rules[1].predicate, contains(&["--first"]));
    }

    #[test]
    fn file_contains_accepts_bounded_non_blank_fragments() {
        assert_eq!(
            validate_rules(&[rule(contains(&["fn total"]))], false, false),
            Ok(())
        );
        for invalid in [
            contains(&[]),
            contains(&["  "]),
            contains(&["x"; MAX_FRAGMENTS + 1]),
            contains(&[&"x".repeat(MAX_VALUE + 1)]),
            Predicate::FileContains {
                path: "../outside.rs".into(),
                fragments: vec!["fn total".into()],
            },
        ] {
            assert_eq!(
                validate_rules(&[rule(invalid)], false, false),
                Err("invalid_task_predicate")
            );
        }
    }

    #[test]
    fn cli_status_requires_the_sandbox_and_a_real_exit_code() {
        assert_eq!(validate_rules(&[rule(status(0))], true, false), Ok(()));
        assert_eq!(
            validate_rules(&[rule(status(0))], false, false),
            Err("task_sandbox_unavailable")
        );
        assert_eq!(
            validate_rules(&[rule(status(127))], true, false),
            Err("invalid_task_predicate")
        );
    }

    #[test]
    fn new_rule_kinds_distinguish_passing_and_failing_controls() {
        let evaluation = Evaluation {
            accepted: true,
            rules: vec![rule(contains(&["a", "b"])), rule(status(0))],
            passing: vec![
                Value::Fragments {
                    found: vec![true, true],
                },
                Value::Status { exit_code: 0 },
            ],
            counterexamples: vec![vec![
                Value::Fragments {
                    found: vec![true, false],
                },
                Value::Status { exit_code: 101 },
            ]],
            coverage: Vec::new(),
            reconciliation: Vec::new(),
        };
        assert_eq!(qualify_controls(&evaluation), Ok(()));
        let mismatched = Measurements {
            expected: vec![Value::Status { exit_code: 0 }],
            observed: vec![Value::Fragments { found: vec![true] }],
        };
        assert_eq!(mismatched.matches(), None);
    }
}
