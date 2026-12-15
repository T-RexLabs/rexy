//! Runs the tool gateway with a file-backed harness and an independent target.

use harness_runtime::gateway::{Call, Capability, Context, Error, Gateway, Grant, Outcome, Tool};
use harness_store::{
    ActionIntent, ActionState, ContractPin, EventKind, GoalKind, GoalStatus, Lease, Store,
    Submission,
};
use serde_json::{json, Value};
use std::cell::Cell;
use std::error::Error as StdError;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

type TestResult = Result<(), Box<dyn StdError>>;

const CAPABILITY: Capability<'static> = Capability {
    name: "fixture.notify",
    version: "1",
};

fn start(path: &Path) -> Result<(Store, Lease, i64), Box<dyn StdError>> {
    let mut store = Store::open(path)?;
    let admitted = store.submit_with_tools(
        &Submission {
            actor: "owner",
            session: "fixture",
            source: "gateway-test",
            idempotency_key: "request-104",
            kind: GoalKind::new("fixture"),
            contract: ContractPin {
                id: "fixture-verification",
                digest: "sha256:approved",
            },
            payload: b"Resolve C-104",
        },
        &[CAPABILITY],
        1,
    )?;
    store.activate("fixture", 1)?;
    let lease = store.claim_next(1, 10)?.ok_or("missing claim")?;
    store.import_inbox(&lease, 1)?;
    Ok((store, lease, admitted.goal_id))
}

fn grant(goal_id: i64) -> Grant<'static> {
    Grant {
        goal_id,
        actor: "owner",
        capabilities: &[CAPABILITY],
    }
}

fn call(id: &str) -> Call<'_> {
    Call {
        id,
        name: CAPABILITY.name,
        arguments: json!({"record_id": "record-104"}),
    }
}

struct Notify<'a> {
    target: PathBuf,
    can_query: bool,
    before_result: Box<dyn FnMut() -> Outcome + 'a>,
}

impl Tool for Notify<'_> {
    fn capability(&self) -> Capability<'static> {
        CAPABILITY
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        if arguments == &json!({"record_id": "record-104"})
            || arguments == &json!({"record_id": "record-104", "note": "updated"})
        {
            Ok(())
        } else {
            Err("invalid_record")
        }
    }

    fn execute(&mut self, context: &Context<'_>, _arguments: &Value) -> Outcome {
        let recorded = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.target)
            .and_then(|mut file| {
                writeln!(file, "{}", context.action_id)?;
                file.sync_all()
            });
        if recorded.is_err() {
            return Outcome::Unknown("target_write_uncertain");
        }
        (self.before_result)()
    }

    fn reconcile(&mut self, context: &Context<'_>) -> Option<Outcome> {
        if self.can_query
            && fs::read_to_string(&self.target)
                .is_ok_and(|contents| contents.lines().any(|line| line == context.action_id))
        {
            return Some(Outcome::Succeeded(json!({"recorded": true})));
        }
        None
    }
}

#[test]
fn gateway_rejects_ungranted_malformed_forged_and_conflicting_calls() -> TestResult {
    let dir = tempfile::tempdir()?;
    let target = dir.path().join("notifications");
    let (mut store, lease, id) = start(&dir.path().join("harness.db"))?;
    let mut gateway = Gateway::new();
    gateway.register(Notify {
        target: target.clone(),
        can_query: false,
        before_result: Box::new(|| Outcome::Succeeded(json!({"recorded": true}))),
    })?;

    let unauthorized = Grant {
        capabilities: &[],
        ..grant(id)
    };
    assert!(matches!(
        gateway.execute(&mut store, &lease, &unauthorized, &call("notify"), || 2),
        Err(Error::Denied)
    ));
    let malformed = Call {
        arguments: json!({"record_id": 104}),
        ..call("notify")
    };
    assert!(matches!(
        gateway.execute(&mut store, &lease, &grant(id), &malformed, || 2),
        Err(Error::InvalidArguments("invalid_record"))
    ));
    let forged = Grant {
        actor: "other",
        ..grant(id)
    };
    assert!(matches!(
        gateway.execute(&mut store, &lease, &forged, &call("notify"), || 2),
        Err(Error::Store(harness_store::Error::GoalUnavailable))
    ));
    assert!(!target.exists());

    let first = gateway.execute(&mut store, &lease, &grant(id), &call("notify"), || 3)?;
    let replay = gateway.execute(&mut store, &lease, &grant(id), &call("notify"), || 4)?;
    assert_eq!(first, replay);
    let changed = Call {
        arguments: json!({"record_id": "record-104", "note": "updated"}),
        ..call("notify")
    };
    assert!(matches!(
        gateway.execute(&mut store, &lease, &grant(id), &changed, || 4),
        Err(Error::Store(harness_store::Error::IdempotencyConflict))
    ));
    assert_eq!(replay.state, ActionState::Succeeded);
    let goal = store.goal(id)?.ok_or("missing goal")?;
    assert_eq!(goal.status, GoalStatus::Running);
    assert_eq!(fs::read_to_string(&target)?, "notify\n");
    Ok(())
}

