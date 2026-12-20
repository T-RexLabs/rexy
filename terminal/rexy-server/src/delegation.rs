use harness_runtime::gateway::{Capability, Outcome, TurnContext, TurnTool};
use harness_store::{GoalKind, Store, Submission};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{io, sync::Arc};

use crate::workspace_tools::{
    ExplorerProfile, ExplorerRequest, ExplorerScope, MAX_DELEGATION_CONTEXT_BYTES,
};

pub(crate) const PIN: Capability<'static> = Capability {
    name: "subagent.spawn",
    version: "1",
};

const MAX_QUESTION_BYTES: usize = 2_048;

pub(crate) const EXPLORE: Capability<'static> = Capability {
    name: "subagent.explore",
    version: "1",
};

pub(crate) const CANCEL: Capability<'static> = Capability {
    name: "subagent.cancel",
    version: "1",
};

pub(crate) const STEER: Capability<'static> = Capability {
    name: "subagent.steer",
    version: "1",
};

pub(crate) const WAIT: Capability<'static> = Capability {
    name: "subagent.wait",
    version: "1",
};

pub(crate) fn explorer_scope(
    workspace: &Arc<crate::workspace::Workspace>,
    scope: Option<String>,
    profile: Option<ExplorerProfile>,
    hooks: &crate::policy::Hooks,
    providers: &[crate::config::SubAgentProviders],
) -> io::Result<Option<Arc<ExplorerScope>>> {
    let Some(scope) = scope else {
        if profile.is_some() {
            return Err(io::Error::other(
                "--explorer-profile requires --explorer-scope",
            ));
        }
        return Ok(None);
    };
    if !hooks.is_empty() {
        return Err(io::Error::other(
            "--explorer-scope cannot be used with tool-call hooks",
        ));
    }
    let first = providers
        .first()
        .ok_or_else(|| io::Error::other("explorer workers are unavailable"))?;
    let selection = first
        .explorer
        .as_deref()
        .map(harness_runtime::model::Provider::selection)
        .ok_or_else(|| io::Error::other("explorer model is unavailable"))?;
    let generation = first.explorer_generation;
    if providers.iter().any(|pair| {
        pair.explorer_generation != generation
            || pair
                .explorer
                .as_deref()
                .is_none_or(|provider| provider.selection() != selection)
    }) {
        return Err(io::Error::other(
            "explorer workers disagree on model selection",
        ));
    }
    let mut scope =
        ExplorerScope::open(workspace, scope, selection, generation).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("cannot bind --explorer-scope: {error}"),
            )
        })?;
    scope.profile = profile;
    Ok(Some(Arc::new(scope)))
}

pub(crate) enum Spawn {
    Advisory(Option<Store>),
    Explorer(Option<(Store, Arc<ExplorerScope>)>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Brief<'a> {
    question: &'a str,
    #[serde(default)]
    context: &'a str,
}

fn brief(arguments: &Value, context_bytes: usize) -> Result<Brief<'_>, &'static str> {
    let brief = Brief::deserialize(arguments).map_err(|_| "invalid_delegation_brief")?;
    if brief.question.trim().is_empty()
        || brief.question.len() > MAX_QUESTION_BYTES
        || brief.context.len() > context_bytes
    {
        return Err("invalid_delegation_brief");
    }
    Ok(brief)
}

fn session_id(context: &TurnContext<'_>) -> String {
    format!("harness:child:{}", context.action_id)
}

fn receipt(goal_id: i64, parent: &harness_store::ParentLink) -> Outcome {
    Outcome::Succeeded(json!({"child_goal_id": goal_id, "parent": parent}))
}

impl TurnTool for Spawn {
    fn capability(&self) -> Capability<'_> {
        match self {
            Self::Advisory(_) => PIN,
            Self::Explorer(_) => EXPLORE,
        }
    }

    fn available_for(&self, _store: &Store, _session: &str) -> bool {
        match self {
            Self::Advisory(store) => store.is_some(),
            Self::Explorer(config) => config.as_ref().is_some_and(|(_, scope)| scope.is_current()),
        }
    }

