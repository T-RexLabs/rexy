use harness_runtime::gateway::{Capability, Outcome, TurnContext, TurnTool};
use harness_store::{GoalKind, Store, Submission};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{io, sync::Arc};

use crate::workspace_tools::{
    explorer_context_bytes, explorer_tool_pins, ExplorerProfile, ExplorerRequest, ExplorerScope,
    MAX_DELEGATION_CONTEXT_BYTES,
};

pub(crate) const PIN: Capability<'static> = Capability {
    name: "subagent.spawn",
    version: "1",
};

mod gate;
pub(crate) use gate::{offer, Gate};

#[derive(Clone, Copy)]
pub(crate) struct Policy {
    pub(crate) default_mode: rexy_protocol::DelegationMode,
    pub(crate) project: bool,
    pub(crate) review_patches: bool,
}

impl Policy {
    pub(crate) fn mode(
        self,
        store: &Store,
        session: &str,
    ) -> Result<rexy_protocol::DelegationMode, harness_store::Error> {
        crate::mode::delegation(store, session, self.default_mode)
    }

    pub(crate) fn status(self, store: &Store, session: &str, edits: &crate::edits::Edits) -> Value {
        use rexy_protocol::DelegationMode;
        let mode = self.mode(store, session).unwrap_or(DelegationMode::Off);
        let guidance = match mode {
            DelegationMode::Off => "Delegation is disabled. Work alone.",
            DelegationMode::Manual if !self.project => "Delegate only on a direct user instruction.",
            _ => "Handle simple tasks alone. For parallel work, save two distinct steps and acceptance criteria with update_plan. Sub-agent tools appear on the next turn or earlier for direct requests. Follow the configured mode without asking in chat.",
        };
        let mut status =
            json!({"mode":mode, "project_requested":self.project, "guidance":guidance});
        if let Ok(children) = current_children(store, session) {
            let stopped: Vec<_> = children
                .iter()
                .filter_map(|child| {
                    Some(json!({
                        "goal_id": child.goal_id, "reason": child.suspension.as_ref()?
                    }))
                })
                .collect();
            if !stopped.is_empty() {
                status["suspended"] = json!(stopped);
            }
            crate::implementation::patches::describe(store, session, edits, &children, &mut status);
        }
        status
    }
}

const GUIDANCE: &str = "Handle simple tasks alone. Manual needs a direct request or trusted directive. Otherwise record steps and acceptance in update_plan. Delegate only independent work with a clear benefit, in one batch of up to four. Ask requires approval. If declined, continue alone. Omit secrets. Resolve findings in the parent and combine duplicate owner decisions into one question.";

pub(crate) fn current_children(
    store: &Store,
    session: &str,
) -> Result<Vec<harness_store::ChildStatus>, harness_store::Error> {
    if !store.current_request_has_children(session)? {
        return Ok(Vec::new());
    }
    let Some((source, _)) = store.latest_user_message(session)? else {
        return Ok(Vec::new());
    };
    store.children_for_request(session, crate::app::ACTOR, source)
}

pub(crate) fn overlapping_paths(left: &str, right: &str) -> bool {
    let left = std::path::PathBuf::from(left.to_uppercase());
    let right = std::path::PathBuf::from(right.to_uppercase());
    left.starts_with(&right) || right.starts_with(&left)
}

pub(crate) fn files(arguments: &Value) -> Result<Vec<String>, &'static str> {
    let paths =
        Vec::<String>::deserialize(&arguments["files"]).map_err(|_| "delegation_needs_files")?;
    if !(1..=8).contains(&paths.len())
        || paths
            .iter()
            .any(|path| !crate::workspace::automatic_write_path(path) || path.contains(['*', '?']))
    {
        return Err("delegation_needs_files");
    }
    Ok(paths)
}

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
    profiles: Vec<ExplorerProfile>,
    hooks: &crate::policy::Hooks,
    providers: &[crate::config::SubAgentProviders],
) -> io::Result<Option<Arc<ExplorerScope>>> {
    let Some(scope) = scope else {
        if !profiles.is_empty() {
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
    let scope = ExplorerScope::open(workspace, scope, selection, generation).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("cannot bind --explorer-scope: {error}"),
        )
    })?;
    Ok(Some(Arc::new(scope.with_profiles(profiles)?)))
}

pub(crate) struct Spawn(pub(crate) Role, pub(crate) Policy);

pub(crate) enum Role {
    Advisory(Option<Store>),
    Explorer(Option<(Store, Arc<ExplorerScope>)>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Brief<'a> {
    question: &'a str,
    #[serde(default)]
    benefit: &'a str,
    #[serde(default)]
    context: &'a str,
    #[serde(default)]
    profile: Option<&'a str>,
}

fn brief<'a, 's>(
    arguments: &'a Value,
    scope: Option<&'s ExplorerScope>,
) -> Result<(Brief<'a>, Option<&'s ExplorerProfile>), &'static str> {
    let brief = Brief::deserialize(arguments).map_err(|_| "invalid_delegation_brief")?;
    if arguments.get("profile").is_some() && (scope.is_none() || brief.profile.is_none()) {
        return Err("invalid_delegation_brief");
    }
    let profile = match scope {
        Some(scope) => scope.select_profile(brief.profile)?,
        None => None,
    };
    if brief.benefit.len() > 256
        || brief.question.trim().is_empty()
        || brief.question.len() > MAX_QUESTION_BYTES
        || brief.context.len() > explorer_context_bytes(profile)
    {
        return Err("invalid_delegation_brief");
    }
    Ok((brief, profile))
}

fn session_id(context: &TurnContext<'_>) -> String {
    format!("harness:child:{}", context.action_id)
}

