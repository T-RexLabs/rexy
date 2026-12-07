//! Local harness command line.

mod daemon;
mod release;

use clap::{Args, Parser, Subcommand};
use harness_store::{GoalTimer, Message, Retry, Store};
use serde_json::{json, Value};
use std::{
    num::NonZeroU16,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

type Error = Box<dyn std::error::Error>;

#[derive(Parser)]
#[command(about = "Run and inspect the local agent harness")]
struct Cli {
    #[arg(long, global = true, default_value = "build/harness.sqlite")]
    db: PathBuf,
    #[arg(long, global = true)]
    registry: Option<PathBuf>,
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Process the ready session queue.
    Serve(daemon::Command),
    /// Open a durable session owned by an actor.
    OpenSession {
        #[arg(long)]
        session: String,
        #[arg(long)]
        actor: String,
    },
    /// Add a message to an existing session.
    Send {
        #[arg(long)]
        session: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        text: String,
    },
    /// Register a recurring timer for an owned goal.
    ScheduleTimer(ScheduleTimer),
    /// Read one goal and its saved verification.
    Status {
        #[arg(long)]
        goal: i64,
    },
    /// Inspect the verifier executions recorded for a goal.
    VerificationExecutions {
        #[arg(long)]
        goal: i64,
    },
    /// List recorded scheduler wake-ups for a session.
    Activations {
        #[arg(long)]
        session: String,
    },
    /// List a requester's unacknowledged goal outcomes.
    Notifications {
        #[arg(long)]
        actor: String,
        #[arg(long, default_value = "100")]
        limit: NonZeroU16,
    },
    /// Acknowledge receipt of a goal outcome.
    AckNotification {
        #[arg(long)]
        actor: String,
        #[arg(long)]
        id: i64,
    },
    /// Read the ordered session history.
    Events {
        #[arg(long)]
        session: String,
        #[arg(long, default_value_t = 0)]
        after: i64,
        #[arg(long)]
        payload: bool,
    },
    /// Request cancellation as the goal owner.
    Cancel {
        #[arg(long)]
        goal: i64,
        #[arg(long)]
        actor: String,
    },
    /// Authorize a new attempt on a failed goal or one that needs review.
    Retry {
        #[arg(long)]
        goal: i64,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        key: String,
        #[arg(long)]
        reason: String,
        /// Confirm that prior uncertain effects have been checked and retry is safe.
        #[arg(long)]
        confirm_uncertain_effects: bool,
    },
    /// Wake a session to resume its earlier unfinished work.
    Resume {
        #[arg(long)]
        session: String,
        #[arg(long)]
        actor: String,
    },
    /// Check the database and any configured registry or model provider.
    Doctor {
        #[arg(long)]
        model: Option<String>,
    },
    /// Inspect an approved contract and check the pinned artifacts.
    InspectContract {
        #[arg(long)]
        id: String,
        #[arg(long)]
        revision: Option<String>,
    },
}

#[derive(Args)]
struct ScheduleTimer {
    #[arg(long)]
    goal: i64,
    #[arg(long)]
    actor: String,
    #[arg(long)]
    id: String,
    /// First due time in Unix milliseconds.
    #[arg(long)]
    first_due_ms: i64,
    /// Time between occurrences in milliseconds.
    #[arg(long, value_parser = clap::value_parser!(i64).range(1..))]
    interval_ms: i64,
    #[arg(long)]
    text: String,
}

fn main() -> ExitCode {
    let args = Cli::parse();
    match args.run() {
        Ok(code) => code,
        Err(error) => {
            if args.json {
                eprintln!("{}", json!({"schema": 1, "error": error.to_string()}));
            } else {
                eprintln!("{error}");
            }
            ExitCode::FAILURE
        }
    }
}

impl Cli {
    fn run(&self) -> Result<ExitCode, Error> {
        match &self.command {
            Command::Serve(command) => command.run(self),
            Command::Doctor { model } => self.doctor(model.as_deref()),
            Command::InspectContract { id, revision } => {
                let path = self
                    .registry
                    .as_deref()
                    .ok_or("--registry is required to inspect contracts")?;
                let registry = harness_store::verification::Registry::open(path)?;
                let (pin, contract) = registry.checked_contract(id, revision.as_deref())?;
                self.reply(
                    &json!({"schema": 1, "contract_digest": pin.digest, "contract": contract}),
                )
            }
            Command::OpenSession { session, actor } => {
                let created = self.open_store()?.open_session(session, actor)?;
                self.reply(&json!({"schema": 1, "session": session, "created": created}))
            }
            Command::Send {
                session,
                actor,
                id,
                text,
            } => self.reply(&self.send(session, actor, id, text)?),
            Command::ScheduleTimer(timer) => self.schedule_timer(timer),
            Command::Status { goal } => self.reply(&self.status(*goal)?),
            Command::VerificationExecutions { goal } => {
                let store = Store::open_read_only(&self.db)?;
                let records = store.verification_executions(*goal)?;
                self.reply(&json!({"schema": 1, "goal_id": goal, "executions": records}))
            }
            Command::Activations { session } => self.activations(session),
            Command::Notifications { actor, limit } => self.notifications(actor, *limit),
            Command::AckNotification { actor, id } => self.acknowledge_notification(actor, *id),
            Command::Events {
                session,
                after,
                payload,
            } => self.reply(&self.events(session, *after, *payload)?),
            Command::Cancel { goal, actor } => {
                let mut store = self.open_store()?;
                let accepted = store.request_cancellation(*goal, actor, now_ms())?;
                self.reply(&json!({"schema": 1, "goal_id": goal, "accepted": accepted}))
            }
            Command::Retry {
                goal,
                actor,
                key,
                reason,
                confirm_uncertain_effects,
            } => {
                let mut store = self.open_store()?;
                let receipt = store.retry_goal(
                    &Retry {
                        goal_id: *goal,
                        actor,
                        key,
                        reason,
                        confirmed_uncertain_effects: *confirm_uncertain_effects,
                    },
                    now_ms(),
                )?;
                self.reply(
                    &json!({"schema": 1, "goal_id": goal, "attempt": receipt.attempt,
                    "accepted": receipt.accepted}),
                )
            }
            Command::Resume { session, actor } => {
                let mut store = self.open_store()?;
                if store.session_owner(session)?.as_ref() != Some(actor) {
                    return Err(harness_store::Error::GoalUnavailable.into());
                }
                let accepted = store.resume_worker(session, now_ms())?;
                self.reply(&json!({"schema": 1, "session": session, "accepted": accepted}))
            }
        }
    }

    fn doctor(&self, model: Option<&str>) -> Result<ExitCode, Error> {
        use harness_store::verification::Registry;

        let database = self
            .open_store()
            .and_then(|store| Ok(store.schema_version()?));
        let registry = self.registry.as_ref().map(Registry::open).transpose();
        let unavailable: Vec<_> = registry
            .iter()
            .flatten()
            .flat_map(Registry::unavailable)
            .map(|(c, error)| json!({"id": c.id, "revision": c.revision, "error": error}))
            .collect();
        let provider = model.map(openai).transpose();
        let ready =
            database.is_ok() && registry.is_ok() && unavailable.is_empty() && provider.is_ok();
        self.emit(&json!({
            "schema": 1, "ready": ready,
            "database_schema": database.as_ref().ok(),
            "database_error": database.err().map(|error| error.to_string()),
            "registry_configured": self.registry.is_some(),
            "registry_error": registry.err().map(|error| error.to_string()),
            "contract_errors": unavailable,
            "provider_configured": model.is_some(),
            "provider_error": provider.err().map(|error| error.to_string()),
        }))?;
        Ok(if ready {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }

    fn reply(&self, value: &Value) -> Result<ExitCode, Error> {
        self.emit(value)?;
        Ok(ExitCode::SUCCESS)
    }

    fn activations(&self, session: &str) -> Result<ExitCode, Error> {
        let activations = self.open_store()?.activations(session)?;
        self.reply(&json!({"schema": 1, "session": session, "activations": activations}))
    }

    fn notifications(&self, actor: &str, limit: NonZeroU16) -> Result<ExitCode, Error> {
        let notifications = self.open_store()?.pending_notifications(actor, limit)?;
        self.reply(&json!({"schema": 1, "notifications": notifications}))
    }

    fn acknowledge_notification(&self, actor: &str, id: i64) -> Result<ExitCode, Error> {
        let acknowledged = self
            .open_store()?
            .acknowledge_notification(actor, id, now_ms())?;
        self.reply(&json!({"schema": 1, "id": id, "acknowledged": acknowledged}))
    }

    fn schedule_timer(&self, timer: &ScheduleTimer) -> Result<ExitCode, Error> {
        let accepted = self.open_store()?.schedule_goal_timer(&GoalTimer {
            goal_id: timer.goal,
            actor: &timer.actor,
            id: &timer.id,
            first_due_ms: timer.first_due_ms,
            interval_ms: timer.interval_ms,
            payload: timer.text.as_bytes(),
        })?;
        self.reply(
            &json!({"schema": 1, "goal_id": timer.goal, "timer_id": timer.id, "accepted": accepted}),
        )
    }

    fn open_store(&self) -> Result<Store, Error> {
        prepare_parent(&self.db)?;
        let store = Store::open(&self.db)?;
        Ok(store)
    }

    fn emit(&self, value: &Value) -> Result<(), Error> {
        if self.json {
            println!("{}", serde_json::to_string(value)?);
        } else {
            println!("{}", serde_json::to_string_pretty(value)?);
        }
        Ok(())
    }

    fn send(&self, session: &str, actor: &str, id: &str, text: &str) -> Result<Value, Error> {
        if id.trim().is_empty() || id.len() > 128 || text.trim().is_empty() || text.len() > 3_000 {
            return Err("invalid message ID or text".into());
        }
        let mut store = self.open_store()?;
        let now = now_ms();
        let accepted = store.enqueue_owned(
            &Message {
                session,
                actor,
                id,
                payload: text.as_bytes(),
            },
            now,
        )?;
        store.activate(session, now)?;
        Ok(json!({"schema": 1, "session": session, "message_id": id, "accepted": accepted}))
    }

    fn status(&self, goal: i64) -> Result<Value, Error> {
        let store = self.open_store()?;
        let (status, attempts) = store.inspect_goal(goal)?.ok_or("goal not found")?;
        let verification = attempts
            .last()
            .and_then(|attempt| attempt.verification.as_ref());
        let parent = store.child_parent(goal)?;
        let tools = store.goal_tools(goal)?;
        Ok(
            json!({"schema": 1, "goal_id": goal, "goal": status, "verification": verification,
                "attempts": attempts, "parent": parent, "tools": tools}),
        )
    }

    fn events(&self, session: &str, after: i64, payload: bool) -> Result<Value, Error> {
        let store = self.open_store()?;
        let history = store.events(session, after)?;
        let mut events = Vec::with_capacity(history.len());
        for event in history {
            if payload {
                let bytes = store.payload(&event.payload_digest)?;
                let contents = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                    Value::String(String::from_utf8_lossy(&bytes).into_owned())
                });
                events.push(json!({"event": event, "payload": contents}));
            } else {
                events.push(serde_json::to_value(&event)?);
            }
        }
        Ok(json!({"schema": 1, "session": session, "events": events}))
    }
}

fn provider_key() -> Result<String, Error> {
    std::env::var("HARNESS_OPENAI_API_KEY")
        .map_err(|_| "HARNESS_OPENAI_API_KEY is unavailable".into())
}

fn openai(model: &str) -> Result<harness_runtime::model::Responses, Error> {
    Ok(harness_runtime::model::Responses::with_api_key(
        model,
        provider_key()?,
        "",
    )?)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or_default()
}

fn prepare_parent(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}
