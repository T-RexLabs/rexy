use super::{record_outcome, Call, Capability, Error, Gateway, Outcome, MAX_PAYLOAD_BYTES};
use harness_store::{Lease, Store, TurnAction, TurnActionIntent, TurnActionStart};
use serde_json::Value;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

/// How often the coordinating thread refreshes the pause flag while reads run.
const PAUSE_POLL: Duration = Duration::from_millis(20);

/// Origin of a call, retained during reconciliation. The worker assigns the identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocationSource<'a> {
    /// A top-level model proposal.
    Model,
    /// An operator command with its durable sequence.
    Operator(i64),
    /// A child read within a single program.
    Program {
        /// Durable action that requested this read.
        parent_action_id: &'a str,
        /// Zero-based ordinal when the action uses the worker's child ID format.
        read_index: Option<usize>,
    },
}

impl<'a> InvocationSource<'a> {
    fn from_action(id: &str, parent: Option<&'a str>, operator: Option<i64>) -> Self {
        if let Some(parent_action_id) = parent {
            // The persisted relationship establishes parentage. IDs alone never do.
            let read_index = id
                .strip_prefix(parent_action_id)
                .and_then(|suffix| suffix.strip_prefix(":read:"))
                .and_then(|index| index.parse().ok());
            return Self::Program {
                parent_action_id,
                read_index,
            };
        }
        operator.map_or(Self::Model, Self::Operator)
    }
}

/// Metadata for a tool acting on behalf of a saved model turn.
pub struct TurnContext<'a> {
    /// Durable action ID used to correlate dispatch and recovery.
    pub action_id: &'a str,
    /// Origin of the action being executed or reconciled.
    pub source: InvocationSource<'a>,
    /// Session on whose behalf this action runs.
    pub session: &'a str,
    /// Durable input sequence of the turn that supplied the action.
    pub input_sequence: i64,
    /// Initiating session owner.
    pub actor: &'a str,
    /// Worker deadline in Unix milliseconds.
    ///
    /// Return before it. The lease ends shortly after, and an outcome reported once the
    /// lease has ended is not recorded.
    pub deadline_ms: i64,
    pub(super) store: &'a Store,
    pub(super) lease: Option<&'a Lease>,
    pub(super) extension_tools: &'a [ToolSummary],
    pub(super) discovery_source: Option<i64>,
}

/// How a registered turn tool reaches the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exposure {
    /// Offered on every request and never displaced.
    Core,
    /// A tool from an extension. It is offered directly while the session has few
    /// of them and is otherwise found with `tool_search` first.
    Extension,
    /// Pinned and callable, but not offered because another tool reaches it.
    Hidden,
    /// Offered only while extension tools are deferred.
    Discovery,
}

/// What `tool_search` can show about one extension tool.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolSummary {
    /// Registered tool name.
    pub name: String,
    /// Pinned adapter version.
    pub version: String,
    /// What the tool does, as its adapter describes it.
    pub description: String,
    /// JSON schema for its arguments.
    pub arguments: Value,
}

