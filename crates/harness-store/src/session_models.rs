use crate::{scheduler::require_lease, turns::append_worker_record, Error, Lease, Store};
use rusqlite::{params, OptionalExtension, Transaction};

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

    /// Reads the explicit effort for a session model.
    ///
    /// # Errors
    /// Returns a database error if the selection cannot be read.
    pub fn session_reasoning_effort(
        &self,
        session: &str,
        provider: &str,
        model: &str,
    ) -> Result<Option<String>, Error> {
        let effort = self
            .connection
            .query_row(
                "SELECT reasoning_effort FROM session_models
             WHERE session_id = ?1 AND provider = ?2 AND model = ?3",
                params![session, provider, model],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(effort.flatten())
    }

    /// Reads the explicitly selected connection identity, if any.
    ///
    /// # Errors
    /// Returns a database error if the selection cannot be read.
    pub fn session_connection(&self, session: &str) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT provider FROM session_connections WHERE session_id = ?1",
                [session],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Selects the model for the next call in an unleased session owned by the caller.
    ///
    /// Returns the unanswered request this choice authorizes the worker to replace, if any.
    ///
    /// # Errors
    /// Returns an error when the session is unowned, a worker holds the lease, or storage fails.
    pub fn select_session_model(
        &mut self,
        session: &str,
        actor: &str,
        provider: &str,
        model: &str,
    ) -> Result<Option<i64>, Error> {
        self.select_session_model_with_effort(session, actor, provider, model, None)
    }

    /// Atomically selects a connection, model and optional reasoning effort.
    ///
    /// # Errors
    /// Returns an error when the session is unowned, leased, or storage fails.
    pub fn select_session_model_with_effort(
        &mut self,
        session: &str,
        actor: &str,
        provider: &str,
        model: &str,
        effort: Option<&str>,
    ) -> Result<Option<i64>, Error> {
        let transaction = self.write()?;
        let leased = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE session_id = ?1 AND status = 'leased')
                 FROM sessions WHERE id = ?1 AND owner = ?2",
                params![session, actor],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
            .ok_or(Error::GoalUnavailable)?;
        if leased {
            return Err(Error::RetryBusy);
        }
        let retry_input = transaction
            .query_row(
                "SELECT input_sequence FROM model_turns
             WHERE session_id = ?1 AND output_sequence IS NULL AND handled = 0",
                [session],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        transaction.execute(
            "INSERT INTO session_connections (session_id, provider) VALUES (?1, ?2)
             ON CONFLICT (session_id) DO UPDATE SET provider = excluded.provider",
            params![session, provider],
        )?;
        // Only the newest explicit selection can authorize a replacement.
        transaction.execute(
            "UPDATE session_models SET retry_input_sequence = NULL WHERE session_id = ?1",
            [session],
        )?;
        transaction.execute(
            "INSERT INTO session_models (session_id, provider, model, retry_input_sequence, reasoning_effort)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (session_id, provider) DO UPDATE SET
                model = excluded.model, retry_input_sequence = excluded.retry_input_sequence,
                 reasoning_effort = excluded.reasoning_effort",
            params![session, provider, model, retry_input, effort],
        )?;
        transaction.commit()?;
        Ok(retry_input)
    }

    /// Replaces an unanswered request after an explicit model selection.
    ///
    /// Returns the new input sequence, or none if the owner did not authorize this
    /// replacement. The previous request remains in the immutable event log.
    ///
    /// # Errors
    /// Returns an error if the lease or pending request is stale, or storage fails.
    pub fn replace_model_request(
        &mut self,
        lease: &Lease,
        input: i64,
        provider: &str,
        model_and_effort: (&str, Option<&str>),
        payload: &[u8],
        now_ms: i64,
    ) -> Result<Option<i64>, Error> {
        let (model, effort) = model_and_effort;
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let authorized = transaction.execute(
            "UPDATE session_models SET retry_input_sequence = NULL
             WHERE session_id = ?1 AND provider = ?2 AND model = ?3 AND retry_input_sequence = ?4
               AND reasoning_effort IS ?5
                AND NOT EXISTS (SELECT 1 FROM session_connections
                   WHERE session_id = ?1 AND provider != ?2)",
            params![lease.session(), provider, model, input, effort],
        )?;
        if authorized == 0 {
            return Ok(None);
        }
        let sequence = replace_unanswered(&transaction, lease, input, payload, now_ms)?;
        transaction.commit()?;
        Ok(Some(sequence))
    }

    /// Records a refreshed projection for an unanswered request without changing its model.
    /// # Errors
    /// Returns an error if the lease or pending request is stale, or storage fails.
    pub fn refresh_model_request(
        &mut self,
        lease: &Lease,
        input: i64,
        payload: &[u8],
        now_ms: i64,
    ) -> Result<i64, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let sequence = replace_unanswered(&transaction, lease, input, payload, now_ms)?;
        transaction.commit()?;
        Ok(sequence)
    }
}

fn replace_unanswered(
    transaction: &Transaction<'_>,
    lease: &Lease,
    input: i64,
    payload: &[u8],
    now_ms: i64,
) -> Result<i64, Error> {
    append_worker_record(
        transaction,
        lease,
        "model_replaced",
        input.to_string().as_bytes(),
        now_ms,
    )?;
    let sequence = append_worker_record(transaction, lease, "model_input", payload, now_ms)?;
    // This row tracks the unresolved call. The original input event remains immutable.
    let changed = transaction.execute(
        "UPDATE model_turns SET input_sequence = ?3
         WHERE session_id = ?1 AND input_sequence = ?2 AND output_sequence IS NULL AND handled = 0",
        params![lease.session(), input, sequence],
    )?;
    if changed != 1 {
        return Err(Error::TurnState);
    }
    Ok(sequence)
}
