use crate::{Error, Store};
use rusqlite::OptionalExtension;

pub(crate) const EXECUTION_SCHEMA_VERSION: i64 = 30;

const GOAL_SOURCE_REPAIR: i64 = 41;

const SESSION_LOOKUPS: &str = include_str!("../migrations/046_session_lookups.sql");
const CONVERSATION_DELETION: i64 = 49;

const MIGRATIONS: [(i64, &str); 49] = [
    (1, include_str!("../migrations/001_sessions.sql")),
    (2, include_str!("../migrations/002_actions.sql")),
    (3, include_str!("../migrations/003_worker.sql")),
    (4, include_str!("../migrations/004_verification.sql")),
    (5, include_str!("../migrations/005_conversations.sql")),
    (6, include_str!("../migrations/006_attempts.sql")),
    (7, include_str!("../migrations/007_child_results.sql")),
    (8, include_str!("../migrations/008_goal_timers.sql")),
    (9, include_str!("../migrations/009_goal_notifications.sql")),
    (10, include_str!("../migrations/010_run_timing.sql")),
    (11, include_str!("../migrations/011_run_boundaries.sql")),
    (12, include_str!("../migrations/012_activation_history.sql")),
    (
        13,
        include_str!("../migrations/013_workload_goal_kinds.sql"),
    ),
    (14, include_str!("../migrations/014_worker_pauses.sql")),
    (15, include_str!("../migrations/015_turn_actions.sql")),
    (16, include_str!("../migrations/016_model_triage.sql")),
    (17, include_str!("../migrations/017_session_tags.sql")),
    (18, include_str!("../migrations/018_session_models.sql")),
    (19, include_str!("../migrations/019_model_replacements.sql")),
    (20, include_str!("../migrations/020_session_titles.sql")),
    (21, include_str!("../migrations/021_memory_activity.sql")),
    (
        22,
        include_str!("../migrations/022_model_response_duration.sql"),
    ),
    (23, include_str!("../migrations/023_conversation_forks.sql")),
    (24, include_str!("../migrations/024_message_revisions.sql")),
    (
        25,
        include_str!("../migrations/025_suppressed_model_outputs.sql"),
    ),
    (
        26,
        include_str!("../migrations/026_context_checkpoints.sql"),
    ),
    (
        27,
        include_str!("../migrations/027_session_preferences.sql"),
    ),
    (28, include_str!("../migrations/028_related_findings.sql")),
    (29, include_str!("../migrations/029_waking_findings.sql")),
    (
        EXECUTION_SCHEMA_VERSION,
        include_str!("../migrations/030_verification_executions.sql"),
    ),
    (31, include_str!("../migrations/031_deferred_messages.sql")),
    (
        32,
        include_str!("../migrations/032_session_connections.sql"),
    ),
    (33, include_str!("../migrations/033_task_qualification.sql")),
    (34, include_str!("../migrations/034_model_routing.sql")),
    (35, include_str!("../migrations/035_work_review.sql")),
    (36, include_str!("../migrations/036_operator_commands.sql")),
    (37, include_str!("../migrations/037_program_reads.sql")),
    (38, include_str!("../migrations/038_snapshot_chunks.sql")),
    (
        39,
        include_str!("../migrations/039_session_reasoning_effort.sql"),
    ),
    (
        40,
        include_str!("../migrations/040_model_owner_sources.sql"),
    ),
    (
        GOAL_SOURCE_REPAIR,
        "ALTER TABLE goals ADD COLUMN owner_source INTEGER",
    ),
    (42, include_str!("../migrations/042_child_waits.sql")),
    (43, include_str!("../migrations/043_child_steering.sql")),
    (
        44,
        include_str!("../migrations/044_implementation_proposals.sql"),
    ),
    (45, include_str!("../migrations/045_message_images.sql")),
    (46, SESSION_LOOKUPS),
    (
        47,
        include_str!("../migrations/047_verification_history.sql"),
    ),
    (48, include_str!("../migrations/048_child_wait_groups.sql")),
    (
        CONVERSATION_DELETION,
        include_str!("../migrations/049_delete_conversation.sql"),
    ),
];
const SCHEMA_VERSION: i64 = MIGRATIONS[MIGRATIONS.len() - 1].0;

impl Store {
    pub(crate) fn migrate(&mut self) -> Result<(), Error> {
        // The event table and the inbox reference each other. Rebuild the event
        // table within one transaction, then check both sides before commit.
        self.connection.pragma_update(None, "foreign_keys", false)?;
        let transaction = self.write()?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if !(0..=SCHEMA_VERSION).contains(&version) {
            return Err(Error::SchemaVersion(version));
        }

        if version < SCHEMA_VERSION {
            for (target, sql) in MIGRATIONS {
                if target <= version {
                    continue;
                }
                // The first schema 40 build only added model_turns.owner_source.
                // Preserve any goal links already written by the second build.
                if target == GOAL_SOURCE_REPAIR && transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('goals') WHERE name='owner_source')",
                    [],
                    |row| row.get::<_, bool>(0),
                )? {
                    continue;
                }
                // Preview desktop databases used 46 for deletion instead of the
                // lookup indexes. They may since have passed through a newer terminal.
                if target == CONVERSATION_DELETION && version >= 46 && transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND name='delete_idle_conversation')",
                    [],
                    |row| row.get::<_, bool>(0),
                )? {
                    if !transaction.query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='session_event_activity')",
                        [],
                        |row| row.get::<_, bool>(0),
                    )? {
                        transaction.execute_batch(SESSION_LOOKUPS)?;
                    }
                    continue;
                }
                transaction.execute_batch(sql)?;
            }
            let broken_table = transaction
                .query_row(
                    "SELECT \"table\" FROM pragma_foreign_key_check LIMIT 1",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(table) = broken_table {
                return Err(Error::MigrationIntegrity(table));
            }
            transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }

        transaction.commit()?;
        self.connection.pragma_update(None, "foreign_keys", true)?;
        Ok(())
    }
}