fn receipt(goal_id: i64, parent: &harness_store::ParentLink) -> Outcome {
    Outcome::Succeeded(json!({"child_goal_id": goal_id, "parent": parent}))
}

impl TurnTool for Spawn {
    fn capability(&self) -> Capability<'_> {
        match &self.0 {
            Role::Advisory(_) => PIN,
            Role::Explorer(_) => EXPLORE,
        }
    }

    fn available_for(&self, store: &Store, session: &str) -> bool {
        offer(store, session, self.1)
            && match &self.0 {
                Role::Advisory(store) => store.is_some(),
                Role::Explorer(config) => {
                    config.as_ref().is_some_and(|(_, scope)| scope.is_current())
                }
            }
    }

    fn description(&self) -> &'static str {
        match &self.0 {
            Role::Advisory(_) => {
                "Get independent advice asynchronously. The sub-agent has only the question and context, no tools."
            }
            Role::Explorer(_) => {
                "Start a read-only sub-agent using the operator-assigned directory and tool policy. It returns findings to this session asynchronously. Do not send secrets."
            }
        }
    }

    fn session_description(&self, _store: &Store, _session: &str) -> Option<String> {
        let Role::Explorer(Some((_, scope))) = &self.0 else {
            return Some(GUIDANCE.to_owned());
        };
        let policy = match scope.profiles() {
            [] => format!("Allowed tools: read, list, search. Explicit context is limited to {MAX_DELEGATION_CONTEXT_BYTES} bytes."),
            [profile] => profile.description(),
            profiles => {
                let policies = profiles.iter().map(ExplorerProfile::description).collect::<Vec<_>>();
                format!("Select a profile by name. {}", policies.join(" "))
            }
        };
        Some(format!(
            "The assigned workspace directory is {:?}. {policy}",
            scope.path
        ))
    }

    fn argument_schema(&self) -> Value {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "benefit": {"type":"string","maxLength":256,"description":"Why this work is independent and worth delegating"},
                "question": {"type": "string", "description": "A specific independent question"},
                "context": {"type": "string", "description": "Only the excerpts needed to answer"}
            },
            "required": ["question"],
            "additionalProperties": false
        });
        if let Role::Explorer(Some((_, scope))) = &self.0 {
            let names: Vec<_> = scope.profiles().iter().map(ExplorerProfile::name).collect();
            if names.len() > 1 {
                schema["required"] = json!(["question", "profile"]);
            }
            if !names.is_empty() {
                schema["properties"]["profile"] = json!({"type": "string", "enum": names});
            }
        }
        schema
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        let scope = match &self.0 {
            Role::Explorer(Some((_, scope))) => Some(&**scope),
            _ => None,
        };
        brief(arguments, scope).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let (store, source, scope) = match &mut self.0 {
            Role::Advisory(Some(store)) => (store, PIN.name, None),
            Role::Explorer(Some((store, scope))) => (store, EXPLORE.name, Some(&**scope)),
            _ => return Outcome::Failed("delegation_disabled"),
        };
        let (brief, profile) = match brief(arguments, scope) {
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
                    profile: profile.cloned(),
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
        let admission = if scope.is_some() {
            context.submit_explorer_with_tools(store, &request, &explorer_tool_pins(profile), now)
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
        let store = match &self.0 {
            Role::Advisory(store) => store.as_ref()?,
            Role::Explorer(config) => &config.as_ref()?.0,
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

    fn available_for(&self, store: &Store, session: &str) -> bool {
        self.0.is_some() && store.current_request_has_children(session).unwrap_or(false)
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

    fn available_for(&self, store: &Store, session: &str) -> bool {
        self.0.is_some() && store.current_request_has_children(session).unwrap_or(false)
    }

    fn description(&self) -> &'static str {
        "Use one subagent.wait call per active goal ID from spawn receipts. Send calls together to wait for several results. Resume when all requested results arrive, the user sends a message or the shared 30-second limit expires. Check host.delegation.suspended first. For suspended assignments complete what you can within scope, then report any gap and its cause. Never ask the user to retrieve an internal report."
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

    fn available_for(&self, store: &Store, session: &str) -> bool {
        self.0.is_some() && store.current_request_has_children(session).unwrap_or(false)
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
    fn explorer_requires_an_explicit_policy_and_enforces_its_byte_limit(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        std::fs::create_dir(directory.path().join("scope"))?;
        let workspace = Arc::new(crate::workspace::Workspace::open(directory.path())?);
        let scope = ExplorerScope::open(
            &workspace,
            "scope".into(),
            harness_runtime::model::Selection {
                provider: "offline".into(),
                model: "Offline".into(),
                reasoning_effort: None,
            },
            None,
        )?
        .with_profiles(vec![
            ExplorerProfile::parse("review:2:read")?,
            ExplorerProfile::parse("index:1:list")?,
        ])?;
        let mut arguments = json!({"question": "Read a report", "context": "é"});
        assert_eq!(
            brief(&arguments, Some(&scope)).err(),
            Some("explorer_profile_required")
        );
        arguments["profile"] = json!("review");
        assert!(brief(&arguments, Some(&scope)).is_ok());
        assert_eq!(
            brief(&arguments, None).err(),
            Some("invalid_delegation_brief")
        );
        arguments["profile"] = json!("index");
        assert_eq!(
            brief(&arguments, Some(&scope)).err(),
            Some("invalid_delegation_brief")
        );
        arguments["profile"] = json!("unknown");
        assert_eq!(
            brief(&arguments, Some(&scope)).err(),
            Some("explorer_profile_unavailable")
        );
        Ok(())
    }
}