impl TurnContext<'_> {
    /// Returns the tools eligible for this discovery call: session extensions
    /// on the ordinary path, or deferred core and extension tools on a routed
    /// request. Other tools receive an empty list.
    #[must_use]
    pub fn extension_tools(&self) -> &[ToolSummary] {
        self.extension_tools
    }

    /// Returns the store for reading host-defined session settings.
    #[must_use]
    pub fn store(&self) -> &Store {
        self.store
    }

    /// Admits a no-tools child for this top-level model action's saved turn.
    /// # Errors
    /// Returns an error if this is not a live top-level model action or admission fails.
    pub fn submit_child(
        &self,
        store: &mut Store,
        request: &harness_store::Submission<'_>,
        now_ms: i64,
    ) -> Result<harness_store::Admission, harness_store::Error> {
        let lease = self.delegation_lease(request.actor)?;
        store.submit_turn_child(lease, self.input_sequence, request, now_ms)
    }

    /// Admits a scoped explorer for this top-level model action's saved turn.
    ///
    /// # Errors
    /// Returns an error if this is not a live top-level model action or admission fails.
    pub fn submit_explorer(
        &self,
        store: &mut Store,
        request: &harness_store::Submission<'_>,
        now_ms: i64,
    ) -> Result<harness_store::Admission, harness_store::Error> {
        let lease = self.delegation_lease(request.actor)?;
        store.submit_turn_explorer(lease, self.input_sequence, request, now_ms)
    }

    /// Admits a scoped Explorer with the exact operator-approved tool subset.
    /// # Errors
    /// Returns an error if this is not a live top-level model action or admission fails.
    pub fn submit_explorer_with_tools(
        &self,
        store: &mut Store,
        request: &harness_store::Submission<'_>,
        tools: &[harness_store::ToolPin<'_>],
        now_ms: i64,
    ) -> Result<harness_store::Admission, harness_store::Error> {
        let lease = self.delegation_lease(request.actor)?;
        store.submit_turn_explorer_with_tools(lease, self.input_sequence, request, tools, now_ms)
    }

    /// Admits an implementation sub-agent from this model action's saved turn.
    /// The host must build the assignment after checking its own workspace policy.
    ///
    /// # Errors
    /// Returns an error if the invocation, lease, saved owner input, or assignment is invalid.
    pub fn submit_implementation(
        &self,
        store: &mut Store,
        request: &harness_store::Submission<'_>,
        now_ms: i64,
    ) -> Result<harness_store::Admission, harness_store::Error> {
        let lease = self.delegation_lease(request.actor)?;
        store.submit_turn_implementation(lease, self.input_sequence, request, now_ms)
    }

    /// Resolves this model action's implementation assignment from the worker lease.
    /// The returned request does not authorize publication.
    ///
    /// # Errors
    /// Returns an error if this is not a leased model invocation or the store rejects the read.
    pub fn implementation_assignment(
        &self,
        now_ms: i64,
    ) -> Result<Option<(i64, Vec<u8>)>, harness_store::Error> {
        let lease = self.delegation_lease(self.actor)?;
        self.store.implementation_assignment(lease, now_ms)
    }

    /// Loads the last successful private patch using this model action's exact lease.
    ///
    /// # Errors
    /// Returns an error if the implementation assignment or action record is unavailable.
    pub fn implementation_patch(
        &self,
        now_ms: i64,
    ) -> Result<Option<Vec<u8>>, harness_store::Error> {
        let lease = self.delegation_lease(self.actor)?;
        self.store.implementation_patch(lease, now_ms)
    }

    /// Requests cancellation on behalf of this top-level model action's saved turn.
    /// # Errors
    /// Returns an error if the action, saved turn, or delegated goal is unavailable.
    pub fn cancel_child(
        &self,
        store: &mut Store,
        child_goal: i64,
        now_ms: i64,
    ) -> Result<bool, harness_store::Error> {
        let lease = self.delegation_lease(self.actor)?;
        store.cancel_turn_child(lease, self.input_sequence, self.actor, child_goal, now_ms)
    }

    /// Records a bounded wait for this model input's delegated goal.
    ///
    /// # Errors
    /// Returns an error if this is not a leased model invocation or the target is unavailable.
    pub fn wait_for_child(
        &self,
        store: &mut Store,
        child_goal: i64,
        now_ms: i64,
    ) -> Result<i64, harness_store::Error> {
        let lease = self.delegation_lease(self.actor)?;
        store.wait_for_turn_child(lease, self.input_sequence, self.actor, child_goal, now_ms)
    }

    /// Queues a steering instruction on behalf of this leased model action.
    ///
    /// # Errors
    /// Returns an error if the invocation or target is not authorized.
    pub fn steer_child(
        &self,
        store: &mut Store,
        child_goal: i64,
        instruction: &str,
        now_ms: i64,
    ) -> Result<bool, harness_store::Error> {
        let lease = self.delegation_lease(self.actor)?;
        store.steer_turn_child(
            lease,
            self.input_sequence,
            self.actor,
            child_goal,
            instruction,
            now_ms,
        )
    }

    fn delegation_lease(&self, actor: &str) -> Result<&Lease, harness_store::Error> {
        if self.source != InvocationSource::Model || actor != self.actor {
            return Err(harness_store::Error::GoalUnavailable);
        }
        self.lease.ok_or(harness_store::Error::GoalUnavailable)
    }

    /// Returns whether the session owner requested a pause, or the pause state is unavailable.
    #[must_use]
    pub fn pause_requested(&self) -> bool {
        self.store
            .worker_pause_requested(self.session)
            .unwrap_or(true)
    }
}

