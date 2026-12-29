//! Behavior checks against file-backed `SQLite` with independent connections.

use harness_store::{
    ActivationReason, ActivationStatus, ContractPin, Error, EventKind, GoalKind, GoalTimer,
    Message, ModelEventKind, RunOutcome, Store, Submission, Timer,
};
use std::error::Error as StdError;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Barrier};
use std::thread;

type TestResult = Result<(), Box<dyn StdError>>;

fn submission(payload: &[u8]) -> Submission<'_> {
    Submission {
        actor: "reviewer",
        session: "fixture-session",
        source: "test-client",
        idempotency_key: "request-104",
        kind: GoalKind::new("fixture"),
        contract: ContractPin {
            id: "fixture-verification",
            digest: "sha256:approved-revision",
        },
        payload,
    }
}

fn message(id: &str, payload: &[u8], at_ms: i64, path: &Path) -> TestResult {
    let mut store = Store::open(path)?;
    assert!(store.enqueue(
        &Message {
            session: "fixture-session",
            actor: "reviewer",
            id,
            payload,
        },
        at_ms,
    )?);
    Ok(())
}

#[test]
fn duplicate_request_returns_the_original_ids_after_reopen() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let original = submission(b"Process request 104");
    let admitted = store.submit(&original, 10)?;
    drop(store);

    let mut store = Store::open(&path)?;
    assert_eq!(store.submit(&original, 20)?, admitted);
    let conflict = submission(b"Process another request");
    assert!(matches!(
        store.submit(&conflict, 20),
        Err(Error::IdempotencyConflict)
    ));
    let mut proposed_contract = submission(original.payload);
    proposed_contract.contract.digest = "sha256:different-revision";
    assert!(matches!(
        store.submit(&proposed_contract, 20),
        Err(Error::IdempotencyConflict)
    ));
    let saved = store.goal(admitted.goal_id)?.ok_or("missing goal")?;
    assert_eq!(saved.contract_digest, original.contract.digest);
    assert_eq!(saved.request_id, admitted.request_id);
    let direct = rusqlite::Connection::open(&path)?;
    let goals = direct.query_row("SELECT COUNT(*) FROM goals", [], |row| row.get::<_, i64>(0))?;
    assert_eq!(goals, 1);

    assert_eq!(store.reconcile(21)?, 1);
    let run = store.claim_next(22, 10)?.ok_or("missing activation")?;
    assert_eq!(store.import_inbox(&run, 23)?, 1);
    assert_eq!(store.import_inbox(&run, 24)?, 0);
    let events = store.events(run.session(), 0)?;
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, EventKind::RunStarted);
    assert_eq!(events[1].kind, EventKind::Request);
    assert_eq!(store.payload(&events[1].payload_digest)?, original.payload);
    Ok(())
}

#[test]
fn a_busy_session_imports_new_messages_once_at_the_next_boundary() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut worker = Store::open(&path)?;
    worker.submit(&submission(b"start"), 10)?;
    assert!(worker.activate("fixture-session", 10)?);
    assert!(!worker.activate("fixture-session", 11)?);
    let active = worker.claim_next(11, 20)?.ok_or("missing activation")?;
    assert_eq!(worker.import_inbox(&active, 11)?, 1);
    worker.append_model_event(&active, ModelEventKind::Input, b"context", 12)?;

    message("follow-up", b"new fact", 13, &path)?;
    let mut scheduler = Store::open(&path)?;
    assert!(scheduler.activate("fixture-session", 13)?);
    assert!(scheduler.claim_next(14, 20)?.is_none());
    assert_eq!(worker.events("fixture-session", 0)?.len(), 3);

    worker.append_model_event(&active, ModelEventKind::Output, b"first reply", 15)?;
    assert_eq!(worker.import_inbox(&active, 16)?, 1);
    assert_eq!(worker.import_inbox(&active, 17)?, 0);
    worker.finish_run(&active, RunOutcome::Succeeded, 18)?;
    assert!(scheduler.claim_next(19, 20)?.is_none());
    let activations = scheduler.activations("fixture-session")?;
    assert_eq!(activations.len(), 2);
    assert_ne!(activations[0].id, activations[1].id);
    assert_eq!(activations[0].status, ActivationStatus::Claimed);
    assert_eq!(activations[1].status, ActivationStatus::Satisfied);
    assert_eq!(activations[1].run_id, None);

    let events = scheduler.events("fixture-session", 0)?;
    let kinds: Vec<_> = events.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::RunStarted,
            EventKind::Request,
            EventKind::ModelInput,
            EventKind::ModelOutput,
            EventKind::Message,
            EventKind::RunEnded
        ]
    );
    assert_eq!(events[4].sequence, 5);
    assert_eq!(events[4].actor.as_deref(), Some("reviewer"));
    assert_eq!(events[4].message_id.as_deref(), Some("follow-up"));
    assert_eq!(scheduler.payload(&events[4].payload_digest)?, b"new fact");
    Ok(())
}

