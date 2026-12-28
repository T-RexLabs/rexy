//! Check the saved parent request before any assignment reaches a child worker.

use super::Policy;
use crate::access::Access;
use harness_runtime::{
    gateway::{InvocationSource, TurnContext},
    model::{Content, Response, TurnProposal},
};
use rexy_protocol::{AccessRequest, DelegationMode};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

const SPAWN: [&str; 3] = [
    super::PIN.name,
    super::EXPLORE.name,
    crate::implementation::PIN.name,
];
const UNAVAILABLE: &str = "delegation_unavailable";
const ALONE: &str = "delegation_declined_continue_alone";
const LIMIT: &str = "delegation_limit_continue_alone";

pub(crate) struct Gate {
    access: Arc<Access>,
    enabled: Arc<AtomicBool>,
    policy: Policy,
    offline: bool,
    model: String,
    workers: usize,
    decision: Option<Decision>,
}

// The root gateway dispatches one saved model response at a time. Never reuse
// a decision across responses, even within the same conversation.
struct Decision {
    session: String,
    input: i64,
    result: Result<(), &'static str>,
}

impl Gate {
    pub(crate) fn new(
        access: Arc<Access>,
        enabled: Arc<AtomicBool>,
        policy: Policy,
        offline: bool,
        model: String,
        workers: usize,
    ) -> Self {
        Self {
            access,
            enabled,
            policy,
            offline,
            model,
            workers,
            decision: None,
        }
    }

    pub(crate) fn refusal(
        &mut self,
        context: &TurnContext<'_>,
        tool: &str,
        arguments: &Value,
    ) -> Option<&'static str> {
        if !SPAWN.contains(&tool) {
            return None;
        }
        if context.source != InvocationSource::Model {
            return Some(UNAVAILABLE);
        }
        if let Some(previous) = &self.decision {
            if previous.session == context.session && previous.input == context.input_sequence {
                return previous.result.err();
            }
        }
        let result = self.review(context, tool, arguments);
        if result.is_ok() {
            self.enabled.store(true, Ordering::Relaxed);
        }
        self.decision = Some(Decision {
            session: context.session.to_owned(),
            input: context.input_sequence,
            result,
        });
        result.err()
    }

    fn review(
        &self,
        context: &TurnContext<'_>,
        tool: &str,
        arguments: &Value,
    ) -> Result<(), &'static str> {
        let store = context.store();
        let session = context.session;
        let turn = store
            .latest_model_turn(session)
            .map_err(|_| UNAVAILABLE)?
            .filter(|turn| turn.input_sequence == context.input_sequence && !turn.handled)
            .ok_or(UNAVAILABLE)?;
        let source = turn.owner_source.ok_or(UNAVAILABLE)?;
        let (_, prompt) = store
            .latest_user_message_through(session, i64::MAX)
            .map_err(|_| UNAVAILABLE)?
            .filter(|(sequence, _)| *sequence == source)
            .ok_or(UNAVAILABLE)?;
        let mode = self.policy.mode(store, session).map_err(|_| UNAVAILABLE)?;
        if mode == DelegationMode::Off {
            return Err("delegation_disabled");
        }
        let prompt = std::str::from_utf8(&prompt)
            .map_err(|_| UNAVAILABLE)?
            .trim_start();
        let fixture =
            self.offline && (prompt.starts_with(":delegate ") || prompt.starts_with(":explore "));
        let direct = fixture || explicit(prompt);
        if mode == DelegationMode::Manual && !direct && !self.policy.project {
            return Err("delegation_manual_continue_alone");
        }

        // Include unsuccessful attempts so a denial cannot cause a second prompt,
        // and a process restart cannot silently finish a partially approved batch.
        for name in SPAWN {
            if store
                .has_other_dispatch(session, source, name, context.action_id)
                .map_err(|_| UNAVAILABLE)?
            {
                return Err(LIMIT);
            }
        }

        let bytes = store
            .event_payload(session, turn.output_sequence.ok_or(UNAVAILABLE)?)
            .map_err(|_| UNAVAILABLE)?;
        let response: Response = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
        let (Content::TurnTools { calls } | Content::Work { calls, .. }) = response.content else {
            return Err(UNAVAILABLE);
        };
        if !calls
            .iter()
            .any(|call| call.name == tool && call.arguments == *arguments)
        {
            return Err(UNAVAILABLE);
        }
        if !direct && !has_plan(store, session, source) {
            return Err("delegation_requires_independent_plan_continue_alone");
        }
        let assignments = assignments(&calls, direct)?;
        if mode != DelegationMode::Ask {
            return Ok(());
        }
        let request = AccessRequest {
            id: format!("{:x}", Sha256::digest(context.action_id.as_bytes())),
            operation: format!(
                "{} proposed · up to {} at once · uses model quota",
                assignments.len(),
                self.workers.min(assignments.len())
            ),
            path: self.model.clone(),
            assignments,
            revision: None,
            expected_text: None,
            replacement: None,
        };
        self.access
            .authorize(context, request)
            .map_err(|reason| match reason {
                "external_access_denied" => ALONE,
                _ => "delegation_interrupted",
            })
    }
}