impl TurnContext<'_> {
    /// Runs a concurrent read on the calling thread with the pause state sampled once.
    ///
    /// A tool's `execute` can call this to share its `execute_read` body. The gateway
    /// dispatches such tools through `execute_read` instead.
    #[must_use]
    pub fn run_read(&self, tool: &dyn ConcurrentRead, arguments: &Value) -> Outcome {
        let pause = AtomicBool::new(self.pause_requested());
        let context = ReadContext {
            action_id: self.action_id,
            source: self.source,
            session: self.session,
            input_sequence: self.input_sequence,
            actor: self.actor,
            deadline_ms: self.deadline_ms,
            pause: &pause,
        };
        tool.execute_read(&context, arguments)
    }
}

/// Metadata for a read-only call that may run beside other reads.
///
/// It carries no store handle: the store is not shared across threads, and a read must not
/// need it. The worker thread refreshes the pause state while the read runs.
pub struct ReadContext<'a> {
    /// Durable action ID used to correlate dispatch and recovery.
    pub action_id: &'a str,
    /// Origin of the action being executed or reconciled.
    pub source: InvocationSource<'a>,
    /// Session on whose behalf this action runs.
    pub session: &'a str,
    /// Durable input sequence of the turn that supplied the action.
    pub input_sequence: i64,
    /// Initiating session owner.
    pub actor: &'a str,
    /// Worker deadline in Unix milliseconds. Return before it.
    pub deadline_ms: i64,
    pause: &'a AtomicBool,
}

impl ReadContext<'_> {
    /// Returns whether the session owner requested a pause, or the pause state is unavailable.
    ///
    /// The value is refreshed on a short interval while the read runs.
    #[must_use]
    pub fn pause_requested(&self) -> bool {
        self.pause.load(Ordering::Relaxed)
    }
}

/// The execution half of a call that is safe to run concurrently with other reads.
///
/// Implement it only for a tool whose call has no side effects, writes nothing to the
/// store, and needs no approval. Shared access across threads is why it requires `Sync`.
pub trait ConcurrentRead: Sync {
    /// Executes the read after its dispatch commits. It may run beside other reads.
    fn execute_read(&self, context: &ReadContext<'_>, arguments: &Value) -> Outcome;
}

/// Restricted interface passed to a host's isolated program interpreter.
pub trait ProgramHost {
    /// Dispatches a single read or a batch of independent reads in order.
    /// # Errors
    /// Refusals, failures and uncertain reads stop the program.
    fn read(&mut self, calls: &[crate::model::TurnProposal]) -> Result<Vec<Value>, &'static str>;

    /// Return the preceding selected result after checking its file revisions.
    /// Hosts without revision checks report a cache miss.
    /// # Errors
    /// A refused or interrupted check must stop the program.
    fn previous(&mut self) -> Result<Value, &'static str> {
        Ok(Value::Null)
    }

    /// Inspect permitted tool metadata without loading it into model history.
    /// # Errors
    /// Returns a safe diagnostic if the host cannot serve this query.
    fn discover(&mut self, _query: super::ProgramQuery) -> Result<Value, &'static str> {
        Err("program_discovery_unavailable")
    }

    /// Records a numeric source location without exposing script error text.
    fn failure_line(&mut self, line: u32);

    /// Requests review of a missing key that was present in a child object.
    fn nested_field_warning(&mut self);

    /// Reports a pause, shutdown or expired worker deadline.
    fn cancelled(&self) -> bool;
}

/// Per-proposal resource limits. Hosts may tighten the worker's ceilings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProgramLimits {
    /// Total child calls, including calls inside batches.
    pub max_reads: usize,
    /// Maximum width of a single batch.
    pub max_batch: usize,
    /// Wall time in milliseconds, also bounded by the worker deadline.
    pub duration_ms: u32,
    /// Bytes of UTF-8 Lua source.
    pub max_source_bytes: usize,
    /// Bytes of JSON selected by Lua before adding host evidence.
    pub max_result_bytes: usize,
    /// Cumulative serialized child data delivered to a program.
    pub max_total_read_bytes: usize,
}

impl Default for ProgramLimits {
    fn default() -> Self {
        Self {
            max_reads: 32,
            max_batch: 8,
            duration_ms: 10_000,
            max_source_bytes: 8192,
            max_result_bytes: 16384,
            max_total_read_bytes: 32 * MAX_PAYLOAD_BYTES,
        }
    }
}

impl ProgramLimits {
    /// Maximum explicit program deadline. The worker can end a run earlier.
    pub const MAX_DURATION_MS: u32 = 60_000;

