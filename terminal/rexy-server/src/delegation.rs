use harness_runtime::gateway::{Capability, Outcome, TurnContext, TurnTool};
use harness_store::{GoalKind, Store, Submission};
use serde::Deserialize;
use serde_json::{json, Value};

pub(crate) const PIN: Capability<'static> = Capability {
    name: "subagent.spawn",
    version: "1",
};

const MAX_QUESTION_BYTES: usize = 2_048;
const MAX_CONTEXT_BYTES: usize = 16_384;

pub(crate) struct Spawn(pub(crate) Option<Store>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Brief<'a> {
    question: &'a str,
    #[serde(default)]
    context: &'a str,
}

fn brief(arguments: &Value) -> Result<Brief<'_>, &'static str> {
    let brief = Brief::deserialize(arguments).map_err(|_| "invalid_delegation_brief")?;
    if brief.question.trim().is_empty()
        || brief.question.len() > MAX_QUESTION_BYTES
        || brief.context.len() > MAX_CONTEXT_BYTES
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
        PIN
    }

    fn available_for(&self, _store: &Store, _session: &str) -> bool {
        self.0.is_some()
    }

    fn description(&self) -> &'static str {
        "Start independent advisory work in an isolated session. The child sees only the question and explicit context, has no tools, and returns its result to this session asynchronously. Do not send secrets."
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
        brief(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let Some(store) = self.0.as_mut() else {
            return Outcome::Failed("delegation_disabled");
        };
        let brief = match brief(arguments) {
            Ok(brief) => brief,
            Err(code) => return Outcome::Failed(code),
        };
        let now = super::now_ms();
        if now >= context.deadline_ms || context.pause_requested() {
            return Outcome::Failed("delegation_interrupted");
        }

        let session = session_id(context);
        let payload = json!({"question": brief.question, "context": brief.context}).to_string();
        let request = Submission {
            actor: context.actor,
            session: &session,
            source: PIN.name,
            idempotency_key: &session,
            kind: GoalKind::new(harness_store::ADVISORY_KIND),
            contract: harness_store::ADVISORY_CONTRACT,
            payload: payload.as_bytes(),
        };
        let admission = match context.submit_child(store, &request, now) {
            Ok(admission) => admission,
            Err(harness_store::Error::ChildCapacity) => {
                return Outcome::Failed("delegation_capacity")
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
        let store = self.0.as_ref()?;
        for goal_id in store.session_goals(&session).ok()? {
            let parent = store.child_parent(goal_id).ok()??;
            if parent.session == context.session {
                return Some(receipt(goal_id, &parent));
            }
        }
        None
    }
}
