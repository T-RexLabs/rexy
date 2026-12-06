//! Checks upgrade of an existing database with consumed inbox records.

use harness_store::{ActivationReason, ActivationStatus, Store};
use rusqlite::Connection;

#[test]
fn upgrade_v1_preserves_the_event_log_and_delivery_positions(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = Connection::open(&path)?;
    previous.pragma_update(None, "foreign_keys", true)?;
    previous.execute_batch(include_str!("../migrations/001_sessions.sql"))?;
    previous.execute_batch(
        "PRAGMA user_version = 1;
         INSERT INTO sessions VALUES ('s');
         INSERT INTO sessions VALUES ('pending-s');
         INSERT INTO activations VALUES ('pending-s', 40);
         INSERT INTO payloads VALUES ('digest', x'74657374');
         INSERT INTO runs VALUES (1, 's', 'token', 10, 20, 15, 'succeeded');
         INSERT INTO inbox VALUES (1, 's', 'message', 'msg-1', 'owner', 'digest', 11, NULL);
         INSERT INTO events VALUES ('s', 1, 1, 1, 'message', 'owner', 'msg-1', 1, 12, 'digest');
         INSERT INTO timers VALUES ('s', 'legacy', 15, 25, 10, 'digest');
         UPDATE inbox SET consumed_sequence = 1;",
    )?;
    drop(previous);

    let mut upgraded = Store::open(&path)?;
    assert_eq!(upgraded.reconcile(25)?, 0);
    let pending = upgraded.activations("pending-s")?;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].reason, ActivationReason::Legacy);
    assert_eq!(pending[0].status, ActivationStatus::Pending);
    assert_eq!(pending[0].ready_at_ms, 40);
    let history = upgraded.events("s", 0)?;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].sequence, 1);
    assert_eq!(history[0].message_id.as_deref(), Some("msg-1"));
    assert_eq!(upgraded.payload(&history[0].payload_digest)?, b"test");
    assert_eq!(upgraded.fire_due_timers(24, 10)?, 0);
    assert_eq!(upgraded.fire_due_timers(25, 10)?, 1);
    let lease = upgraded
        .claim_next(25, 10)?
        .ok_or("missing timer activation")?;
    assert_eq!(upgraded.import_inbox(&lease, 26)?, 1);
    let timer = upgraded.events("s", 1)?;
    assert_eq!(timer[0].kind, harness_store::EventKind::RunStarted);
    assert_eq!(timer[1].message_id.as_deref(), Some("legacy:25"));
    assert_eq!(timer[1].goal_id, None);
    assert_eq!(
        upgraded.activations("s")?[0].reason,
        ActivationReason::Timer
    );
    assert!(upgraded.claim_next(39, 10)?.is_none());
    let pending_run = upgraded
        .claim_next(40, 10)?
        .ok_or("missing migrated activation")?;
    let claimed = upgraded.activations("pending-s")?;
    assert_eq!(claimed[0].id, pending[0].id);
    assert_eq!(claimed[0].status, ActivationStatus::Claimed);
    assert_eq!(claimed[0].run_id, Some(pending_run.run_id()));

    let direct = Connection::open(&path)?;
    let version = direct.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
    assert_eq!(version, 35);
    let runs = upgraded.run_timings("s")?;
    assert_eq!(runs[0].ready_at_ms, None);
    assert_eq!(runs[1].ready_at_ms, Some(25));
    assert!(direct.execute("DELETE FROM events", []).is_err());
    Ok(())
}

