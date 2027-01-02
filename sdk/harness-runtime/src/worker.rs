//! Connects durable session history to a provider and the tool gateway.

mod compaction;
mod conversation;
mod program;
mod projection;
mod review;
mod roadmap;
pub use roadmap::{session_roadmap, RoadmapSummary, RoadmapTracker};
mod saved_context;
mod tools;
mod work;

use crate::{
    gateway::{self, Call, Capability, Gateway, Grant, Operation, Timing, TurnCall, TurnGrant},
    model::{
        self, Content, Message, Proposal, Provider, Request, Response, ToolDefinition,
        TurnProposal, TurnToolDefinition,
    },
};
pub use harness_store::DEADLINE_RETRY_SCHEDULED;
use harness_store::{ActionState, GoalStatus, Lease, ModelTurn, RunOutcome, Store, Suspension};
pub use projection::WindowPolicy;
use projection::{
    add_progress, cap_history, tool_history, Budget, HISTORY_INDEX_BYTES, PROGRESS_BYTES,
};
use serde_json::json;
use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

const MAX_RECORD_BYTES: usize = 1_048_576;
const MAX_TOOL_DEFINITIONS: usize = 64;
const PINNED_TOOL_UNAVAILABLE: &str = "pinned_tool_unavailable";

/// Limits for one worker activation.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum provider calls, including interrupted calls retried in this run.
    pub model_calls: u32,
    /// Input and output token budget, charged from reported usage.
    pub tokens: u32,
    /// Maximum new tool proposals handled in this run. Calls run in proposal order, except
    /// that a contiguous run of calls to tools that declare themselves concurrent reads
    /// executes in parallel. Each call counts against this limit.
    pub tool_calls: u32,
    /// Limit for one activation's execution in milliseconds.
    pub duration_ms: u32,
    /// Maximum number of events included in one model request.
    pub context_records: u32,
    /// Maximum number of source bytes included from any one event.
    pub context_bytes_per_record: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            model_calls: 8,
            tokens: 32_768,
            tool_calls: 12,
            duration_ms: 60_000,
            context_records: 32,
            context_bytes_per_record: 2_048,
        }
    }
}

/// Backoff for transient provider failures: rate limits, server errors, dropped connections
/// and broken streams.
///
/// A failing call is repeated inside the activation with exponential backoff. When those
/// repeats run out, the session wakes again later, a bounded number of times, without a user
/// message. A model deadline is not repeated in place: the worker may schedule a wake, and the next
/// call is a smaller request when the history can be compacted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProviderRetry {
    /// Repeats inside one activation after the first failure.
    pub attempts: u32,
    /// Wait before the first repeat. Each later repeat doubles it.
    pub base: Duration,
    /// Longest wait before any repeat, including a wait the provider requested.
    pub cap: Duration,
    /// Times the session is scheduled to wake again after the repeats run out.
    pub requeues: u32,
    /// Wait before the first scheduled wake-up. Each later one doubles it.
    pub requeue_delay: Duration,
}

impl Default for ProviderRetry {
    fn default() -> Self {
        Self {
            attempts: 4,
            base: Duration::from_secs(1),
            cap: Duration::from_secs(30),
            requeues: 3,
            requeue_delay: Duration::from_secs(30),
        }
    }
}

/// Reason recorded when the session is scheduled to retry a transient provider failure.
pub const PROVIDER_RETRY_SCHEDULED: &str = "provider_retry_scheduled";

/// How often a backoff wait looks for a stop or pause request.
const BACKOFF_SLICE: Duration = Duration::from_millis(250);

/// The observed result of checking the worker queue once.
#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    /// No ready session was available.
    Idle,
    /// The run handled its current work.
    Finished,
    /// The run paused and recorded a diagnostic.
    Suspended(&'static str),
}

/// A failure to use the persistent worker protocol.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No positive, representable worker budget is configured.
    #[error("invalid worker limits")]
    Limits,
    /// Storage rejected the operation.
    #[error(transparent)]
    Store(#[from] harness_store::Error),
    /// A gateway persistence or encoding operation failed.
    #[error(transparent)]
    Gateway(#[from] gateway::Error),
    /// A model record could not be decoded or encoded.
    #[error("invalid worker record")]
    Encoding(#[from] serde_json::Error),
    /// A persisted request or response did not match this worker protocol.
    #[error("worker record has an unsupported version or session")]
    Protocol,
    /// The selected provider cannot be opened by the host.
    #[error("selected model provider unavailable")]
    ProviderUnavailable,
    /// The host does not currently authorize model execution for the saved session.
    #[error("saved session is not authorized by the current model execution policy")]
    SessionPolicyUnavailable,
    /// A configured semantic route cannot be resolved.
    #[error("automatic model routing unavailable")]
    RoutingUnavailable,
    /// The Auto classifier failed with a provider diagnostic code, without provider text.
    #[error("automatic model classifier failed")]
    RoutingClassifierFailed(&'static str),
    /// The approved verification could not be recorded.
    #[error(transparent)]
    Verification(#[from] harness_store::verification::Error),
}

impl Error {
    /// Whether the run failed because its lease expired and could no longer be used.
    #[must_use]
    pub fn lost_lease(&self) -> bool {
        use harness_store::{verification, Error::StaleLease};
        matches!(
            self,
            Self::Store(StaleLease)
                | Self::Gateway(gateway::Error::Store(StaleLease))
                | Self::Verification(verification::Error::Store(StaleLease))
        )
    }
}

// Only fixed messages cross the persistence boundary; provider error bodies may
// echo credentials or prompts even if obvious key formats have been redacted.
fn classifier_failure_detail(code: &str) -> &'static str {
    match code {
        "provider_max_output_tokens" => "Auto classifier reached its output limit.",
        "provider_unauthorized" | "chatgpt_account_needs_attention" => {
            "Auto classifier authorization failed. Check provider credentials."
        }
        "provider_rate_limit" => "Auto classifier usage limit reached. Wait before retrying.",
        "provider_deadline" => "Auto classifier timed out.",
        "provider_model_unavailable" => "Auto classifier model unavailable. Choose a manual model.",
        "provider_endpoint_not_found" => {
            "Auto classifier endpoint not found. Check the provider URL."
        }
        "provider_unavailable" => "Auto classifier provider had a server error.",
        "provider_transport" => "Auto classifier connection failed. Check the network and retry.",
        "provider_context_overflow" => {
            "Auto classifier input exceeded the context limit. Choose a manual model."
        }
        "provider_http_status" => "Provider rejected the Auto classifier request.",
        "provider_output_shape" | "provider_response_format" | "provider_response_size" => {
            "Auto classifier returned an invalid response."
        }
        "router_selection_changed" => {
            "Saved Auto classifier connection changed. Check settings or choose a manual model."
        }
        _ => "Auto classifier request failed.",
    }
}

/// The stage that rejected a task proposal. Only a trusted host sets this value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectionClass {
    /// A deterministic draft-format or reference error before qualification.
    Structural,
    /// A measured baseline, capability or independent review failure.
    Qualification,
}

/// Why a host declined a task proposal.
#[derive(Debug, Eq, PartialEq)]
pub struct Rejection {
    /// Stable diagnostic code explained to the model.
    pub code: &'static str,
    /// Stage that declined the proposal.
    pub class: RejectionClass,
    /// Bounded observation that shows the proposing model what to change.
    pub detail: Option<String>,
}

impl From<&'static str> for Rejection {
    fn from(code: &'static str) -> Self {
        Self {
            code,
            class: RejectionClass::Qualification,
            detail: None,
        }
    }
}

impl Rejection {
    /// Classifies a local deterministic draft validation error.
    #[must_use]
    pub fn structural(mut self) -> Self {
        self.class = RejectionClass::Structural;
        self
    }
}

/// Code for a proposal sent after the request's task was already accepted.
pub const TASK_ALREADY_ACCEPTED: &str = "task_already_accepted";

/// Task proposal and context supplied to the host for independent review.
pub struct TaskProposal<'a> {
    /// The user message that authorizes the task.
    pub source_sequence: i64,
    /// The proposed independent checks.
    pub rules: &'a serde_json::Value,
    /// Proposed mapping of material requirements to checks.
    pub coverage: &'a [model::task_profile::CoverageItem],
    /// The records visible to the proposing model.
    pub messages: &'a [model::Message],
}

/// Disposition of a task draft before the model can continue.
pub enum TaskDisposition {
    /// The host admitted the task synchronously.
    Admitted,
    /// Qualification continues against the captured baseline.
    Pending {
        /// Pinned pre-change workspace identity.
        baseline_revision: String,
    },
}

/// A trusted host callback for goals whose model and tool work reached a safe boundary.
pub trait Finalizer {
    /// Whether this session may admit or finish checkable tasks during this run.
    fn enabled_for(&self, _store: &Store, _session: &str) -> bool {
        true
    }
    /// Whether this host implements direct goal admission from a saved message.
    fn accepts_goal_proposals(&self) -> bool {
        false
    }

    /// Checks a model proposal against the user's stored request before admitting a goal.
    ///
    /// Returns a diagnostic when the host must decline the request.
    ///
    /// # Errors
    ///
    /// Returns an error if the host cannot record the transition.
    fn propose_goal(
        &mut self,
        _store: &mut Store,
        _lease: &Lease,
        _source_sequence: i64,
        _now_ms: i64,
    ) -> Result<Result<(), &'static str>, Error> {
        Ok(Err("goal_proposals_disabled"))
    }

    /// Qualifies a task rule proposal before admitting it.
    ///
    /// # Errors
    ///
    /// Returns an error if the host cannot record the transition.
    fn propose_task(
        &mut self,
        _store: &mut Store,
        _lease: &Lease,
        _source_sequence: i64,
        _rules: &serde_json::Value,
        _deadline_ms: i64,
    ) -> Result<Result<(), &'static str>, Error> {
        Ok(Err("task_rules_unavailable"))
    }

    /// Qualifies a task proposal using the records visible to its proposing model.
    ///
    /// # Errors
    ///
    /// Returns an error if the host cannot record the transition.
    fn propose_task_with_context(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        source_sequence: i64,
        rules: &serde_json::Value,
        _messages: &[model::Message],
        deadline_ms: i64,
    ) -> Result<Result<(), Rejection>, Error> {
        Ok(self
            .propose_task(store, lease, source_sequence, rules, deadline_ms)?
            .map_err(Rejection::from))
    }

    /// Qualifies a task with its proposed requirement coverage.
    ///
    /// # Errors
    /// Returns an error if the host cannot record the transition.
    fn propose_task_with_coverage(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        proposal: &TaskProposal<'_>,
        deadline_ms: i64,
    ) -> Result<Result<(), Rejection>, Error> {
        self.propose_task_with_context(
            store,
            lease,
            proposal.source_sequence,
            proposal.rules,
            proposal.messages,
            deadline_ms,
        )
    }

    /// Starts qualification, allowing hosts to keep expensive checks off the work path.
    ///
    /// # Errors
    /// Returns an error if the host cannot record or prepare the proposal.
    fn start_task_qualification(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        proposal: &TaskProposal<'_>,
        proposal_sequence: i64,
        deadline_ms: i64,
    ) -> Result<Result<TaskDisposition, Rejection>, Error> {
        let _ = proposal_sequence;
        Ok(self
            .propose_task_with_coverage(store, lease, proposal, deadline_ms)?
            .map(|()| TaskDisposition::Admitted))
    }

    /// Reports whether the host plans independent checks without a worker proposal.
    fn host_owned_verification(&self) -> bool {
        false
    }

    /// Starts independent work qualification before the first potential mutation.
    /// Returns a disposition only when a new qualification was attempted.
    ///
    /// # Errors
    /// Returns an error if the baseline or request identity cannot be recorded.
    fn start_work_qualification(
        &mut self,
        _store: &Store,
        _lease: &Lease,
        _request: &Request,
        _proposal: &TurnProposal,
        _output_sequence: i64,
        _deadline_ms: i64,
    ) -> Result<Option<Result<TaskDisposition, Rejection>>, Error> {
        Ok(None)
    }

    /// Polls a previously saved qualification. A waiting poll is bounded by the operation deadline.
    ///
    /// # Errors
    /// Returns an error if the host cannot record the admitted goal.
    fn poll_task_qualification(
        &mut self,
        _store: &mut Store,
        _lease: &Lease,
        _qualification: &harness_store::TaskQualification,
        _wait: bool,
        _deadline_ms: i64,
    ) -> Result<Option<Result<(), Rejection>>, Error> {
        Ok(Some(Err("task_baseline_lost".into())))
    }

    /// Reports whether this host qualifies task-specific rules.
    fn task_rules_available(&self) -> bool {
        false
    }

    /// Describes the rule draft format for hosts that accept model-authored checks.
    fn task_rule_schema(&self) -> Option<serde_json::Value> {
        None
    }

    /// Number of qualification rejections after which the host lets the request
    /// continue as unverified work. Structural failures have a separate bound.
    /// `None` keeps the request blocked when either bound is exhausted.
    fn unverified_after_rejections(&self) -> Option<i64> {
        None
    }

    /// Applies host-specific prerequisites before a turn tool dispatch.
    ///
    /// # Errors
    ///
    /// Returns an error if the host cannot read the prerequisites.
    fn allow_turn_tool(
        &self,
        _store: &Store,
        _session: &str,
        _proposal: &TurnProposal,
    ) -> Result<bool, Error> {
        Ok(true)
    }

    /// Records unresolved action outcomes before suspension.
    ///
    /// # Errors
    ///
    /// Returns an error if the host cannot persist the review state.
    fn review_uncertain(&mut self, _store: &mut Store, _lease: &Lease) -> Result<(), Error> {
        Ok(())
    }

    /// Checks saved target state before the run releases its lease.
    ///
    /// Returns false when some work must wait for another activation.
    ///
    /// # Errors
    ///
    /// Returns an error if the host cannot finish the durable transition.
    fn finish(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        clock: &dyn Fn() -> i64,
        deadline_ms: i64,
    ) -> Result<bool, Error>;
}

