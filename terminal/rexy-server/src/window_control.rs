//! One transient, user-approved control plan on a private desktop connection.
//! The worker waits for the host, never the stdio dispatcher.
use harness_runtime::gateway::{Capability, InvocationSource, Outcome, TurnContext, TurnTool};
use harness_store::Store;
use rexy_protocol::{CheckboxStep as Step, ControlReply, ControlRole, RemoteError};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

pub(crate) const PIN: Capability<'static> = Capability {
    name: "desktop.set_checkbox",
    version: "1",
};

pub(crate) const PLAN: Capability<'static> = Capability {
    name: "desktop.window_steps",
    version: "1",
};

pub(crate) fn is_control(name: &str) -> bool {
    name == PIN.name || name == PLAN.name
}

#[derive(Clone, Copy)]
pub(crate) enum Reply {
    Checkbox(Step),
    Plan(usize, ControlReply),
}

#[derive(Clone)]
pub(crate) struct Bridge {
    plans: bool,
    stop: Arc<AtomicBool>,
    slot: Arc<Mutex<Option<Request>>>,
}

struct Request {
    session: String,
    message: String,
    expires: Instant,
    roles: Option<Vec<ControlRole>>,
    pending: Option<Proposal>,
}

struct Proposal {
    action: String,
    instructions: Value,
    index: usize,
    claimed: bool,
    reply: mpsc::Sender<Outcome>,
}

// Failures carry stable codes. Include the verified prefix so a model can
// distinguish a stopped plan from one that never ran.
fn partial(completed: usize, changed: bool) -> &'static str {
    match (completed, changed) {
        (1, true) => "target_changed_after_1_verified_step",
        (2, true) => "target_changed_after_2_verified_steps",
        (3, true) => "target_changed_after_3_verified_steps",
        (4, true) => "target_changed_after_4_verified_steps",
        (1, false) => "stopped_after_1_verified_step",
        (2, false) => "stopped_after_2_verified_steps",
        (3, false) => "stopped_after_3_verified_steps",
        (4, false) => "stopped_after_4_verified_steps",
        _ => "window_interrupted",
    }
}

impl Bridge {
    pub(crate) fn new(stop: Arc<AtomicBool>) -> Self {
        Self {
            plans: false,
            stop,
            slot: Arc::default(),
        }
    }

    pub(crate) fn for_plans(&self) -> Self {
        Self {
            plans: true,
            ..self.clone()
        }
    }

