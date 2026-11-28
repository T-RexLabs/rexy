use rexy_protocol::{CommandDecision, CommandOutput, CommandState, CommandSummary};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use std::{path::Path, time::Duration};

pub(super) struct Ledger {
    connection: Connection,
}

const COLUMNS: &str = "id, argv, directory, snapshot, policy, state";

impl Ledger {
    pub(super) fn open(path: &Path) -> rusqlite::Result<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        connection.execute_batch(include_str!("schema.sql"))?;
        Ok(Self { connection })
    }

    pub(super) fn find_action(&self, action: &str) -> rusqlite::Result<Option<i64>> {
        self.connection
            .query_row(
                "SELECT id FROM commands WHERE action = ?1",
                [action],
                |row| row.get(0),
            )
            .optional()
    }

    pub(super) fn request(
        &mut self,
        action: &str,
        session: &str,
        command: &super::Arguments,
        snapshot: &str,
    ) -> rusqlite::Result<Option<i64>> {
        let argv = serde_json::to_string(&command.argv)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let new = transaction.query_row(
            "INSERT INTO commands (action, session, argv, directory, snapshot, policy, state, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7
             WHERE (SELECT count(*) FROM commands WHERE session = ?2 AND state IN ('pending','approved','running')) < 12
             ON CONFLICT(action) DO NOTHING RETURNING id",
            params![action, session, argv, command.directory, snapshot, super::POLICY, crate::now_ms()],
            |row| row.get(0),
        ).optional()?;
        let id = if new.is_some() {
            new
        } else {
            transaction.query_row(
                "SELECT id FROM commands WHERE action = ?1 AND session = ?2 AND argv = ?3 AND directory = ?4 AND snapshot = ?5 AND policy = ?6",
                params![action, session, argv, command.directory, snapshot, super::POLICY], |row| row.get(0),
            ).optional()?
        };
        transaction.commit()?;
        Ok(id)
    }

    pub(super) fn list(&self, session: &str) -> rusqlite::Result<Vec<CommandSummary>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM commands WHERE session = ?1
             ORDER BY CASE WHEN state IN ('pending','approved','running') THEN 0 ELSE 1 END, id DESC LIMIT 32"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map([session], summary)?;
        rows.collect()
    }

    pub(super) fn get(&self, session: &str, id: i64) -> rusqlite::Result<Option<CommandSummary>> {
        let sql = format!("SELECT {COLUMNS} FROM commands WHERE session = ?1 AND id = ?2");
        self.connection
            .query_row(&sql, params![session, id], summary)
            .optional()
    }

    pub(super) fn output(&self, session: &str, id: i64) -> rusqlite::Result<Option<CommandOutput>> {
        let text: Option<String> = self
            .connection
            .query_row(
                "SELECT output FROM commands WHERE session = ?1 AND id = ?2",
                params![session, id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        text.map(|text| read_json(&text, 0)).transpose()
    }

    pub(super) fn decide(
        &mut self,
        session: &str,
        id: i64,
        snapshot: &str,
        decision: CommandDecision,
    ) -> rusqlite::Result<bool> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (sql, label) = match decision {
            CommandDecision::Approve => (
                "UPDATE commands SET decision = ?4, state = 'approved', decided_at = ?6
                 WHERE session = ?1 AND id = ?2 AND snapshot = ?3 AND state = 'pending' AND policy = ?5", "approve",
            ),
            CommandDecision::Reject => (
                "UPDATE commands SET decision = ?4, state = 'rejected', decided_at = ?5, resolved_at = ?5
                 WHERE session = ?1 AND id = ?2 AND snapshot = ?3 AND state = 'pending'", "reject",
            ),
            CommandDecision::Cancel => (
                "UPDATE commands SET cancel_requested = 1,
                     state = CASE WHEN state = 'approved' THEN 'cancelled' ELSE state END,
                     resolved_at = CASE WHEN state = 'approved' THEN ?4 ELSE resolved_at END
                 WHERE session = ?1 AND id = ?2 AND snapshot = ?3 AND state IN ('approved','running')", "",
            ),
        };
        let now = crate::now_ms();
        let changed = match decision {
            CommandDecision::Approve => transaction.execute(
                sql,
                params![session, id, snapshot, label, super::POLICY, now],
            )?,
            CommandDecision::Reject => {
                transaction.execute(sql, params![session, id, snapshot, label, now])?
            }
            CommandDecision::Cancel => {
                transaction.execute(sql, params![session, id, snapshot, now])?
            }
        };
        let accepted = changed != 0 || transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE session = ?1 AND id = ?2 AND snapshot = ?3
             AND ((?4 <> '' AND decision = ?4) OR (?4 = '' AND cancel_requested = 1)))",
            params![session, id, snapshot, label], |row| row.get(0),
        )?;
        transaction.commit()?;
        Ok(accepted)
    }

    pub(super) fn claim(&mut self) -> rusqlite::Result<Option<CommandSummary>> {
        let sql = format!(
            "UPDATE commands SET state = 'running', started_at = ?1
             WHERE id = (SELECT id FROM commands WHERE state = 'approved' ORDER BY id LIMIT 1)
             RETURNING {COLUMNS}"
        );
        self.connection
            .query_row(&sql, [crate::now_ms()], summary)
            .optional()
    }

    pub(super) fn recover_running(&mut self) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE commands SET state = CASE WHEN cancel_requested = 1 THEN 'cancelled' ELSE 'interrupted' END,
                 resolved_at = ?1 WHERE state = 'running'",
            [crate::now_ms()],
        )?;
        Ok(())
    }

    pub(super) fn cancelled(&self, id: i64) -> rusqlite::Result<bool> {
        self.connection.query_row(
            "SELECT cancel_requested FROM commands WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
    }

    pub(super) fn finish(
        &mut self,
        id: i64,
        state: &str,
        output: &CommandOutput,
    ) -> rusqlite::Result<()> {
        let output = serde_json::to_string(output)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        self.connection.execute(
            "UPDATE commands SET state = ?2, output = ?3, resolved_at = ?4 WHERE state = 'running' AND id = ?1",
            params![id, state, output, crate::now_ms()],
        )?;
        Ok(())
    }
}