#[test]
fn upgrades_existing_tags_when_the_previous_build_recorded_version_16(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let mut previous = Store::open(&path)?;
    previous.open_session("session", "owner")?;
    assert!(previous.set_session_tag("owner", "session", "review", true)?);
    drop(previous);
    let metadata = Connection::open(&path)?;
    metadata.execute_batch(
        "DROP TABLE model_routes;
         DROP TABLE verification_executions;
         DROP VIEW context_deliveries;
         DROP VIEW wakeable_inbox;
         DROP TABLE deferred_messages;
         DROP TABLE related_findings;
         DELETE FROM event_kinds WHERE name = 'related_finding';
         DROP INDEX session_context_checkpoints;
         DELETE FROM event_kinds WHERE name IN ('context_compacted', 'context_overflow');
         DROP INDEX suppressed_model_outputs;
         ALTER TABLE model_turns DROP COLUMN suppressed;
         DROP VIEW deliverable_inbox;
         DROP TABLE message_revisions;
         DROP TABLE conversation_prefix;
         DROP TABLE conversation_forks;
         DROP INDEX model_turns_by_response;
         ALTER TABLE model_turns DROP COLUMN response_duration_ms;
         DROP INDEX memory_capture_once;
         DELETE FROM event_kinds WHERE name = 'memory_captured';
         DROP TABLE session_titles;
         DROP TABLE session_connections;
         DROP TABLE session_models;
         DELETE FROM event_kinds WHERE name = 'model_replaced';
         PRAGMA user_version = 16;",
    )?;
    drop(metadata);

    let upgraded = Store::open(&path)?;
    assert_eq!(upgraded.schema_version()?, 35);
    assert_eq!(upgraded.session_tags("owner")?["session"], ["review"]);
    assert!(upgraded.session_tags("another-owner")?.is_empty());
    Ok(())
}

#[test]
fn a_broken_foreign_key_rolls_back_the_upgrade() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = Connection::open(&path)?;
    previous.pragma_update(None, "foreign_keys", false)?;
    previous.execute_batch(include_str!("../migrations/001_sessions.sql"))?;
    previous.execute_batch(
        "PRAGMA user_version = 1;
         INSERT INTO activations VALUES ('missing-session', 10);",
    )?;
    drop(previous);

    assert!(matches!(
        Store::open(&path),
        Err(harness_store::Error::MigrationIntegrity(table)) if table == "activations"
    ));
    let unchanged = Connection::open(&path)?;
    let version = unchanged.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
    let added_table = unchanged.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'actions')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    assert_eq!(version, 1);
    assert!(!added_table);
    Ok(())
}

#[test]
fn schema_two_actions_survive_without_granting_new_tool_access(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = Connection::open(&path)?;
    previous.pragma_update(None, "foreign_keys", false)?;
    previous.execute_batch(include_str!("../migrations/001_sessions.sql"))?;
    previous.execute_batch(include_str!("../migrations/002_actions.sql"))?;
    previous.execute_batch(
        "PRAGMA user_version = 2;
         INSERT INTO sessions VALUES ('s');
         INSERT INTO payloads VALUES ('digest', x'74657374');
         INSERT INTO requests VALUES (1, 's', 'owner', 'fixture', 'key', 'digest', 10);
         INSERT INTO goals VALUES (1, 1, 'case', 'checked', 'revision', 'active', NULL);
         INSERT INTO runs VALUES (1, 's', 'token', 10, 20, 15, 'succeeded');
         INSERT INTO actions VALUES ('past', 's', 1, 1, 'owner', 'case.notify', '1', 'digest', 'succeeded', 'digest');",
    )?;
    drop(previous);

    let upgraded = Store::open(&path)?;
    assert!(upgraded.goal_tools(1)?.is_empty());
    assert_eq!(upgraded.session_owner("s")?.as_deref(), Some("owner"));
    let past = upgraded.action("past")?.ok_or("missing action")?;
    assert_eq!(past.state, harness_store::ActionState::Succeeded);
    assert_eq!(past.tool_version, "1");
    assert!(upgraded.latest_model_turn("s")?.is_none());
    Ok(())
}

