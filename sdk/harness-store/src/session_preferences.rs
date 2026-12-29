use crate::{Error, Store};
use rusqlite::{params, OptionalExtension};

impl Store {
    /// Reads a host-defined preference that follows a session into a fork.
    ///
    /// # Errors
    /// Returns a storage error if the preference cannot be read.
    pub fn session_preference(&self, session: &str, name: &str) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM session_preferences WHERE session_id = ?1 AND name = ?2",
                params![session, name],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Changes a host preference when the session owner has no active worker lease.
    ///
    /// # Errors
    /// Returns an error for an unowned or leased session or a storage failure.
    pub fn set_session_preference(
        &mut self,
        session: &str,
        actor: &str,
        name: &str,
        value: &str,
    ) -> Result<(), Error> {
        self.write_session_preference(session, actor, name, value, false)
    }

    /// Updates a preference only between requests. A pending turn must run
    /// with the authority under which it was admitted, including after restart.
    ///
    /// # Errors
    /// Returns an error for an unowned or busy session or a storage failure.
    pub fn set_idle_session_preference(
        &mut self,
        session: &str,
        actor: &str,
        name: &str,
        value: &str,
    ) -> Result<(), Error> {
        self.write_session_preference(session, actor, name, value, true)
    }

    fn write_session_preference(
        &mut self,
        session: &str,
        actor: &str,
        name: &str,
        value: &str,
        require_idle: bool,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        let leased: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE session_id = ?1 AND status = 'leased')
             FROM sessions WHERE id = ?1 AND owner = ?2",
                params![session, actor],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::GoalUnavailable)?;
        if leased {
            return Err(Error::RetryBusy);
        }
        if require_idle {
            let pending: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM worker_pauses WHERE session_id = ?1)
                    OR EXISTS(SELECT 1 FROM activations WHERE session_id = ?1 AND status = 'pending')
                    OR EXISTS(SELECT 1 FROM deliverable_inbox WHERE session_id = ?1
                              AND kind = 'message' AND consumed_sequence IS NULL)
                    OR EXISTS(SELECT 1 FROM model_turns WHERE session_id = ?1
                              AND handled = 0 AND suppressed = 0)",
                [session],
                |row| row.get(0),
            )?;
            if pending {
                return Err(Error::RetryBusy);
            }
        }
        transaction.execute(
            "INSERT INTO session_preferences (session_id, name, value) VALUES (?1, ?2, ?3)
             ON CONFLICT (session_id, name) DO UPDATE SET value = excluded.value",
            params![session, name, value],
        )?;
        transaction.commit()?;
        Ok(())
    }
}