#[test]
fn run_boundaries_commit_with_the_claim_and_release() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let inspector = rusqlite::Connection::open(&path)?;
    store.submit(&submission(b"start"), 5)?;
    assert!(store.activate("fixture-session", 5)?);
    let pending = store.activations("fixture-session")?;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].status, ActivationStatus::Pending);
    assert_eq!(pending[0].reason, ActivationReason::Inbox);
    assert!(!store.activate("fixture-session", 6)?);
    inspector.execute_batch(
        "CREATE TRIGGER reject_start BEFORE INSERT ON events WHEN NEW.kind = 'run_started'
         BEGIN SELECT RAISE(ABORT, 'start unavailable'); END;",
    )?;
    assert!(store.claim_next(6, 20).is_err());
    assert_eq!(store.activations("fixture-session")?, pending);
    assert!(store.run_timings("fixture-session")?.is_empty());
    assert!(store.events("fixture-session", 0)?.is_empty());
    inspector.execute_batch("DROP TRIGGER reject_start;")?;

    let lease = store
        .claim_next(7, 20)?
        .ok_or("claim did not survive rollback")?;
    inspector.execute_batch(
        "CREATE TRIGGER reject_end BEFORE INSERT ON events WHEN NEW.kind = 'run_ended'
         BEGIN SELECT RAISE(ABORT, 'end unavailable'); END;",
    )?;
    assert!(store.finish_run(&lease, RunOutcome::Succeeded, 8).is_err());
    assert!(store.run_timings("fixture-session")?[0]
        .ended_at_ms
        .is_none());
    assert_eq!(store.import_inbox(&lease, 9)?, 1);
    inspector.execute_batch("DROP TRIGGER reject_end;")?;
    store.finish_run(&lease, RunOutcome::Succeeded, 10)?;
    assert!(matches!(
        store.finish_run(&lease, RunOutcome::Succeeded, 10),
        Err(Error::StaleLease)
    ));

    let observer = Store::open(&path)?;
    let claimed = observer.activations("fixture-session")?;
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, pending[0].id);
    assert_eq!(claimed[0].status, ActivationStatus::Claimed);
    assert_eq!(claimed[0].run_id, Some(lease.run_id()));
    let events = observer.events("fixture-session", 0)?;
    assert_eq!(events.len(), 3);
    for (event, kind, data) in [
        (
            &events[0],
            EventKind::RunStarted,
            serde_json::json!({
                "schema": 1, "activation_id": pending[0].id, "activation_reason": "inbox",
                "ready_at_ms": 5, "expires_at_ms": 27,
            }),
        ),
        (
            &events[2],
            EventKind::RunEnded,
            serde_json::json!({"schema": 1, "status": "succeeded", "ended_at_ms": 10}),
        ),
    ] {
        assert_eq!(event.kind, kind);
        assert_eq!(event.run_id, lease.run_id());
        assert_eq!(event.actor.as_deref(), Some("scheduler"));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&observer.payload(&event.payload_digest)?)?,
            data
        );
    }
    Ok(())
}

