use crate::{
    edits::implementation::{Base, Proposal},
    workspace::Workspace,
};
use harness_runtime::{
    gateway::{Capability, Outcome, TurnContext, TurnTool},
    model::Selection,
    worker::{Error, Finalizer},
};
use harness_store::{
    GoalKind, Lease, Store, Submission, IMPLEMENTATION_CONTRACT, IMPLEMENTATION_KIND,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use snapshots::Snapshots;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

mod delivery;
pub(crate) mod patches;
mod snapshots;
mod tools;
pub(crate) use tools::register;

pub(crate) const PIN: Capability<'static> = Capability {
    name: "subagent.implement",
    version: "1",
};

pub(crate) struct Policy {
    workspace: Arc<Workspace>,
    selection: Selection,
    generation: Option<[u8; 16]>,
    checks: crate::commands::PrivateChecks,
    stop: Arc<AtomicBool>,
    snapshots: Snapshots,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Brief {
    question: String,
    #[serde(default)]
    benefit: String,
    files: Vec<String>,
    #[serde(default)]
    context: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    question: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<String>,
    context: String,
    selection: Selection,
    generation: Option<[u8; 16]>,
    base: Base,
    #[serde(default)]
    auto_apply: bool,
}

impl Policy {
    pub(crate) fn new(
        workspace: &Arc<Workspace>,
        hooks: &crate::policy::Hooks,
        providers: &[crate::config::SubAgentProviders],
        checks: crate::commands::PrivateChecks,
        stop: Arc<AtomicBool>,
    ) -> std::io::Result<Option<Arc<Self>>> {
        let Some(first) = providers.first() else {
            return Ok(None);
        };
        let Some(provider) = first.implementation.as_deref() else {
            return Ok(None);
        };
        if !hooks.is_empty() {
            return Err(std::io::Error::other(
                "--implementation-sub-agents cannot be used with tool-call hooks",
            ));
        }
        let selection = provider.selection();
        let generation = first.implementation_generation;
        if providers.iter().any(|entry| {
            entry.implementation_generation != generation
                || entry
                    .implementation
                    .as_deref()
                    .is_none_or(|provider| provider.selection() != selection)
        }) {
            return Err(std::io::Error::other(
                "Implementation sub-agents disagree on model selection",
            ));
        }
        Ok(Some(Arc::new(Self {
            workspace: workspace.clone(),
            selection,
            generation,
            checks,
            stop,
            snapshots: Snapshots::default(),
        })))
    }

    pub(crate) fn release_finished(&self, store: &Store) {
        self.snapshots.release_finished(store);
    }

    fn assignment(&self, bytes: &[u8]) -> Option<Assignment> {
        let assignment: Assignment = serde_json::from_slice(bytes).ok()?;
        (assignment.selection == self.selection && assignment.generation == self.generation)
            .then_some(assignment)
    }

    pub(crate) fn authorizes(
        &self,
        store: &Store,
        session: &str,
    ) -> Result<bool, harness_store::Error> {
        let goals = store.session_goals(session)?;
        let [goal] = goals.as_slice() else {
            return Ok(false);
        };
        Ok(self.parent_session(store, *goal)?.is_some()
            && store.implementation_request(session)?.is_some_and(|bytes| {
                self.assignment(&bytes)
                    .is_some_and(|assignment| assignment.base.same_directory(&self.workspace))
            }))
    }

    fn parent_session(
        &self,
        store: &Store,
        goal: i64,
    ) -> Result<Option<String>, harness_store::Error> {
        if self.stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        Ok(store.child_parent(goal)?.and_then(|parent| {
            crate::mode::writable(store, &parent.session).then_some(parent.session)
        }))
    }
}

pub(crate) struct Spawn(
    pub(crate) Option<(Store, Arc<Policy>)>,
    pub(crate) crate::delegation::Policy,
);

fn brief(arguments: &Value) -> Result<Brief, &'static str> {
    let brief = Brief::deserialize(arguments).map_err(|_| "invalid_delegation_brief")?;
    crate::delegation::files(arguments)?;
    if brief.benefit.len() > 256
        || brief.question.trim().is_empty()
        || brief.question.len() > 2_048
        || brief.context.len() > crate::workspace_tools::MAX_DELEGATION_CONTEXT_BYTES
    {
        return Err("invalid_delegation_brief");
    }
    Ok(brief)
}

fn receipt(store: &Store, session: &str, action: &str) -> Option<Outcome> {
    let goals = store.session_goals(action).ok()?;
    let [goal] = goals.as_slice() else {
        return None;
    };
    let goal = *goal;
    let parent = store.child_parent(goal).ok()??;
    (parent.session == session).then(|| {
        Outcome::Succeeded(json!({
            "child_goal_id": goal, "parent": parent,
        }))
    })
}

