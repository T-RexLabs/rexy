//! Checks upgrade of an existing database with consumed inbox records.

use harness_store::{ActivationReason, ActivationStatus, Store};
use rusqlite::Connection;

/// Build the historical schema itself rather than partially undoing the current one.
fn previous_schema(
    path: &std::path::Path,
    version: u32,
) -> Result<Connection, Box<dyn std::error::Error>> {
    let connection = Connection::open(path)?;
    connection.pragma_update(None, "foreign_keys", false)?;
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut files = std::fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    files.sort_by_key(std::fs::DirEntry::file_name);
    for file in files {
        let name = file.file_name();
        let Some((number, _)) = name.to_str().and_then(|name| name.split_once('_')) else {
            continue;
        };
        if number.parse::<u32>()? <= version {
            connection.execute_batch(&std::fs::read_to_string(file.path())?)?;
        }
    }
    connection.pragma_update(None, "user_version", version)?;
    connection.execute(
        "INSERT INTO sessions(id, owner) VALUES ('session','owner')",
        [],
    )?;
    Ok(connection)
}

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
    assert_eq!(version, 49);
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
    let metadata = previous_schema(&path, 16)?;
    metadata.execute_batch(include_str!("../migrations/017_session_tags.sql"))?;
    metadata.execute("INSERT INTO session_tags VALUES ('session','review')", [])?;
    drop(metadata);

    let upgraded = Store::open(&path)?;
    assert_eq!(upgraded.schema_version()?, 49);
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
    let previous = previous_schema(&path, 30)?;
    previous.execute_batch(
        "INSERT INTO payloads VALUES ('prompt', CAST('Existing prompt' AS BLOB));
        INSERT INTO inbox(session_id,kind,message_id,actor,payload_digest,arrived_at_ms)
        VALUES ('session','message','old','owner','prompt',1);",
    )?;
    drop(previous);
    let mut store = Store::open(&path)?;
    assert_eq!(store.schema_version()?, 49);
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
    let previous = previous_schema(&path, 31)?;
    previous.execute(
        "INSERT INTO session_models(session_id,provider,model) VALUES ('session','original-provider','chosen-model')",
        [],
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

#[test]
fn schema_36_preserves_existing_command_actions_without_a_program_parent(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = previous_schema(&path, 36)?;
    previous.execute_batch(
        "INSERT INTO payloads VALUES ('digest', x'7b7d');
         INSERT INTO runs(id,session_id,token,started_at_ms,expires_at_ms,ended_at_ms,status)
         VALUES (1,'session','token',10,20,15,'succeeded');
         INSERT INTO operator_commands VALUES(1,'session','msg',x'7b7d');
         INSERT INTO actions(id,session_id,operator_command,dispatched_run_id,actor,tool,tool_version,input_digest,state,result_digest)
         VALUES('past','session',1,1,'owner','workspace.command','1','digest','succeeded','digest');"
    )?;
    drop(previous);
    let store = Store::open(&path)?;
    assert_eq!(
        store.turn_action("past")?.ok_or("lost command")?.tool,
        "workspace.command"
    );
    let parent: Option<String> = Connection::open(path)?.query_row(
        "SELECT program_parent FROM actions WHERE id='past'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(parent, None);
    Ok(())
}

#[test]
fn schema_37_inline_snapshots_remain_readable_and_reusable(
) -> Result<(), Box<dyn std::error::Error>> {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir()?;
    let path = root.path().join("previous.db");
    let previous = previous_schema(&path, 37)?;
    let bytes = serde_json::to_vec(&serde_json::json!({
        "messages":[{"sequence":1,"text":"a".repeat(20_000)}],"tools":[]
    }))?;
    let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    previous.execute(
        "INSERT INTO payloads VALUES (?1,?2)",
        rusqlite::params![digest, bytes],
    )?;
    drop(previous);
    let mut store = Store::open(&path)?;
    assert_eq!(store.payload(&digest)?, bytes);
    store.enqueue_owned(
        &harness_store::Message {
            session: "session",
            actor: "owner",
            id: "start",
            payload: b"resume",
        },
        1,
    )?;
    store.activate("session", 1)?;
    let lease = store.claim_next(2, 1_000)?.ok_or("claim")?;
    store.import_inbox(&lease, 3)?;
    let seq = store.begin_model_turn(&lease, 2, &bytes, 4)?;
    assert_eq!(store.event_payload("session", seq)?, bytes);
    let db = Connection::open(path)?;
    let chunks: i64 = db.query_row("SELECT count(*) FROM snapshot_chunks", [], |row| row.get(0))?;
    assert_eq!(chunks, 0);
    Ok(())
}

#[test]
fn both_schema_40_layouts_resume_owner_delivery() -> Result<(), Box<dyn std::error::Error>> {
    for legacy in [true, false] {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("store.sqlite3");
        let previous = previous_schema(&path, 40)?;
        previous.execute_batch(
            "INSERT INTO payload_records (digest,bytes) VALUES ('data',x'616263');
             INSERT INTO requests VALUES (1,'session','owner','fixture','key','data',10);
             INSERT INTO goals (id,request_id,kind,contract_id,contract_digest,status)
                VALUES (1,1,'case','check','pinned','active');",
        )?;
        if legacy {
            previous.execute_batch("ALTER TABLE goals DROP COLUMN owner_source")?;
        } else {
            previous.execute("UPDATE goals SET owner_source=7 WHERE id=1", [])?;
        }
        drop(previous);

        for _ in 0..2 {
            let store = Store::open(&path)?;
            assert_eq!(store.model_delivery_owner_source("session", 0, 1)?, None);
            assert_eq!(store.schema_version()?, 49);
        }

        let direct = Connection::open(&path)?;
        let saved = direct.query_row(
            "SELECT contract_digest, owner_source FROM goals WHERE id=1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?)),
        )?;
        assert_eq!(saved, ("pinned".into(), (!legacy).then_some(7)));
    }
    Ok(())
}

#[test]
fn schema_41_adds_no_wait_to_an_existing_turn() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = previous_schema(&path, 41)?;
    previous.execute_batch(
        "INSERT INTO payload_records (digest,bytes) VALUES ('input',x'7b7d');
         INSERT INTO runs(id,session_id,token,started_at_ms,expires_at_ms,ended_at_ms,status)
         VALUES (1,'session','token',1,20,15,'suspended');
         INSERT INTO events(session_id,sequence,schema_version,run_id,kind,payload_digest,at_ms)
         VALUES ('session',1,1,1,'model_input','input',2);
         INSERT INTO model_turns(session_id,input_sequence,source_through)
         VALUES ('session',1,0);",
    )?;
    drop(previous);

    let upgraded = Store::open(&path)?;
    assert_eq!(upgraded.schema_version()?, 49);
    let turn = upgraded.latest_model_turn("session")?.ok_or("lost turn")?;
    assert_eq!(turn.input_sequence, 1);
    assert_eq!(turn.output_sequence, None);
    assert_eq!(upgraded.event_payload("session", 1)?, b"{}");
    let db = Connection::open(path)?;
    let waits: i64 = db.query_row("SELECT count(*) FROM child_waits", [], |row| row.get(0))?;
    assert_eq!(waits, 0);
    Ok(())
}

#[test]
fn schema_47_keeps_the_wait_target_and_original_deadline() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = previous_schema(&path, 47)?;
    previous.execute_batch(
        "INSERT INTO sessions(id, owner) VALUES ('child','owner');
         INSERT INTO payload_records (digest,bytes) VALUES ('input',x'7b7d');
         INSERT INTO runs(id,session_id,token,started_at_ms,expires_at_ms,ended_at_ms,status)
         VALUES (1,'session','token',1,20,15,'suspended');
         INSERT INTO events(session_id,sequence,schema_version,run_id,kind,payload_digest,at_ms)
         VALUES ('session',1,1,1,'model_input','input',2);
         INSERT INTO model_turns(session_id,input_sequence,source_through) VALUES ('session',1,0);
         INSERT INTO requests VALUES (1,'session','owner','fixture','root','input',1),
                                     (2,'child','owner','fixture','task','input',2);
         INSERT INTO goals (id,request_id,kind,contract_id,contract_digest,status) VALUES
               (1,1,'case','check','pinned','active'), (2,2,'case','check','pinned','active');
         INSERT INTO child_sessions VALUES ('child',2,1,1);
         INSERT INTO child_waits VALUES ('session',1,2,1,30005);",
    )?;
    drop(previous);

    let upgraded = Store::open(&path)?;
    assert_eq!(upgraded.schema_version()?, 49);
    let db = Connection::open(path)?;
    let deadline: i64 = db.query_row(
        "SELECT deadline_ms FROM child_waits WHERE session_id='session' AND input_sequence=1
           AND child_goal=2 AND child_attempt=1",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(deadline, 30_005);
    Ok(())
}

#[test]
fn session_indexes_preserve_recovery_and_activity_across_upgrade(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = previous_schema(&path, 45)?;
    previous.execute_batch(
        r#"INSERT INTO payload_records(digest,bytes) VALUES
               ('prompt', x'6869'), ('input', x'7b7d'),
               ('reply', CAST('{"content":{"finish":"waiting","text":"ok"}}' AS BLOB));
           INSERT INTO runs(id,session_id,token,started_at_ms,expires_at_ms,ended_at_ms,status)
               VALUES (1,'session','token',1,100,90,'succeeded');
           INSERT INTO events(session_id,sequence,schema_version,run_id,kind,at_ms,payload_digest)
               VALUES ('session',1,1,1,'run_started',1,'input'),
                      ('session',2,1,1,'message',2,'prompt'),
                      ('session',3,1,1,'model_input',3,'input'),
                      ('session',4,1,1,'model_output',80,'reply'),
                      ('session',5,1,1,'message',5,'prompt'),
                      ('session',6,1,1,'model_input',6,'input'),
                      ('session',7,1,1,'model_output',7,'reply'),
                      ('session',8,1,1,'message',8,'prompt'),
                      ('session',9,1,1,'run_ended',9,'input');
           INSERT INTO model_turns(session_id,input_sequence,source_through,output_sequence,handled,suppressed)
               VALUES ('session',3,2,4,1,0), ('session',6,5,7,1,1);
           INSERT INTO sessions(id,owner) VALUES ('queued','owner'), ('private','other');
           INSERT INTO inbox(session_id,kind,message_id,actor,payload_digest,arrived_at_ms)
               VALUES ('queued','message','first','owner','prompt',100),
                      ('queued','message','second','owner','input',10);"#,
    )?;
    drop(previous);

    let mut store = Store::open(&path)?;
    assert_eq!(store.schema_version()?, 49);
    assert_eq!(store.resume_events("session", 9, 5)?, [1, 2, 4, 5, 8, 9]);
    assert_eq!(store.resume_events("session", 3, 8)?, [1, 2]);
    let catalog = store.session_details("owner")?;
    assert_eq!(catalog.len(), 2);
    assert_eq!(catalog[0].id, "queued");
    assert_eq!(catalog[0].activity_ms, Some(100));
    assert_eq!(catalog[0].preview.as_deref(), Some(b"hi".as_slice()));
    assert_eq!(catalog[1].activity_ms, Some(80));

    store.fork_conversation("owner", "session", 4, "fork")?;
    drop(store);
    let reopened = Store::open(&path)?;
    assert_eq!(reopened.resume_events("fork", 9, 8)?, [2, 4]);
    assert_eq!(reopened.resume_events("fork", 3, 8)?, [2]);
    assert_eq!(reopened.event_payload("session", 2)?, b"hi");
    Ok(())
}

#[test]
fn verification_history_survives_schema_46_upgrade() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    let previous = previous_schema(&path, 46)?;
    previous.execute_batch(
        "INSERT INTO payload_records(digest, bytes) VALUES ('report', x'7b7d');
         INSERT INTO runs(id, session_id, token, started_at_ms, expires_at_ms, ended_at_ms, status)
             VALUES (1, 'session', 'token', 1, 100, 90, 'succeeded');
         INSERT INTO events(session_id, sequence, schema_version, run_id, kind, at_ms, payload_digest)
             VALUES ('session', 1, 1, 1, 'verification', 1, 'report');",
    )?;
    drop(previous);

    for _ in 0..2 {
        let store = Store::open(&path)?;
        assert_eq!(store.schema_version()?, 49);
        assert_eq!(store.event_payload("session", 1)?, b"{}");
    }
    Ok(())
}