#[test]
fn an_expired_claim_cannot_append_after_recovery() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(b"start"), 2)?;
    store.activate("fixture-session", 2)?;
    let old = store.claim_next(2, 5)?.ok_or("missing run")?;
    store.import_inbox(&old, 3)?;
    let output = store.append_model_event(&old, ModelEventKind::Output, b"saved reply", 4)?;
    drop(store);

    let mut reopened = Store::open(&path)?;
    assert_eq!(reopened.reconcile(7)?, 1);
    message("while-down", b"new fact", 7, &path)?;
    let new = reopened.claim_next(7, 5)?.ok_or("missing recovery run")?;
    assert_ne!(old.run_id(), new.run_id());
    let activations = reopened.activations("fixture-session")?;
    assert_eq!(activations[1].reason, ActivationReason::LeaseExpired);
    assert_eq!(activations[1].run_id, Some(new.run_id()));
    assert!(matches!(
        reopened.append_model_event(&old, ModelEventKind::Output, b"stale reply", 8),
        Err(Error::StaleLease)
    ));
    assert!(matches!(
        reopened.finish_run(&old, RunOutcome::Succeeded, 8),
        Err(Error::StaleLease)
    ));
    assert_eq!(reopened.import_inbox(&new, 8)?, 1);
    let replay = reopened.events("fixture-session", 0)?;
    assert_eq!(replay.len(), 6);
    assert_eq!(replay[2].sequence, output);
    assert_eq!(reopened.payload(&replay[2].payload_digest)?, b"saved reply");
    assert_eq!(replay[3].kind, EventKind::RunEnded);
    assert_eq!(replay[3].run_id, old.run_id());
    assert_eq!(replay[4].kind, EventKind::RunStarted);
    assert_eq!(reopened.payload(&replay[5].payload_digest)?, b"new fact");
    let runs = reopened.run_timings("fixture-session")?;
    assert!(runs[0].lease_expired);
    assert_eq!(runs[0].ended_at_ms, Some(7));
    assert_eq!(runs[1].ready_at_ms, Some(7));
    assert!(!runs[1].lease_expired);
    assert_eq!(runs[1].ended_at_ms, None);
    Ok(())
}

#[test]
fn an_owner_restart_recovers_a_live_lease_left_by_a_dead_process() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(b"start"), 2)?;
    store.activate("fixture-session", 2)?;
    let old = store.claim_next(2, 1_000_000)?.ok_or("missing run")?;
    store.import_inbox(&old, 3)?;
    store.append_model_event(&old, ModelEventKind::Output, b"saved reply", 4)?;
    drop(store); // The owning process dies without releasing its claim.

    let mut reopened = Store::open(&path)?;
    assert_eq!(reopened.reconcile(7)?, 0);
    assert!(reopened.claim_next(7, 5)?.is_none());
    assert_eq!(reopened.expire_abandoned_leases(7)?, 1);
    assert_eq!(reopened.reconcile(7)?, 1);
    let new = reopened.claim_next(7, 5)?.ok_or("missing recovery run")?;
    assert_ne!(old.run_id(), new.run_id());
    assert!(matches!(
        reopened.append_model_event(&old, ModelEventKind::Output, b"stale reply", 8),
        Err(Error::StaleLease)
    ));
    let runs = reopened.run_timings("fixture-session")?;
    assert!(runs[0].lease_expired);
    assert_eq!(runs[0].ended_at_ms, Some(7));
    Ok(())
}

#[test]
fn two_workers_racing_for_an_activation_get_one_claim() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut first = Store::open(&path)?;
    first.submit(&submission(b"start"), 10)?;
    first.activate("fixture-session", 10)?;
    let mut second = Store::open(&path)?;
    let barrier = Arc::new(Barrier::new(2));
    let worker_barrier = Arc::clone(&barrier);

    let worker = thread::spawn(move || {
        worker_barrier.wait();
        first.claim_next(11, 10)
    });
    barrier.wait();
    let second_claim = second.claim_next(11, 10);
    let first_claim = worker.join().map_err(|_| "first worker panicked")??;
    let held = usize::from(first_claim.is_some()) + usize::from(second_claim?.is_some());
    assert_eq!(held, 1);
    let events = second.events("fixture-session", 0)?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::RunStarted);
    Ok(())
}

#[test]
fn a_process_exit_preserves_the_last_model_output_and_pending_inbox() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let status = Command::new(std::env::current_exe()?)
        .args(["--exact", "exit_after_model_output"])
        .env("HARNESS_TEST_PROCESS_DB", &path)
        .output()?;
    assert_eq!(
        status.status.code(),
        Some(77),
        "child output: {}",
        String::from_utf8_lossy(&status.stdout)
    );

    let mut store = Store::open(&path)?;
    assert_eq!(store.reconcile(20)?, 1);
    let recovered = store.claim_next(20, 10)?.ok_or("missing recovery run")?;
    assert_eq!(store.import_inbox(&recovered, 21)?, 1);
    let history = store.events("fixture-session", 0)?;
    let kinds: Vec<_> = history.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::RunStarted,
            EventKind::Request,
            EventKind::ModelInput,
            EventKind::ModelOutput,
            EventKind::RunEnded,
            EventKind::RunStarted,
            EventKind::Message,
        ]
    );
    assert_eq!(history[4].run_id, history[0].run_id);
    assert_ne!(history[3].run_id, recovered.run_id());
    assert_eq!(store.payload(&history[3].payload_digest)?, b"saved reply");
    assert_eq!(history[4].at_ms, 20);
    let ended: serde_json::Value =
        serde_json::from_slice(&store.payload(&history[4].payload_digest)?)?;
    assert_eq!(
        ended,
        serde_json::json!({
            "schema": 1, "status": "suspended", "ended_at_ms": 15, "reason": "lease_expired",
        })
    );
    assert_eq!(history[5].run_id, recovered.run_id());
    assert_eq!(history[6].message_id.as_deref(), Some("while-busy"));
    assert_eq!(history[6].run_id, recovered.run_id());
    Ok(())
}

