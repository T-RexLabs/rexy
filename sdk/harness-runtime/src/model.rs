//! Model request, response and provider adapters.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::VecDeque, time::Duration};

mod anthropic;
pub mod catalog;
mod native;
mod openai;
mod responses;
pub mod routing;
pub mod task_profile;
pub mod triage;
mod wire;
/// Advisory work review and coverage records.
pub mod work_review;

pub use anthropic::Anthropic;
pub use openai::OpenAi;
pub use responses::{Responses, Responses as ChatGpt};
pub(crate) use wire::work_state;

/// Version of the persisted worker request and response format.
pub const SCHEMA: u32 = 1;

/// Identity used to reproduce a request after interruption.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// Provider implementation.
    pub provider: String,
    /// Requested model revision or name.
    pub model: String,
    /// Explicit session override; absent for connection defaults and older requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

impl Selection {
    pub(crate) fn is_chatgpt_plan(&self) -> bool {
        self.provider.split(':').next() == Some(responses::PLAN_PROVIDER)
    }

    /// Whether this native adapter can encode images with a user message.
    /// Custom gateways still determine which of their models accept vision input.
    #[must_use]
    pub fn supports_images(&self) -> bool {
        let adapter = self.provider.split(':').next().unwrap_or_default();
        matches!(
            adapter,
            responses::PLAN_PROVIDER | responses::API_PROVIDER | openai::PROVIDER
        ) && !matches!(
            self.model.as_str(),
            "o1-mini" | "o1-preview" | "o3-mini" | "gpt-4"
        ) && !self.model.starts_with("gpt-3.5")
    }

    /// Select a provider and model with the connection's default reasoning effort.
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            reasoning_effort: None,
        }
    }

    /// Override the connection default for this selection.
    #[must_use]
    pub fn with_reasoning_effort(mut self, effort: impl Into<String>) -> Self {
        self.reasoning_effort = Some(effort.into());
        self
    }
}

/// One referenced item in the model context.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    /// Source sequence in the durable event stream.
    pub sequence: i64,
    /// Source event type.
    pub kind: String,
    /// Goal associated with the source, when available.
    pub goal_id: Option<i64>,
    /// Data supplied to the model for this event.
    pub text: String,
    /// Whether the source exceeded the context byte limit.
    pub truncated: bool,
    /// Stable tool action ID, when this message records an action result.
    pub action_id: Option<String>,
    /// Durable state of the tool action.
    pub action_state: Option<String>,
}

/// Model-facing definition for a tool allowed on one goal.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDefinition {
    /// Goal that grants the capability.
    pub goal_id: i64,
    /// Registered tool name.
    pub name: String,
    /// Pinned adapter version.
    pub version: String,
    /// Description of the tool.
    pub description: String,
    /// JSON schema for its arguments.
    pub arguments: Value,
}

/// A tool available on behalf of the current model turn.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TurnToolDefinition {
    /// Registered tool name.
    pub name: String,
    /// Pinned adapter version.
    pub version: String,
    /// Description of the tool.
    pub description: String,
    /// JSON schema for its arguments.
    pub arguments: Value,
    /// Whether the tool exists but is not offered until `tool_search` loads it.
    ///
    /// A deferred entry omits its schema and description.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deferred: bool,
    /// Host opt-in captured at request creation. Old requests grant no deferred access.
    #[serde(default, skip_serializing_if = "is_false")]
    pub program_deferred: bool,
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if passes a reference"
)]
fn is_false(value: &bool) -> bool {
    !value
}

/// A Responses wire layout pinned to the saved request, not its retry time.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseCache {
    /// Stable developer instructions followed by conversation input.
    DeveloperPrefix,
    /// Developer instructions and chronologically appended host state.
    AppendOnly,
    /// Legacy explicit cache boundaries before the changing request tail.
    ExplicitPrefix,
    /// Explicit boundaries on append-only history, including native reasoning.
    ExplicitAppendOnly,
}

impl ResponseCache {
    pub(crate) fn retains_native_history(self) -> bool {
        matches!(self, Self::AppendOnly | Self::ExplicitAppendOnly)
    }
}