#[test]
fn cancellation_blocks_new_dispatch_and_waits_for_the_inflight_result() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let target = dir.path().join("notifications");
    let (mut store, lease, id) = start(&path)?;
    assert!(matches!(
        store.request_cancellation(id, "other", 2),
        Err(harness_store::Error::GoalUnavailable)
    ));

    let mut requester = Store::open(&path)?;
    let active = &lease;
    let clock = Cell::new(2);
    let callback_clock = &clock;
    let mut gateway = Gateway::new();
    gateway.register(Notify {
        target: target.clone(),
        can_query: false,
        before_result: Box::new(move || {
            let accepted = requester.request_cancellation(id, "owner", 3);
            let pending = requester
                .goal(id)
                .ok()
                .flatten()
                .is_some_and(|goal| goal.status == GoalStatus::Cancelling);
            assert!(matches!(accepted, Ok(true)));
            assert!(pending);
            assert!(requester.action("notify").is_ok_and(|action| {
                action.is_some_and(|record| record.state == ActionState::Dispatched)
            }));
            let blocked_intent = ActionIntent {
                id: "another-worker-call",
                goal_id: id,
                actor: "owner",
                tool: CAPABILITY.name,
                tool_version: CAPABILITY.version,
                input: b"{}",
            };
            assert!(matches!(
                requester.begin_action(active, &blocked_intent, 3),
                Err(harness_store::Error::GoalInactive)
            ));
            assert!(matches!(requester.finish_cancellations(active, 3), Ok(0)));
            callback_clock.set(4);
            Outcome::Succeeded(json!({"recorded": true}))
        }),
    })?;

    let action = gateway.execute(&mut store, &lease, &grant(id), &call("notify"), || {
        clock.get()
    })?;
    assert_eq!(action.state, ActionState::Succeeded);
    assert_eq!(
        store.goal(id)?.ok_or("missing goal")?.status,
        GoalStatus::Cancelled
    );
    let activations = store.activations("fixture")?;
    assert_eq!(
        activations[1].reason,
        harness_store::ActivationReason::Cancellation
    );
    assert_eq!(
        activations[1].status,
        harness_store::ActivationStatus::Pending
    );
    assert!(matches!(
        gateway.execute(&mut store, &lease, &grant(id), &call("next"), || 5),
        Err(Error::Store(harness_store::Error::GoalInactive))
    ));
    assert_eq!(fs::read_to_string(target)?, "notify\n");
    let history = store.events("fixture", 2)?;
    let kinds: Vec<_> = history.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::ToolIntent,
            EventKind::ToolResult,
            EventKind::GoalCancelled
        ]
    );
    assert_eq!(history[0].action_id.as_deref(), Some("notify"));
    assert_eq!(history[2].goal_id, Some(id));
    Ok(())
}