    /// Apply hard ceilings even when the caller supplied a larger allowance.
    #[must_use]
    pub fn bounded(self) -> Self {
        let ceiling = Self::default();
        Self {
            max_reads: self.max_reads.min(ceiling.max_reads),
            max_batch: self.max_batch.min(ceiling.max_batch).min(self.max_reads),
            duration_ms: self.duration_ms.min(Self::MAX_DURATION_MS),
            max_source_bytes: self.max_source_bytes.min(ceiling.max_source_bytes),
            max_result_bytes: self.max_result_bytes.min(ceiling.max_result_bytes),
            max_total_read_bytes: self.max_total_read_bytes.min(ceiling.max_total_read_bytes),
        }
    }
}

/// An isolated computation that can request reads through the worker.
pub trait ToolProgram {
    /// Resource allowances for this execution.
    fn limits(&self) -> ProgramLimits {
        ProgramLimits::default()
    }

    /// Returns only the value selected by the program or a safe failure code.
    fn run(&self, arguments: &Value, host: &mut dyn ProgramHost) -> Outcome;
}

pub(crate) enum Dispatch {
    Recorded(TurnAction),
    Program(Box<dyn ToolProgram>, usize),
}

/// Host assertion about the data a program call may consume.
/// This never grants access to an unpinned tool or enables concurrent execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramAccess<'a> {
    /// Keep a tool outside programs.
    Denied,
    /// Reads can be combined only within the same nonempty host-defined group.
    Read(&'a str),
    /// Deterministic local computation over arguments alone. The host guarantees
    /// no external I/O, credentials, side effects or use of ambient session data.
    Pure,
}

/// A host-registered adapter for ordinary model turns.
pub trait TurnTool {
    /// Returns the tool name and version.
    fn capability(&self) -> Capability<'_>;

    /// Checks a previously returned file revision without returning any new content.
    /// Hosts without a freshness check cannot vouch for a saved file observation.
    fn revision_matches(&self, _path: &str, _revision: &str) -> bool {
        false
    }

    /// Reports whether new model requests can use this adapter.
    fn available(&self) -> bool {
        true
    }

    /// Reports whether this session can use the adapter.
    fn available_for(&self, _store: &Store, _session: &str) -> bool {
        self.available()
    }

    /// Reports how this session's model reaches the tool. Built-in tools are core.
    fn exposure(&self, _store: &Store, _session: &str) -> Exposure {
        Exposure::Core
    }

    /// Adds session-specific text to the description. It must stay the same for the
    /// whole session, so the offered tool list keeps its prefix.
    fn session_description(&self, _store: &Store, _session: &str) -> Option<String> {
        None
    }

    /// Describes the tool to the model.
    fn description(&self) -> &'static str;

    /// Returns the JSON schema advertised for this tool's arguments.
    fn argument_schema(&self) -> Value;

    /// Checks the arguments before they are recorded.
    ///
    /// # Errors
    ///
    /// Returns a credential-free code for invalid input.
    fn validate(&self, arguments: &Value) -> Result<(), &'static str>;

    /// Explains a validation failure to the model. Return only a short,
    /// credential-free correction, without quoting the submitted arguments.
    fn validation_hint(&self, _arguments: &Value, _code: &str) -> Option<String> {
        None
    }

    /// Opts a read into programs. A program may use only one data source.
    fn program_source(&self) -> Option<&str> {
        None
    }

    /// Declares program access. Existing source declarations remain authoritative
    /// unless the host explicitly implements this method.
    fn program_access(&self) -> ProgramAccess<'_> {
        self.program_source()
            .map_or(ProgramAccess::Denied, ProgramAccess::Read)
    }

    /// Opt a versioned extension into program discovery while its schema is deferred.
    /// The saved request and current adapter must both permit this.
    fn allow_deferred_program_calls(&self) -> bool {
        false
    }

    /// Detaches the interpreter so the worker can dispatch reads on this gateway.
    fn program(&self) -> Option<Box<dyn ToolProgram>> {
        None
    }

    /// Returns the concurrent execution half when this tool's calls are read-only and may
    /// run beside other such calls. Tools default to sequential execution.
    fn concurrent_read(&self) -> Option<&dyn ConcurrentRead> {
        None
    }

    /// Executes the action after its dispatch commits.
    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome;

    /// Observes a previously dispatched action without repeating its effect.
    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        None
    }
}

/// A host check that runs after an action is recorded and before its adapter.
///
/// It receives the tool name and arguments and returns a credential-free code to
/// refuse the call. It cannot grant a call the gateway would refuse.
pub(crate) type TurnPolicy<'a> =
    dyn FnMut(&TurnContext<'_>, &str, &Value) -> Option<&'static str> + 'a;

/// Authority selected by the worker from the saved model turn.
pub(crate) struct TurnGrant<'a> {
    pub(crate) operator_command: Option<i64>,
    pub(crate) program_parent: Option<&'a str>,
    pub(crate) input_sequence: i64,
    // Discovery scope, not a capability grant.
    pub(crate) discovery_source: Option<i64>,
    pub(crate) capability: Capability<'a>,
}