/// Exact provider input stored before a model call.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Persisted schema version.
    pub schema: u32,
    /// Session the model is processing.
    pub session: String,
    /// Provider and requested model.
    pub selection: Selection,
    /// Bounded session context.
    pub messages: Vec<Message>,
    /// Available tools and their schemas.
    pub tools: Vec<ToolDefinition>,
    /// Tools the host allows this turn to use.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turn_tools: Vec<TurnToolDefinition>,
    /// Exact retrieved memory items and their source revisions for replay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory: Vec<harness_store::MemoryItem>,
    /// Provider output token limit for this call.
    pub max_output_tokens: u32,
    /// Ordered image data URLs keyed by the original user event. The worker resolves
    /// these from the immutable inbox at dispatch, including on replay. Persisting
    /// the event sequence avoids copying image bytes into every model checkpoint.
    #[serde(skip)]
    pub images: std::collections::BTreeMap<i64, Vec<String>>,
    /// Optional cache layout; earlier requests retain their original rendering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_cache: Option<ResponseCache>,
}

/// A model-proposed action with no granted authority of its own.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    /// Goal on whose behalf the model proposes the tool.
    pub goal_id: i64,
    /// Proposed tool name.
    pub name: String,
    /// Proposed tool arguments.
    pub arguments: Value,
}

/// A model-proposed tool call on behalf of the current turn.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TurnProposal {
    /// Proposed registered tool name.
    pub name: String,
    /// Proposed tool arguments.
    pub arguments: Value,
}

/// Advisory execution notes for one stable roadmap task.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFocus {
    /// Stable task ID from the selected roadmap.
    pub task: usize,
    /// Specific missing fact that requires investigation.
    #[serde(default)]
    pub question: String,
    /// Chosen implementation approach supported by findings.
    #[serde(default)]
    pub decision: String,
}

/// Model-authored working notes tied to results in the current session.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkProgress {
    /// Changes to existing roadmap tasks. The parent goal supplies stable IDs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub updates: Vec<work_review::TaskUpdate>,
    /// Pending roadmap task for the next action. Older plans have no binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<Box<TaskFocus>>,
    /// Advisory proposal or owner-directed revision of an existing roadmap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_change: Option<Box<work_review::GoalChange>>,
    /// Original owner message for a continuing roadmap, scoped to this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_source: Option<i64>,
    /// Current objective, as understood from the user's instructions.
    #[serde(default)]
    pub objective: String,
    /// Advisory interpretation of the current request, never an authorization or contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<WorkIntent>,
    /// Findings associated with saved observations.
    #[serde(default)]
    pub findings: Vec<Finding>,
    /// The next action that would move the objective forward.
    #[serde(default)]
    pub next_step: String,
}

/// Task interpretation supplied alongside ordinary work, not in a separate model turn.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkIntent {
    /// Relevant host-defined task guidance.
    pub profile: task_profile::TaskProfile,
    /// Constraints from the requester or environment, interpreted by the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<String>,
    /// Optional milestone name for each acceptance outcome, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub milestones: Vec<String>,
    /// Named implementation and validation steps, kept in execution order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    /// Observable outcomes to work toward; independent qualification remains authoritative.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acceptance: Vec<String>,
    /// Advisory acceptance coverage submitted using the saved checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Box<work_review::WorkReview>>,
}

impl WorkIntent {
    /// Does the advisory plan identify multiple steps and observable outcomes?
    /// This is a structure check, not a claim that the plan is correct.
    #[must_use]
    pub fn has_plan(&self) -> bool {
        self.steps
            .iter()
            .filter(|step| !step.trim().is_empty())
            .count()
            >= 2
            && self
                .acceptance
                .iter()
                .any(|outcome| !outcome.trim().is_empty())
    }

    /// Keeps advisory context bounded before projection or independent review.
    #[must_use]
    pub fn bounded(mut self) -> Self {
        for items in [
            &mut self.constraints,
            &mut self.steps,
            &mut self.acceptance,
            &mut self.milestones,
        ] {
            for item in items {
                *item = item.chars().take(300).collect();
            }
        }
        if let Some(review) = &mut self.review {
            review.bound();
        }
        self
    }
}

/// A model interpretation of a tool result.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    /// Sequence of the saved tool result.
    pub sequence: i64,
    /// The model's short note about the result.
    pub note: String,
}