/// Largest per-record context a host can configure.
const MAX_CONTEXT_BYTES_PER_RECORD: u32 = 256 * 1024;

type SummaryObserver = std::sync::Arc<dyn Fn(&str, bool) + Send + Sync>;

/// Runs one session at a time with bounded model and tool work.
pub struct Worker {
    claim_scope: harness_store::ClaimScope,
    limits: Limits,
    history_bytes: usize,
    window: WindowPolicy,
    model_timeout_ms: Option<NonZeroU32>,
    stream_ceiling_ms: Option<NonZeroU32>,
    provider_retry: ProviderRetry,
    summary_observer: Option<SummaryObserver>,
    continuous: bool,
}

impl Worker {
    /// Reports when a provider starts and stops summarizing a session.
    /// The observer receives the session ID and whether the call is active.
    #[must_use]
    pub fn with_summary_observer(
        mut self,
        observe: impl Fn(&str, bool) + Send + Sync + 'static,
    ) -> Self {
        self.summary_observer = Some(std::sync::Arc::new(observe));
        self
    }

    /// Creates a worker that enforces the given limits.
    ///
    /// # Errors
    ///
    /// Returns an error for unusable context, token, time, or call limits.
    pub fn new(limits: Limits) -> Result<Self, Error> {
        if limits.context_records == 0
            || limits.context_records > 64
            || limits.context_bytes_per_record == 0
            || limits.context_bytes_per_record > MAX_CONTEXT_BYTES_PER_RECORD
            || limits.model_calls == 0
            || limits.tokens == 0
            || limits.duration_ms == 0
        {
            return Err(Error::Limits);
        }
        Ok(Self {
            claim_scope: harness_store::ClaimScope::All,
            limits,
            history_bytes: usize::MAX,
            window: WindowPolicy::default(),
            model_timeout_ms: None,
            stream_ceiling_ms: None,
            provider_retry: ProviderRetry::default(),
            summary_observer: None,
            continuous: false,
        })
    }

    /// Restricts scheduler claims without changing the configured tool policy.
    #[must_use]
    pub fn with_claim_scope(mut self, scope: harness_store::ClaimScope) -> Self {
        self.claim_scope = scope;
        self
    }

    /// Caps the source bytes replayed from earlier model replies and tool results.
    /// Input deliveries keep their separate record and byte limits.
    #[must_use]
    pub fn with_history_byte_limit(mut self, bytes: usize) -> Self {
        self.history_bytes = bytes;
        self
    }

    /// Sets a host cap on the total context tokens for one request.
    /// A smaller provider-reported context window takes precedence.
    #[must_use]
    pub fn with_context_token_limit(mut self, tokens: Option<NonZeroU32>) -> Self {
        self.window.cap = tokens.map(NonZeroU32::get);
        self
    }

    /// Sets the context window and reply limit to assume for a model that the
    /// provider cannot describe. Models the provider knows keep their own values.
    #[must_use]
    pub fn with_unknown_model_limits(
        mut self,
        context_tokens: Option<NonZeroU32>,
        output_tokens: Option<NonZeroU32>,
    ) -> Self {
        self.window.unknown_window = context_tokens.map(NonZeroU32::get);
        self.window.unknown_output = output_tokens.map(NonZeroU32::get);
        self
    }

    /// The request window policy shared with the session information display.
    #[must_use]
    pub fn window_policy(&self) -> WindowPolicy {
        self.window
    }

    /// Continues across model and tool calls with renewable operation deadlines.
    /// The host's configured token window protects each request.
    #[must_use]
    pub fn with_continuous_context(mut self) -> Self {
        self.continuous = true;
        self
    }

    /// Sets the per-call model deadline in continuous mode.
    /// Bounded activations, tool calls, and recovery keep their existing deadlines.
    #[must_use]
    pub fn with_model_timeout(mut self, millis: Option<NonZeroU32>) -> Self {
        self.model_timeout_ms = millis;
        self
    }

    /// Allows monitored conversation streams to renew their progress window
    /// up to this hard limit. Does not extend bounded runs or summary calls.
    #[must_use]
    pub fn with_stream_ceiling(mut self, millis: Option<NonZeroU32>) -> Self {
        self.stream_ceiling_ms = millis;
        self
    }

    /// Sets how transient provider failures are repeated and rescheduled.
    #[must_use]
    pub fn with_provider_retry(mut self, retry: ProviderRetry) -> Self {
        self.provider_retry = retry;
        self
    }

    /// Claims the next session, recovers unfinished work, and runs to a boundary.
    ///
    /// Supply a trusted Unix millisecond clock for durable deadlines. A suspended
    /// session can be inspected and woken with [`Store::resume_worker`].
    ///
    /// # Errors
    ///
    /// Returns an error if the worker could not read or save durable state.
    pub fn run_next(
        &self,
        store: &mut Store,
        provider: &mut dyn Provider,
        gateway: &mut Gateway<'_>,
        clock: &dyn Fn() -> i64,
    ) -> Result<Outcome, Error> {
        self.run_next_with(store, provider, gateway, clock, None)
    }

    /// Runs the next session and lets a trusted host finish its goals before releasing the lease.
    ///
    /// # Errors
    ///
    /// Returns an error if execution or finalization could not read or save its state.
    pub fn run_next_with<'run>(
        &self,
        store: &'run mut Store,
        provider: &'run mut dyn Provider,
        gateway: &'run mut Gateway<'_>,
        clock: &'run dyn Fn() -> i64,
        finalizer: Option<&'run mut dyn Finalizer>,
    ) -> Result<Outcome, Error> {
        self.run_next_until(store, provider, gateway, clock, finalizer, &|| false)
    }

    /// Runs a session until it completes, reaches a limit, or receives a stop request.
    ///
    /// The stop request is checked at model and tool boundaries. The worker
    /// records a suspension and requeues any claimed session before it returns.
    /// # Errors
    /// Returns an error if execution or suspension could not be recorded.
    pub fn run_next_until<'run>(
        &self,
        store: &'run mut Store,
        provider: &'run mut dyn Provider,
        gateway: &'run mut Gateway<'_>,
        clock: &'run dyn Fn() -> i64,
        finalizer: Option<&'run mut dyn Finalizer>,
        stopping: &'run dyn Fn() -> bool,
    ) -> Result<Outcome, Error> {
        self.run_next_observed(
            store,
            provider,
            gateway,
            clock,
            RunOptions {
                finalizer,
                stopping,
                on_draft: None,
            },
        )
    }

    /// Runs a session and reports draft replies from providers that stream.
    ///
    /// The draft callback receives the session, input sequence, and latest text.
    /// An absent value clears the draft when the model call settles.
    /// # Errors
    /// Returns an error if execution or suspension could not be recorded.
    pub fn run_next_observed<'run>(
        &self,
        store: &'run mut Store,
        provider: &'run mut dyn Provider,
        gateway: &'run mut Gateway<'_>,
        clock: &'run dyn Fn() -> i64,
        options: RunOptions<'run>,
    ) -> Result<Outcome, Error> {
        self.run_next_configured(store, provider, gateway, clock, options, None)
    }

    /// Runs a session with an optional, independently selected classifier.
    /// # Errors
    /// Returns an error if execution or suspension could not be recorded.
    pub fn run_next_configured<'run>(
        &self,
        store: &'run mut Store,
        provider: &'run mut dyn Provider,
        gateway: &'run mut Gateway<'_>,
        clock: &'run dyn Fn() -> i64,
        options: RunOptions<'run>,
        triage: Option<&'run mut model::triage::Classifier>,
    ) -> Result<Outcome, Error> {
        self.run_next_with_context(
            store,
            provider,
            gateway,
            clock,
            options,
            ContextOptions {
                triage,
                memory: None,
            },
        )
    }

    /// Runs a session with optional memory and triage selected by the host.
    /// # Errors
    /// Returns an error if the worker cannot save or retrieve authorized state.
    pub fn run_next_with_context<'run>(
        &self,
        store: &'run mut Store,
        provider: &'run mut dyn Provider,
        gateway: &'run mut Gateway<'_>,
        clock: &'run dyn Fn() -> i64,
        options: RunOptions<'run>,
        context: ContextOptions<'run>,
    ) -> Result<Outcome, Error> {
        self.run_next_routed(store, |_, _| Ok(provider), gateway, clock, options, context)
    }

    /// Claims a session and lets the host resolve its provider before starting the run.
    ///
    /// Saved model requests retain their original provider selection across recovery.
    ///
    /// # Errors
    /// Returns an error if the host cannot resolve a provider or the worker cannot save state.
    pub fn run_next_routed<'run>(
        &self,
        store: &'run mut Store,
        provider_for: impl FnOnce(&Store, &str) -> Result<&'run mut dyn Provider, Error>,
        gateway: &'run mut Gateway<'_>,
        clock: &'run dyn Fn() -> i64,
        options: RunOptions<'run>,
        context: ContextOptions<'run>,
    ) -> Result<Outcome, Error> {
        self.run_next_configured_gateway(
            store,
            provider_for,
            gateway,
            clock,
            options,
            context,
            |_, _| Ok(()),
        )
    }

    /// Configures the tool gateway for the claimed session before recovery and execution.
    ///
    /// # Errors
    ///
    /// Returns an error if the host cannot configure its tools or run the session.
    #[allow(
        clippy::too_many_arguments,
        reason = "Existing hosts configure the gateway and select a provider through this public entry point"
    )]
    pub fn run_next_configured_gateway<'run>(
        &self,
        store: &'run mut Store,
        provider_for: impl FnOnce(&Store, &str) -> Result<&'run mut dyn Provider, Error>,
        gateway: &'run mut Gateway<'_>,
        clock: &'run dyn Fn() -> i64,
        options: RunOptions<'run>,
        context: ContextOptions<'run>,
        configure: impl FnOnce(&str, &mut Gateway<'_>) -> Result<(), Error>,
    ) -> Result<Outcome, Error> {
        self.run_next_with_provider_route(
            store,
            |store, lease, _| provider_for(store, lease.session()).map(ProviderRoute::manual),
            gateway,
            clock,
            options,
            context,
            configure,
        )
    }

    /// Allows a host to pin an automatic model route under the claimed lease
    /// before the worker builds its request.
    /// # Errors
    /// Returns an error if the host cannot configure its provider or tools.
    #[allow(
        clippy::too_many_arguments,
        reason = "Route selection and gateway configuration have distinct callbacks under the claimed lease"
    )]
    pub fn run_next_with_provider_route<'run>(
        &self,
        store: &'run mut Store,
        provider_for: impl FnOnce(&mut Store, &Lease, i64) -> Result<ProviderRoute<'run>, Error>,
        gateway: &'run mut Gateway<'_>,
        clock: &'run dyn Fn() -> i64,
        options: RunOptions<'run>,
        context: ContextOptions<'run>,
        configure: impl FnOnce(&str, &mut Gateway<'_>) -> Result<(), Error>,
    ) -> Result<Outcome, Error> {
        match self.run_claimed(
            store,
            provider_for,
            gateway,
            clock,
            options,
            context,
            configure,
        ) {
            // Lease expiry is part of the protocol: another worker owns the session now and
            // resumes it from the last committed boundary, so this worker just steps aside.
            Err(error) if error.lost_lease() => Ok(Outcome::Suspended(LEASE_LOST)),
            result => result,
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "Mirrors run_next_with_provider_route, which maps its lease result"
    )]
    fn run_claimed<'run>(
        &self,
        store: &'run mut Store,
        provider_for: impl FnOnce(&mut Store, &Lease, i64) -> Result<ProviderRoute<'run>, Error>,
        gateway: &'run mut Gateway<'_>,
        clock: &'run dyn Fn() -> i64,
        options: RunOptions<'run>,
        context: ContextOptions<'run>,
        configure: impl FnOnce(&str, &mut Gateway<'_>) -> Result<(), Error>,
    ) -> Result<Outcome, Error> {
        if (options.stopping)() {
            return Ok(Outcome::Idle);
        }
        let now = clock();
        let duration = i64::from(self.limits.duration_ms);
        let deadline = now.checked_add(duration).ok_or(Error::Limits)?;
        store.reconcile(now)?;
        // Keep time to record a bounded operation's outcome after its deadline.
        let Some(lease) = store.claim_next_in(self.claim_scope, now, duration + 5_000)? else {
            return Ok(Outcome::Idle);
        };
        if let Err(error) = configure(lease.session(), gateway) {
            store.suspend_worker(&lease, "pinned_tool_unavailable", clock())?;
            return Err(error);
        }
        if !(options.stopping)() && !store.worker_pause_requested(lease.session())? {
            gateway.recover_before(store, &lease, clock, Some(deadline))?;
            gateway.recover_turn_tools(store, &lease, clock, deadline)?;
        }
        if (options.stopping)() {
            store.defer_worker(&lease, SHUTDOWN_REQUESTED, clock())?;
            return Ok(Outcome::Suspended(SHUTDOWN_REQUESTED));
        }
        if store.worker_pause_requested(lease.session())? {
            store.suspend_worker(&lease, "user_paused", clock())?;
            return Ok(Outcome::Suspended("user_paused"));
        }
        let routing = gateway.timings.start();
        let route = match provider_for(store, &lease, deadline) {
            Ok(provider) => provider,
            Err(error @ (Error::RoutingUnavailable | Error::RoutingClassifierFailed(_))) => {
                let reason = "model_routing_unavailable";
                let suspension = match error {
                    Error::RoutingClassifierFailed(code) => {
                        Suspension::with_detail(reason, classifier_failure_detail(code))
                    }
                    _ => Suspension::new(reason),
                };
                store.hold_worker(&lease, &suspension, clock())?;
                return Ok(Outcome::Suspended(reason));
            }
            Err(Error::ProviderUnavailable) => {
                // A missing configured connection cannot recover through HTTP retries.
                let reason = "provider_connection_unavailable";
                store.hold_worker(&lease, &Suspension::new(reason), clock())?;
                return Ok(Outcome::Suspended(reason));
            }
            Err(Error::SessionPolicyUnavailable) => {
                let reason = "session_policy_unavailable";
                store.hold_worker(&lease, &Suspension::new(reason), clock())?;
                return Ok(Outcome::Suspended(reason));
            }
            Err(error) => {
                store.suspend_worker(&lease, "provider_unavailable", clock())?;
                return Err(error);
            }
        };
        let finalizer = options
            .finalizer
            .filter(|finalizer| finalizer.enabled_for(store, lease.session()));
        let stream_ceiling_ms = self
            .stream_ceiling_ms
            .filter(|_| self.continuous && route.provider.monitors_stream_progress());
        let mut run = Run {
            routing: routing.map(|start| Timing::new(0, Operation::Route, start, false)),
            claim_scope: self.claim_scope,
            roadmaps: roadmap::Roadmaps::default(),
            store,
            lease,
            provider: route.provider,
            route_source: route.source,
            tool_profile: route.tools,
            route_requires_plan: route.requires_plan,
            gateway,
            finalizer,
            clock,
            stopping: options.stopping,
            on_draft: options.on_draft,
            summary_observer: self.summary_observer.clone(),
            triage: context.triage,
            memory: context.memory,
            deadline,
            limits: self.limits,
            history_bytes: self.history_bytes,
            window: self.window,
            model_timeout_ms: self
                .model_timeout_ms
                .map_or(self.limits.duration_ms, NonZeroU32::get),
            stream_ceiling_ms,
            continuous: self.continuous,
            retry: self.provider_retry,
            turns_left: self.limits.model_calls,
            tokens_left: self.limits.tokens,
            tools_left: self.limits.tool_calls,
        };
        run.advance()
    }
}