impl TurnTool for Spawn {
    fn capability(&self) -> Capability<'_> {
        PIN
    }

    fn available_for(&self, store: &Store, session: &str) -> bool {
        self.0.is_some()
            && crate::mode::writable(store, session)
            && crate::delegation::offer(store, session, self.1)
    }

    fn description(&self) -> &'static str {
        "Delegate an independent private patch and configured checks. Use the same delegation rules as subagent.spawn. Keep assigned files exclusive. Wait for host.delegation.patches before integration. Never recreate pending or rejected changes."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object", "additionalProperties":false, "required":["question","files"],
            "properties":{"question":{"type":"string"}, "context":{"type":"string"},
                "benefit":{"type":"string","maxLength":256,"description":"Why this work is independent and worth delegating"},
                "files":{"type":"array","minItems":1,"maxItems":8,"items":{"type":"string"},
                    "description":"Exclusive workspace-relative file paths for this patch. No overlap with other assignments."}},
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        brief(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        if !self.available_for(context.store(), context.session) {
            return Outcome::Failed("implementation_unavailable");
        }
        let Some((store, policy)) = &mut self.0 else {
            return Outcome::Failed("implementation_unavailable");
        };
        let stop = || {
            policy.stop.load(Ordering::Relaxed)
                || crate::now_ms() >= context.deadline_ms
                || context.pause_requested()
        };
        let Ok(brief) = brief(arguments) else {
            return Outcome::Failed("invalid_delegation_brief");
        };
        let Ok((base, snapshot)) = Base::capture(&policy.workspace, &stop) else {
            return Outcome::Failed("implementation_base_unavailable");
        };
        let assignment = Assignment {
            question: brief.question,
            files: brief.files,
            context: brief.context,
            selection: policy.selection.clone(),
            generation: policy.generation,
            auto_apply: !self.1.review_patches,
            base,
        };
        let Ok(payload) = serde_json::to_vec(&assignment) else {
            return Outcome::Failed("implementation_unavailable");
        };
        let session = format!("harness:child:{}", context.action_id);
        let request = Submission {
            actor: context.actor,
            session: &session,
            source: PIN.name,
            idempotency_key: &session,
            kind: GoalKind::new(IMPLEMENTATION_KIND),
            contract: IMPLEMENTATION_CONTRACT,
            payload: &payload,
        };
        if stop() || !crate::mode::writable(context.store(), context.session) {
            return Outcome::Failed("delegation_interrupted");
        }
        // Publish the original before admission can wake another thread.
        if !policy.snapshots.retain(&session, snapshot) {
            return Outcome::Failed("implementation_snapshot_capacity");
        }
        let admitted = context.submit_implementation(store, &request, crate::now_ms());
        if admitted.is_err() {
            policy.snapshots.release(&session);
        }
        match admitted {
            Ok(_) => receipt(store, context.session, &session)
                .unwrap_or(Outcome::Unknown("delegation_receipt_unavailable")),
            Err(harness_store::Error::ChildCapacity) => Outcome::Failed("delegation_capacity"),
            Err(_) => Outcome::Failed("implementation_unavailable"),
        }
    }

    fn reconcile(&mut self, context: &TurnContext<'_>) -> Option<Outcome> {
        let (store, _) = self.0.as_ref()?;
        receipt(
            store,
            context.session,
            &format!("harness:child:{}", context.action_id),
        )
    }
}

pub(crate) struct Reply(pub(crate) Arc<Policy>);

impl Finalizer for Reply {
    fn finish(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        clock: &dyn Fn() -> i64,
        deadline_ms: i64,
    ) -> Result<bool, Error> {
        let Some((goal, bytes)) = store.implementation_assignment(lease, clock())? else {
            // No reply can be settled for a cancelled, stale or already settled assignment.
            // Closing this activation leaves any pending cancellation for its own worker.
            return Ok(true);
        };
        let assignment = self
            .0
            .assignment(&bytes)
            .filter(|assignment| assignment.base.same_directory(&self.0.workspace))
            .ok_or(Error::SessionPolicyUnavailable)?;
        let patch = store.implementation_patch(lease, clock())?;
        if let Some(patch) = &patch {
            Proposal::from_patch_result(patch, &assignment.base)
                .map_err(|_| Error::SessionPolicyUnavailable)?;
        }
        let issue = delivery::issue(store, lease.session(), patch.as_deref())?;
        if self.0.parent_session(store, goal)?.is_none() {
            return Err(Error::SessionPolicyUnavailable);
        }
        let now = clock();
        if now >= deadline_ms {
            return Ok(false);
        }
        if let Some((code, detail)) = issue {
            store.withhold_implementation_patch(lease, goal, code, &detail, now)?;
        } else if let Some(patch) = patch {
            store.complete_implementation_reply(lease, goal, &patch, now)?;
        } else {
            store.complete_implementation_without_patch(lease, goal, now)?;
        }
        Ok(true)
    }
}