/// Why the provider ended this turn.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "finish", rename_all = "snake_case", deny_unknown_fields)]
pub enum Content {
    /// The model supplied a reply.
    Reply {
        /// Assistant response text.
        text: String,
    },
    /// A public progress update without a terminal answer. Continue the turn.
    Commentary,
    /// The model proposed tool calls.
    Tools {
        /// Tool proposals, in dispatch order.
        calls: Vec<Proposal>,
    },
    /// The model proposed tool calls on behalf of the current turn.
    TurnTools {
        /// Tool proposals, in dispatch order.
        calls: Vec<TurnProposal>,
    },
    /// The model proposes actions and records the current work.
    Work {
        /// Working notes to carry across tool calls and compaction.
        progress: WorkProgress,
        /// Tool proposals, in dispatch order.
        calls: Vec<TurnProposal>,
    },
    /// The model reports a prerequisite it needs to continue the task.
    Waiting {
        /// Explanation and the action or input needed from the user.
        text: String,
        /// The outstanding prerequisite.
        prerequisite: String,
        /// Required tool, if one is unavailable.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        missing_tool: Option<String>,
    },
    /// The model asks the host to consider a saved user request for a new goal.
    GoalRequest {
        /// Sequence of the user message that authorizes the request.
        source_sequence: i64,
    },
    /// The model selects a built-in instruction profile without requesting authority.
    TaskProfile {
        /// Sequence of the user message being classified.
        source_sequence: i64,
        /// Task-specific guidance selected from the host catalog.
        profile: task_profile::TaskProfile,
    },
    /// The model supplies a proposed task-specific rule set.
    TaskRequest {
        /// Sequence of the user message that authorizes the task.
        source_sequence: i64,
        /// Rules to qualify under the host's evaluator policy.
        rules: serde_json::Value,
        /// Requirement-to-rule mapping for broad tasks.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        coverage: Vec<task_profile::CoverageItem>,
    },
    /// The provider exhausted its token limit.
    Limit,
    /// The provider blocked the request or response.
    Blocked,
}

/// Token counts reported by the provider.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    /// Input tokens for this request.
    pub input_tokens: u32,
    /// Output tokens for this request.
    pub output_tokens: u32,
    /// Input tokens served from the provider prompt cache, included in `input_tokens`.
    #[serde(default)]
    pub cached_input_tokens: u32,
    /// Input tokens written to the prompt cache, if reported by the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u32>,
}

impl Usage {
    /// Record total token counts when the provider supplies no cache details.
    #[must_use]
    pub fn new(input_tokens: u32, output_tokens: u32) -> Self {
        Self {
            input_tokens,
            output_tokens,
            ..Self::default()
        }
    }
}

/// Provider-owned response data retained for stateless continuation only.
/// It grants no permission and is never the source of an action or its outcome.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOutput {
    /// The exact provider and model identity that emitted the items.
    pub selection: Option<Selection>,
    /// The provider's original response items, including opaque reasoning.
    pub items: Vec<Value>,
}

/// Credential-free measurement of a Responses request's continuity.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CacheTrace {
    /// Opaque cache-accounting key, not a raw session identifier.
    pub key: String,
    /// Number of actual input items.
    pub input_items: usize,
    /// Serialized HTTP request bytes.
    pub wire_bytes: usize,
    /// Prior completed response from the same cache-key scope.
    pub previous_response_id: Option<String>,
    /// Number of prior input and output items.
    pub previous_items: usize,
    /// Length of their exact matching prefix in the current input.
    pub matching_items: usize,
    /// Whether non-input request parameters were unchanged.
    pub same_configuration: bool,
    /// Provider transport that carried the request.
    #[serde(default)]
    pub transport: String,
    /// Whether the request sent only new input items.
    #[serde(default)]
    pub incremental: bool,
    /// Time from transport dispatch to the first parsed provider event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_event_ms: Option<u64>,
    /// First nonempty text or tool argument delta, for transient diagnostics only.
    #[serde(skip)]
    pub first_delta_ms: Option<u64>,
    /// Whether this live response included an explicit cache read count.
    #[serde(skip)]
    pub cache_read_reported: bool,
    /// Provider-reported subset of output tokens. Never persisted.
    #[serde(skip)]
    pub reasoning_tokens: Option<u64>,
    /// Number of parsed provider events including completion.
    #[serde(default)]
    pub stream_events: u64,
}