#[test]
fn exit_after_model_output() -> TestResult {
    let Some(path) = std::env::var_os("HARNESS_TEST_PROCESS_DB") else {
        return Ok(());
    };
    let path = Path::new(&path);
    let mut store = Store::open(path)?;
    store.submit(&submission(b"start"), 5)?;
    store.activate("fixture-session", 5)?;
    let lease = store.claim_next(5, 10)?.ok_or("missing claim")?;
    store.import_inbox(&lease, 6)?;
    store.append_model_event(&lease, ModelEventKind::Input, b"context", 7)?;
    message("while-busy", b"arrived during call", 8, path)?;
    store.append_model_event(&lease, ModelEventKind::Output, b"saved reply", 9)?;
    // Exit without releasing the lease or dropping the connection.
    std::process::exit(77);
}

#[test]
fn stored_history_rejects_update_delete_and_replacement() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(b"start"), 5)?;
    store.activate("fixture-session", 5)?;
    let lease = store.claim_next(5, 10)?.ok_or("missing claim")?;
    store.import_inbox(&lease, 6)?;

    let direct = rusqlite::Connection::open(&path)?;
    for statement in [
        "UPDATE events SET at_ms = 99",
        "DELETE FROM events",
        "INSERT OR REPLACE INTO events SELECT * FROM events",
        "UPDATE payloads SET bytes = x'5374616c65'",
    ] {
        assert!(direct.execute(statement, []).is_err(), "{statement}");
    }
    let history = store.events("fixture-session", 0)?;
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].kind, EventKind::RunStarted);
    assert_eq!(history[1].at_ms, 6);
    assert_eq!(store.payload(&history[1].payload_digest)?, b"start");
    Ok(())
}

#[test]
fn timer_occurrences_enter_the_inbox_once_across_restarts() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(b"start"), 1)?;
    let timer = Timer {
        id: "fixture-reminder",
        session: "fixture-session",
        first_due_ms: 10,
        interval_ms: Some(5),
        payload: b"review request",
    };
    assert!(store.schedule_timer(&timer)?);
    assert_eq!(store.fire_due_timers(9, 10)?, 0);
    assert_eq!(store.fire_due_timers(10, 10)?, 1);
    drop(store);

    let mut reopened = Store::open(&path)?;
    assert!(!reopened.schedule_timer(&timer)?);
    let conflicting_timer = Timer {
        interval_ms: None,
        ..timer
    };
    assert!(matches!(
        reopened.schedule_timer(&conflicting_timer),
        Err(Error::IdempotencyConflict)
    ));
    assert_eq!(reopened.fire_due_timers(10, 10)?, 0);
    assert_eq!(reopened.fire_due_timers(15, 10)?, 1);
    assert_eq!(reopened.fire_due_timers(15, 10)?, 0);
    let run = reopened
        .claim_next(15, 10)?
        .ok_or("missing timer wake-up")?;
    assert_eq!(reopened.import_inbox(&run, 16)?, 3);
    let history = reopened.events("fixture-session", 0)?;
    assert_eq!(history[2].kind, EventKind::Timer);
    assert_eq!(
        history[2].message_id.as_deref(),
        Some("fixture-reminder:10")
    );
    assert_eq!(history[3].kind, EventKind::Timer);
    assert_eq!(
        history[3].message_id.as_deref(),
        Some("fixture-reminder:15")
    );
    assert_eq!(
        reopened.payload(&history[3].payload_digest)?,
        b"review request"
    );
    Ok(())
}

