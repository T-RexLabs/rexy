//! Validates and records tool actions before handing control to adapters.

use harness_store::{Action, ActionIntent, ActionOutcome, ActionStart, GoalStatus, Lease, Store};
use serde_json::{json, Value};
use std::fmt;

mod context_search;
mod discovery;
mod escaped;
mod history;
mod task_draft;
mod timing;
mod turn;

pub use timing::{Operation, Timing};

pub use context_search::{SearchContext, SEARCH_CONTEXT};
pub(crate) use discovery::program_catalog;
pub use discovery::{
    loaded_tools, loaded_tools_for_route, LoadedTool, ProgramQuery, ToolSearch, MAX_LOADED_TOOLS,
    TOOL_SEARCH,
};
pub use escaped::{escaped_prefix, escaped_suffix};
pub use history::{SavedToolResult, SAVED_TOOL_RESULT};
pub use task_draft::{SavedTaskDraft, SAVED_TASK_DRAFT};
pub use turn::{
    ConcurrentRead, Exposure, InvocationSource, ProgramAccess, ProgramHost, ProgramLimits,
    ReadContext, ToolProgram, ToolSummary, TurnContext, TurnTool,
};
pub(crate) use turn::{Dispatch, TurnCall, TurnGrant};

/// Maximum size of serialized tool arguments and successful results.
pub const MAX_PAYLOAD_BYTES: usize = 65_536;

pub use harness_store::ToolPin as Capability;

/// Authority assembled by the control plane for the current goal.
#[derive(Debug)]
pub struct Grant<'a> {
    /// Goal on whose behalf this tool runs.
    pub goal_id: i64,
    /// Authenticated owner of the goal.
    pub actor: &'a str,
    /// Tool names and exact versions available to the goal.
    pub capabilities: &'a [Capability<'a>],
}

/// A tool invocation with a stable ID assigned by the worker.
#[derive(Debug)]
pub struct Call<'a> {
    /// Durable action ID used to correlate dispatch and recovery.
    pub id: &'a str,
    /// Tool proposed by the model or supplied by a trusted caller.
    pub name: &'a str,
    /// Tool arguments. The adapter checks its own schema before dispatch.
    pub arguments: Value,
}

/// Dispatch metadata supplied by the gateway to the tool.
pub struct Context<'a> {
    /// Stable identifier for downstream reconciliation.
    pub action_id: &'a str,
    /// Authorized goal ID.
    pub goal_id: i64,
    /// Attempt which owns this action.
    pub attempt: i64,
    /// Initiating requester.
    pub actor: &'a str,
    /// Worker deadline in Unix milliseconds, when a worker limit applies.
    ///
    /// Return before it. The lease ends shortly after, and an outcome reported once the
    /// lease has ended is not recorded.
    pub deadline_ms: Option<i64>,
    /// Immutable request bytes supplied by the trusted goal registry.
    pub request_payload: &'a [u8],
    store: &'a Store,
}

impl Context<'_> {
    /// Returns whether an in-flight read-only tool should stop.
    #[must_use]
    pub fn cancellation_requested(&self) -> bool {
        match self.store.goal(self.goal_id) {
            Ok(Some(goal)) => matches!(goal.status, GoalStatus::Cancelling | GoalStatus::Cancelled),
            _ => true,
        }
    }
}

impl fmt::Debug for Context<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Context")
            .field("action_id", &self.action_id)
            .field("goal_id", &self.goal_id)
            .field("attempt", &self.attempt)
            .field("actor", &self.actor)
            .field("deadline_ms", &self.deadline_ms)
            .finish_non_exhaustive()
    }
}