/// Settles one queued explorer cancellation without loading a provider or tool adapter.
/// A paused explorer remains paused; this activation is only for cancellation and audit.
/// # Errors
/// Returns an error if the claim, recovery, or audit write fails.
pub fn settle_explorer_cancellation(
    store: &mut Store,
    clock: &dyn Fn() -> i64,
) -> Result<Outcome, Error> {
    let Some(lease) = store.claim_explorer_cancellation(clock(), 5_000)? else {
        return Ok(Outcome::Idle);
    };
    recover_delegated_cancellation(store, &lease, clock)
}

/// Settles one implementation cancellation without a provider or tool adapter.
/// This recovery does not clear an operator pause.
/// # Errors
/// Returns an error if the claim, recovery, or audit write fails.
pub fn settle_implementation_cancellation(
    store: &mut Store,
    clock: &dyn Fn() -> i64,
) -> Result<Outcome, Error> {
    let Some(lease) = store.claim_implementation_cancellation(clock(), 5_000)? else {
        return Ok(Outcome::Idle);
    };
    recover_delegated_cancellation(store, &lease, clock)
}

fn recover_delegated_cancellation(
    store: &mut Store,
    lease: &Lease,
    clock: &dyn Fn() -> i64,
) -> Result<Outcome, Error> {
    let mut gateway = Gateway::new();
    gateway.recover_turn_tools(store, lease, clock, clock())?;
    store.import_inbox(lease, clock())?;
    // With no adapters, interrupted goal actions are recorded as unknown, not replayed.
    gateway.recover_before(store, lease, clock, None)?;
    store.finish_run(lease, RunOutcome::Cancelled, clock())?;
    Ok(Outcome::Finished)
}

/// A provider selected by the host before projection and context budgeting.
pub struct ProviderRoute<'run> {
    /// Model provider pinned for this activation.
    pub provider: &'run mut dyn Provider,
    /// The user message covered by automatic routing, or none for manual mode.
    pub source: Option<i64>,
    /// Advisory profile for initial tool exposure.
    pub tools: model::routing::ToolProfile,
    /// Whether the advisory semantic route requires a plan and coverage before completion.
    pub requires_plan: bool,
}

impl<'run> ProviderRoute<'run> {
    /// Preserves manual model selection.
    pub fn manual(provider: &'run mut dyn Provider) -> Self {
        Self {
            provider,
            source: None,
            tools: model::routing::ToolProfile::General,
            requires_plan: false,
        }
    }
}

/// Optional host controls for one worker activation.
pub struct RunOptions<'run> {
    /// A trusted host finalizer for settled goals.
    pub finalizer: Option<&'run mut dyn Finalizer>,
    /// Signals broker shutdown at model and tool boundaries.
    pub stopping: &'run dyn Fn() -> bool,
    /// Receives temporary model output keyed by session and model input.
    pub on_draft: Option<&'run mut DraftObserver<'run>>,
}

/// Optional context features chosen and authorized by the embedding host.
#[derive(Default)]
pub struct ContextOptions<'run> {
    /// Independently configured classifier for a delivered user message.
    pub triage: Option<&'run mut model::triage::Classifier>,
    /// Workspace memory enabled for this host worker.
    pub memory: Option<crate::memory::MemoryContext<'run>>,
}

/// Reports or clears the current draft for one model call.
pub type DraftObserver<'run> = dyn FnMut(&str, i64, Option<&str>) + 'run;

struct Run<'a, 'tool> {
    routing: Option<Timing>,
    claim_scope: harness_store::ClaimScope,
    roadmaps: roadmap::Roadmaps,
    store: &'a mut Store,
    lease: Lease,
    provider: &'a mut dyn Provider,
    route_source: Option<i64>,
    tool_profile: model::routing::ToolProfile,
    route_requires_plan: bool,
    gateway: &'a mut Gateway<'tool>,
    finalizer: Option<&'a mut dyn Finalizer>,
    clock: &'a dyn Fn() -> i64,
    stopping: &'a dyn Fn() -> bool,
    on_draft: Option<&'a mut DraftObserver<'a>>,
    summary_observer: Option<SummaryObserver>,
    triage: Option<&'a mut model::triage::Classifier>,
    memory: Option<crate::memory::MemoryContext<'a>>,
    deadline: i64,
    limits: Limits,
    history_bytes: usize,
    window: WindowPolicy,
    model_timeout_ms: u32,
    stream_ceiling_ms: Option<NonZeroU32>,
    continuous: bool,
    retry: ProviderRetry,
    turns_left: u32,
    tokens_left: u32,
    tools_left: u32,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct StoredClassification {
    output: model::triage::Output,
    within_budget: bool,
}

/// How the worker continues after the host rejects a goal or task proposal.
struct RejectionOutcome {
    /// The model may revise the proposal.
    retrying: bool,
    /// The request proceeds without verification.
    unverified: bool,
    /// The model receives another turn.
    followup: bool,
    /// Counts at the current rejection boundary, omitted for non-task reminders.
    budgets: Option<AdmissionBudgets>,
}

const STRUCTURAL_REJECTION_LIMIT: i64 = 2;
const DEFAULT_QUALIFICATION_LIMIT: i64 = 2;

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
struct RejectionBudget {
    rejections: i64,
    limit: i64,
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
struct AdmissionBudgets {
    structural: RejectionBudget,
    qualification: RejectionBudget,
}

impl AdmissionBudgets {
    fn exhausted(self) -> bool {
        self.structural.rejections >= self.structural.limit
            || self.qualification.rejections >= self.qualification.limit
    }

    fn reject(&mut self, class: RejectionClass) {
        match class {
            RejectionClass::Structural => self.structural.rejections += 1,
            RejectionClass::Qualification => self.qualification.rejections += 1,
        }
    }
}

impl RejectionOutcome {
    const UNVERIFIED: Self = Self {
        retrying: false,
        unverified: true,
        followup: true,
        budgets: None,
    };

    const RETRY: Self = Self {
        retrying: true,
        unverified: false,
        followup: true,
        budgets: None,
    };
}

fn rejection_payload(
    source_sequence: i64,
    proposal_sequence: Option<i64>,
    rules: bool,
    rejection: &Rejection,
    outcome: &RejectionOutcome,
) -> Result<Vec<u8>, Error> {
    let mut payload = json!({
        "source_sequence": source_sequence,
        "proposal_sequence": proposal_sequence,
        "code": rejection.code,
        "task_rules": rules,
        "retrying": outcome.retrying,
        "unverified": outcome.unverified,
    });
    if let Some(budgets) = outcome.budgets {
        payload["rejection_class"] = json!(rejection.class);
        payload["retry_budgets"] = json!(budgets);
    }
    if let Some(detail) = &rejection.detail {
        payload["detail"] = json!(detail);
    }
    Ok(serde_json::to_vec(&payload)?)
}

struct SelectedContext {
    delivered: i64,
    records: Vec<harness_store::ContextRecord>,
    conversation: Vec<i64>,
    required: Vec<i64>,
}

struct TurnRequest {
    through: i64,
    request: Request,
    required: Vec<i64>,
    conversation: Vec<i64>,
    progress: Vec<harness_store::ContextRecord>,
    progress_bytes: usize,
}

enum Wait {
    Elapsed,
    PastDeadline,
    Stopped(&'static str),
}

/// The provider's answer after transient failures were repeated.
struct Settled {
    response: Result<model::Response, model::Error>,
    /// Start of the attempt that produced the response.
    started: Instant,
}

impl Settled {
    /// Time only the final attempt, excluding any earlier backoff.
    fn timed_response(self) -> (Result<model::Response, model::Error>, Option<u32>) {
        let elapsed = self.started.elapsed().as_millis();
        let response = self.response.map_err(|mut error| {
            if error.code == "provider_deadline" {
                let phase = error
                    .detail
                    .as_deref()
                    .unwrap_or("The model request timed out.");
                error.detail = Some(format!("{phase} Elapsed {elapsed} ms."));
            }
            error
        });
        let duration_ms = u32::try_from(elapsed).ok();
        (response, duration_ms)
    }
}

/// What to do with the session after a provider failure.
enum Recovery {
    WakeLater {
        delay: Duration,
        reason: &'static str,
        detail: String,
    },
    Stop {
        detail: String,
    },
}

/// A pseudo-random share of a thousand, from the clock's sub-second part.
fn jitter_permille() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.subsec_nanos() % 1_000)
}

enum Step {
    Continue,
    Stop(&'static str),
    /// The provider failed this model input. Transient failures can be rescheduled.
    ProviderFailed {
        input: i64,
        error: model::Error,
    },
}

/// Reason recorded when the worker suspends for process shutdown.
pub const SHUTDOWN_REQUESTED: &str = "shutdown_requested";

/// Reason reported when another worker took over the session after this lease expired.
pub const LEASE_LOST: &str = "lease_lost";

impl Run<'_, '_> {
    fn dispatch_operator_command(&mut self) -> Result<bool, Error> {
        let Some((id, arguments)) = self.store.next_operator_command(self.lease.session())? else {
            return Ok(false);
        };
        let grant = TurnGrant {
            operator_command: Some(id),
            program_parent: None,
            input_sequence: 0,
            discovery_source: None,
            capability: Capability {
                name: "workspace.command",
                version: "1",
            },
        };
        let action_id = format!("operator:{id}");
        let call = Call {
            id: &action_id,
            name: grant.capability.name,
            arguments: serde_json::from_slice(&arguments)?,
        };
        self.gateway.execute_turn_tool(
            self.store,
            &self.lease,
            &grant,
            &call,
            self.clock,
            self.deadline,
        )?;
        Ok(true)
    }