#[test]
fn cancellation_stops_future_goal_occurrences_and_preserves_queued_ones() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut worker = Store::open(&path)?;
    let goal_id = worker.submit(&submission(b"start"), 1)?.goal_id;
    let request = GoalTimer {
        goal_id,
        actor: "reviewer",
        id: "goal",
        first_due_ms: 5,
        interval_ms: 5,
        payload: b"goal reminder",
    };
    assert!(worker.schedule_goal_timer(&request)?);
    assert!(worker.schedule_timer(&Timer {
        id: "session",
        session: "fixture-session",
        first_due_ms: 10,
        interval_ms: Some(5),
        payload: b"session reminder",
    })?);
    assert_eq!(worker.fire_due_timers(5, 10)?, 1);
    let mut owner = Store::open(&path)?;
    assert!(owner.request_cancellation(goal_id, "reviewer", 10)?);

    let mut restarted = Store::open(&path)?;
    assert_eq!(restarted.fire_due_timers(10, 10)?, 1);
    let lease = restarted.claim_next(10, 20)?.ok_or("missing claim")?;
    assert_eq!(restarted.finish_cancellations(&lease, 11)?, 1);
    assert_eq!(restarted.import_inbox(&lease, 11)?, 3);
    let history = restarted.events("fixture-session", 0)?;
    let delivered: Vec<_> = history
        .iter()
        .filter(|event| event.kind == EventKind::Timer)
        .map(|event| (event.message_id.as_deref(), event.goal_id))
        .collect();
    assert_eq!(
        delivered,
        [(Some("goal:5"), Some(goal_id)), (Some("session:10"), None)]
    );
    assert!(!restarted.schedule_goal_timer(&request)?);
    assert_eq!(restarted.fire_due_timers(15, 10)?, 1);
    Ok(())
}

#[test]
fn a_goal_owner_without_session_access_cannot_schedule_a_timer() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(b"start"), 1)?;
    let other = Submission {
        actor: "other-requester",
        ..submission(b"second goal")
    };
    let goal_id = store.submit(&other, 2)?.goal_id;
    assert!(matches!(
        store.schedule_goal_timer(&GoalTimer {
            goal_id,
            actor: other.actor,
            id: "reminder",
            first_due_ms: 10,
            interval_ms: 5,
            payload: b"reminder",
        }),
        Err(Error::GoalUnavailable)
    ));
    assert_eq!(store.fire_due_timers(10, 10)?, 0);
    Ok(())
}

#[test]
fn a_newer_schema_is_rejected_without_modifying_it() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let direct = rusqlite::Connection::open(&path)?;
    direct.pragma_update(None, "user_version", 100)?;
    assert!(matches!(Store::open(&path), Err(Error::SchemaVersion(100))));
    let version = direct.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
    assert_eq!(version, 100);
    Ok(())
}

#[test]
fn finishing_a_run_preserves_a_wake_up_for_unimported_input() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut worker = Store::open(&path)?;
    worker.submit(&submission(b"start"), 10)?;
    worker.activate("fixture-session", 10)?;
    let first = worker.claim_next(11, 20)?.ok_or("missing initial run")?;
    assert_eq!(worker.import_inbox(&first, 12)?, 1);

    message("late", b"more work", 13, &path)?;
    let mut scheduler = Store::open(&path)?;
    assert!(scheduler.activate("fixture-session", 13)?);
    worker.finish_run(&first, RunOutcome::Succeeded, 14)?;

    let next = scheduler.claim_next(15, 20)?.ok_or("lost activation")?;
    assert_eq!(scheduler.import_inbox(&next, 16)?, 1);
    assert_eq!(
        scheduler.events("fixture-session", 4)?[0]
            .message_id
            .as_deref(),
        Some("late")
    );
    Ok(())
}

#[test]
fn an_open_reader_does_not_block_a_writer() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.sqlite");
    drop(Store::open(&path)?);
    let mut reader = rusqlite::Connection::open(&path)?;
    let snapshot = reader.transaction()?;
    let goals: i64 = snapshot.query_row("SELECT count(*) FROM goals", [], |row| row.get(0))?;
    assert_eq!(goals, 0);
    let started = std::time::Instant::now();
    Store::open(&path)?.submit(&submission(b"while-reading"), 1)?;
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    snapshot.commit()?;
    Ok(())
}