    fn description(&self) -> &'static str {
        match self {
            Self::Advisory(_) => {
                "Start independent advisory work in an isolated session. The sub-agent sees only the question and explicit context, has no tools, and returns its result to this session asynchronously. Do not send secrets."
            }
            Self::Explorer(_) => {
                "Start a read-only sub-agent using the operator-assigned directory and tool policy. It returns findings to this session asynchronously. Do not send secrets."
            }
        }
    }

    fn session_description(&self, _store: &Store, _session: &str) -> Option<String> {
        let Self::Explorer(Some((_, scope))) = self else {
            return None;
        };
        let policy = scope.profile.as_ref().map_or_else(
            || format!("Allowed tools: read, list, search. Explicit context is limited to {MAX_DELEGATION_CONTEXT_BYTES} bytes."),
            ExplorerProfile::description,
        );
        Some(format!(
            "The assigned workspace directory is {:?}. {policy}",
            scope.path
        ))
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "question": {"type": "string", "description": "A specific independent question"},
                "context": {"type": "string", "description": "Only the excerpts needed to answer"}
            },
            "required": ["question"],
            "additionalProperties": false
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        let context_bytes = match self {
            Self::Explorer(Some((_, scope))) => scope.context_bytes(),
            _ => MAX_DELEGATION_CONTEXT_BYTES,
        };
        brief(arguments, context_bytes).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let (store, source, scope) = match self {
            Self::Advisory(Some(store)) => (store, PIN.name, None),
            Self::Explorer(Some((store, scope))) => (store, EXPLORE.name, Some(&**scope)),
            _ => return Outcome::Failed("delegation_disabled"),
        };
        let context_bytes =
            scope.map_or(MAX_DELEGATION_CONTEXT_BYTES, ExplorerScope::context_bytes);
        let brief = match brief(arguments, context_bytes) {
            Ok(brief) => brief,
            Err(code) => return Outcome::Failed(code),
        };
        let now = super::now_ms();
        if now >= context.deadline_ms || context.pause_requested() {
            return Outcome::Failed("delegation_interrupted");
        }

        let session = session_id(context);
        let (kind, contract, payload) = if let Some(scope) = scope {
            if !scope.is_current() {
                return Outcome::Failed("explorer_scope_unavailable");
            }
            (
                harness_store::EXPLORER_KIND,
                harness_store::EXPLORER_CONTRACT,
                serde_json::to_string(&ExplorerRequest {
                    question: brief.question,
                    context: brief.context,
                    scope: &scope.path,
                    directory_identity: &scope.identity,
                    selection: scope.selection.clone(),
                    generation: scope.generation,
                    profile: scope.profile.clone(),
                }),
            )
        } else {
            (
                harness_store::ADVISORY_KIND,
                harness_store::ADVISORY_CONTRACT,
                Ok(json!({"question": brief.question, "context": brief.context}).to_string()),
            )
        };
        let Ok(payload) = payload else {
            return Outcome::Failed("delegation_unavailable");
        };
        let request = Submission {
            actor: context.actor,
            session: &session,
            source,
            idempotency_key: &session,
            kind: GoalKind::new(kind),
            contract,
            payload: payload.as_bytes(),
        };
        let admission = if let Some(scope) = scope {
            context.submit_explorer_with_tools(store, &request, &scope.tool_pins(), now)
        } else {
            context.submit_child(store, &request, now)
        };
        let admission = match admission {
            Ok(admission) => admission,
            Err(harness_store::Error::ChildCapacity) => {
                return Outcome::Failed("delegation_capacity");
            }
            Err(_) => return Outcome::Failed("delegation_unavailable"),
        };
        match store.child_parent(admission.goal_id) {
            Ok(Some(parent)) => receipt(admission.goal_id, &parent),
            _ => Outcome::Unknown("delegation_receipt_unavailable"),
        }
    }

    fn reconcile(&mut self, context: &TurnContext<'_>) -> Option<Outcome> {
        let session = session_id(context);
        let store = match self {
            Self::Advisory(store) => store.as_ref()?,
            Self::Explorer(config) => &config.as_ref()?.0,
        };
        for goal_id in store.session_goals(&session).ok()? {
            let parent = store.child_parent(goal_id).ok()??;
            if parent.session == context.session {
                return Some(receipt(goal_id, &parent));
            }
        }
        None
    }
}

pub(crate) struct Cancel(pub(crate) Option<Store>);

pub(crate) struct Wait(pub(crate) Option<Store>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancellation {
    sub_agent_goal_id: i64,
}

impl Cancellation {
    fn goal_id(arguments: &Value) -> Result<i64, &'static str> {
        let request = Self::deserialize(arguments).map_err(|_| "invalid_sub_agent_goal_id")?;
        if request.sub_agent_goal_id <= 0 {
            return Err("invalid_sub_agent_goal_id");
        }
        Ok(request.sub_agent_goal_id)
    }
}