    fn current(&self) -> MutexGuard<'_, Option<Request>> {
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.stop.load(Ordering::Relaxed)
            || slot.as_ref().is_some_and(|r| r.expires <= Instant::now())
        {
            *slot = None;
        }
        slot
    }

    pub(crate) fn admit(
        &self,
        session: &str,
        message: &str,
        roles: Option<Vec<ControlRole>>,
        send: impl FnOnce() -> Result<Value, RemoteError>,
    ) -> Result<Value, RemoteError> {
        if roles.as_ref().is_some_and(|r| !(1..=5).contains(&r.len())) {
            return Err(crate::app::rpc_error(-32602, "Select one to five controls"));
        }
        // Serialize admission with tool discovery. A duplicate message cannot renew access.
        let mut slot = self.current();
        if slot.is_some() || self.stop.load(Ordering::Relaxed) {
            return Err(crate::app::rpc_error(-32602, "Desktop control busy"));
        }
        let receipt = send()?;
        if receipt["added"] != true {
            return Err(crate::app::rpc_error(
                -32602,
                "Inspect again before requesting control",
            ));
        }
        *slot = Some(Request {
            session: session.into(),
            message: message.into(),
            expires: Instant::now() + Duration::from_secs(60),
            roles,
            pending: None,
        });
        Ok(receipt)
    }

    pub(crate) fn proposal(&self, session: &str) -> Option<(&'static str, Value)> {
        let slot = self.current();
        let request = slot.as_ref().filter(|r| r.session == session)?;
        let p = request.pending.as_ref()?;
        let mut proposal = p.instructions.clone();
        proposal["message"] = json!(request.message);
        proposal["action"] = json!(p.action);
        Some((
            if request.roles.is_some() {
                "window_plan"
            } else {
                "checkbox"
            },
            proposal,
        ))
    }

    pub(crate) fn exchange(
        &self,
        session: &str,
        message: &str,
        action: Option<&str>,
        reply: Reply,
    ) -> Value {
        let mut slot = self.current();
        let denied = json!({"active":false});
        let Some(request) = slot.as_mut().filter(|r| {
            r.session == session
                && r.message == message
                && r.roles.is_some() == matches!(reply, Reply::Plan(..))
        }) else {
            return denied;
        };
        if matches!(
            reply,
            Reply::Checkbox(Step::Cancel) | Reply::Plan(_, ControlReply::Cancel)
        ) {
            if let Some(p) = request.pending.take() {
                let outcome = if p.claimed {
                    Outcome::Unknown("window_unverified")
                } else if p.index > 0 {
                    Outcome::Failed(partial(p.index, false))
                } else if request.roles.is_some() {
                    Outcome::Failed("window_cancelled")
                } else {
                    Outcome::Failed("checkbox_cancelled")
                };
                let _ = p.reply.send(outcome);
            }
            *slot = None;
            return denied;
        }
        let Some(p) = request
            .pending
            .as_mut()
            .filter(|p| action == Some(&p.action))
        else {
            return denied;
        };
        let step = match reply {
            Reply::Plan(i, op) if i == p.index => op,
            Reply::Checkbox(Step::Claim) => ControlReply::Claim,
            Reply::Checkbox(Step::Stale) => ControlReply::Stale,
            Reply::Checkbox(Step::Uncertain) => ControlReply::Uncertain,
            Reply::Checkbox(Step::On) if p.instructions["checked"] == true => {
                ControlReply::Verified
            }
            Reply::Checkbox(Step::Off) if p.instructions["checked"] == false => {
                ControlReply::Verified
            }
            _ => return denied,
        };
        if step == ControlReply::Claim && !p.claimed {
            p.claimed = true;
            let remaining = request
                .expires
                .saturating_duration_since(Instant::now())
                .as_millis();
            return json!({"active":true,"action":p.action,"index":p.index,"checked":p.instructions["checked"],"remaining":remaining});
        }
        if !p.claimed {
            return denied;
        }
        let outcome = match step {
            ControlReply::Verified if request.roles.is_some() => {
                p.index += 1;
                p.claimed = false;
                if p.index < p.instructions["steps"].as_array().map_or(0, Vec::len) {
                    return json!({"active":true,"completed":p.index});
                }
                Outcome::Succeeded(json!({"verified":true,"completed":p.index}))
            }
            ControlReply::Verified => {
                Outcome::Succeeded(json!({"verified":true,"checked":p.instructions["checked"]}))
            }
            ControlReply::Uncertain => Outcome::Unknown("window_unverified"),
            ControlReply::Stale if p.index > 0 => Outcome::Failed(partial(p.index, true)),
            ControlReply::Stale => Outcome::Failed("window_target_changed"),
            _ => return denied,
        };
        let delivered = p.reply.send(outcome).is_ok();
        *slot = None;
        json!({"active":delivered})
    }

    pub(crate) fn describe_access(&self, store: &Store, session: &str, host: &mut Value) {
        if self.available_for(store, session) || self.for_plans().available_for(store, session) {
            let slot = self.current();
            if let Some(r) = slot.as_ref().filter(|r| r.session == session) {
                host["app_window"] = json!({
                    "selection":r.roles.as_ref().map_or_else(||json!("one checkbox"),|roles|json!(roles)),
                    "permission":"Request one plan for this message. Rexy handles approval. Workspace mode applies to files and commands only."
                });
            }
        }
    }

    fn input(&self, store: &Store, session: &str) -> Option<(i64, String)> {
        let id = {
            let slot = self.current();
            let request = slot.as_ref().filter(|r| {
                r.session == session && r.roles.is_some() == self.plans && r.pending.is_none()
            })?;
            request.message.clone()
        };
        let (seq, _) = store.latest_user_message(session).ok()??;
        let event = store.events_page(session, seq - 1, 1).ok()?.pop()?;
        (event.message_id.as_ref() == Some(&id)).then_some((seq, id))
    }
}