#[test]
fn a_successful_run_does_not_release_followups_while_a_goal_remains_active() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("goal.sqlite3"))?;
    let admitted = store.submit(&submission(b"Task with independent checks"), 1)?;
    store.activate("fixture-session", 1)?;
    let lease = store.claim_next(2, 1_000)?.ok_or("No run")?;
    store.import_inbox(&lease, 3)?;
    let followup = Message {
        session: "fixture-session",
        actor: "reviewer",
        id: "later",
        payload: b"Independent task",
    };
    store.enqueue_owned_after_current(&followup, 4)?;
    assert!(!store.user_message_pending("fixture-session")?);
    store.finish_run(&lease, RunOutcome::Succeeded, 5)?;
    assert!(store.goal(admitted.goal_id)?.is_some());
    assert!(store.queued_messages("fixture-session", "reviewer", 32)?[0].deferred);
    assert!(!store.activate("fixture-session", 6)?);
    Ok(())
}

#[test]
fn foreground_work_has_priority_over_automatic_learning() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.open_session("workspace", "owner")?;
    assert!(!store.foreground_work_pending(10)?);
    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "task",
            payload: b"work",
        },
        20,
    )?;
    store.activate("workspace", 20)?;
    assert!(!store.foreground_work_pending(10)?);
    assert!(store.foreground_work_pending(20)?);
    let lease = store.claim_next(20, 100)?.ok_or("missing lease")?;
    assert!(store.foreground_work_pending(21)?);
    store.import_inbox(&lease, 21)?;
    store.finish_run(&lease, RunOutcome::Succeeded, 22)?;
    assert!(!store.foreground_work_pending(22)?);
    Ok(())
}

#[test]
fn snapshots_share_immutable_bytes_and_replay_through_sql_and_store() -> TestResult {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir()?;
    let path = root.path().join("history.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(b"start"), 1)?;
    store.activate("fixture-session", 1)?;
    let lease = store.claim_next(2, 1_000)?.ok_or("claim")?;
    store.import_inbox(&lease, 3)?;
    let mut originals = Vec::new();
    let mut records = Vec::new();
    for sequence in 1..=16 {
        records.push(serde_json::json!({"sequence":sequence, "text":format!("record {sequence} {}","é\n".repeat(2_000))}));
        let bytes = serde_json::to_vec(&serde_json::json!({"messages":records,"tools":[]}))?;
        let seq = store.append_model_event(&lease, ModelEventKind::Input, &bytes, 4)?;
        originals.push((seq, bytes));
    }
    let checkpoint = serde_json::to_vec(&serde_json::json!({"messages":records,"through":16,
        "summary_response":{"usage":{"input_tokens":123,"output_tokens":4}}}))?;
    store.save_context_checkpoint(&lease, &checkpoint, 5)?;
    drop(store);
    let reopened = Store::open_read_only(&path)?;
    let direct = rusqlite::Connection::open(&path)?;
    let mut logical = 0;
    for (seq, bytes) in &originals {
        let digest = format!("sha256:{:x}", Sha256::digest(bytes));
        assert_eq!(&reopened.event_payload("fixture-session", *seq)?, bytes);
        assert_eq!(&reopened.payload(&digest)?, bytes);
        let raw: Vec<u8> = direct.query_row(
            "SELECT bytes FROM payloads WHERE digest=?1",
            [digest],
            |row| row.get(0),
        )?;
        assert_eq!(&raw, bytes);
        logical += bytes.len();
    }
    assert_eq!(
        reopened.context_checkpoint("fixture-session")?,
        Some(checkpoint)
    );
    assert_eq!(
        reopened.conversation_usage("fixture-session")?.input_tokens,
        123
    );
    let stored: i64 = direct.query_row(
        "SELECT sum(length(bytes)) + (SELECT sum(length(bytes)) FROM snapshot_chunks) FROM payload_records",
        [], |row| row.get(0),
    )?;
    assert!(
        usize::try_from(stored)? < logical / 2,
        "stored {stored} of {logical} bytes"
    );
    for statement in [
        "UPDATE snapshot_chunks SET bytes=x'00'",
        "DELETE FROM snapshot_chunks",
        "INSERT OR REPLACE INTO snapshot_chunks SELECT id, digest, x'00' FROM snapshot_chunks",
        "UPDATE payload_records SET chunked=0",
        "INSERT OR REPLACE INTO payload_records SELECT digest,bytes,0 FROM payload_records WHERE chunked=1"
    ] {
        assert!(direct.execute(statement, []).is_err(), "{statement}");
    }
    Ok(())
}

#[test]
fn conversation_deletion_preserves_shared_payloads_and_protected_history() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("conversations.db");
    let mut store = Store::open(&path)?;
    let db = rusqlite::Connection::open(&path)?;
    db.pragma_update(None, "foreign_keys", true)?;
    let delete = |session: &str, owner: &str| {
        db.execute(
            "INSERT INTO conversation_deletion(session_id,owner) VALUES(?1,?2)",
            [session, owner],
        )
    };
    for session in ["first", "second"] {
        store.open_session(session, "owner")?;
        let message = Message {
            session,
            id: "shared",
            actor: "owner",
            payload: b"same prompt",
        };
        if session == "first" {
            let images = ["data:image/png;base64,AAAA".to_owned()];
            store.enqueue_owned_with_images(&message, 1, false, &images)?;
        } else {
            store.enqueue_owned(&message, 1)?;
        }
        store.activate(session, 2)?;
        let lease = store.claim_next(3, 1000)?.ok_or("missing lease")?;
        store.import_inbox(&lease, 4)?;
        assert!(delete(session, "owner").is_err());
        let reply = format!("reply for {session}");
        store.append_model_event(&lease, ModelEventKind::Output, reply.as_bytes(), 5)?;
        store.finish_run(&lease, RunOutcome::Succeeded, 6)?;
    }
    let goal = store.submit(&submission(b"retain this goal"), 10)?;
    assert!(delete("fixture-session", "reviewer").is_err());
    assert!(delete("first", "other").is_err());
    let retained = store.events("second", 0)?;
    delete("first", "owner")?;
    assert_eq!(store.session_owner("first")?, None);
    assert_eq!(store.events("second", 0)?.len(), retained.len());
    for event in retained {
        store.payload(&event.payload_digest)?;
    }
    assert!(store.goal(goal.goal_id)?.is_some());
    let remaining: i64 = db.query_row(
        "SELECT (SELECT count(*) FROM message_images)
            + (SELECT count(*) FROM events WHERE session_id='first')
            + (SELECT count(*) FROM inbox WHERE session_id='first')
            + (SELECT count(*) FROM payloads WHERE instr(bytes, 'reply for first') OR instr(bytes,'data:image/png'))
            + (SELECT count(*) FROM conversation_deletion)
            + (SELECT count(*) FROM deletion_payloads)
            + (SELECT count(*) FROM deletion_chunks)
            + (SELECT count(*) FROM pragma_foreign_key_check)",
        [], |row| row.get(0))?;
    assert_eq!(remaining, 0);
    assert!(db.execute("DELETE FROM events", []).is_err());
    assert!(db.execute("DELETE FROM payload_records", []).is_err());
    Ok(())
}