impl TurnTool for Cancel {
    fn capability(&self) -> Capability<'_> {
        CANCEL
    }

    fn available_for(&self, _store: &Store, _session: &str) -> bool {
        self.0.is_some()
    }

    fn description(&self) -> &'static str {
        "Request cancellation of a sub-agent delegated for the current owner message. Use the goal ID from its spawn receipt. Cancellation settles asynchronously."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"sub_agent_goal_id": {"type": "integer", "minimum": 1}},
            "required": ["sub_agent_goal_id"],
            "additionalProperties": false
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        Cancellation::goal_id(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let Some(store) = &mut self.0 else {
            return Outcome::Failed("delegation_disabled");
        };
        let goal_id = match Cancellation::goal_id(arguments) {
            Ok(goal_id) => goal_id,
            Err(code) => return Outcome::Failed(code),
        };
        let now = super::now_ms();
        if now >= context.deadline_ms || context.pause_requested() {
            return Outcome::Failed("delegation_interrupted");
        }

        match context.cancel_child(store, goal_id, now) {
            Ok(changed) => Outcome::Succeeded(json!({
                "sub_agent_goal_id": goal_id,
                "cancellation_requested": true,
                "already_requested": !changed,
            })),
            Err(harness_store::Error::GoalInactive) => {
                Outcome::Failed("sub_agent_already_finished")
            }
            Err(_) => Outcome::Failed("sub_agent_unavailable"),
        }
    }
}

impl TurnTool for Wait {
    fn capability(&self) -> Capability<'_> {
        WAIT
    }

    fn available_for(&self, _store: &Store, _session: &str) -> bool {
        self.0.is_some()
    }

    fn description(&self) -> &'static str {
        "Wait for one sub-agent delegated for the current owner message. Use its spawn receipt goal ID. The next model step resumes when the result arrives or after 30 seconds."
    }

    fn argument_schema(&self) -> Value {
        Cancel(None).argument_schema()
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        Cancellation::goal_id(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let Some(store) = &mut self.0 else {
            return Outcome::Failed("delegation_disabled");
        };
        let goal_id = match Cancellation::goal_id(arguments) {
            Ok(goal_id) => goal_id,
            Err(code) => return Outcome::Failed(code),
        };
        let now = super::now_ms();
        if now >= context.deadline_ms || context.pause_requested() {
            return Outcome::Failed("delegation_interrupted");
        }
        match context.wait_for_child(store, goal_id, now) {
            Ok(deadline) => Outcome::Succeeded(json!({
                "sub_agent_goal_id": goal_id,
                "wait_deadline_ms": deadline,
            })),
            Err(_) => Outcome::Failed("sub_agent_wait_unavailable"),
        }
    }
}

pub(crate) struct Steer(pub(crate) Option<Store>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Steering<'a> {
    sub_agent_goal_id: i64,
    instruction: &'a str,
}

impl<'a> Steering<'a> {
    fn parse(arguments: &'a Value) -> Result<Self, &'static str> {
        let steering = Self::deserialize(arguments).map_err(|_| "invalid_sub_agent_steer")?;
        if steering.sub_agent_goal_id <= 0
            || steering.instruction.trim().is_empty()
            || steering.instruction.len() > 1024
        {
            return Err("invalid_sub_agent_steer");
        }
        Ok(steering)
    }
}

impl TurnTool for Steer {
    fn capability(&self) -> Capability<'_> {
        STEER
    }

    fn available_for(&self, _store: &Store, _session: &str) -> bool {
        self.0.is_some()
    }

    fn description(&self) -> &'static str {
        "Send a short instruction to an open sub-agent delegated for the current owner message. Use its spawn receipt goal ID. Steering is queued without changing the sub-agent's permissions."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "sub_agent_goal_id": {"type": "integer", "minimum": 1},
                "instruction": {"type": "string", "minLength": 1, "maxLength": 1024}
            },
            "required": ["sub_agent_goal_id", "instruction"],
            "additionalProperties": false
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        Steering::parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let Some(store) = &mut self.0 else {
            return Outcome::Failed("delegation_disabled");
        };
        let steering = match Steering::parse(arguments) {
            Ok(steering) => steering,
            Err(code) => return Outcome::Failed(code),
        };
        let now = super::now_ms();
        if now >= context.deadline_ms || context.pause_requested() {
            return Outcome::Failed("delegation_interrupted");
        }
        match context.steer_child(store, steering.sub_agent_goal_id, steering.instruction, now) {
            Ok(added) => Outcome::Succeeded(json!({
                "sub_agent_goal_id": steering.sub_agent_goal_id,
                "steering_queued": true,
                "already_queued": !added,
            })),
            Err(_) => Outcome::Failed("sub_agent_steer_unavailable"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_brief_context_limit_counts_utf8_bytes() {
        let arguments = json!({"question": "Read a report", "context": "é"});
        assert!(brief(&arguments, 2).is_ok());
        assert_eq!(brief(&arguments, 1).err(), Some("invalid_delegation_brief"));
        assert!(brief(&json!({"question": "Read a report"}), 0).is_ok());
    }
}