    fn import_deliveries(&mut self) -> Result<(), Error> {
        let start = self.gateway.timings.start();
        let now = (self.clock)();
        let imported = self.store.import_inbox(&self.lease, now)?;
        if let Some(start) = start.filter(|_| imported > 0) {
            let session = self.lease.session();
            if let Ok(cursor) = self.store.event_cursor(session) {
                let mut inbox = Timing::new(cursor, Operation::Inbox, start, false);
                if let Ok(Some(arrival)) = self.store.message_arrival(session, cursor) {
                    if let Ok(wait) = u64::try_from(now.saturating_sub(arrival)) {
                        inbox.counts.insert("queue_ms", wait);
                    }
                }
                self.gateway.timings.report(session, inbox);
            }
        }
        if imported > 0 && self.stop_requested()?.is_none() {
            self.gateway
                .handle_import(self.store, self.lease.session(), imported)?;
        }
        Ok(())
    }

    // The source cursor is only known once context selection has completed.
    fn report_preparation(
        &mut self,
        through: i64,
        catalog: Option<Timing>,
        preparation: Option<Instant>,
    ) {
        for mut sample in self.routing.take().into_iter().chain(catalog) {
            sample.input = through;
            self.gateway.timings.report(self.lease.session(), sample);
        }
        self.gateway.timings.finish(
            self.lease.session(),
            through,
            Operation::Context,
            preparation,
            false,
        );
    }

    fn settle_pending_reply(&mut self) -> Result<(), Error> {
        // A provider can finish while the operator pauses. Decide the
        // saved text before appending the stop so history readers can
        // reach it. Never start a model call or tool during a pause.
        if let Some(output) = self.store.pending_reply(self.lease.session())? {
            let turn = self
                .store
                .latest_model_turn(self.lease.session())?
                .filter(|turn| turn.output_sequence == Some(output))
                .ok_or(harness_store::Error::TurnState)?;
            self.resume_turn(&turn)?;
        }
        Ok(())
    }

    fn advance(&mut self) -> Result<Outcome, Error> {
        loop {
            if let Some(reason) = self.stop_requested()? {
                self.settle_pending_reply()?;
                return self.suspend(reason);
            }
            self.renew_operation(self.limits.duration_ms)?;
            self.store
                .finish_cancellations(&self.lease, (self.clock)())?;
            self.import_deliveries()?;
            // These isolated sessions own exactly one child request. Import it
            // for the audit trail, but never start a cancelled model call.
            if matches!(
                self.claim_scope,
                harness_store::ClaimScope::Advisory
                    | harness_store::ClaimScope::Explorer
                    | harness_store::ClaimScope::Implementation
            ) && self.store.runnable_goals(self.lease.session())?.is_empty()
            {
                return self.end_activation();
            }
            if self.dispatch_operator_command()? {
                continue;
            }
            let catalog = self.gateway.timings.start();
            let Some(tools) = self.tool_definitions()? else {
                return self.suspend(PINNED_TOOL_UNAVAILABLE);
            };
            let latest = self.store.latest_model_turn(self.lease.session())?;
            if let Some(outcome) = self.defer_before_model(latest.as_ref())? {
                return Ok(outcome);
            }
            if latest.as_ref().is_none_or(|turn| turn.handled) && self.poll_qualification(false)? {
                continue;
            }
            let step = if let Some(turn) = latest.as_ref().filter(|turn| !turn.handled) {
                self.resume_turn(turn)?
            } else {
                let through = latest.as_ref().map_or(0, |turn| turn.source_through);
                let followup = latest.as_ref().is_some_and(|turn| turn.followup);
                let Some(turn_tools) = self.turn_tool_definitions()? else {
                    return self.suspend(PINNED_TOOL_UNAVAILABLE);
                };
                let catalog = catalog.map(|start| Timing::new(0, Operation::Catalog, start, false));
                let preparation = self.gateway.timings.start();
                let request = if self.continuous {
                    let retry = self.followup_retry(latest.as_ref())?;
                    self.continuous_request(through, followup, retry, tools, turn_tools)?
                } else {
                    Ok(self.build_request(through, followup, tools, turn_tools)?)
                };
                let request = match request {
                    Ok(Some(request)) => request,
                    Ok(None) => {
                        if self.poll_qualification(true)? {
                            continue;
                        }
                        if self.pending_qualification()?.is_some() {
                            self.store.defer_worker(
                                &self.lease,
                                "task_qualification_pending",
                                (self.clock)(),
                            )?;
                            return Ok(Outcome::Suspended("task_qualification_pending"));
                        }
                        return self.finish();
                    }
                    Err(reason) => return self.suspend(reason),
                };
                self.report_preparation(request.through, catalog, preparation);
                // Release the lease while the host owns the wake-up. Work is
                // incomplete, so do not verify goals or release their baselines.
                if followup
                    && self.gateway.reply_guard(&request.request)
                        == gateway::ReplyGuard::WaitForHost
                {
                    if let Some(reason) = self.stop_requested()? {
                        return self.suspend(reason);
                    }
                    return self.end_activation();
                }
                let owner_source = self.request_owner_source(latest.as_ref(), request.through)?;
                self.start_turn(request, owner_source)?
            };
            match step {
                Step::Continue => {}
                Step::Stop(reason) => {
                    if reason == "unknown_action" {
                        if let Some(host) = self.finalizer.as_deref_mut() {
                            host.review_uncertain(self.store, &self.lease)?;
                        }
                    }
                    return self.suspend(reason);
                }
                Step::ProviderFailed { input, error } => {
                    return self.suspend_after_provider_failure(input, &error);
                }
            }
        }
    }

    /// Release the session lease before a wait or a change of provider.
    /// Both paths persist the next wake-up before returning.
    fn defer_before_model(&mut self, latest: Option<&ModelTurn>) -> Result<Option<Outcome>, Error> {
        if let Some(turn) = latest.filter(|turn| turn.handled && turn.followup) {
            if self.store.suspend_for_turn_child(
                &self.lease,
                turn.input_sequence,
                (self.clock)(),
            )? {
                return Ok(Some(Outcome::Suspended("subagent_wait")));
            }
        }
        if self.needs_next_model_route(latest)? {
            // Reroute before choosing the next context window. The delivered
            // message remains durable across activations.
            self.store
                .defer_worker(&self.lease, "next_model_route", (self.clock)())?;
            return Ok(Some(Outcome::Suspended("next_model_route")));
        }
        Ok(None)
    }

    fn needs_next_model_route(&self, latest: Option<&ModelTurn>) -> Result<bool, Error> {
        let Some(source) = self.route_source else {
            return Ok(false);
        };
        let session = self.lease.session();
        let settled = self.store.settled_model_source(session)?;
        Ok(settled >= source
            && latest.is_none_or(|turn| turn.handled && !turn.followup)
            && self
                .store
                .latest_user_message(session)?
                .is_some_and(|(next, _)| next > settled))
    }

    fn followup_retry(&self, latest: Option<&ModelTurn>) -> Result<conversation::Retry, Error> {
        let Some(turn) = latest.filter(|turn| turn.followup) else {
            return Ok(conversation::Retry::default());
        };
        let session = self.lease.session();
        let input = turn.input_sequence;
        Ok(conversation::Retry {
            context: self
                .store
                .model_context_retry_pending(session, input)?
                .then_some(input),
            output_limit: self.store.model_output_reached_limit(session, input)?,
        })
    }

    fn pending_qualification(&self) -> Result<Option<harness_store::TaskQualification>, Error> {
        let Some((source, _)) = self.store.latest_user_message(self.lease.session())? else {
            return Ok(None);
        };
        Ok(self
            .store
            .pending_task_qualification(self.lease.session(), source)?)
    }

    fn poll_qualification(&mut self, wait: bool) -> Result<bool, Error> {
        let Some(pending) = self.pending_qualification()? else {
            return Ok(false);
        };
        let Some(host) = self.finalizer.as_deref_mut() else {
            return Ok(false);
        };
        let Some(decision) =
            host.poll_task_qualification(self.store, &self.lease, &pending, wait, self.deadline)?
        else {
            return Ok(false);
        };
        if let Err(rejection) = decision {
            let outcome = if pending.host_owned || host.host_owned_verification() {
                RejectionOutcome::UNVERIFIED
            } else {
                self.task_rejection_outcome(pending.source_sequence, &rejection)?
            };
            let payload = rejection_payload(
                pending.source_sequence,
                Some(pending.proposal_sequence),
                true,
                &rejection,
                &outcome,
            )?;
            self.store.record_deferred_goal_rejection(
                &self.lease,
                &payload,
                outcome.followup,
                (self.clock)(),
            )?;
        }
        Ok(true)
    }

    fn renew_operation(&mut self, millis: u32) -> Result<(), Error> {
        if self.continuous {
            let now = (self.clock)();
            let duration = i64::from(millis);
            self.deadline = now.checked_add(duration).ok_or(Error::Limits)?;
            self.store.renew(&self.lease, now, duration + 5_000)?;
        }
        Ok(())
    }

    fn suspend(&mut self, reason: &'static str) -> Result<Outcome, Error> {
        if reason == SHUTDOWN_REQUESTED {
            self.store
                .defer_worker(&self.lease, reason, (self.clock)())?;
        } else {
            self.store
                .suspend_worker(&self.lease, reason, (self.clock)())?;
        }
        Ok(Outcome::Suspended(reason))
    }

    /// Ends the activation after a provider failure, either with a delayed wake-up or with
    /// a suspension that carries the provider's explanation so the operator sees the cause.
    fn suspend_after_provider_failure(
        &mut self,
        input: i64,
        error: &model::Error,
    ) -> Result<Outcome, Error> {
        let now = (self.clock)();
        match self.provider_recovery(input, error)? {
            Recovery::WakeLater {
                delay,
                reason,
                detail,
            } => {
                if let Some(start) = self.gateway.timings.start() {
                    let mut sample = Timing::new(input, Operation::Requeue, start, false);
                    sample.counts.insert(
                        "scheduled_ms",
                        u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                    );
                    self.gateway.timings.report(self.lease.session(), sample);
                }
                let wake = now.saturating_add(i64::try_from(delay.as_millis()).unwrap_or(i64::MAX));
                self.store.defer_worker_until(
                    &self.lease,
                    &Suspension::with_detail(reason, &detail),
                    now,
                    wake,
                )?;
                Ok(Outcome::Suspended(reason))
            }
            Recovery::Stop { detail } => {
                self.store.suspend_worker_with_detail(
                    &self.lease,
                    &Suspension::with_detail(error.code, &detail),
                    now,
                )?;
                Ok(Outcome::Suspended(error.code))
            }
        }
    }

    /// Reopen the automatic retry budget only after sustained progress.
    /// The delivery cap also bounds loops that alternate tool calls and timeouts.
    fn deadline_retry(&self, input: i64) -> Result<bool, Error> {
        if self.retry.attempts == 0 {
            return Ok(false);
        }
        let session = self.lease.session();
        let delivery = if self.continuous {
            self.store
                .latest_model_turn(session)?
                .filter(|turn| turn.input_sequence == input && turn.source_through > 0)
                .map_or(input, |turn| turn.source_through)
        } else {
            input
        };
        let (wakes, completed) = self.store.deadline_progress(session, delivery)?;
        Ok(completed.is_none()
            || (self.continuous && wakes < 3 && completed.is_some_and(|count| count >= 3)))
    }

    /// Chooses between a delayed retry and a stop.
    fn provider_recovery(&self, input: i64, error: &model::Error) -> Result<Recovery, Error> {
        let session = self.lease.session();
        let cause = error.detail.as_deref().unwrap_or(error.code);
        if error.code == "provider_deadline" {
            let reason = error
                .detail
                .as_deref()
                .unwrap_or("The model request timed out.");
            if self.deadline_retry(input)? {
                return Ok(Recovery::WakeLater {
                    delay: self.retry.base,
                    reason: DEADLINE_RETRY_SCHEDULED,
                    detail: format!("Retrying automatically. {reason}"),
                });
            }
            return Ok(Recovery::Stop {
                detail: reason.to_owned(),
            });
        }
        if !error.is_transient() {
            return Ok(Recovery::Stop {
                detail: cause.to_owned(),
            });
        }
        let used = self
            .store
            .count_suspensions(session, input, PROVIDER_RETRY_SCHEDULED)?;
        if used >= self.retry.requeues {
            return Ok(Recovery::Stop {
                detail: format!(
                    "{cause}; automatic retries are exhausted. Send any message to retry."
                ),
            });
        }
        let delay = self.retry.requeue_delay.saturating_mul(1 << used.min(16));
        Ok(Recovery::WakeLater {
            delay,
            reason: PROVIDER_RETRY_SCHEDULED,
            detail: format!(
                "{cause}; retrying automatically in {} s ({} of {})",
                delay.as_secs(),
                used + 1,
                self.retry.requeues
            ),
        })
    }

