use super::{Assignment, Policy, Proposal, Workspace};
use crate::workspace_tools::Kind;
use harness_runtime::gateway::{Capability, Error, Gateway, Outcome, TurnContext, TurnTool};
use harness_store::{Store, ToolPin, IMPLEMENTATION_TOOLS};
use serde_json::{json, Value};
use std::sync::{atomic::Ordering, Arc};

pub(crate) fn register(gateway: &mut Gateway<'_>, policy: &Arc<Policy>) -> Result<(), Error> {
    for pin in IMPLEMENTATION_TOOLS {
        let operation = match pin.name {
            "subagent.read" => Operation::Read(Kind::Read),
            "subagent.list" => Operation::Read(Kind::List),
            "subagent.search" => Operation::Read(Kind::Search),
            "subagent.patch" => Operation::Patch,
            "subagent.test" => Operation::Test,
            _ => return Err(Error::Unavailable),
        };
        gateway.register_turn_tool(Tool {
            operation,
            pin,
            policy: policy.clone(),
        })?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Operation {
    Read(Kind),
    Patch,
    Test,
}

struct Tool {
    operation: Operation,
    pin: ToolPin<'static>,
    policy: Arc<Policy>,
}

impl Tool {
    fn test(
        &self,
        context: &TurnContext<'_>,
        goal: i64,
        assignment: &Assignment,
        arguments: &Value,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let patch = context
            .implementation_patch(crate::now_ms())
            .map_err(|_| "implementation_patch_unavailable")?
            .ok_or("implementation_patch_unavailable")?;
        let proposal = Proposal::from_patch_result(&patch, &assignment.base)
            .map_err(|_| "implementation_patch_unavailable")?;
        let snapshot = proposal
            .snapshot_for_test(&self.policy.workspace, stop)
            .map_err(|_| "implementation_base_unavailable")?;
        let current_profile = || {
            let parent = self
                .policy
                .parent_session(context.store(), goal)
                .map_err(|_| "implementation_policy_unavailable")?
                .ok_or("implementation_policy_unavailable")?;
            crate::mode::profile(context.store(), &parent)
                .map_err(|_| "command_profile_unavailable")
        };
        let (state, output) =
            self.policy
                .checks
                .run(&snapshot, arguments, &current_profile, stop)?;
        Ok(json!({
            "check": arguments["check"],
            "proposal_digest": crate::edits::proposal_digest(&patch),
            "state": state,
            "output": output,
        }))
    }
}

impl TurnTool for Tool {
    fn capability(&self) -> Capability<'_> {
        Capability {
            name: self.pin.name,
            version: self.pin.version,
        }
    }

    fn description(&self) -> &'static str {
        match self.operation {
            Operation::Read(Kind::List) => "List files in the original filtered assignment snapshot.",
            Operation::Read(Kind::Read) => "Read text and its revision from the original filtered assignment snapshot.",
            Operation::Read(Kind::Search) => "Search text in the original filtered assignment snapshot.",
            Operation::Patch => "Prepare one complete patch against the original snapshot, using snapshot revisions for existing files. A successful patch replaces the prior proposal. This never updates the live workspace.",
            Operation::Test => "Run an operator-configured check on the latest successful patch in a disposable snapshot. A replacement patch must be tested separately.",
        }
    }

    fn argument_schema(&self) -> Value {
        match self.operation {
            Operation::Read(kind) => kind.private_schema(),
            Operation::Patch => Proposal::patch_schema(),
            Operation::Test => self.policy.checks.schema(),
        }
    }

    fn available_for(&self, store: &Store, session: &str) -> bool {
        self.policy.authorizes(store, session).unwrap_or(false)
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        match self.operation {
            Operation::Read(kind) => kind.validate_private(arguments),
            Operation::Patch => Proposal::validate_patch(arguments),
            Operation::Test => self.policy.checks.validate(arguments),
        }
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let Ok(Some((goal, bytes))) = context.implementation_assignment(crate::now_ms()) else {
            return Outcome::Failed("implementation_assignment_unavailable");
        };
        let stop = || {
            self.policy.stop.load(Ordering::Relaxed)
                || crate::now_ms() >= context.deadline_ms
                || context.pause_requested()
                || !matches!(
                    self.policy.parent_session(context.store(), goal),
                    Ok(Some(_))
                )
        };
        let Some(assignment) = self.policy.assignment(&bytes) else {
            return Outcome::Failed("implementation_policy_unavailable");
        };
        let workspace = &self.policy.workspace;
        let result = match self.operation {
            Operation::Read(kind) => assignment
                .base
                .restore(workspace, &stop)
                .and_then(|snapshot| {
                    let private = Workspace::open(snapshot.path())?;
                    kind.read_private(&private, arguments, &stop)
                        .map_err(std::io::Error::other)
                })
                .map_err(|_| "implementation_read_failed"),
            Operation::Patch => Proposal::prepare(&assignment.base, workspace, arguments, &stop)
                .map_err(|_| "implementation_patch_failed"),
            Operation::Test => self.test(context, goal, &assignment, arguments, &stop),
        };
        if stop()
            || !matches!(
                context.implementation_assignment(crate::now_ms()),
                Ok(Some(_))
            )
        {
            return Outcome::Failed("implementation_interrupted");
        }
        match result {
            Ok(value) => Outcome::Succeeded(value),
            Err(code) => Outcome::Failed(code),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("implementation_tool_interrupted"))
    }
}