#[test]
fn killed_worker_is_recovered_without_repeating_the_external_effect() -> TestResult {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("harness.db");
    let target = dir.path().join("notifications");
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "stop_inside_tool", "--nocapture"])
        .env("HARNESS_GATEWAY_TEST_DB", &database)
        .env("HARNESS_GATEWAY_TEST_TARGET", &target)
        .stdout(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()?;
    let output = child.stdout.take().ok_or("missing child output")?;
    let reached_boundary = BufReader::new(output)
        .lines()
        .any(|line| line.is_ok_and(|line| line.ends_with("effect committed")));
    if reached_boundary {
        child.kill()?;
    }
    let status = child.wait()?;
    assert!(reached_boundary);
    assert!(!status.success());

    let mut store = Store::open(&database)?;
    let action = store.action("notify")?.ok_or("missing action")?;
    assert_eq!(action.state, ActionState::Dispatched);
    assert_eq!(store.reconcile(11)?, 1);
    let lease = store
        .claim_next(11, 10)?
        .ok_or("missing recovery activation")?;
    let mut gateway = Gateway::new();
    gateway.register(Notify {
        target: target.clone(),
        can_query: false,
        before_result: Box::new(|| Outcome::Succeeded(json!({"recorded": true}))),
    })?;
    let recovered = gateway.recover(&mut store, &lease, || 12)?;
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].state, ActionState::Unknown);
    let replay = gateway.execute(
        &mut store,
        &lease,
        &grant(action.goal_id),
        &call("notify"),
        || 13,
    )?;
    assert_eq!(replay.state, ActionState::Unknown);
    let effects = fs::read_to_string(target)?;
    println!("harness-external-effects: {}", effects.lines().count());
    assert_eq!(effects, "notify\n");
    assert_eq!(
        store.goal(action.goal_id)?.ok_or("missing goal")?.status,
        GoalStatus::NeedsReview
    );
    Ok(())
}

#[test]
fn recovery_queries_the_target_by_action_id() -> TestResult {
    let dir = tempfile::tempdir()?;
    let target = dir.path().join("notifications");
    let (mut store, lease, id) = start(&dir.path().join("harness.db"))?;
    let intent = ActionIntent {
        id: "notify",
        goal_id: id,
        actor: "owner",
        tool: CAPABILITY.name,
        tool_version: CAPABILITY.version,
        input: br#"{"record_id":"record-104"}"#,
    };
    store.begin_action(&lease, &intent, 2)?;
    fs::write(&target, "notify\n")?;
    store.finish_run(&lease, harness_store::RunOutcome::Failed, 3)?;
    assert_eq!(store.reconcile(11)?, 1);
    let successor = store
        .claim_next(11, 10)?
        .ok_or("missing recovery activation")?;
    let activations = store.activations("fixture")?;
    assert_eq!(
        activations[1].reason,
        harness_store::ActivationReason::UnfinishedAction
    );
    assert_eq!(activations[1].run_id, Some(successor.run_id()));
    let mut gateway = Gateway::new();
    gateway.register(Notify {
        target: target.clone(),
        can_query: true,
        before_result: Box::new(|| Outcome::Failed("unexpected_call")),
    })?;

    let recovered = gateway.recover(&mut store, &successor, || 12)?;
    assert_eq!(recovered[0].state, ActionState::Succeeded);
    assert_eq!(recovered[0].id, "notify");
    assert_eq!(fs::read_to_string(target)?, "notify\n");
    assert!(gateway.recover(&mut store, &successor, || 13)?.is_empty());
    Ok(())
}

#[test]
fn stop_inside_tool() -> TestResult {
    let Some(path) = std::env::var_os("HARNESS_GATEWAY_TEST_DB") else {
        return Ok(());
    };
    let target = std::env::var_os("HARNESS_GATEWAY_TEST_TARGET").ok_or("missing target path")?;
    let (mut store, lease, id) = start(Path::new(&path))?;
    let mut gateway = Gateway::new();
    gateway.register(Notify {
        target: PathBuf::from(target),
        can_query: false,
        before_result: Box::new(|| {
            println!("effect committed");
            let _ = io::stdout().flush();
            let _ = io::stdin().read_line(&mut String::new());
            Outcome::Succeeded(json!({"recorded": true}))
        }),
    })?;
    gateway.execute(&mut store, &lease, &grant(id), &call("notify"), || 3)?;
    Err("test worker should be killed before recording the result".into())
}