#[test]
fn conversation_deletion_collects_only_unshared_snapshot_chunks() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("snapshots.db");
    let mut store = Store::open(&path)?;
    let db = rusqlite::Connection::open(&path)?;
    db.pragma_update(None, "foreign_keys", true)?;
    let mut retained = None;
    for session in ["first", "second"] {
        store.open_session(session, "owner")?;
        store.enqueue_owned(
            &Message {
                session,
                actor: "owner",
                id: "test",
                payload: b"test",
            },
            1,
        )?;
        store.activate(session, 2)?;
        let lease = store.claim_next(3, 1000)?.ok_or("missing lease")?;
        store.import_inbox(&lease, 4)?;
        let bytes = serde_json::to_vec(&serde_json::json!({"messages":[
            {"text":"shared".repeat(6000)}, {"text":session.repeat(6000)}
        ],"tools":[]}))?;
        let seq = store.append_model_event(&lease, ModelEventKind::Input, &bytes, 5)?;
        retained = Some((seq, bytes));
        store.finish_run(&lease, RunOutcome::Succeeded, 6)?;
    }
    let chunks = || {
        db.query_row("SELECT count(*) FROM snapshot_chunks", [], |row| {
            row.get::<_, i64>(0)
        })
    };
    let before = chunks()?;
    let delete = |session: &str| {
        db.execute(
            "INSERT INTO conversation_deletion VALUES(?1,'owner')",
            [session],
        )
    };
    delete("first")?;
    let (seq, bytes) = retained.ok_or("no snapshots")?;
    assert_eq!(store.event_payload("second", seq)?, bytes);
    assert!(chunks()? > 0 && chunks()? < before);
    delete("second")?;
    assert_eq!(chunks()?, 0);
    Ok(())
}
