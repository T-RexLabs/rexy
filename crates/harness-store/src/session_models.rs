use crate::{Error, Store};
use rusqlite::{params, OptionalExtension};

impl Store {
    /// Reads the model selected for a session under this provider configuration.
    ///
    /// # Errors
    /// Returns a database error if the selection cannot be read.
    pub fn session_model(&self, session: &str, provider: &str) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT model FROM session_models WHERE session_id = ?1 AND provider = ?2",
                params![session, provider],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Changes the model for the next turn in an idle session owned by the caller.
    ///
    /// # Errors
    /// Returns an error when the session is unowned, has unfinished work, or storage fails.
    pub fn select_session_model(
        &mut self,
        session: &str,
        actor: &str,
        provider: &str,
        model: &str,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        let state = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE session_id = ?1 AND status = 'leased')
                 OR EXISTS(SELECT 1 FROM inbox WHERE session_id = ?1 AND consumed_sequence IS NULL)
                 OR coalesce((
                      SELECT NOT handled OR followup FROM model_turns WHERE session_id = ?1
                      ORDER BY input_sequence DESC LIMIT 1
                 ), 0)
             FROM sessions WHERE id = ?1 AND owner = ?2",
                params![session, actor],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
            .ok_or(Error::GoalUnavailable)?;
        if state {
            return Err(Error::RetryBusy);
        }
        transaction.execute(
            "INSERT INTO session_models (session_id, provider, model) VALUES (?1, ?2, ?3)
             ON CONFLICT (session_id, provider) DO UPDATE SET model = excluded.model",
            params![session, provider, model],
        )?;
        transaction.commit()?;
        Ok(())
    }
}