#[test]
fn schema_three_pending_model_turn_survives_verification_upgrade(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = Connection::open(&path)?;
    previous.pragma_update(None, "foreign_keys", false)?;
    previous.execute_batch(include_str!("../migrations/001_sessions.sql"))?;
    previous.execute_batch(include_str!("../migrations/002_actions.sql"))?;
    previous.execute_batch(include_str!("../migrations/003_worker.sql"))?;
    previous.execute_batch(
        "PRAGMA user_version = 3;
         INSERT INTO sessions VALUES ('s');
         INSERT INTO payloads VALUES ('digest', x'74657374');
         INSERT INTO runs VALUES (1, 's', 'token', 10, 20, NULL, 'leased');
         INSERT INTO events (session_id, sequence, schema_version, run_id, kind, at_ms, payload_digest)
             VALUES ('s', 1, 1, 1, 'model_input', 11, 'digest');
         INSERT INTO model_turns (session_id, input_sequence, source_through) VALUES ('s', 1, 0);",
    )?;
    drop(previous);

    let read_only = Store::open_read_only(&path)?;
    assert!(read_only.verification_executions(1)?.is_empty());
    assert_eq!(read_only.schema_version()?, 3);
    drop(read_only);

    let mut upgraded = Store::open(&path)?;
    let pending = upgraded
        .latest_model_turn("s")?
        .ok_or("missing pending turn")?;
    assert_eq!(pending.input_sequence, 1);
    assert!(pending.output_sequence.is_none());
    assert_eq!(
        upgraded.event_payload("s", pending.input_sequence)?,
        b"test"
    );
    assert!(upgraded.verification(1)?.is_none());
    assert_eq!(upgraded.reconcile(20)?, 1);
    let later = upgraded
        .claim_next(21, 20)?
        .ok_or("missing replacement claim")?;
    let history = upgraded.events("s", 0)?;
    assert_eq!(history[0].sequence, 1);
    assert_eq!(history[0].kind, harness_store::EventKind::ModelInput);
    assert_eq!(history[1].kind, harness_store::EventKind::RunEnded);
    assert_eq!(history[1].run_id, 1);
    assert_eq!(history[2].kind, harness_store::EventKind::RunStarted);
    assert_eq!(history[2].run_id, later.run_id());
    Ok(())
}