    fn finish(&mut self) -> Result<Outcome, Error> {
        if let Some(reason) = self.stop_requested()? {
            return self.suspend(reason);
        }
        if let Some(finalizer) = self.finalizer.as_deref_mut() {
            if !finalizer.finish(self.store, &self.lease, self.clock, self.deadline)? {
                self.store
                    .defer_worker(&self.lease, "verification_time_limit", (self.clock)())?;
                return Ok(Outcome::Suspended("verification_time_limit"));
            }
        }
        self.end_activation()
    }

    fn end_activation(&mut self) -> Result<Outcome, Error> {
        self.store
            .finish_run(&self.lease, RunOutcome::Succeeded, (self.clock)())?;
        Ok(Outcome::Finished)
    }

    /// Both worker modes must present the same active instructions. A short
    /// history page may omit steering or contain only a clipped copy.
    fn select_context(&self, through: i64) -> Result<SelectedContext, Error> {
        let session = self.lease.session();
        let harness_store::ModelContext {
            mut records,
            conversation,
        } = self.store.project_model_context(
            session,
            through,
            self.limits.context_records,
            self.limits.context_bytes_per_record,
        )?;
        let delivered = records
            .iter()
            .filter(|item| item.delivery)
            .fold(through, |latest, item| latest.max(item.sequence));
        let settled = self.store.settled_model_source(session)?;
        let mut required = Vec::new();
        if self.claim_scope != harness_store::ClaimScope::Root {
            for instruction in self.store.child_steering_context(session, delivered)? {
                if instruction.sequence <= settled {
                    required.push(instruction.sequence);
                }
                records.retain(|item| item.sequence != instruction.sequence);
                records.push(instruction);
            }
        }
        records.sort_unstable_by_key(|item| item.sequence);
        required.extend(
            records
                .iter()
                .filter(|item| item.delivery && item.sequence > settled)
                .map(|item| item.sequence),
        );
        Ok(SelectedContext {
            delivered,
            records,
            conversation,
            required,
        })
    }

    fn build_request(
        &self,
        through: i64,
        followup: bool,
        tools: Vec<ToolDefinition>,
        turn_tools: Vec<TurnToolDefinition>,
    ) -> Result<Option<TurnRequest>, Error> {
        let session = self.lease.session();
        let SelectedContext {
            delivered: next_through,
            records: mut context,
            conversation,
            required,
        } = self.select_context(through)?;
        if next_through == through && !followup {
            return Ok(None);
        }
        let progress = if followup {
            self.store.unfinished_tool_progress(session)?
        } else {
            Vec::new()
        };
        let progress_bytes = if progress.is_empty() {
            0
        } else {
            PROGRESS_BYTES.min(self.history_bytes / 4)
        };
        let mut remaining_history = self.history_bytes - progress_bytes;
        let history_tool = gateway::SAVED_TOOL_RESULT;
        let history = if turn_tools
            .iter()
            .any(|tool| tool.name == history_tool.name && tool.version == history_tool.version)
        {
            let operations = self.store.tool_observations(session, history_tool.name)?;
            let sequence = context
                .last()
                .map_or(next_through, |record| record.sequence);
            tool_history(
                sequence,
                &operations,
                HISTORY_INDEX_BYTES.min(remaining_history / 3),
            )
        } else {
            None
        };
        if let Some(index) = &history {
            remaining_history -= index.text.len();
        }
        for record in &mut context {
            saved_context::project(self.store, session, &turn_tools, record)?;
        }
        if self.claim_scope == harness_store::ClaimScope::Implementation {
            saved_context::compact_patch_calls(session, &mut context);
        }
        cap_history(&mut context, &conversation, remaining_history);
        let mut messages = context
            .into_iter()
            .map(|item| Message {
                sequence: item.sequence,
                kind: item.kind,
                goal_id: item.goal_id,
                text: String::from_utf8_lossy(&item.bytes).into_owned(),
                truncated: item.truncated,
                action_id: item.action_id,
                action_state: item.action_state,
            })
            .collect::<Vec<_>>();
        add_progress(&mut messages, &progress, progress_bytes);
        messages.extend(history);
        let request = Request {
            schema: model::SCHEMA,
            session: self.lease.session().to_owned(),
            selection: self.provider.selection(),
            messages,
            tools,
            turn_tools,
            memory: Vec::new(),
            max_output_tokens: self.tokens_left.min(self.window.reply_limit(self.provider)),
            images: std::collections::BTreeMap::new(),
            response_cache: self.provider.response_cache(),
        };
        Ok(Some(TurnRequest {
            through: next_through,
            request,
            required,
            conversation,
            progress,
            progress_bytes,
        }))
    }

    fn request_owner_source(
        &self,
        previous: Option<&ModelTurn>,
        delivered: i64,
    ) -> Result<Option<i64>, Error> {
        let through = previous.map_or(0, |turn| turn.source_through);
        let unfinished = previous.filter(|turn| turn.followup);
        if delivered == through {
            return Ok(unfinished.and_then(|turn| turn.owner_source));
        }

        let source =
            self.store
                .model_delivery_owner_source(self.lease.session(), through, delivered)?;
        // Steering can arrive while work on another request is still in flight.
        // Attribute actions only if both parts name the same owner message.
        Ok(
            source
                .filter(|source| unfinished.is_none_or(|turn| turn.owner_source == Some(*source))),
        )
    }

    fn tool_definitions(&self) -> Result<Option<Vec<ToolDefinition>>, Error> {
        let mut definitions = Vec::new();
        for goal_id in self.store.runnable_goals(self.lease.session())? {
            for tool in self.store.goal_tools(goal_id)? {
                let pin = Capability {
                    name: &tool.name,
                    version: &tool.version,
                };
                let Some(adapter) = self.gateway.approved_adapter(pin) else {
                    return Ok(None);
                };
                if definitions.len() < MAX_TOOL_DEFINITIONS {
                    definitions.push(ToolDefinition {
                        goal_id,
                        name: tool.name,
                        version: tool.version,
                        description: adapter.description().to_owned(),
                        arguments: adapter.argument_schema(),
                    });
                }
            }
        }
        Ok(Some(definitions))
    }

    fn start_turn(&mut self, input: TurnRequest, owner_source: Option<i64>) -> Result<Step, Error> {
        let TurnRequest {
            through,
            mut request,
            required,
            conversation,
            progress,
            progress_bytes,
        } = input;
        if let Some(reason) = self.model_limit()? {
            return Ok(Step::Stop(reason));
        }
        if let Err(reason) = self.classify_message(through, &mut request)? {
            return Ok(Step::Stop(reason));
        }
        if let Some(memory) = &mut self.memory {
            let actor = self
                .store
                .session_owner(self.lease.session())?
                .ok_or(Error::Protocol)?;
            let start = self.gateway.timings.start();
            let capture = memory.apply(&actor, through, &mut request, (self.clock)());
            self.gateway.timings.finish(
                self.lease.session(),
                through,
                Operation::Memory,
                start,
                capture.is_err(),
            );
            if capture? {
                self.store
                    .record_memory_capture(&self.lease, through, (self.clock)())?;
            }
        }
        if let Some(reason) = self.model_limit()? {
            return Ok(Step::Stop(reason));
        }
        if self.continuous {
            while !conversation::fits_window(self.provider, &request, self.context_window()) {
                if request.memory.pop().is_none() {
                    return Ok(Step::Stop("model_context_limit"));
                }
            }
            self.append_saved_context(&mut request)?;
        } else if let Err(reason) = self.budget().fit(
            self.provider,
            &mut request,
            &required,
            &conversation,
            &progress,
            progress_bytes,
        ) {
            return Ok(Step::Stop(reason));
        }
        let Some(payload) = self.encode_request(&mut request)? else {
            return Ok(Step::Stop("projection_size_limit"));
        };
        let persist = self.gateway.timings.start();
        let sequence = self.store.begin_model_turn_for_owner_source(
            &self.lease,
            through,
            owner_source,
            &payload,
            (self.clock)(),
        )?;
        if let Some(start) = persist {
            let mut sample = Timing::new(sequence, Operation::Persist, start, false);
            sample.counts.insert("saved_bytes", payload.len() as u64);
            self.gateway.timings.report(self.lease.session(), sample);
        }
        self.call_model(sequence, request)
    }

    fn classify_message(
        &mut self,
        source: i64,
        request: &mut Request,
    ) -> Result<Result<(), &'static str>, Error> {
        let classification = match self.classification(source, request)? {
            Ok(Some(classification)) => classification,
            Ok(None) => return Ok(Ok(())),
            Err(reason) => return Ok(Err(reason)),
        };
        request.messages.push(Message {
            sequence: source,
            kind: "model_triage".to_owned(),
            goal_id: None,
            text: classification.route.name().to_owned(),
            truncated: false,
            action_id: None,
            action_state: None,
        });
        Ok(Ok(()))
    }

    fn classification(
        &mut self,
        source: i64,
        request: &Request,
    ) -> Result<Result<Option<model::triage::Output>, &'static str>, Error> {
        let input = if let Some(record) = self.store.triage_record(self.lease.session(), source)? {
            if let Some(digest) = record.response_digest {
                let saved: StoredClassification =
                    serde_json::from_slice(&self.store.payload(&digest)?)?;
                return Ok(Ok(saved.within_budget.then_some(saved.output)));
            }
            serde_json::from_slice(&self.store.payload(&record.request_digest)?)?
        } else {
            let Some(classifier) = &self.triage else {
                return Ok(Ok(None));
            };
            let Some(message) = request
                .messages
                .iter()
                .find(|message| message.kind == "message" && message.sequence == source)
            else {
                return Ok(Ok(None));
            };
            if !self.continuous && self.limits.model_calls < 2 {
                return Ok(Ok(None));
            }
            if !self.continuous && self.turns_left < 2 {
                return Ok(Err("model_call_limit"));
            }
            let input = model::triage::Input {
                selection: classifier.selection().clone(),
                message: message.clone(),
                max_output_tokens: self.limits.tokens.saturating_sub(1).min(128),
            };
            let needed = classifier
                .estimate_input_tokens(&input)
                .saturating_add(input.max_output_tokens);
            if !self.continuous && needed >= self.limits.tokens {
                return Ok(Ok(None));
            }
            let payload = serde_json::to_vec(&input)?;
            self.store
                .begin_triage(&self.lease, source, &payload, (self.clock)())?;
            input
        };
        self.call_classifier(source, &input)
            .map(|result| result.map(Some))
    }

