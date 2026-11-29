use crate::{
    history::{append_run_event, save_payload, RunEvent},
    scheduler::require_lease,
    Error, Lease, Store,
};
use rusqlite::{params, OptionalExtension};

/// Persisted information about a currently active worker.
pub struct ActiveWork {
    /// A tool dispatched by the active run which has yet to report its result.
    pub tool: Option<String>,
    /// ID of the dispatched tool, when one is active.
    pub tool_id: Option<String>,
    /// Whether a recorded model request still has no response.
    pub awaiting_model: bool,
}

impl Store {
    /// Reads the current work for an unexpired session lease.
    ///
    /// # Errors
    /// Returns a storage error if the run state cannot be read.
    pub fn active_work(&self, session: &str, now_ms: i64) -> Result<Option<ActiveWork>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT
               tool.tool, tool.id,
               EXISTS(SELECT 1 FROM model_turns WHERE session_id = r.session_id
                      AND handled = 0 AND output_sequence IS NULL)
             FROM runs r
             LEFT JOIN actions tool ON tool.id = (
                SELECT a.id FROM actions a
                WHERE a.session_id = r.session_id AND a.dispatched_run_id = r.id
                  AND a.state = 'dispatched'
                ORDER BY a.rowid DESC LIMIT 1
             )
             WHERE r.session_id = ?1 AND r.status = 'leased' AND r.expires_at_ms > ?2",
                params![session, now_ms],
                |row| {
                    Ok(ActiveWork {
                        tool: row.get(0)?,
                        tool_id: row.get(1)?,
                        awaiting_model: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Reads when model work first began after the previous settled reply.
    ///
    /// Pass the reply or suspension sequence for historical work, or `i64::MAX`
    /// for current work. A resumed turn retains the original model input time.
    ///
    /// # Errors
    /// Returns an error if the turn history cannot be read.
    pub fn turn_started_at(&self, session: &str, before: i64) -> Result<Option<i64>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT e.at_ms FROM model_turns input
             JOIN events e ON e.session_id = input.session_id AND e.sequence = input.input_sequence
             WHERE input.session_id = ?1 AND input.input_sequence < ?2
               AND input.input_sequence > COALESCE((
                   SELECT output_sequence FROM model_turns
                   WHERE session_id = ?1 AND output_sequence < ?2
                     AND handled = 1 AND followup = 0 AND suppressed = 0
                   ORDER BY output_sequence DESC LIMIT 1
               ), 0)
             ORDER BY input.input_sequence LIMIT 1",
                params![session, before],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Finds the delivery boundary associated with a model input.
    ///
    /// # Errors
    /// Returns a storage error if the turn cannot be read.
    pub fn model_source(&self, session: &str, input: i64) -> Result<Option<i64>, Error> {
        Ok(self.connection.query_row(
            "SELECT source_through FROM model_turns WHERE session_id = ?1 AND input_sequence = ?2",
            params![session, input],
            |row| row.get(0),
        ).optional()?)
    }

    /// Finds the conversation turn that dispatched a tool action.
    ///
    /// # Errors
    /// Returns a storage error if the action cannot be read.
    pub fn tool_source(&self, session: &str, id: &str) -> Result<Option<i64>, Error> {
        Ok(self.connection.query_row(
            "SELECT t.source_through FROM actions a
             JOIN model_turns t ON t.session_id = a.session_id AND t.input_sequence = a.turn_input_sequence
             WHERE a.session_id = ?1 AND a.id = ?2",
            params![session, id],
            |row| row.get(0),
        ).optional()?)
    }

    /// Records a saved automatic memory once per source message, after the memory store commits.
    ///
    /// # Errors
    /// Returns an error for a stale lease or failed history write.
    pub fn record_memory_capture(
        &mut self,
        lease: &Lease,
        source: i64,
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let payload = source.to_string();
        let digest = save_payload(&transaction, payload.as_bytes())?;
        let saved = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM events
             WHERE session_id = ?1 AND kind = 'memory_captured' AND payload_digest = ?2)",
            params![lease.session(), digest],
            |row| row.get::<_, bool>(0),
        )?;
        if !saved {
            append_run_event(
                &transaction,
                lease,
                RunEvent {
                    kind: "memory_captured",
                    at_ms: now_ms,
                    payload_digest: &digest,
                    actor: None,
                    goal_id: None,
                    action_id: None,
                },
            )?;
        }
        transaction.commit()?;
        Ok(())
    }
}