#[test]
fn legacy_certificate_remains_the_first_attempt_before_and_after_migration(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = Connection::open(&path)?;
    previous.pragma_update(None, "foreign_keys", false)?;
    for migration in [
        include_str!("../migrations/001_sessions.sql"),
        include_str!("../migrations/002_actions.sql"),
        include_str!("../migrations/003_worker.sql"),
        include_str!("../migrations/004_verification.sql"),
    ] {
        previous.execute_batch(migration)?;
    }
    let certificate = serde_json::json!({"schema": 1, "goal_id": 1, "contract_digest": "approved",
        "evidence_digest": "evidence", "verifier_digest": "verifier", "verdict": "fail",
        "checks": [], "diagnostic": null});
    previous.execute(
        "INSERT INTO payloads VALUES ('certificate', ?1)",
        [serde_json::to_vec(&certificate)?],
    )?;
    previous.execute_batch(
        "PRAGMA user_version = 4;
         INSERT INTO sessions (id) VALUES ('case');
         INSERT INTO payloads VALUES ('request', x'74657374'), ('evidence', x'74657374');
         INSERT INTO requests VALUES (1, 'case', 'owner', 'fixture', 'start', 'request', 10);
         INSERT INTO goals VALUES (1, 1, 'case', 'fixture', 'approved', 'failed', NULL);
         INSERT INTO evidence VALUES (1, 'evidence', 21);
         INSERT INTO verifications VALUES (1, 1, 'evidence', 'approved', 'verifier', 'fail', 'certificate', 22);",
    )?;
    drop(previous);
    let inspect_legacy = |version: i64| -> Result<_, Box<dyn std::error::Error>> {
        let read_only = Store::open_read_only(&path)?;
        let records = read_only.verification_executions(1)?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].verification_id, 1);
        assert_eq!(records[0].session, "case");
        assert_eq!(records[0].attempt, 1);
        assert_eq!(records[0].certificate_digest, "certificate");
        assert_eq!(records[0].recorded_at_ms, 22);
        assert_eq!(serde_json::to_value(&records[0].certificate)?, certificate);
        assert_eq!(
            records[0].execution,
            harness_store::verification::ExecutionStatus::Historical
        );
        assert!(read_only.verification_executions(2)?.is_empty());
        assert_eq!(read_only.schema_version()?, version);
        Ok(records)
    };
    let schema_four_records = inspect_legacy(4)?;
    let previous = Connection::open(&path)?;
    previous.execute_batch(include_str!("../migrations/005_conversations.sql"))?;
    previous.pragma_update(None, "user_version", 5)?;
    drop(previous);
    let schema_five_records = inspect_legacy(5)?;
    assert_eq!(schema_four_records, schema_five_records);

    let mut store = Store::open(&path)?;
    let (goal, attempts) = store.inspect_goal(1)?.ok_or("missing goal")?;
    assert_eq!(goal.attempt, 1);
    assert_eq!(attempts[0].status, harness_store::AttemptStatus::Rejected);
    assert_eq!(attempts[0].started_at_ms, 10);
    assert_eq!(
        serde_json::to_value(&attempts[0].verification)?,
        certificate
    );
    let records = store.verification_executions(1)?;
    assert_eq!(records, schema_five_records);
    assert_eq!(
        records[0].certificate,
        attempts[0]
            .verification
            .clone()
            .ok_or("missing certificate")?
    );
    let limit = std::num::NonZeroU16::MIN;
    let prior_outcomes = store.pending_notifications("owner", limit)?;
    assert_eq!(prior_outcomes.len(), 1);
    let outcome = &prior_outcomes[0];
    assert_eq!(outcome.attempt, 1);
    assert_eq!(outcome.status, harness_store::GoalStatus::Failed);
    assert_eq!(outcome.certificate_digest.as_deref(), Some("certificate"));
    assert_eq!(outcome.recorded_at_ms, 22);
    store.retry_goal(
        &harness_store::Retry {
            goal_id: 1,
            actor: "owner",
            key: "retry",
            reason: "Check corrected source data.",
            confirmed_uncertain_effects: false,
        },
        23,
    )?;
    assert!(store.verification(1)?.is_none());
    assert_eq!(
        serde_json::to_value(&store.attempts(1)?[0].verification)?,
        certificate
    );
    assert_eq!(store.pending_notifications("owner", limit)?, prior_outcomes);
    Ok(())
}