impl<'a> TurnGrant<'a> {
    fn source(&self, id: &str) -> InvocationSource<'a> {
        InvocationSource::from_action(id, self.program_parent, self.operator_command)
    }
}

/// One saved call with the authority selected for it.
pub(crate) struct TurnCall<'a> {
    pub(crate) grant: TurnGrant<'a>,
    pub(crate) call: Call<'a>,
}

/// Result of committing a call's dispatch intent.
enum TurnStart {
    /// The same call was recorded earlier; nothing is dispatched again.
    Existing(TurnAction),
    /// The intent is committed and the call may execute.
    Dispatched { actor: String, bytes: usize },
}

/// Progress of one call within a concurrent batch.
enum TurnSlot {
    /// The call ended before execution, with its recorded action or its error.
    Settled(Result<TurnAction, Error>),
    /// The intent is committed. A refusal is the failed outcome code to record instead
    /// of executing.
    Dispatched {
        actor: String,
        bytes: usize,
        refusal: Option<&'static str>,
    },
}

/// Owned inputs for one concurrent read.
struct ReadJob<'a> {
    reader: Option<&'a dyn ConcurrentRead>,
    arguments: &'a Value,
    context: ReadContext<'a>,
}

impl<'a> Gateway<'a> {
    /// Registers an adapter that acts on behalf of a model turn.
    ///
    /// # Errors
    ///
    /// Returns an error if the exact name and version are registered already.
    pub fn register_turn_tool(&mut self, tool: impl TurnTool + 'a) -> Result<(), Error> {
        if self.approved_turn_adapter(tool.capability()).is_some() {
            return Err(Error::DuplicateTool);
        }
        self.turn_tools.push(Box::new(tool));
        Ok(())
    }