/// Public interim text, kept separate from replies and opaque provider history.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ModelUpdate {
    /// Assistant narration, including text accompanying ordinary tool calls.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commentary: String,
    /// Only provider-designated public summary text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
}

impl ModelUpdate {
    /// Whether this response has no progress to display.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commentary.is_empty() && self.summary.is_empty()
    }

    const MAX_BYTES: usize = 4096;

    fn append(target: &mut String, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        // Keep display metadata bounded independently of native replay and tool payloads.
        let separator = if target.is_empty() { "" } else { "\n\n" };
        let available = Self::MAX_BYTES.saturating_sub(target.len() + separator.len());
        let mut end = available.min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if end > 0 {
            target.push_str(separator);
            target.push_str(&text[..end]);
        }
    }
}

/// One finalized model response stored in the event log.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    /// Persisted schema version.
    pub schema: u32,
    /// Provider-assigned response identifier.
    pub request_id: String,
    /// Actual model version reported by the provider.
    pub model: String,
    /// Response body and finish reason.
    pub content: Content,
    /// Optional public progress for this response, independent of the finish reason.
    #[serde(default, skip_serializing_if = "ModelUpdate::is_empty")]
    pub update: ModelUpdate,
    /// Opaque provider response history, independent of interpreted content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_output: Option<NativeOutput>,
    /// Digest of the fully composed system/developer prompt, where available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_revision: Option<String>,
    /// Local wire continuity measurements; no prompt contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_trace: Option<CacheTrace>,
    /// Measured token consumption.
    pub usage: Usage,
}

impl Response {
    /// Build a response in the current schema without optional provider metadata.
    pub fn new(
        request_id: impl Into<String>,
        model: impl Into<String>,
        content: Content,
        usage: Usage,
    ) -> Self {
        Self {
            schema: SCHEMA,
            request_id: request_id.into(),
            model: model.into(),
            content,
            usage,
            update: ModelUpdate::default(),
            native_output: None,
            prompt_revision: None,
            cache_trace: None,
        }
    }
}

/// Estimates tokens for request bytes without a tokenizer.
///
/// Measured JSON-heavy requests used about 3.4 bytes per token, and code and
/// prose use more. Assuming 3.25 bytes per token stays slightly above that
/// measurement, so estimates remain safe without wasting a tenth of the window
/// as the former three bytes per token did. The overflow retry and the
/// provider's reported usage remain the authority.
pub(crate) fn estimate_tokens(bytes: usize) -> u32 {
    u32::try_from(bytes.saturating_mul(4).div_ceil(13))
        .unwrap_or(u32::MAX)
        .saturating_add(64)
}

/// A provider failure with a stable diagnostic code and a bounded, credential-free detail.
#[derive(Clone, Debug, thiserror::Error)]
#[error("model provider error: {code}")]
pub struct Error {
    /// Credential-free reason code.
    pub code: &'static str,
    /// HTTP status and the provider's own error text, cropped. Never a request or header.
    pub detail: Option<String>,
    /// How long the provider asked the caller to wait before retrying.
    pub retry_after: Option<std::time::Duration>,
}

impl Error {
    /// Creates a failure that carries only its reason code.
    #[must_use]
    pub const fn new(code: &'static str) -> Self {
        Self {
            code,
            detail: None,
            retry_after: None,
        }
    }

    /// Whether the same request may succeed later without any change by the user.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        matches!(
            self.code,
            "provider_rate_limit"
                | "provider_unavailable"
                | "provider_transport"
                | "provider_response_failed"
                | "provider_stream_error"
                | "provider_stream_incomplete"
                | "provider_deadline"
        )
    }
}

/// A provider for synchronous, bounded model calls.
pub trait Provider {
    /// Returns the provider and model selection for this instance.
    fn selection(&self) -> Selection;

    /// Stable interactive connection ID followed by verified historical IDs.
    /// Empty for providers that only support exact request revisions.
    fn session_connections(&self) -> &[String] {
        &[]
    }