#[test]
fn schema_eight_outcomes_are_recovered_without_inventing_run_boundaries(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = Connection::open(&path)?;
    previous.pragma_update(None, "foreign_keys", false)?;
    for migration in [
        include_str!("../migrations/001_sessions.sql"),
        include_str!("../migrations/002_actions.sql"),
        include_str!("../migrations/003_worker.sql"),
        include_str!("../migrations/004_verification.sql"),
        include_str!("../migrations/005_conversations.sql"),
        include_str!("../migrations/006_attempts.sql"),
        include_str!("../migrations/007_child_results.sql"),
        include_str!("../migrations/008_goal_timers.sql"),
    ] {
        previous.execute_batch(migration)?;
    }
    previous.execute_batch(
        "PRAGMA user_version = 8;
         INSERT INTO sessions VALUES ('s', 'owner');
         INSERT INTO payloads VALUES ('data', x'616263');
         INSERT INTO requests VALUES
            (1, 's', 'owner', 'fixture', 'first', 'data', 10),
            (2, 's', 'owner', 'fixture', 'second', 'data', 10);
         INSERT INTO goals VALUES
            (1, 1, 'case', 'rule', 'approved', 'needs_review', NULL, 1),
            (2, 2, 'case', 'rule', 'approved', 'cancelled', 11, 1);
         INSERT INTO runs VALUES (1, 's', 'token', 10, 21, 14, 'succeeded');
         INSERT INTO actions VALUES ('effect', 's', 1, 1, 'owner', 'case.notify', '1',
                                     'data', 'unknown', 'data', 1);
         INSERT INTO events (session_id, sequence, schema_version, run_id, kind, at_ms,
                             payload_digest, goal_id, action_id) VALUES
            ('s', 1, 1, 1, 'tool_result', 12, 'data', 1, 'effect'),
            ('s', 2, 1, 1, 'goal_cancelled', 13, 'data', 2, NULL);",
    )?;
    drop(previous);

    let upgraded = Store::open(&path)?;
    let limit = std::num::NonZeroU16::new(2).ok_or("invalid limit")?;
    let outbox = upgraded.pending_notifications("owner", limit)?;
    assert_eq!(outbox.len(), 2);
    assert_eq!(outbox[0].status, harness_store::GoalStatus::NeedsReview);
    assert_eq!(outbox[0].uncertain_action_id.as_deref(), Some("effect"));
    assert_eq!(outbox[1].status, harness_store::GoalStatus::Cancelled);
    let events = upgraded.events("s", 0)?;
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, harness_store::EventKind::ToolResult);
    assert_eq!(events[1].kind, harness_store::EventKind::GoalCancelled);
    Ok(())
}

#[test]
fn schema_thirty_pending_prompts_remain_immediately_deliverable(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("previous.db");
    let mut store = Store::open(&path)?;
    store.open_session("session", "owner")?;
    store.enqueue_owned(
        &harness_store::Message {
            session: "session",
            actor: "owner",
            id: "old",
            payload: b"Existing prompt",
        },
        1,
    )?;
    drop(store);
    let previous = Connection::open(&path)?;
    previous.execute_batch("DROP TABLE model_routes;
        DROP VIEW wakeable_inbox;
        DROP TABLE deferred_messages;
        DROP TABLE session_connections;
        CREATE VIEW wakeable_inbox AS
        SELECT i.* FROM deliverable_inbox i
        WHERE NOT EXISTS (SELECT 1 FROM related_findings f WHERE f.inbox_ordinal=i.ordinal AND f.wakes=0);
        PRAGMA user_version=30;")?;
    drop(previous);
    let mut store = Store::open(&path)?;
    assert_eq!(store.schema_version()?, 35);
    assert!(!store.queued_messages("session", "owner", 32)?[0].deferred);
    assert!(store.user_message_pending("session")?);
    store.activate("session", 2)?;
    let lease = store.claim_next(2, 1_000)?.ok_or("Missing activation")?;
    assert_eq!(store.import_inbox(&lease, 3)?, 1);
    Ok(())
}

#[test]
fn schema_thirty_one_preserves_existing_provider_model_choices(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("previous.db");
    let mut store = Store::open(&path)?;
    store.open_session("session", "owner")?;
    store.select_session_model("session", "owner", "original-provider", "chosen-model")?;
    drop(store);

    let previous = Connection::open(&path)?;
    previous.execute_batch(
        "DROP TABLE model_routes; DROP TABLE session_connections; PRAGMA user_version=31;",
    )?;
    drop(previous);

    let mut upgraded = Store::open(&path)?;
    assert_eq!(
        upgraded
            .session_model("session", "original-provider")?
            .as_deref(),
        Some("chosen-model")
    );
    assert_eq!(upgraded.session_connection("session")?, None);
    upgraded.select_session_model("session", "owner", "new-provider", "new-model")?;
    drop(upgraded);

    let reopened = Store::open(&path)?;
    assert_eq!(
        reopened.session_connection("session")?.as_deref(),
        Some("new-provider")
    );
    assert_eq!(
        reopened
            .session_model("session", "original-provider")?
            .as_deref(),
        Some("chosen-model")
    );
    Ok(())
}