impl TurnTool for Bridge {
    fn capability(&self) -> Capability<'_> {
        if self.plans {
            PLAN
        } else {
            PIN
        }
    }

    fn available_for(&self, store: &Store, session: &str) -> bool {
        self.input(store, session).is_some()
    }

    fn description(&self) -> &'static str {
        if self.plans {
            return "Propose one ordered plan for the selected App Window controls, including in plan or read-only mode. No mode switch is needed. Use one step per selected target at most. Number targets from 1 in selection order. Each value is a string: checkbox 'on' or 'off', scroll absolute integer percentage '0' (top) through '100' (bottom), text exact replacement including spaces. Never request secrets, submit, or infer window contents. Rexy reviews and verifies the steps. Do not retry. Report the verified steps in sequence. If a target changed, the remaining steps were not run. Ask the user to Inspect again and select only the remaining targets. Never ask for a screenshot.";
        }
        "Use this tool once when the user asks to turn the selected App Window checkbox on or off. It is available independently of project file permissions, including plan and read-only access. No mode switch is needed. The desktop asks for approval and verifies the state. You cannot see other controls or screen content. Report only the observed state or cancellation. Never retry."
    }

    fn argument_schema(&self) -> Value {
        if self.plans {
            return json!({"type":"object","additionalProperties":false,"required":["steps"],"properties":{
                "steps":{"type":"array","minItems":1,"maxItems":5,"items":{"type":"object","additionalProperties":false,
                "required":["target","value"],"properties":{"target":{"type":"integer","minimum":1,"maximum":5},"value":{"type":"string","maxLength":256}}}}
            }});
        }
        json!({"type":"object","properties":{"checked":{"type":"boolean"}},"required":["checked"],"additionalProperties":false})
    }

    fn validate(&self, args: &Value) -> Result<(), &'static str> {
        if self.plans {
            return validate_plan(args, None);
        }
        if args
            .as_object()
            .is_some_and(|map| map.len() == 1 && args["checked"].is_boolean())
        {
            Ok(())
        } else {
            Err("invalid_checkbox_state")
        }
    }

    fn execute(&mut self, ctx: &TurnContext<'_>, args: &Value) -> Outcome {
        let denied = Outcome::Failed("window_not_authorized");
        let Some((sequence, id)) = self.input(ctx.store(), ctx.session) else {
            return denied;
        };
        if ctx.source != InvocationSource::Model
            || ctx.actor != crate::app::ACTOR
            || !ctx
                .store()
                .latest_model_turn(ctx.session)
                .ok()
                .flatten()
                .is_some_and(|turn| {
                    turn.input_sequence == ctx.input_sequence && turn.owner_source == Some(sequence)
                })
            || ctx.pause_requested()
        {
            return denied;
        }
        let (tx, rx) = mpsc::channel();
        let Ok(ms) = u64::try_from(ctx.deadline_ms.saturating_sub(crate::now_ms())) else {
            return denied;
        };
        let expires = {
            let mut slot = self.current();
            let Some(r) = slot
                .as_mut()
                .filter(|r| r.session == ctx.session && r.message == id && r.pending.is_none())
            else {
                return denied;
            };
            if self.plans != r.roles.is_some()
                || (self.plans && validate_plan(args, r.roles.as_deref()).is_err())
            {
                return Outcome::Failed("window_plan_outside_selection");
            }
            r.expires = r
                .expires
                .min(Instant::now() + Duration::from_millis(ms.min(60000)));
            r.pending = Some(Proposal {
                action: ctx.action_id.into(),
                instructions: args.clone(),
                index: 0,
                claimed: false,
                reply: tx,
            });
            r.expires
        };
        while Instant::now() < expires
            && !self.stop.load(Ordering::Relaxed)
            && !ctx.pause_requested()
        {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(outcome) => return outcome,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
        let mut slot = self.current();
        if slot
            .as_ref()
            .filter(|r| r.session == ctx.session && r.message == id)
            .and_then(|r| r.pending.as_ref())
            .is_some_and(|p| p.action == ctx.action_id)
        {
            *slot = None;
        }
        rx.try_recv()
            .unwrap_or(Outcome::Unknown("window_interrupted"))
    }

    fn reconcile(&mut self, _: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Unknown("window_interrupted"))
    }
}

// Validate structure before admission and check the same plan against the
// actual selection at dispatch. No selector, coordinate or key event is legal.
fn validate_plan(args: &Value, roles: Option<&[ControlRole]>) -> Result<(), &'static str> {
    let invalid = "invalid_window_plan";
    let steps = args["steps"].as_array().ok_or(invalid)?;
    if args.as_object().is_none_or(|m| m.len() != 1) || !(1..=5).contains(&steps.len()) {
        return Err(invalid);
    }
    let mut used = [false; 5];
    for step in steps {
        let index = step["target"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|n| n.checked_sub(1))
            .ok_or(invalid)?;
        let seen = used.get_mut(index).ok_or(invalid)?;
        let value = step["value"].as_str().ok_or(invalid)?;
        let hidden = value.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' |
                '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
        });
        if *seen || step.as_object().is_none_or(|m| m.len() != 2) || value.len() > 256 || hidden {
            return Err(invalid);
        }
        *seen = true;
        if let Some(selection) = roles {
            match selection.get(index) {
                Some(ControlRole::Checkbox) if matches!(value, "on" | "off") => (),
                Some(ControlRole::Scroll)
                    if value
                        .parse::<u8>()
                        .is_ok_and(|n| n <= 100 && n.to_string() == value) => {}
                Some(ControlRole::Text) => (),
                _ => return Err(invalid),
            }
        }
    }
    Ok(())
}

#[test]
fn plans_reject_unselected_targets_repeats_and_unsafe_values() {
    let roles = [
        ControlRole::Text,
        ControlRole::Scroll,
        ControlRole::Checkbox,
    ];
    for (target, value) in [
        (0, "a"),
        (4, "a"),
        (1, "a\nb"),
        (1, "a\u{202e}b"),
        (2, "101"),
        (2, "-1"),
        (3, "yes"),
    ] {
        assert!(validate_plan(
            &json!({"steps":[{"target":target,"value":value}]}),
            Some(&roles)
        )
        .is_err());
    }
    assert!(validate_plan(
        &json!({"steps":[{"target":1,"value":"a"},{"target":1,"value":"b"}]}),
        Some(&roles)
    )
    .is_err());
}
