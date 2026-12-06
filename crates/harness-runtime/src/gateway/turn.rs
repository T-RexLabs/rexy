use super::{record_outcome, Call, Capability, Error, Gateway, Outcome, MAX_PAYLOAD_BYTES};
use harness_store::{Lease, Store, TurnAction, TurnActionIntent, TurnActionStart};
use serde_json::Value;

/// Metadata for a tool acting on behalf of a saved model turn.
pub struct TurnContext<'a> {
    /// Durable action ID used to correlate dispatch and recovery.
    pub action_id: &'a str,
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
}

impl TurnContext<'_> {
    /// Returns the store for reading host-defined session settings.
    #[must_use]
    pub fn store(&self) -> &Store {
        self.store
    }

    /// Returns whether the session owner requested a pause, or the pause state is unavailable.
    #[must_use]
    pub fn pause_requested(&self) -> bool {
        self.store
            .worker_pause_requested(self.session)
            .unwrap_or(true)
    }
}

/// A host-registered adapter for ordinary model turns.
pub trait TurnTool {
    /// Returns the tool name and version.
    fn capability(&self) -> Capability<'_>;

    /// Reports whether new model requests can use this adapter.
    fn available(&self) -> bool {
        true
    }

    /// Reports whether this session can use the adapter.
    fn available_for(&self, _store: &Store, _session: &str) -> bool {
        self.available()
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
    pub(crate) input_sequence: i64,
    pub(crate) capability: Capability<'a>,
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

    pub(crate) fn execute_turn_tool(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        grant: &TurnGrant<'_>,
        call: &Call<'_>,
        clock: &dyn Fn() -> i64,
        deadline_ms: i64,
    ) -> Result<TurnAction, Error> {
        // The gateway checks the call again at its authority boundary.
        let input = self.validate_turn_tool(grant, call)?;
        let tool = self
            .turn_tools
            .iter_mut()
            .find(|tool| tool.capability() == grant.capability)
            .ok_or(Error::Unavailable)?;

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
        if let TurnActionStart::Existing(action) =
            store.begin_turn_action(lease, &intent, clock())?
        {
            return Ok(action);
        }

        let context = TurnContext {
            action_id: call.id,
            session: lease.session(),
            input_sequence: grant.input_sequence,
            actor: &actor,
            deadline_ms,
            store,
        };
        let refusal = self
            .turn_policy
            .as_mut()
            .and_then(|policy| policy(&context, call.name, &call.arguments));
        let outcome = if let Some(code) = refusal {
            Outcome::Failed(code)
        } else if tool.available_for(store, lease.session()) {
            tool.execute(&context, &call.arguments)
        } else {
            Outcome::Failed("turn_tool_unavailable")
        };
        record_outcome(outcome, |record| {
            store.record_turn_action_outcome(lease, call.id, record, clock())
        })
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
                session: lease.session(),
                input_sequence: action.input_sequence,
                actor: &action.actor,
                deadline_ms,
                store,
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