fn read_json<T: serde::de::DeserializeOwned>(text: &str, column: usize) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, error.into())
    })
}

fn summary(row: &Row<'_>) -> rusqlite::Result<CommandSummary> {
    let state = match row.get_ref(5)?.as_str()? {
        "pending" => CommandState::Pending,
        "approved" => CommandState::Approved,
        "running" => CommandState::Running,
        "rejected" => CommandState::Rejected,
        "stale" => CommandState::Stale,
        "succeeded" => CommandState::Succeeded,
        "failed" => CommandState::Failed,
        "cancelled" => CommandState::Cancelled,
        "interrupted" => CommandState::Interrupted,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(CommandSummary {
        id: row.get(0)?,
        argv: read_json(row.get_ref(1)?.as_str()?, 1)?,
        directory: row.get(2)?,
        snapshot: row.get(3)?,
        policy: row.get(4)?,
        state,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_exact_reviewed_request_dispatches_once_across_reopen() -> Result<(), crate::Failure>
    {
        let root = tempfile::tempdir()?;
        let db = root.path().join("commands.sqlite3");
        let mut ledger = Ledger::open(&db)?;
        let args = super::super::Arguments {
            argv: vec!["printf".into(), "two words".into()],
            directory: ".".into(),
        };
        let snap = "a".repeat(64);
        let id = ledger
            .request("tool-1", "session", &args, &snap)?
            .ok_or("command not saved")?;
        assert!(ledger.claim()?.is_none());
        drop(ledger);

        let mut ledger = Ledger::open(&db)?;
        assert_eq!(ledger.request("tool-1", "session", &args, &snap)?, Some(id));
        assert!(!ledger.decide("other", id, &snap, CommandDecision::Approve)?);
        assert!(!ledger.decide("session", id, &"b".repeat(64), CommandDecision::Approve)?);
        assert!(ledger.decide("session", id, &snap, CommandDecision::Approve)?);
        let claimed = ledger.claim()?.ok_or("approval not claimed")?;
        assert_eq!(claimed.argv, args.argv);
        assert!(ledger.decide("session", id, &snap, CommandDecision::Approve)?);
        assert!(ledger.claim()?.is_none());
        assert!(!ledger.decide("session", id, &snap, CommandDecision::Reject)?);
        drop(ledger);

        let mut ledger = Ledger::open(&db)?;
        ledger.recover_running()?;
        assert_eq!(
            ledger
                .get("session", id)?
                .ok_or("missing recovered command")?
                .state,
            CommandState::Interrupted
        );
        assert!(ledger.claim()?.is_none());
        Ok(())
    }
}
