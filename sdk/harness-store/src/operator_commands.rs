use crate::{activations::queue_activation, ActivationReason, Error, Store};
use rusqlite::{params, OptionalExtension};

impl Store {
    /// Read the original arguments only for an operator-owned command action in this session.
    /// # Errors
    /// Returns an error if storage cannot read the action.
    pub fn operator_arguments_for_action(
        &self,
        session: &str,
        action: &str,
    ) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.connection.query_row(
            "SELECT c.arguments FROM actions a JOIN operator_commands c ON c.id=a.operator_command
             WHERE a.id=?1 AND c.session_id=?2 AND a.session_id=c.session_id",
            params![action, session], |row| row.get(0),
        ).optional()?)
    }

    /// Save an owner-requested command and wake its worker atomically.
    /// # Errors
    /// Rejects ownership and retry conflicts, or returns a database error.
    pub fn enqueue_operator_command(
        &mut self,
        session: &str,
        owner: &str,
        message: &str,
        arguments: &[u8],
        now: i64,
    ) -> Result<bool, Error> {
        let tx = self.write()?;
        if crate::admission::session_owner(&tx, session)?.as_deref() != Some(owner) {
            return Err(Error::GoalUnavailable);
        }
        let existing: Option<Vec<u8>> = tx
            .query_row(
                "SELECT arguments FROM operator_commands WHERE session_id=?1 AND message_id=?2",
                params![session, message],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(previous) = existing {
            return if previous == arguments {
                Ok(false)
            } else {
                Err(Error::IdempotencyConflict)
            };
        }
        tx.execute(
            "INSERT INTO operator_commands(session_id,message_id,arguments) VALUES (?1,?2,?3)",
            params![session, message, arguments],
        )?;
        queue_activation(&tx, session, now, ActivationReason::WorkerResume)?;
        tx.commit()?;
        Ok(true)
    }

    /// Return the oldest admitted command that has not dispatched yet.
    /// # Errors
    /// Returns an error if storage cannot read the queue.
    pub fn next_operator_command(&self, session: &str) -> Result<Option<(i64, Vec<u8>)>, Error> {
        Ok(self.connection.query_row("SELECT c.id,c.arguments FROM operator_commands c WHERE c.session_id=?1 AND NOT EXISTS (SELECT 1 FROM actions a WHERE a.operator_command=c.id) ORDER BY c.id LIMIT 1", [session], |row| Ok((row.get(0)?,row.get(1)?))).optional()?)
    }
}
