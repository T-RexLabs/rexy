//! One transient, user-selected control on a private desktop connection.
//! The worker waits for the host, never the stdio dispatcher.
use harness_runtime::gateway::{Capability, InvocationSource, Outcome, TurnContext, TurnTool};
use harness_store::Store;
use rexy_protocol::{CheckboxStep as Step, RemoteError};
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

#[derive(Clone)]
pub(crate) struct Bridge {
    stop: Arc<AtomicBool>,
    slot: Arc<Mutex<Option<Request>>>,
}

struct Request {
    session: String,
    message: String,
    expires: Instant,
    pending: Option<Proposal>,
}

struct Proposal {
    action: String,
    checked: bool,
    claimed: bool,
    reply: mpsc::Sender<Outcome>,
}

impl Bridge {
    pub(crate) fn new(stop: Arc<AtomicBool>) -> Self {
        Self {
            stop,
            slot: Arc::default(),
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
        send: impl FnOnce() -> Result<Value, RemoteError>,
    ) -> Result<Value, RemoteError> {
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
            pending: None,
        });
        Ok(receipt)
    }

    pub(crate) fn proposal(&self, session: &str) -> Option<Value> {
        let slot = self.current();
        let request = slot.as_ref().filter(|r| r.session == session)?;
        let p = request.pending.as_ref()?;
        Some(json!({"message":request.message,"action":p.action,"checked":p.checked}))
    }

    pub(crate) fn exchange(
        &self,
        session: &str,
        message: &str,
        action: Option<&str>,
        step: Step,
    ) -> Value {
        let mut slot = self.current();
        let inactive = json!({"active":false});
        let Some(request) = slot
            .as_mut()
            .filter(|r| r.session == session && r.message == message)
        else {
            return inactive;
        };
        if step == Step::Cancel {
            if let Some(p) = request.pending.take() {
                let _ = p.reply.send(if p.claimed {
                    Outcome::Unknown("checkbox_unverified")
                } else {
                    Outcome::Failed("checkbox_cancelled")
                });
            }
            *slot = None;
            return inactive;
        }
        let Some(p) = &mut request.pending else {
            return inactive;
        };
        if action != Some(&p.action) {
            return inactive;
        }
        if step == Step::Claim && !p.claimed {
            p.claimed = true;
            let remaining = request
                .expires
                .saturating_duration_since(Instant::now())
                .as_millis();
            return json!({"active":true,"action":p.action,"checked":p.checked,"remaining":remaining});
        }
        if !p.claimed {
            return inactive;
        }
        let outcome = match step {
            Step::On | Step::Off if (step == Step::On) == p.checked => {
                Outcome::Succeeded(json!({"verified":true,"checked":p.checked}))
            }
            Step::Uncertain => Outcome::Unknown("checkbox_unverified"),
            Step::Stale => Outcome::Failed("checkbox_target_changed"),
            _ => return inactive,
        };
        let delivered = p.reply.send(outcome).is_ok();
        *slot = None;
        json!({"active":delivered})
    }

    pub(crate) fn describe_access(&self, store: &Store, session: &str, host: &mut Value) {
        if self.available_for(store, session) {
            host["app_window"] = json!({
                "selection":"one checkbox",
                "permission":"Request one state change for this message. Rexy handles approval. Workspace mode applies to files and commands only."
            });
        }
    }

    fn input(&self, store: &Store, session: &str) -> Option<(i64, String)> {
        let id = {
            let slot = self.current();
            let request = slot
                .as_ref()
                .filter(|r| r.session == session && r.pending.is_none())?;
            request.message.clone()
        };
        let (seq, _) = store.latest_user_message(session).ok()??;
        let event = store.events_page(session, seq - 1, 1).ok()?.pop()?;
        (event.message_id.as_ref() == Some(&id)).then_some((seq, id))
    }
}

impl TurnTool for Bridge {
    fn capability(&self) -> Capability<'_> {
        PIN
    }

    fn available_for(&self, store: &Store, session: &str) -> bool {
        self.input(store, session).is_some()
    }

    fn description(&self) -> &'static str {
        "Use this tool once when the user asks to turn the selected App Window checkbox on or off. It is available independently of project file permissions, including plan and read-only access. No mode switch is needed. The desktop asks for approval and verifies the state. You cannot see other controls or screen content. Report only the observed state or cancellation. Never retry."
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object","properties":{"checked":{"type":"boolean"}},"required":["checked"],"additionalProperties":false})
    }

    fn validate(&self, args: &Value) -> Result<(), &'static str> {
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
        let denied = Outcome::Failed("checkbox_not_authorized");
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
            r.expires = r
                .expires
                .min(Instant::now() + Duration::from_millis(ms.min(60000)));
            r.pending = Some(Proposal {
                action: ctx.action_id.into(),
                checked: args["checked"] == true,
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
            .unwrap_or(Outcome::Unknown("checkbox_interrupted"))
    }

    fn reconcile(&mut self, _: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Unknown("checkbox_interrupted"))
    }
}