/// A result supplied by a trusted tool adapter.
pub enum Outcome {
    /// The effect is known and the output contains only fields safe to record.
    Succeeded(Value),
    /// The adapter confirmed failure. The code is safe to record.
    Failed(&'static str),
    /// The adapter cannot determine the effect. The code is safe to record.
    Unknown(&'static str),
}

/// An adapter available to the gateway. Adapters own downstream time limits.
pub trait Tool {
    /// Returns this tool's name and version.
    fn capability(&self) -> Capability<'_>;

    /// Describes the tool to the model.
    fn description(&self) -> &'static str {
        ""
    }

    /// Returns the schema advertised for the arguments.
    fn argument_schema(&self) -> Value {
        json!({"type": "object"})
    }

    /// Checks the argument schema, including whether its fields are safe to record.
    ///
    /// # Errors
    ///
    /// Returns a stable error code for invalid input.
    fn validate(&self, arguments: &Value) -> Result<(), &'static str>;

    /// Executes the requested operation after durable dispatch has committed.
    fn execute(&mut self, context: &Context<'_>, arguments: &Value) -> Outcome;

    /// Reads the downstream outcome by action ID if the target supports it.
    ///
    /// This operation must leave the target unchanged.
    fn reconcile(&mut self, _context: &Context<'_>) -> Option<Outcome> {
        None
    }
}

/// An action rejected by the gateway.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The current goal lacks the requested capability.
    #[error("tool capability denied")]
    Denied,
    /// The approved tool version is unavailable.
    #[error("approved tool version unavailable")]
    Unavailable,
    /// The tool version is already registered.
    #[error("tool version already registered")]
    DuplicateTool,
    /// The arguments failed the tool's schema checks.
    #[error("invalid tool arguments: {0}")]
    InvalidArguments(&'static str),
    /// The tool arguments exceed the gateway byte limit.
    #[error("tool argument size limit exceeded")]
    PayloadLimit,
    /// The gateway could not encode a value.
    #[error("could not encode tool payload")]
    Encoding(#[from] serde_json::Error),
    /// The persistent dispatch or result could not be recorded.
    #[error(transparent)]
    Store(#[from] harness_store::Error),
}

type InboxHandler<'a> =
    dyn Fn(&Store, &str, std::ops::RangeInclusive<i64>) -> Result<(), harness_store::Error> + 'a;
type HostStatus<'a> = dyn Fn(&Store, &str) -> Value + 'a;

/// Publication of a reply immediately following an asynchronous tool request.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ReplyGuard {
    /// Stream drafts and publish normally.
    #[default]
    Publish,
    /// Wait for a complete response before displaying it.
    HoldDraft,
    /// End this activation before a new provider call. The host owns the wake-up.
    WaitForHost,
    /// The host already resolved this request. Discard a late reply.
    Superseded,
}

type SessionToolFilter<'a> = dyn Fn(&Store, &str, &str) -> bool + 'a;
type ReplyPolicy<'a> = dyn Fn(&crate::model::Request) -> ReplyGuard + 'a;

/// Coordinates registered tool adapters and their durable dispatch records.
#[derive(Default)]
pub struct Gateway<'a> {
    tools: Vec<Box<dyn Tool + 'a>>,
    turn_tools: Vec<Box<dyn TurnTool + 'a>>,
    reply_guard: Option<Box<ReplyPolicy<'a>>>,
    host_status: Option<Box<HostStatus<'a>>>,
    inbox_handler: Option<Box<InboxHandler<'a>>>,
    turn_policy: Option<Box<turn::TurnPolicy<'a>>>,
    pub(crate) timings: timing::Timings,
    session_filter: Option<Box<SessionToolFilter<'a>>>,
}

impl<'a> Gateway<'a> {
    /// Creates a gateway with no registered tools.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Observe completed calls. The callback runs on worker and read threads and must return promptly.
    pub fn set_timing_observer(&mut self, observer: impl Fn(&str, Timing) + Send + Sync + 'static) {
        self.timings.0 = Some(std::sync::Arc::new(observer));
    }

    /// Stop observing calls on subsequent worker activations.
    pub fn clear_timing_observer(&mut self) {
        self.timings = timing::Timings::default();
    }

    /// Check host state before streaming and before saving a terminal reply.
    /// Tool calls and other actions are always processed normally.
    pub fn set_reply_guard(&mut self, policy: impl Fn(&crate::model::Request) -> ReplyGuard + 'a) {
        self.reply_guard = Some(Box::new(policy));
    }

    pub(crate) fn reply_guard(&self, request: &crate::model::Request) -> ReplyGuard {
        self.reply_guard
            .as_ref()
            .map(|policy| policy(request))
            .unwrap_or_default()
    }

    /// Supplies trusted host status to the model's work state for this gateway.
    pub fn set_host_status(&mut self, status: Value) {
        self.set_host_status_source(move || status.clone());
    }

    /// Reads current host status when preparing a model request.
    pub fn set_host_status_source(&mut self, status: impl Fn() -> Value + 'a) {
        self.set_session_host_status_source(move |_, _| status());
    }

    /// Reads host status with access to the current session's saved history.
    pub fn set_session_host_status_source(&mut self, status: impl Fn(&Store, &str) -> Value + 'a) {
        self.host_status = Some(Box::new(status));
    }

    pub(crate) fn host_status(&self, store: &Store, session: &str) -> Option<Value> {
        self.host_status
            .as_ref()
            .map(|status| status(store, session))
    }

    /// Restrict which pinned turn tools a session can see and dispatch.
    /// The filter can only remove authority. Existing adapter checks and hooks still apply.
    pub fn set_session_tool_filter(&mut self, filter: impl Fn(&Store, &str, &str) -> bool + 'a) {
        self.session_filter = Some(Box::new(filter));
    }

    pub(crate) fn tool_allowed(&self, store: &Store, session: &str, name: &str) -> bool {
        self.session_filter
            .as_ref()
            .is_none_or(|filter| filter(store, session, name))
    }

    /// Process newly imported events under the session lease before the next turn.
    /// The inbox transaction has committed. A restart does not repeat this callback.
    pub fn set_inbox_handler(
        &mut self,
        handler: impl Fn(&Store, &str, std::ops::RangeInclusive<i64>) -> Result<(), harness_store::Error>
            + 'a,
    ) {
        self.inbox_handler = Some(Box::new(handler));
    }

    pub(crate) fn handle_import(
        &self,
        store: &Store,
        session: &str,
        count: usize,
    ) -> Result<(), harness_store::Error> {
        if let Some(handler) = &self.inbox_handler {
            let last = store.event_cursor(session)?;
            let count = i64::try_from(count).map_err(|_| harness_store::Error::TurnState)?;
            handler(store, session, last - count + 1..=last)?;
        }
        Ok(())
    }

    /// Adds one host-owned tool adapter.
    ///
    /// # Errors
    ///
    /// Returns an error if this name and version are already registered.
    pub fn register(&mut self, tool: impl Tool + 'a) -> Result<(), Error> {
        let capability = tool.capability();
        if self.find_tool(capability).is_some() {
            return Err(Error::DuplicateTool);
        }
        self.tools.push(Box::new(tool));
        Ok(())
    }

    /// Validates an invocation, commits its intent, calls the tool and saves the outcome.
    ///
    /// An exact replay returns the prior action. The supplied clock is read before
    /// dispatch and again after the external call.
    ///
    /// # Errors
    ///
    /// Returns an error if authorization, validation, encoding or persistence fails.
    pub fn execute(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        grant: &Grant<'_>,
        call: &Call<'_>,
        clock: impl Fn() -> i64,
    ) -> Result<Action, Error> {
        self.execute_before(store, lease, grant, call, clock, None)
    }

    pub(crate) fn execute_before(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        grant: &Grant<'_>,
        call: &Call<'_>,
        clock: impl Fn() -> i64,
        deadline_ms: Option<i64>,
    ) -> Result<Action, Error> {
        let mut matches = grant
            .capabilities
            .iter()
            .filter(|capability| capability.name == call.name);
        let capability = *matches.next().ok_or(Error::Denied)?;
        if matches.next().is_some() {
            return Err(Error::Denied);
        }
        let timings = self.timings.clone();
        let tool = self.find_tool(capability).ok_or(Error::Unavailable)?;
        let input = serde_json::to_vec(&call.arguments)?;
        if input.len() > MAX_PAYLOAD_BYTES {
            return Err(Error::PayloadLimit);
        }
        tool.validate(&call.arguments)
            .map_err(Error::InvalidArguments)?;
        let request_payload = store.goal_request(grant.goal_id)?;

        let intent = ActionIntent {
            id: call.id,
            goal_id: grant.goal_id,
            actor: grant.actor,
            tool: capability.name,
            tool_version: capability.version,
            input: &input,
        };
        match store.begin_action(lease, &intent, clock())? {
            ActionStart::Existing(action) => return Ok(action),
            ActionStart::Dispatch => {}
        }
        let action = store
            .action(call.id)?
            .ok_or(harness_store::Error::NoOutstandingAction)?;

        let context = Context {
            action_id: call.id,
            goal_id: grant.goal_id,
            attempt: action.attempt,
            actor: grant.actor,
            deadline_ms,
            request_payload: &request_payload,
            store,
        };
        let (outcome, mut sample) = timings.execute(0, Operation::Tool, || {
            tool.execute(&context, &call.arguments)
        });
        if let Some(sample) = &mut sample {
            sample.input = store
                .latest_model_turn(lease.session())
                .ok()
                .flatten()
                .map_or(0, |turn| turn.input_sequence);
            sample.tool(call.name, input.len(), false);
        }
        let saved = record_sized_outcome(outcome, |record, bytes| {
            timings.result(lease.session(), sample, bytes, record);
            store.record_action_outcome(lease, call.id, record, clock())
        })?;
        store.finish_cancellations(lease, clock())?;
        Ok(saved)
    }

    /// Resolves interrupted dispatches by action ID before the worker starts new work.
    ///
    /// An unavailable observation produces a durable unknown result.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or persistence checks fail.
    pub fn recover(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        clock: impl Fn() -> i64,
    ) -> Result<Vec<Action>, Error> {
        self.recover_before(store, lease, clock, None)
    }

    pub(crate) fn recover_before(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        clock: impl Fn() -> i64,
        deadline_ms: Option<i64>,
    ) -> Result<Vec<Action>, Error> {
        let interrupted = store.interrupted_actions(lease, clock())?;
        let mut recovered = Vec::with_capacity(interrupted.len());
        for action in &interrupted {
            let request_payload = store.goal_request(action.goal_id)?;
            let capability = Capability {
                name: &action.tool,
                version: &action.tool_version,
            };
            let context = Context {
                action_id: &action.id,
                goal_id: action.goal_id,
                attempt: action.attempt,
                actor: &action.actor,
                deadline_ms,
                request_payload: &request_payload,
                store,
            };
            let outcome = self
                .find_tool(capability)
                .and_then(|tool| tool.reconcile(&context))
                .unwrap_or(Outcome::Unknown("no_confirmed_outcome"));
            recovered.push(record_outcome(outcome, |record| {
                store.record_action_outcome(lease, &action.id, record, clock())
            })?);
        }
        store.finish_cancellations(lease, clock())?;
        Ok(recovered)
    }

    pub(crate) fn approved_adapter(&self, pin: Capability<'_>) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .map(Box::as_ref)
            .find(|tool| tool.capability() == pin)
    }

    fn find_tool(&mut self, capability: Capability<'_>) -> Option<&mut Box<dyn Tool + 'a>> {
        self.tools
            .iter_mut()
            .find(|tool| tool.capability() == capability)
    }
}

pub(crate) fn record_outcome<T>(
    outcome: Outcome,
    persist: impl FnOnce(ActionOutcome<'_>) -> Result<T, harness_store::Error>,
) -> Result<T, Error> {
    record_sized_outcome(outcome, |record, _| persist(record))
}

pub(crate) fn record_sized_outcome<T>(
    outcome: Outcome,
    persist: impl FnOnce(ActionOutcome<'_>, usize) -> Result<T, harness_store::Error>,
) -> Result<T, Error> {
    let bytes;
    let recorded = match outcome {
        Outcome::Succeeded(output) => {
            bytes = serde_json::to_vec(&output)?;
            if bytes.len() > MAX_PAYLOAD_BYTES {
                ActionOutcome::Unknown(br#"{"code":"result_over_limit"}"#)
            } else {
                ActionOutcome::Succeeded(&bytes)
            }
        }
        Outcome::Failed(code) => {
            bytes = serde_json::to_vec(&json!({"code": code}))?;
            ActionOutcome::Failed(&bytes)
        }
        Outcome::Unknown(code) => {
            bytes = serde_json::to_vec(&json!({"code": code}))?;
            ActionOutcome::Unknown(&bytes)
        }
    };
    Ok(persist(recorded, bytes.len())?)
}