#[test]
fn message_images_survive_upgrade_retry_and_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.db");
    drop(previous_schema(&path, 44)?);
    let mut store = Store::open(&path)?;
    let message = harness_store::Message {
        session: "session",
        id: "m",
        actor: "owner",
        payload: b"Review [Image #1]",
    };
    let images = ["data:image/png;base64,AAAA".to_owned()];
    assert!(matches!(
        store.enqueue_owned_with_images(
            &message,
            1,
            false,
            &["https://example.com/image.png".into()]
        ),
        Err(harness_store::Error::InvalidInput(_))
    ));
    assert!(store.enqueue_owned_with_images(&message, 1, false, &images)?);
    let queued = store.queued_messages("session", "owner", 1)?;
    let prompt = queued.first().ok_or("missing image prompt")?;
    assert!(matches!(
        store.revise_queued_message(
            "session",
            "owner",
            prompt.ordinal,
            prompt.revision,
            Some(b"no images"),
            1
        ),
        Err(harness_store::Error::InvalidInput(_))
    ));
    assert!(!store.enqueue_owned_with_images(&message, 2, false, &images)?);
    assert!(matches!(
        store.enqueue_owned(&message, 3),
        Err(harness_store::Error::IdempotencyConflict)
    ));
    assert!(matches!(
        store.enqueue_owned_with_images(&message, 4, false, &["data:image/png;base64,BBBB".into()]),
        Err(harness_store::Error::IdempotencyConflict)
    ));
    store.activate("session", 5)?;
    let lease = store.claim_next(6, 100)?.ok_or("missing claim")?;
    store.import_inbox(&lease, 7)?;
    let sequence = store
        .events("session", 0)?
        .into_iter()
        .find(|e| e.message_id.as_deref() == Some("m"))
        .ok_or("missing event")?
        .sequence;
    drop(store);
    let store = Store::open(&path)?;
    assert_eq!(
        store.message_images("session", &[sequence], images[0].len())?[&sequence],
        images
    );
    assert!(store.message_images("session", &[sequence], 1)?[&sequence].is_empty());
    assert!(store.message_images("other", &[sequence], 1024)?.is_empty());
    Ok(())
}

#[test]
fn desktop_and_main_history_layouts_upgrade_without_losing_sessions(
) -> Result<(), Box<dyn std::error::Error>> {
    for version in [45, 46, 48] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("history.db");
        let previous = previous_schema(&path, version)?;
        if version == 45 {
            // The desktop preview used 46 for deletion before main shipped lookup indexes.
            previous.execute_batch(include_str!("../migrations/049_delete_conversation.sql"))?;
            previous.pragma_update(None, "user_version", 46)?;
        }
        drop(previous);
        let store = Store::open(&path)?;
        assert_eq!(store.schema_version()?, 49);
        assert_eq!(store.session_details("owner")?.len(), 1);
        drop(store);
        let connection = Connection::open(&path)?;
        connection.execute_batch(
            "SELECT * FROM events INDEXED BY session_event_activity LIMIT 0;
            INSERT INTO conversation_deletion(session_id, owner) VALUES ('session','owner');",
        )?;
        drop(connection);
        assert!(Store::open(&path)?.session_details("owner")?.is_empty());
    }
    Ok(())
}