    /// Lets the host refuse turn actions. A refusal is saved as the action's failed outcome.
    pub fn set_turn_policy(
        &mut self,
        policy: impl FnMut(&TurnContext<'_>, &str, &Value) -> Option<&'static str> + 'a,
    ) {
        self.turn_policy = Some(Box::new(policy));
    }

    pub(crate) fn approved_turn_adapter(&self, pin: Capability<'_>) -> Option<&dyn TurnTool> {
        self.turn_tools
            .iter()
            .map(Box::as_ref)
            .find(|tool| tool.capability() == pin)
    }

    /// Lists eligible tools for discovery, and nothing for other adapters.
    fn searchable_tools(
        &self,
        store: &Store,
        session: &str,
        grant: &TurnGrant<'_>,
    ) -> Result<Vec<ToolSummary>, Error> {
        let searching = self
            .approved_turn_adapter(grant.capability)
            .is_some_and(|tool| tool.exposure(store, session) == Exposure::Discovery);
        if !searching {
            return Ok(Vec::new());
        }
        // For a routed request, only the deferred identities in the exact saved
        // request are discoverable. A search cannot add an unpinned or hidden tool.
        let routed: Option<crate::model::Request> = grant
            .discovery_source
            .map(|_| {
                let bytes = store.event_payload(session, grant.input_sequence)?;
                Ok::<_, Error>(serde_json::from_slice(&bytes)?)
            })
            .transpose()?;
        let mut tools = Vec::new();
        for pinned in store.session_tools(session)? {
            let pin = Capability {
                name: &pinned.name,
                version: &pinned.version,
            };
            let Some(adapter) = self.approved_turn_adapter(pin) else {
                continue;
            };
            let exposure = adapter.exposure(store, session);
            let eligible = if let Some(request) = &routed {
                matches!(exposure, Exposure::Core | Exposure::Extension)
                    && request.turn_tools.iter().any(|tool| {
                        tool.deferred && tool.name == pinned.name && tool.version == pinned.version
                    })
            } else {
                exposure == Exposure::Extension
            };
            if !eligible
                || !self.tool_allowed(store, session, pin.name)
                || !adapter.available_for(store, session)
            {
                continue;
            }
            let arguments = adapter.argument_schema();
            let description = arguments["description"]
                .as_str()
                .unwrap_or_else(|| adapter.description())
                .to_owned();
            tools.push(ToolSummary {
                name: pinned.name,
                version: pinned.version,
                description,
                arguments,
            });
        }
        Ok(tools)
    }

    /// Validates the complete saved call before any host-side preparation starts.
    /// The returned bytes are the exact input recorded if execution proceeds.
    pub(crate) fn validate_turn_tool(
        &self,
        grant: &TurnGrant<'_>,
        call: &Call<'_>,
    ) -> Result<Vec<u8>, Error> {
        if grant.capability.name != call.name {
            return Err(Error::Denied);
        }
        let tool = self
            .approved_turn_adapter(grant.capability)
            .ok_or(Error::Unavailable)?;
        let input = serde_json::to_vec(&call.arguments)?;
        if input.len() > MAX_PAYLOAD_BYTES {
            return Err(Error::PayloadLimit);
        }
        tool.validate(&call.arguments)
            .map_err(Error::InvalidArguments)?;
        Ok(input)
    }

    /// Reports whether the pinned adapter's calls may run beside other reads.
    pub(crate) fn is_concurrent_read(&self, pin: Capability<'_>) -> bool {
        self.approved_turn_adapter(pin)
            .is_some_and(|tool| tool.concurrent_read().is_some())
    }

    /// Validates the call and commits its dispatch intent.
    ///
    /// The gateway checks the call again at its authority boundary. The store write
    /// transaction ends before this returns.
    fn start_turn_action(
        &self,
        store: &mut Store,
        lease: &Lease,
        grant: &TurnGrant<'_>,
        call: &Call<'_>,
        clock: &dyn Fn() -> i64,
    ) -> Result<TurnStart, Error> {
        let input = self.validate_turn_tool(grant, call)?;
        let actor = store
            .session_owner(lease.session())?
            .ok_or(harness_store::Error::GoalUnavailable)?;
        let intent = TurnActionIntent {
            id: call.id,
            input_sequence: grant.input_sequence,
            actor: &actor,
            capability: grant.capability,
            input: &input,
        };
        let start = if let Some(parent) = grant.program_parent {
            store.begin_program_read(lease, &intent, parent, clock())?
        } else {
            store.begin_session_action(lease, &intent, grant.operator_command, clock())?
        };
        Ok(match start {
            TurnActionStart::Existing(action) => TurnStart::Existing(action),
            TurnActionStart::Dispatch => TurnStart::Dispatched {
                actor,
                bytes: input.len(),
            },
        })
    }

    /// Runs a contiguous batch of concurrent-read calls and records their results.
    ///
    /// Every intent commits, in call order, before any call executes. The calls then run
    /// in parallel on scoped threads that borrow only the adapters and owned inputs, and
    /// the results commit in call order after all of them return. No store transaction is
    /// open while the reads run, and the store stays on the calling thread, which keeps the
    /// pause state current for the readers. Each call yields its own result, so a refused
    /// call does not affect the others.
    pub(crate) fn execute_turn_reads(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        calls: &[TurnCall<'_>],
        clock: &dyn Fn() -> i64,
        deadline_ms: i64,
    ) -> Vec<Result<TurnAction, Error>> {
        let policy = self.timings.start();
        let mut slots: Vec<TurnSlot> = calls
            .iter()
            .map(|call| {
                match self.start_turn_action(store, lease, &call.grant, &call.call, clock) {
                    Ok(TurnStart::Existing(action)) => TurnSlot::Settled(Ok(action)),
                    Ok(TurnStart::Dispatched { actor, bytes }) => TurnSlot::Dispatched {
                        bytes,
                        actor,
                        refusal: None,
                    },
                    Err(error) => TurnSlot::Settled(Err(error)),
                }
            })
            .collect();

        self.screen_dispatched(store, lease, calls, &mut slots, deadline_ms);
        if let Some(first) = calls.first() {
            self.timings.finish(
                lease.session(),
                first.grant.input_sequence,
                super::Operation::Policy,
                policy,
                slots.iter().any(|slot| {
                    matches!(
                        slot,
                        TurnSlot::Dispatched {
                            refusal: Some(_),
                            ..
                        }
                    )
                }),
            );
        }
        let outcomes = self.run_reads(store, lease, calls, &slots, deadline_ms);
        calls
            .iter()
            .zip(slots)
            .zip(outcomes)
            .map(|((call, slot), (outcome, mut sample))| match slot {
                TurnSlot::Settled(result) => result,
                TurnSlot::Dispatched { refusal, bytes, .. } => {
                    if let Some(sample) = &mut sample {
                        sample.dispatch_delay(policy);
                        sample.tool(call.call.name, bytes, call.grant.program_parent.is_some());
                        sample.counts.insert("batch_size", calls.len() as u64);
                    }
                    let outcome = refusal.map_or(outcome, Outcome::Failed);
                    super::record_sized_outcome(outcome, |record, size| {
                        self.timings.result(lease.session(), sample, size, record);
                        store.record_turn_action_outcome(lease, call.call.id, record, clock())
                    })
                }
            })
            .collect()
    }

    /// Applies the host policy and availability checks to each dispatched call, as the
    /// sequential path does, before any call executes.
    fn screen_dispatched(
        &mut self,
        store: &Store,
        lease: &Lease,
        calls: &[TurnCall<'_>],
        slots: &mut [TurnSlot],
        deadline_ms: i64,
    ) {
        for (call, slot) in calls.iter().zip(slots) {
            let TurnSlot::Dispatched { actor, refusal, .. } = slot else {
                continue;
            };
            let context = TurnContext {
                action_id: call.call.id,
                source: call.grant.source(call.call.id),
                session: lease.session(),
                input_sequence: call.grant.input_sequence,
                actor,
                deadline_ms,
                store,
                lease: Some(lease),
                extension_tools: &[],
                discovery_source: None,
            };
            if !self.tool_allowed(store, lease.session(), call.call.name) {
                *refusal = Some("turn_tool_unavailable");
                continue;
            }
            *refusal = self
                .turn_policy
                .as_mut()
                .and_then(|policy| policy(&context, call.call.name, &call.call.arguments));
            if refusal.is_none()
                && !self
                    .approved_turn_adapter(call.grant.capability)
                    .is_some_and(|tool| tool.available_for(store, lease.session()))
            {
                *refusal = Some("turn_tool_unavailable");
            }
        }
    }

    /// Executes every accepted call on its own thread and returns outcomes by call index.
    /// Calls that were settled or refused get a placeholder that the caller discards.
    fn run_reads(
        &self,
        store: &Store,
        lease: &Lease,
        calls: &[TurnCall<'_>],
        slots: &[TurnSlot],
        deadline_ms: i64,
    ) -> Vec<(Outcome, Option<super::Timing>)> {
        let pause = AtomicBool::new(
            store
                .worker_pause_requested(lease.session())
                .unwrap_or(true),
        );
        let jobs: Vec<Option<ReadJob<'_>>> = calls
            .iter()
            .zip(slots)
            .map(|(call, slot)| {
                let TurnSlot::Dispatched {
                    actor,
                    refusal: None,
                    ..
                } = slot
                else {
                    return None;
                };
                Some(ReadJob {
                    reader: self
                        .approved_turn_adapter(call.grant.capability)
                        .and_then(TurnTool::concurrent_read),
                    arguments: &call.call.arguments,
                    context: ReadContext {
                        action_id: call.call.id,
                        source: call.grant.source(call.call.id),
                        session: lease.session(),
                        input_sequence: call.grant.input_sequence,
                        actor,
                        deadline_ms,
                        pause: &pause,
                    },
                })
            })
            .collect();

        let timings = &self.timings;
        thread::scope(|scope| {
            let (done, finished) = mpsc::channel();
            let handles: Vec<_> = jobs
                .iter()
                .map(|job| {
                    let done = done.clone();
                    job.as_ref().map(|job| {
                        scope.spawn(move || {
                            let outcome = job.reader.map_or(
                                (Outcome::Failed("turn_tool_not_concurrent"), None),
                                |reader| {
                                    timings.execute(
                                        job.context.input_sequence,
                                        super::Operation::Read,
                                        || reader.execute_read(&job.context, job.arguments),
                                    )
                                },
                            );
                            // The receiver outlives every sender, so a failed send is moot.
                            let _ = done.send(());
                            outcome
                        })
                    })
                })
                .collect();
            drop(done);

            let mut running = handles.iter().flatten().count();
            while running > 0 {
                match finished.recv_timeout(PAUSE_POLL) {
                    Ok(()) => running -= 1,
                    Err(RecvTimeoutError::Timeout) => pause.store(
                        store
                            .worker_pause_requested(lease.session())
                            .unwrap_or(true),
                        Ordering::Relaxed,
                    ),
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            handles
                .into_iter()
                .map(|handle| {
                    handle.map_or((Outcome::Unknown("turn_tool_skipped"), None), |handle| {
                        handle
                            .join()
                            .unwrap_or((Outcome::Unknown("turn_tool_panicked"), None))
                    })
                })
                .collect()
        })
    }

    pub(crate) fn execute_turn_tool(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        grant: &TurnGrant<'_>,
        call: &Call<'_>,
        clock: &dyn Fn() -> i64,
        deadline_ms: i64,
    ) -> Result<Dispatch, Error> {
        let policy = self.timings.start();
        let (actor, bytes) = match self.start_turn_action(store, lease, grant, call, clock)? {
            TurnStart::Existing(action) => return Ok(Dispatch::Recorded(action)),
            TurnStart::Dispatched { actor, bytes } => (actor, bytes),
        };
        if !self.tool_allowed(store, lease.session(), call.name) {
            self.timings.finish(
                lease.session(),
                grant.input_sequence,
                super::Operation::Policy,
                policy,
                true,
            );
            return record_outcome(Outcome::Failed("turn_tool_unavailable"), |record| {
                store.record_turn_action_outcome(lease, call.id, record, clock())
            })
            .map(Dispatch::Recorded);
        }
        let extension_tools = self.searchable_tools(store, lease.session(), grant)?;
        let tool = self
            .turn_tools
            .iter_mut()
            .find(|tool| tool.capability() == grant.capability)
            .ok_or(Error::Unavailable)?;

        let context = TurnContext {
            action_id: call.id,
            source: grant.source(call.id),
            session: lease.session(),
            input_sequence: grant.input_sequence,
            actor: &actor,
            deadline_ms,
            store,
            lease: Some(lease),
            extension_tools: &extension_tools,
            discovery_source: grant.discovery_source,
        };
        let refusal = self
            .turn_policy
            .as_mut()
            .and_then(|policy| policy(&context, call.name, &call.arguments));
        let refusal = refusal.or_else(|| {
            (!tool.available_for(store, lease.session())).then_some("turn_tool_unavailable")
        });
        self.timings.finish(
            lease.session(),
            grant.input_sequence,
            super::Operation::Policy,
            policy,
            refusal.is_some(),
        );
        let (outcome, mut sample) = if let Some(code) = refusal {
            (Outcome::Failed(code), None)
        } else if let Some(program) = tool.program() {
            if grant.program_parent.is_none() && grant.operator_command.is_none() {
                return Ok(Dispatch::Program(program, bytes));
            }
            (Outcome::Failed("program_nested"), None)
        } else {
            self.timings
                .execute(grant.input_sequence, super::Operation::Tool, || {
                    tool.execute(&context, &call.arguments)
                })
        };
        if let Some(sample) = &mut sample {
            sample.dispatch_delay(policy);
            sample.tool(call.name, bytes, grant.program_parent.is_some());
        }
        super::record_sized_outcome(outcome, |record, size| {
            self.timings.result(lease.session(), sample, size, record);
            store.record_turn_action_outcome(lease, call.id, record, clock())
        })
        .map(Dispatch::Recorded)
    }

    pub(crate) fn recover_turn_tools(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        clock: &dyn Fn() -> i64,
        deadline_ms: i64,
    ) -> Result<(), Error> {
        for action in store.interrupted_turn_actions(lease, clock())? {
            let pin = Capability {
                name: &action.tool,
                version: &action.version,
            };
            let context = TurnContext {
                action_id: &action.id,
                source: InvocationSource::from_action(
                    &action.id,
                    action.program_parent.as_deref(),
                    action.operator_command,
                ),
                session: lease.session(),
                input_sequence: action.input_sequence,
                actor: &action.actor,
                deadline_ms,
                store,
                lease: None,
                extension_tools: &[],
                discovery_source: None,
            };
            let outcome = self
                .turn_tools
                .iter_mut()
                .find(|tool| tool.capability() == pin)
                .and_then(|tool| tool.reconcile(&context))
                .unwrap_or(Outcome::Unknown("no_confirmed_outcome"));
            record_outcome(outcome, |record| {
                store.record_turn_action_outcome(lease, &action.id, record, clock())
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod origin_tests {
    use super::InvocationSource;

    #[test]
    fn only_a_recorded_parent_makes_an_action_a_program_read() {
        let id = "turn:read:12";
        assert_eq!(
            InvocationSource::from_action(id, None, None),
            InvocationSource::Model
        );
        assert_eq!(
            InvocationSource::from_action(id, None, Some(9)),
            InvocationSource::Operator(9)
        );
        assert_eq!(
            InvocationSource::from_action(id, Some("turn"), None),
            InvocationSource::Program {
                parent_action_id: "turn",
                read_index: Some(12)
            }
        );
    }
}