    /// Bind a newly opened conversation adapter to a compatible saved ID.
    /// Strict SDK callers retain the original prompt-pinned selection by default.
    fn bind_session_connection(&mut self, identity: &str) -> bool {
        self.selection().provider == identity
    }

    /// Sets an explicit session reasoning effort on a newly constructed provider.
    ///
    /// # Errors
    /// Returns an error if the provider cannot apply the effort.
    fn set_session_effort(&mut self, _effort: &str) -> Result<(), Error> {
        Err(Error::new("provider_configuration"))
    }

    /// Estimates input tokens for this request, including provider instructions.
    ///
    /// Providers without an estimator may return `None`. Actual usage is still
    /// checked after the call. This method must not make network requests.
    fn estimate_input_tokens(&self, _request: &Request) -> Option<u32> {
        None
    }

    /// Selects a cache wire layout for a newly admitted conversation request.
    fn response_cache(&self) -> Option<ResponseCache> {
        None
    }

    /// Reports the selected model's total context window, when known.
    fn context_window(&self) -> Option<u32> {
        None
    }

    /// Reports the most tokens one reply from the selected model can contain,
    /// when known.
    fn max_output_tokens(&self) -> Option<u32> {
        None
    }

    /// Whether the provider accepts the requested output limit as a hard cap.
    fn enforces_output_limit(&self) -> bool {
        true
    }

    /// Returns a finalized response within the supplied timeout.
    ///
    /// # Errors
    ///
    /// Returns a credential-free diagnostic on transport or protocol failure.
    fn complete(&mut self, request: &Request, timeout: Duration) -> Result<Response, Error>;

    /// Returns the effort setting to pin for a newly admitted classifier request.
    fn classifier_effort(&self) -> routing::ClassifierEffort {
        routing::ClassifierEffort::ProviderDefault
    }

    /// Completes an isolated routing request, with classifier-specific diagnostics if available.
    ///
    /// # Errors
    /// Returns a diagnostic on transport or protocol failure.
    fn complete_classifier(
        &mut self,
        request: &Request,
        effort: routing::ClassifierEffort,
        timeout: Duration,
    ) -> Result<Response, Error> {
        if effort != routing::ClassifierEffort::ProviderDefault {
            return Err(Error::new("router_selection_changed"));
        }
        self.complete(request, timeout)
    }

    /// Whether this adapter can distinguish output progress from transport activity.
    fn monitors_stream_progress(&self) -> bool {
        false
    }

    /// Allows an interactive stream to continue while it makes progress.
    /// Adapters without progress monitoring keep the original timeout.
    ///
    /// # Errors
    /// Returns a credential-free diagnostic on interruption or provider failure.
    fn complete_streaming(
        &mut self,
        request: &Request,
        timeout: Duration,
        ceiling: Duration,
        on_draft: &mut dyn FnMut(&str),
        _check: &mut dyn FnMut() -> Result<(), Error>,
    ) -> Result<Response, Error> {
        self.complete_with_progress(request, timeout.min(ceiling), on_draft)
    }

    /// Returns a finalized response and reports available draft reply text.
    ///
    /// Each update replaces the previous draft. Providers can complete without
    /// updates. The caller must use the finalized response for durable work.
    ///
    /// # Errors
    /// Returns a credential-free diagnostic on transport or protocol failure.
    fn complete_with_progress(
        &mut self,
        request: &Request,
        timeout: Duration,
        _on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        self.complete(request, timeout)
    }
}

/// A deterministic provider for offline runs and regression fixtures.
pub struct Scripted {
    selection: Selection,
    replies: VecDeque<Response>,
}

impl Scripted {
    /// Creates a scripted provider for the specified model and responses.
    pub fn new(model: impl Into<String>, replies: impl IntoIterator<Item = Response>) -> Self {
        Self {
            selection: Selection {
                provider: "scripted".to_owned(),
                model: model.into(),
                reasoning_effort: None,
            },
            replies: replies.into_iter().collect(),
        }
    }
}

impl Provider for Scripted {
    fn selection(&self) -> Selection {
        self.selection.clone()
    }

    fn complete(&mut self, _request: &Request, _timeout: Duration) -> Result<Response, Error> {
        self.replies
            .pop_front()
            .ok_or(Error::new("script_exhausted"))
    }
}