// Keep the full schemas out of ordinary requests and the initial planning turn.
// The gateway still checks authority against the exact saved action at dispatch.
pub(crate) fn offer(store: &harness_store::Store, session: &str, policy: Policy) -> bool {
    if !policy
        .mode(store, session)
        .is_ok_and(|mode| mode != DelegationMode::Off)
    {
        return false;
    }
    let Ok(Some((source, message))) = store.latest_user_message_through(session, i64::MAX) else {
        return false;
    };
    let Ok(prompt) = std::str::from_utf8(&message) else {
        return false;
    };
    let prompt = prompt.trim_start();
    explicit(prompt)
        || prompt.starts_with(":delegate ")
        || prompt.starts_with(":explore ")
        || has_plan(store, session, source)
}

fn has_plan(store: &harness_store::Store, session: &str, source: i64) -> bool {
    let Ok(Some(bytes)) = store.initial_work_plan(session, source) else {
        return false;
    };
    let Ok(Response {
        content: Content::Work { progress, .. },
        ..
    }) = serde_json::from_slice(&bytes)
    else {
        return false;
    };
    progress.intent.is_some_and(|intent| {
        let mut steps = intent
            .steps
            .iter()
            .map(|step| step.trim())
            .filter(|step| !step.is_empty());
        intent.has_plan()
            && steps
                .next()
                .is_some_and(|first| steps.any(|step| !first.eq_ignore_ascii_case(step)))
    })
}

fn explicit(prompt: &str) -> bool {
    let line = prompt
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    [
        "use sub-agents",
        "use subagents",
        "use a sub-agent",
        "use a subagent",
        "delegate to sub-agents",
    ]
    .iter()
    .any(|prefix| {
        line.strip_prefix(prefix).is_some_and(|tail| {
            matches!(tail, "" | ".") || tail.starts_with(": ") || tail.starts_with(" to ")
        })
    })
}

fn assignments(calls: &[TurnProposal], direct: bool) -> Result<Vec<String>, &'static str> {
    let mut tasks = Vec::new();
    let mut files = Vec::new();
    let mut questions = Vec::new();
    for call in calls
        .iter()
        .filter(|call| SPAWN.contains(&call.name.as_str()))
    {
        if tasks.len() == 4 {
            return Err(LIMIT);
        }
        let args = &call.arguments;
        let question = args["question"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        if question.is_empty() || questions.contains(&question) {
            return Err("delegation_needs_distinct_assignments");
        }
        questions.push(question);
        let benefit = args["benefit"].as_str().unwrap_or_default().trim();
        if !direct && benefit.is_empty() {
            return Err("delegation_needs_benefit_continue_alone");
        }
        let role = match call.name.as_str() {
            "subagent.spawn" => "Advice",
            "subagent.explore" => "Explore",
            _ => "Private patch · filtered workspace access",
        };
        let mut task = format!(
            "{role} — {}",
            review_line(args["question"].as_str().unwrap_or_default())
        );
        if !benefit.is_empty() {
            task.push('\n');
            task.push_str(&review_line(benefit));
        }
        if call.name == crate::implementation::PIN.name {
            let paths = super::files(args)?;
            for path in &paths {
                let key = path.to_lowercase();
                if files.iter().any(|other: &String| {
                    other == &key
                        || key.starts_with(&format!("{other}/"))
                        || other.starts_with(&format!("{key}/"))
                }) {
                    return Err("delegation_overlapping_files");
                }
                files.push(key);
            }
            task.push('\n');
            task.push_str(&review_line(&paths.join(", ")));
        }
        tasks.push(task);
    }
    Ok(tasks)
}

fn review_line(text: &str) -> String {
    text.replace(crate::review_character_is_hidden, " ")
}