    fn call_classifier(
        &mut self,
        source: i64,
        input: &model::triage::Input,
    ) -> Result<Result<model::triage::Output, &'static str>, Error> {
        let Some(classifier) = &mut self.triage else {
            return Ok(Err("triage_selection_changed"));
        };
        let needed = classifier
            .estimate_input_tokens(input)
            .saturating_add(input.max_output_tokens);
        if !self.continuous && needed >= self.limits.tokens {
            return Ok(Err("model_request_budget"));
        }
        if !self.continuous && self.turns_left < 2 {
            return Ok(Err("model_call_limit"));
        }
        if !self.continuous && self.tokens_left <= needed {
            return Ok(Err("token_limit"));
        }
        let remaining = self.deadline.saturating_sub((self.clock)());
        let millis = u64::try_from(remaining.max(0)).map_err(|_| Error::Limits)?;
        if millis == 0 {
            return Ok(Err("time_limit"));
        }
        if !self.continuous {
            self.turns_left -= 1;
        }
        let start = self.gateway.timings.start();
        let result = classifier.classify(input, Duration::from_millis(millis));
        if let Some(start) = start {
            let mut sample = Timing::new(source, Operation::Classify, start, result.is_err());
            if let Ok(output) = &result {
                sample.usage(output.usage);
            }
            self.gateway.timings.report(self.lease.session(), sample);
        }
        let result = match result {
            Ok(output) => output,
            Err(error) => return Ok(Err(error.code)),
        };
        let used = result
            .usage
            .input_tokens
            .saturating_add(result.usage.output_tokens);
        let saved = StoredClassification {
            within_budget: self.continuous
                || (used < self.tokens_left
                    && result.usage.output_tokens <= input.max_output_tokens),
            output: result,
        };
        self.store.finish_triage(
            &self.lease,
            source,
            &serde_json::to_vec(&saved)?,
            (self.clock)(),
        )?;
        if !saved.within_budget {
            return Ok(Err("provider_token_overrun"));
        }
        if !self.continuous {
            self.tokens_left -= used;
        }
        Ok(Ok(saved.output))
    }

    fn resume_turn(&mut self, turn: &ModelTurn) -> Result<Step, Error> {
        let mut request: Request = self.read_request(turn.input_sequence)?;
        if request.schema != model::SCHEMA || request.session != self.lease.session() {
            return Err(Error::Protocol);
        }
        if let Some(output_sequence) = turn.output_sequence {
            let response: Response = self.read_response(output_sequence)?;
            if response.schema != model::SCHEMA {
                return Err(Error::Protocol);
            }
            if self.continuous {
                self.checkpoint_deadline_retry(turn, &request)?;
            }
            return self.handle_response(turn, output_sequence, &request, &response.content);
        }
        if let Some(reason) = self.model_limit()? {
            return Ok(Step::Stop(reason));
        }
        let selection = self.provider.selection();
        if request.selection != selection {
            return self.retry_with_selected_model(turn, request, selection);
        }
        // An unanswered call has no effects to reconcile. A later delivery
        // changes its input. Use the ordinary projection and owner binding
        // on the next iteration instead of sending a stale request first.
        if self.continuous
            && self.store.has_undelivered_context(
                self.lease.session(),
                turn.input_sequence,
                i64::MAX,
            )?
        {
            self.store
                .supersede_unanswered(&self.lease, turn.input_sequence, (self.clock)())?;
            return Ok(Step::Continue);
        }
        if self.refresh_saved_request(turn, &mut request)? {
            let Some(payload) = self.encode_request(&mut request)? else {
                return Ok(Step::Stop("projection_size_limit"));
            };
            let sequence = self.store.refresh_model_request(
                &self.lease,
                turn.input_sequence,
                &payload,
                (self.clock)(),
            )?;
            return self.call_model(sequence, request);
        }
        if !self.continuous {
            if let Err(reason) = self.budget().check_replay(self.provider, &request) {
                return Ok(Step::Stop(reason));
            }
        }
        self.store
            .record_model_retry(&self.lease, turn.input_sequence, (self.clock)())?;
        self.call_model(turn.input_sequence, request)
    }

    fn retry_with_selected_model(
        &mut self,
        turn: &ModelTurn,
        mut request: Request,
        selection: model::Selection,
    ) -> Result<Step, Error> {
        // A provider change is never a fallback. The owner must have explicitly
        // selected this connection; replacement below checks the exact saved input.
        if request.selection.provider != selection.provider
            && self
                .store
                .session_connection(self.lease.session())?
                .as_deref()
                != Some(&selection.provider)
        {
            return Ok(Step::Stop("provider_selection_changed"));
        }
        request.selection = selection;
        self.refresh_saved_request(turn, &mut request)?;
        if !self.continuous {
            if let Err(reason) = self.budget().check_replay(self.provider, &request) {
                return Ok(Step::Stop(reason));
            }
        }
        let Some(payload) = self.encode_request(&mut request)? else {
            return Ok(Step::Stop("projection_size_limit"));
        };
        let Some(sequence) = self.store.replace_model_request(
            &self.lease,
            turn.input_sequence,
            &request.selection.provider,
            (
                &request.selection.model,
                request.selection.reasoning_effort.as_deref(),
            ),
            &payload,
            (self.clock)(),
        )?
        else {
            return Ok(Step::Stop("provider_selection_changed"));
        };
        self.call_model(sequence, request)
    }

    /// Protect continuous plain work from repeated tool cycles, including
    /// work without a roadmap. New deliveries and explicit retries start fresh.
    fn repeated_work(&self, through: i64) -> Result<bool, Error> {
        const LIMIT: u32 = 24;
        if self.finalizer.is_some()
            || !self.store.repeated_followups(&self.lease, through, LIMIT)?
        {
            return Ok(false);
        }
        Ok(self
            .gateway
            .host_status(self.store, self.lease.session())
            .is_some_and(|host| host["workspace_mode"] == "work"))
    }

    fn refresh_saved_request(
        &mut self,
        turn: &ModelTurn,
        request: &mut Request,
    ) -> Result<bool, Error> {
        if !self.continuous {
            return Ok(false);
        }
        // A pre-upgrade request can still contain a superseded step and
        // mandatory phase instructions. Reproject only the derived state.
        let previous = model::work_state(request);
        let mut refresh = previous.as_ref().is_none_or(|state| {
            state["continuation"]["action"].is_string() || state["planning_required"] == true
        });
        // A paused or requeued request may outlive a file revision check.
        let recheck = previous.as_ref().is_some_and(|state| {
            state["host"]["desktop"] == "project" && state["host"]["workspace_changes"].is_object()
        });
        if refresh || recheck {
            let state = self.work_state(request, turn.source_through)?;
            if let Some(saved) = request
                .messages
                .iter_mut()
                .rev()
                .find(|m| m.kind == work::WORK_STATE)
            {
                refresh |= *saved != state.message;
                *saved = state.message;
            } else {
                request.messages.insert(0, state.message);
            }
        }
        let timed_out = self
            .store
            .model_request_timed_out(self.lease.session(), turn.input_sequence)?;
        let reduced = timed_out
            && conversation::reduce_timed_out_request(
                self.provider,
                request,
                self.context_window(),
            )?;
        Ok(refresh || reduced)
    }

    fn stop_requested(&self) -> Result<Option<&'static str>, Error> {
        if (self.stopping)() {
            return Ok(Some(SHUTDOWN_REQUESTED));
        }
        Ok(self
            .store
            .worker_pause_requested(self.lease.session())?
            .then_some("user_paused"))
    }

    fn model_limit(&self) -> Result<Option<&'static str>, Error> {
        if let Some(reason) = self.stop_requested()? {
            return Ok(Some(reason));
        }
        Ok(if (self.clock)() >= self.deadline {
            Some("time_limit")
        } else if !self.continuous && self.turns_left == 0 {
            Some("model_call_limit")
        } else if !self.continuous && self.tokens_left == 0 {
            Some("token_limit")
        } else {
            None
        })
    }

    fn budget(&self) -> Budget {
        Budget {
            run_tokens: self.limits.tokens,
            remaining: self.tokens_left,
            window: self.window,
        }
    }

    fn call_model(&mut self, input: i64, mut request: Request) -> Result<Step, Error> {
        // Only delivered user events can supply images. Never interpret text, paths
        // or model output as authority to read a local file.
        let sequences: Vec<_> = request
            .messages
            .iter()
            .filter(|m| m.kind == "message")
            .map(|m| m.sequence)
            .collect();
        request.images =
            self.store
                .message_images(self.lease.session(), &sequences, 16 * 1024 * 1024)?;
        if !request.images.is_empty() {
            if !request.selection.supports_images() {
                return Ok(Step::Stop("image_input_unsupported"));
            }
            for message in &mut request.messages {
                if message.kind == "message"
                    && request
                        .images
                        .get(&message.sequence)
                        .is_some_and(Vec::is_empty)
                {
                    message
                        .text
                        .push_str("\n[Earlier images omitted due to size]");
                    request.images.remove(&message.sequence);
                }
            }
        }
        let result = self.complete_model(input, &request);
        if let Some(observer) = &mut self.on_draft {
            observer(self.lease.session(), input, None);
        }
        result
    }

    // Reserve the entire possible call before dispatch. No transaction or
    // lease renewal is needed while the transport waits for the next event.
    fn call_budget_ms(&self) -> u32 {
        self.stream_ceiling_ms
            .map_or(self.model_timeout_ms, NonZeroU32::get)
    }

    fn complete_model(&mut self, input: i64, request: &Request) -> Result<Step, Error> {
        self.renew_operation(self.call_budget_ms())?;
        let remaining = self.deadline.saturating_sub((self.clock)());
        let millis = u64::try_from(remaining.max(0)).map_err(|_| Error::Limits)?;
        if millis == 0 {
            return Ok(Step::Stop("time_limit"));
        }
        if !self.continuous {
            self.turns_left -= 1;
        }
        let timeout = Duration::from_millis(millis);
        let started = Instant::now();
        let response = self.request_model(input, request, timeout, 0);
        let settled = match self.retry_transient(input, request, response, started)? {
            Ok(settled) => settled,
            Err(reason) => return Ok(Step::Stop(reason)),
        };
        let (response, duration_ms) = settled.timed_response();
        let response = match response {
            Ok(response) => response,
            Err(error)
                if self.continuous
                    && error.code == "provider_context_overflow"
                    && !request
                        .messages
                        .iter()
                        .any(|message| message.kind == conversation::OVERFLOW_RETRY) =>
            {
                self.store
                    .retry_model_context(&self.lease, input, (self.clock)())?;
                return Ok(Step::Continue);
            }
            Err(error) => return Ok(Step::ProviderFailed { input, error }),
        };
        if response.schema != model::SCHEMA
            || response.model.is_empty()
            || response.request_id.is_empty()
        {
            return Ok(Step::Stop("invalid_provider_response"));
        }
        let payload = serde_json::to_vec(&response)?;
        if payload.len() > MAX_RECORD_BYTES {
            return Ok(Step::Stop("response_size_limit"));
        }
        let used = u64::from(response.usage.input_tokens) + u64::from(response.usage.output_tokens);
        let exceeded_output = self.provider.enforces_output_limit()
            && response.usage.output_tokens > request.max_output_tokens;
        let over_budget =
            !self.continuous && (used > u64::from(self.tokens_left) || exceeded_output);
        let persist = self.gateway.timings.start();
        if !over_budget
            && matches!(
                response.content,
                Content::Reply { .. } | Content::Waiting { .. }
            )
            && self.gateway.reply_guard(request) == gateway::ReplyGuard::Superseded
        {
            self.store.record_superseded_reply(
                &self.lease,
                input,
                &payload,
                (self.clock)(),
                duration_ms,
            )?;
        } else {
            self.store.record_model_response_with_duration(
                &self.lease,
                input,
                &payload,
                over_budget,
                (self.clock)(),
                duration_ms,
            )?;
        }
        if let Some(start) = persist {
            let mut sample = Timing::new(input, Operation::Persist, start, false);
            sample.counts.insert("saved_bytes", payload.len() as u64);
            self.gateway.timings.report(self.lease.session(), sample);
        }
        if over_budget {
            return Ok(Step::Stop("provider_token_overrun"));
        }
        if !self.continuous {
            self.tokens_left -= u32::try_from(used).map_err(|_| Error::Limits)?;
        }
        Ok(Step::Continue)
    }

    /// Repeats a transient provider failure with exponential backoff and jitter. The wait
    /// honors the provider's `Retry-After`, the run deadline and stop or pause requests,
    /// and holds neither a transaction nor more lease than the renewal below covers.
    fn retry_transient(
        &mut self,
        input: i64,
        request: &Request,
        mut response: Result<model::Response, model::Error>,
        mut started: Instant,
    ) -> Result<Result<Settled, &'static str>, Error> {
        let mut repeats = 0;
        while let Err(error) = &response {
            if matches!(error.code, "user_paused" | SHUTDOWN_REQUESTED) {
                return Ok(Err(error.code));
            }
            // Invalid interactive output has no committed actions. It shares the
            // in-run budget but cannot schedule later wakes. Deadlines need a smaller request.
            let repeat = match error.code {
                "provider_output_shape" => self.continuous,
                "provider_deadline" => false,
                _ => error.is_transient(),
            };
            if !repeat || repeats >= self.retry.attempts {
                break;
            }
            let delay = self.backoff_delay(error, repeats);
            let waiting = self.gateway.timings.start();
            let waited = self.wait_for_retry(delay);
            self.gateway.timings.finish(
                self.lease.session(),
                input,
                Operation::Retry,
                waiting,
                !matches!(waited, Ok(Wait::Elapsed)),
            );
            match waited? {
                Wait::Elapsed => {}
                Wait::PastDeadline => break,
                Wait::Stopped(reason) => return Ok(Err(reason)),
            }
            self.store
                .record_model_retry(&self.lease, input, (self.clock)())?;
            repeats += 1;
            self.renew_operation(self.call_budget_ms())?;
            let remaining = self.deadline.saturating_sub((self.clock)());
            let millis = u64::try_from(remaining.max(0)).map_err(|_| Error::Limits)?;
            if millis == 0 {
                break;
            }
            if let Some(observer) = &mut self.on_draft {
                observer(self.lease.session(), input, None);
            }
            started = Instant::now();
            response = self.request_model(input, request, Duration::from_millis(millis), repeats);
        }
        Ok(Ok(Settled { response, started }))
    }

    /// Doubles from the base wait, adds up to a quarter in jitter, and never waits less
    /// than the provider asked or more than the cap.
    fn backoff_delay(&self, error: &model::Error, repeats: u32) -> Duration {
        let doubled = self.retry.base.saturating_mul(1 << repeats.min(16));
        let jitter = doubled.mul_f64(f64::from(jitter_permille()) / 4_000.0);
        let delay = doubled.saturating_add(jitter);
        error
            .retry_after
            .map_or(delay, |asked| delay.max(asked))
            .min(self.retry.cap)
    }

    /// Sleeps in short slices so a stop or pause request ends the wait. Returns the stop
    /// reason, or declines to wait when the delay would pass the run deadline.
    fn wait_for_retry(&mut self, delay: Duration) -> Result<Wait, Error> {
        let millis = i64::try_from(delay.as_millis()).map_err(|_| Error::Limits)?;
        if self.continuous {
            // The lease must outlive the wait and the next call.
            self.renew_operation(
                u32::try_from(millis)
                    .unwrap_or(u32::MAX)
                    .saturating_add(self.call_budget_ms()),
            )?;
        } else if (self.clock)().saturating_add(millis) >= self.deadline {
            return Ok(Wait::PastDeadline);
        }
        let until = Instant::now() + delay;
        loop {
            if let Some(reason) = self.stop_requested()? {
                return Ok(Wait::Stopped(reason));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(Wait::Elapsed);
            }
            std::thread::sleep(left.min(BACKOFF_SLICE));
        }
    }

    fn request_model(
        &mut self,
        input: i64,
        request: &Request,
        timeout: Duration,
        retry: u32,
    ) -> Result<model::Response, model::Error> {
        let start = self.gateway.timings.start();
        let result = self.invoke_provider(input, request, timeout);
        if let Some(start) = start {
            let mut sample = Timing::new(input, Operation::Model, start, result.is_err());
            sample.model(request, result.as_ref().ok(), self.context_window());
            sample.counts.insert("retry_index", retry.into());
            if matches!(&result, Err(error) if matches!(error.code, "user_paused" | SHUTDOWN_REQUESTED))
            {
                sample.counts.insert("cancelled", 1);
                sample.failed = false;
            }
            self.gateway.timings.report(self.lease.session(), sample);
        }
        result
    }

    fn invoke_provider(
        &mut self,
        input: i64,
        request: &Request,
        timeout: Duration,
    ) -> Result<model::Response, model::Error> {
        let publish = self.gateway.reply_guard(request) == gateway::ReplyGuard::Publish
            && !self.hold_review_draft(request);
        let monitored = self.stream_ceiling_ms.is_some();
        if !monitored && self.on_draft.is_none() {
            return self.provider.complete(request, timeout);
        }
        let session = self.lease.session();
        let mut draft = |text: &str| {
            if let Some(observer) = self.on_draft.as_mut().filter(|_| publish) {
                observer(session, input, Some(text));
            }
        };
        if !monitored {
            return self
                .provider
                .complete_with_progress(request, timeout, &mut draft);
        }

        let mut next_poll = Instant::now();
        let mut check = || {
            if (self.stopping)() {
                return Err(model::Error::new(SHUTDOWN_REQUESTED));
            }
            let now = Instant::now();
            if now >= next_poll {
                next_poll = now + Duration::from_millis(250);
                if self
                    .store
                    .worker_pause_requested(session)
                    .map_err(|_| model::Error::new("pause_check_failed"))?
                {
                    return Err(model::Error::new("user_paused"));
                }
            }
            Ok(())
        };
        self.provider.complete_streaming(
            request,
            Duration::from_millis(u64::from(self.model_timeout_ms)),
            timeout,
            &mut draft,
            &mut check,
        )
    }

    fn handle_response(
        &mut self,
        turn: &ModelTurn,
        output: i64,
        request: &Request,
        content: &Content,
    ) -> Result<Step, Error> {
        let (followup, step) = match content {
            Content::Reply { .. } => {
                if let Some(step) = self.review_reply(turn)? {
                    return Ok(step);
                }
                (false, Step::Continue)
            }
            Content::Commentary => {
                let previous = self
                    .store
                    .preceding_handled_output(self.lease.session(), turn)?
                    .map(|sequence| self.read_response(sequence))
                    .transpose()?;
                if previous.is_some_and(|response| matches!(response.content, Content::Commentary))
                {
                    (false, Step::Stop("repeated_commentary_without_action"))
                } else {
                    (true, Step::Continue)
                }
            }
            Content::Waiting { .. } => (false, Step::Continue),
            Content::Work { calls, progress } if calls.is_empty() => {
                if !work::has_task_updates(progress)
                    && self.preceding_plan(turn)?.is_some_and(|previous| {
                        !work::reopens_investigation(request, &previous, progress)
                    })
                {
                    (false, Step::Stop("repeated_plan_without_action"))
                } else {
                    (true, Step::Continue)
                }
            }
            Content::GoalRequest { source_sequence } => {
                return self.handle_goal_proposal(turn, request, *source_sequence, None);
            }
            Content::TaskProfile {
                source_sequence, ..
            } => {
                return self.handle_task_profile(turn, request, *source_sequence);
            }
            Content::TaskRequest {
                source_sequence,
                rules,
                coverage,
            } => {
                return self.handle_goal_proposal(
                    turn,
                    request,
                    *source_sequence,
                    Some((rules, coverage)),
                );
            }
            // A reply cut off at its output limit is retried once with more room.
            Content::Limit
                if self.continuous
                    && !request
                        .messages
                        .iter()
                        .any(|message| message.kind == conversation::OUTPUT_LIMIT_RETRY) =>
            {
                (true, Step::Continue)
            }
            Content::Limit => (false, Step::Stop("provider_output_limit")),
            Content::Blocked => (false, Step::Stop("provider_blocked")),
            Content::Tools { calls } => {
                let stopped = self.dispatch_proposals(output, calls, |run, id, proposal| {
                    run.dispatch_proposal(id, request, proposal)
                })?;
                return self.finish_proposals(turn, stopped);
            }
            Content::TurnTools { calls } | Content::Work { calls, .. } => {
                let stopped = self.dispatch_turn_proposals(output, calls, request, turn)?;
                return self.finish_proposals(turn, stopped);
            }
        };
        self.store
            .finish_model_turn(&self.lease, turn.input_sequence, followup, (self.clock)())?;
        Ok(step)
    }

    /// Accepts one profile selection for the advertised current request.
    /// The selection only supplies instructions; it grants no tools or goal.
    fn handle_task_profile(
        &mut self,
        turn: &ModelTurn,
        request: &Request,
        source: i64,
    ) -> Result<Step, Error> {
        let advertised = request
            .messages
            .iter()
            .rev()
            .find(|message| message.kind == work::WORK_STATE)
            .and_then(|message| serde_json::from_str::<serde_json::Value>(&message.text).ok())
            .and_then(|state| {
                state
                    .get("task_profile_source")
                    .and_then(serde_json::Value::as_i64)
            });
        let current = self
            .store
            .latest_user_message(self.lease.session())?
            .map(|(sequence, _)| sequence);
        let valid = advertised == Some(source)
            && current == Some(source)
            && self.saved_task_profile(source)?.is_none();
        self.store
            .finish_model_turn(&self.lease, turn.input_sequence, valid, (self.clock)())?;
        if valid {
            Ok(Step::Continue)
        } else {
            Ok(Step::Stop("invalid_task_profile"))
        }
    }

    fn finish_proposals(
        &mut self,
        turn: &ModelTurn,
        stopped: Option<&'static str>,
    ) -> Result<Step, Error> {
        let (followup, step) = match stopped {
            Some(reason @ ("unknown_action" | "empty_tool_response")) => {
                (false, Step::Stop(reason))
            }
            Some(reason) => return Ok(Step::Stop(reason)),
            None => (true, Step::Continue),
        };
        self.store
            .finish_model_turn(&self.lease, turn.input_sequence, followup, (self.clock)())?;
        Ok(step)
    }

    fn handle_goal_proposal(
        &mut self,
        turn: &ModelTurn,
        request: &Request,
        sequence: i64,
        rules: Option<(&serde_json::Value, &[model::task_profile::CoverageItem])>,
    ) -> Result<Step, Error> {
        if (self.clock)() >= self.deadline {
            return Ok(Step::Stop("time_limit"));
        }
        let now = (self.clock)();
        let visible = request.messages.iter().any(|message| {
            message.sequence == sequence && message.kind == "message" && !message.truncated
        });
        // A model can continue ordinary work while qualification is pending,
        // but cannot start a second job for the same request.
        if rules.is_some() && self.pending_qualification()?.is_some() {
            self.store
                .suppress_repeated_task_proposal(&self.lease, turn.input_sequence, now)?;
            return Ok(Step::Continue);
        }
        let decision = match (visible, self.finalizer.as_deref_mut()) {
            (true, Some(host)) => match rules {
                Some((rules, coverage)) => host.start_task_qualification(
                    self.store,
                    &self.lease,
                    &TaskProposal {
                        source_sequence: sequence,
                        rules,
                        coverage,
                        messages: &request.messages,
                    },
                    turn.output_sequence.ok_or(Error::Protocol)?,
                    self.deadline,
                )?,
                None => host
                    .propose_goal(self.store, &self.lease, sequence, now)?
                    .map(|()| TaskDisposition::Admitted)
                    .map_err(Rejection::from),
            },
            (true, None) => Err("goal_proposals_disabled".into()),
            (false, _) => Err("goal_source_not_visible".into()),
        };
        match decision {
            Ok(TaskDisposition::Admitted) => {
                self.store
                    .finish_model_turn(&self.lease, turn.input_sequence, false, now)?;
            }
            Ok(TaskDisposition::Pending { baseline_revision }) => {
                let pending = harness_store::TaskQualification {
                    source_sequence: sequence,
                    proposal_sequence: turn.output_sequence.ok_or(Error::Protocol)?,
                    baseline_revision,
                    host_owned: false,
                };
                self.store.start_task_qualification(
                    &self.lease,
                    turn.input_sequence,
                    &pending,
                    (self.clock)(),
                )?;
            }
            Err(rejection) => {
                let outcome = if rules.is_some() {
                    self.task_rejection_outcome(sequence, &rejection)?
                } else {
                    RejectionOutcome::RETRY
                };
                let payload = rejection_payload(
                    sequence,
                    turn.output_sequence,
                    rules.is_some(),
                    &rejection,
                    &outcome,
                )?;
                self.store.record_goal_rejection(
                    &self.lease,
                    turn.input_sequence,
                    &payload,
                    outcome.followup,
                    (self.clock)(),
                )?;
            }
        }
        Ok(Step::Continue)
    }

    /// Decides how a rejected task proposal continues for the current request.
    fn task_rejection_outcome(
        &self,
        sequence: i64,
        rejection: &Rejection,
    ) -> Result<RejectionOutcome, Error> {
        let current = self
            .store
            .latest_user_message(self.lease.session())?
            .map_or(sequence, |(sequence, _)| sequence);
        if rejection.code == TASK_ALREADY_ACCEPTED {
            // The model gets one reminder to edit; a second repeat ends the turn,
            // which asks the host to check the result as before.
            let repeats = self
                .store
                .repeated_task_proposals(self.lease.session(), current)?
                + 1;
            return Ok(RejectionOutcome {
                retrying: repeats == 1,
                unverified: false,
                followup: repeats == 1,
                budgets: None,
            });
        }
        let (structural, qualification) = self
            .store
            .task_rejection_counts(self.lease.session(), current)?;
        let threshold = self
            .finalizer
            .as_deref()
            .and_then(Finalizer::unverified_after_rejections);
        let mut budgets = AdmissionBudgets {
            structural: RejectionBudget {
                rejections: structural,
                limit: STRUCTURAL_REJECTION_LIMIT,
            },
            qualification: RejectionBudget {
                rejections: qualification,
                limit: threshold.unwrap_or(DEFAULT_QUALIFICATION_LIMIT).max(1),
            },
        };
        let already_exhausted = budgets.exhausted()
            || self
                .store
                .task_admission_decision(self.lease.session(), current)?
                .is_some();
        budgets.reject(rejection.class);
        let exhausted =
            already_exhausted || budgets.exhausted() || rejection.code == "task_baseline_lost";
        let retrying = !exhausted;
        let unverified = threshold.is_some() && exhausted;
        // Terminal fallback can only be offered once, even if the next code belongs
        // to the other budget. Strict hosts never permit unverified continuation.
        Ok(RejectionOutcome {
            retrying,
            unverified,
            followup: retrying || (unverified && !already_exhausted),
            budgets: Some(budgets),
        })
    }

    fn dispatch_proposals<T>(
        &mut self,
        output: i64,
        calls: &[T],
        dispatch: impl Fn(&mut Self, &str, &T) -> Result<bool, Error>,
    ) -> Result<Option<&'static str>, Error> {
        if calls.is_empty() {
            return Ok(Some("empty_tool_response"));
        }
        for (index, proposal) in calls.iter().enumerate() {
            let id = match self.admit_proposal(output, index)? {
                Admission::Skip => continue,
                Admission::Interrupted(reason) | Admission::Exhausted(reason) => {
                    return Ok(Some(reason));
                }
                Admission::Run(id) => id,
            };
            if dispatch(self, &id, proposal)? {
                return Ok(Some("unknown_action"));
            }
        }
        Ok(None)
    }

    /// Decides whether the proposal at `index` may start, and charges the tool budget.
    fn admit_proposal(&mut self, output: i64, index: usize) -> Result<Admission, Error> {
        if let Some(reason) = self.stop_requested()? {
            return Ok(Admission::Interrupted(reason));
        }
        let id = format!("model:{}:{output}:{index}", self.lease.session());
        let prior = self.store.action(&id)?.map(|action| action.state);
        let prior = match prior {
            Some(state) => Some(state),
            None => self.store.turn_action(&id)?.map(|action| action.state),
        };
        if let Some(state) = prior {
            return Ok(
                if matches!(state, ActionState::Unknown | ActionState::Dispatched) {
                    Admission::Exhausted("unknown_action")
                } else {
                    Admission::Skip
                },
            );
        }
        if self.store.tool_rejected(self.lease.session(), &id)? {
            return Ok(Admission::Skip);
        }
        self.renew_operation(self.limits.duration_ms)?;
        if (self.clock)() >= self.deadline {
            return Ok(Admission::Exhausted("time_limit"));
        }
        if !self.continuous {
            if self.tools_left == 0 {
                return Ok(Admission::Exhausted("tool_call_limit"));
            }
            self.tools_left -= 1;
        }
        Ok(Admission::Run(id))
    }

    /// Dispatches turn-tool proposals in order. A contiguous run of concurrent reads is
    /// staged, then committed and executed together. Any other call, a refused read, or the
    /// end of the proposals closes the run first, so records stay in proposal order.
    fn dispatch_turn_proposals(
        &mut self,
        output: i64,
        calls: &[TurnProposal],
        request: &Request,
        turn: &ModelTurn,
    ) -> Result<Option<&'static str>, Error> {
        if calls.is_empty() {
            return Ok(Some("empty_tool_response"));
        }
        let mut staged: Vec<StagedRead<'_>> = Vec::new();
        for (index, proposal) in calls.iter().enumerate() {
            let id = match self.admit_proposal(output, index)? {
                Admission::Skip => continue,
                // A stop request means staged calls never start; they stay unrecorded.
                Admission::Interrupted(reason) => return Ok(Some(reason)),
                Admission::Exhausted(reason) => {
                    let unknown = self.run_staged_reads(turn, &mut staged)?;
                    return Ok(Some(if unknown { "unknown_action" } else { reason }));
                }
                Admission::Run(id) => id,
            };
            let concurrent = advertised_turn_tool(request, proposal).filter(|tool| {
                self.gateway.is_concurrent_read(Capability {
                    name: &tool.name,
                    version: &tool.version,
                })
            });
            if let Some(tool) = concurrent {
                match self.screen_turn_proposal(&id, request, turn, proposal)? {
                    Screen::Ready => staged.push(StagedRead { id, tool, proposal }),
                    Screen::Refused(code, hint) => {
                        if self.run_staged_reads(turn, &mut staged)? {
                            return Ok(Some("unknown_action"));
                        }
                        self.reject(&id, code, hint)?;
                    }
                }
                continue;
            }
            if self.run_staged_reads(turn, &mut staged)?
                || self.dispatch_turn_proposal(&id, request, turn, proposal)?
            {
                return Ok(Some("unknown_action"));
            }
        }
        Ok(self
            .run_staged_reads(turn, &mut staged)?
            .then_some("unknown_action"))
    }

    /// Commits and executes the staged reads together, then empties the stage.
    /// Returns whether any call ended with an unknown outcome.
    fn run_staged_reads(
        &mut self,
        turn: &ModelTurn,
        staged: &mut Vec<StagedRead<'_>>,
    ) -> Result<bool, Error> {
        if staged.is_empty() {
            return Ok(false);
        }
        let calls: Vec<TurnCall<'_>> = staged
            .iter()
            .map(|read| {
                turn_call(
                    &read.id,
                    turn.input_sequence,
                    read.tool,
                    read.proposal,
                    self.discovery_source(),
                )
            })
            .collect();
        let results = self.gateway.execute_turn_reads(
            self.store,
            &self.lease,
            &calls,
            self.clock,
            self.deadline,
        );
        let mut unknown = false;
        for (read, result) in staged.iter().zip(results) {
            unknown |= self.resolve_dispatch(&read.id, result.map(|action| action.state))?;
        }
        staged.clear();
        Ok(unknown)
    }

    fn dispatch_proposal(
        &mut self,
        id: &str,
        request: &Request,
        proposal: &Proposal,
    ) -> Result<bool, Error> {
        let Some(tool) = request
            .tools
            .iter()
            .find(|tool| tool.goal_id == proposal.goal_id && tool.name == proposal.name)
        else {
            self.reject(id, "tool_not_advertised", None)?;
            return Ok(false);
        };
        let Some(goal) = self.store.goal(proposal.goal_id)?.filter(|goal| {
            goal.session == self.lease.session()
                && matches!(goal.status, GoalStatus::Queued | GoalStatus::Running)
        }) else {
            self.reject(id, "goal_unavailable", None)?;
            return Ok(false);
        };
        let capability = Capability {
            name: &tool.name,
            version: &tool.version,
        };
        let grant = Grant {
            goal_id: proposal.goal_id,
            actor: &goal.owner,
            capabilities: &[capability],
        };
        let call = Call {
            id,
            name: &proposal.name,
            arguments: proposal.arguments.clone(),
        };
        let result = self.gateway.execute_before(
            self.store,
            &self.lease,
            &grant,
            &call,
            self.clock,
            Some(self.deadline),
        );
        self.resolve_dispatch(id, result.map(|action| action.state))
    }

    fn dispatch_turn_proposal(
        &mut self,
        id: &str,
        request: &Request,
        turn: &ModelTurn,
        proposal: &TurnProposal,
    ) -> Result<bool, Error> {
        match self.screen_turn_proposal(id, request, turn, proposal)? {
            Screen::Refused(code, hint) => {
                self.reject(id, code, hint)?;
                Ok(false)
            }
            Screen::Ready => {
                let tool = advertised_turn_tool(request, proposal).ok_or(Error::Protocol)?;
                let TurnCall { grant, call } = turn_call(
                    id,
                    turn.input_sequence,
                    tool,
                    proposal,
                    self.discovery_source(),
                );
                let result = self.gateway.execute_turn_tool(
                    self.store,
                    &self.lease,
                    &grant,
                    &call,
                    self.clock,
                    self.deadline,
                );
                match result {
                    Ok(gateway::Dispatch::Program(program, bytes)) => self.execute_program(
                        id,
                        request,
                        turn,
                        &proposal.arguments,
                        program.as_ref(),
                        bytes,
                    ),
                    Ok(gateway::Dispatch::Recorded(action)) => {
                        Ok(action.state == ActionState::Unknown)
                    }
                    Err(error) => self.resolve_dispatch(id, Err(error)),
                }
            }
        }
    }

    /// Checks a turn proposal and runs the host's qualification before it may dispatch.
    /// It records no rejection itself, so a caller can close earlier work first.
    fn screen_turn_proposal(
        &mut self,
        id: &str,
        request: &Request,
        turn: &ModelTurn,
        proposal: &TurnProposal,
    ) -> Result<Screen, Error> {
        let Some(tool) = advertised_turn_tool(request, proposal) else {
            return Ok(Screen::Refused(unoffered_code(request, proposal), None));
        };
        let call = turn_call(
            id,
            turn.input_sequence,
            tool,
            proposal,
            self.discovery_source(),
        );
        self.screen_selected_call(request, turn, proposal, &call)
    }

    // Direct and program selection differ. Qualification and validation stay shared.
    fn screen_selected_call(
        &mut self,
        request: &Request,
        turn: &ModelTurn,
        proposal: &TurnProposal,
        selected: &TurnCall<'_>,
    ) -> Result<Screen, Error> {
        let input_sequence = turn.input_sequence;
        let output_sequence = turn.output_sequence.ok_or(Error::Protocol)?;
        let TurnCall { grant, call } = selected;
        // Static validation must precede baseline capture and model review.
        if let Err(error) = self.gateway.validate_turn_tool(grant, call) {
            let hint = if let gateway::Error::InvalidArguments(code) = &error {
                self.gateway
                    .approved_turn_adapter(grant.capability)
                    .and_then(|tool| tool.validation_hint(&call.arguments, code))
            } else {
                None
            };
            return Ok(Screen::Refused(refusal_code(error)?, hint));
        }
        if let Some(host) = self.finalizer.as_deref_mut() {
            if let Some(decision) = host.start_work_qualification(
                self.store,
                &self.lease,
                request,
                proposal,
                output_sequence,
                self.deadline,
            )? {
                let (source_sequence, _) = self
                    .store
                    .latest_user_message(self.lease.session())?
                    .ok_or(Error::Protocol)?;
                match decision {
                    Ok(TaskDisposition::Pending { baseline_revision }) => {
                        self.store.start_task_qualification(
                            &self.lease,
                            input_sequence,
                            &harness_store::TaskQualification {
                                source_sequence,
                                proposal_sequence: output_sequence,
                                baseline_revision,
                                host_owned: true,
                            },
                            (self.clock)(),
                        )?;
                    }
                    Ok(TaskDisposition::Admitted) => {}
                    Err(rejection) => {
                        let payload = rejection_payload(
                            source_sequence,
                            Some(output_sequence),
                            true,
                            &rejection,
                            &RejectionOutcome::UNVERIFIED,
                        )?;
                        self.store.record_deferred_goal_rejection(
                            &self.lease,
                            &payload,
                            true,
                            (self.clock)(),
                        )?;
                    }
                }
            }
        }
        if let Some(host) = self.finalizer.as_deref() {
            if !host.allow_turn_tool(self.store, self.lease.session(), proposal)? {
                return Ok(Screen::Refused("qualified_task_required", None));
            }
        }
        Ok(Screen::Ready)
    }

    fn resolve_dispatch(
        &mut self,
        id: &str,
        result: Result<ActionState, gateway::Error>,
    ) -> Result<bool, Error> {
        match result {
            Ok(state) => Ok(state == ActionState::Unknown),
            Err(error) => {
                self.reject(id, refusal_code(error)?, None)?;
                Ok(false)
            }
        }
    }

    fn reject(&mut self, id: &str, code: &str, hint: Option<String>) -> Result<(), Error> {
        let mut payload = json!({"action_id": id, "code": code});
        if code == tools::NOT_LOADED {
            payload["hint"] = tools::NOT_LOADED_HINT.into();
        } else if let Some(hint) = hint {
            payload["hint"] = hint.into();
        }
        self.store.record_tool_rejection(
            &self.lease,
            id,
            &serde_json::to_vec(&payload)?,
            (self.clock)(),
        )?;
        Ok(())
    }

    fn read_response(&self, sequence: i64) -> Result<Response, Error> {
        let bytes = self.store.event_payload(self.lease.session(), sequence)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(Error::Protocol);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

/// Whether the proposal at one position may start.
enum Admission {
    /// Handled in an earlier run, or already rejected.
    Skip,
    /// The user or host asked to stop. Calls not yet committed stay unstarted.
    Interrupted(&'static str),
    /// A budget or earlier state ends the proposals. Calls already admitted still run.
    Exhausted(&'static str),
    /// Dispatch the proposal under this action ID.
    Run(String),
}

/// Outcome of the checks that precede a turn proposal's dispatch.
enum Screen {
    /// The call may dispatch.
    Ready,
    /// The call is refused with this credential-free code.
    Refused(&'static str, Option<String>),
}

/// A screened concurrent read waiting for its run to close.
struct StagedRead<'r> {
    id: String,
    tool: &'r TurnToolDefinition,
    proposal: &'r TurnProposal,
}

fn advertised_turn_tool<'r>(
    request: &'r Request,
    proposal: &TurnProposal,
) -> Option<&'r TurnToolDefinition> {
    request
        .turn_tools
        .iter()
        .find(|tool| tool.name == proposal.name && !tool.deferred)
}

/// Names why a proposed tool is not on offer: deferred behind `tool_search`, or unknown.
fn unoffered_code(request: &Request, proposal: &TurnProposal) -> &'static str {
    let deferred = request
        .turn_tools
        .iter()
        .any(|tool| tool.name == proposal.name && tool.deferred);
    if deferred {
        tools::NOT_LOADED
    } else {
        "tool_not_advertised"
    }
}

fn turn_call<'r>(
    id: &'r str,
    input_sequence: i64,
    tool: &'r TurnToolDefinition,
    proposal: &'r TurnProposal,
    discovery_source: Option<i64>,
) -> TurnCall<'r> {
    TurnCall {
        grant: TurnGrant {
            operator_command: None,
            program_parent: None,
            input_sequence,
            discovery_source,
            capability: Capability {
                name: &tool.name,
                version: &tool.version,
            },
        },
        call: Call {
            id,
            name: &proposal.name,
            arguments: proposal.arguments.clone(),
        },
    }
}

/// Maps a gateway refusal to its recorded code. Other errors end the run.
fn refusal_code(error: gateway::Error) -> Result<&'static str, Error> {
    Ok(match error {
        gateway::Error::InvalidArguments(code) => code,
        gateway::Error::Denied | gateway::Error::Store(harness_store::Error::ToolUnapproved) => {
            "tool_denied"
        }
        gateway::Error::Unavailable => "tool_unavailable",
        gateway::Error::PayloadLimit => "tool_argument_limit",
        gateway::Error::Store(
            harness_store::Error::GoalUnavailable | harness_store::Error::GoalInactive,
        ) => "goal_unavailable",
        other => return Err(other.into()),
    })
}
