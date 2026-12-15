use crate::{history::save_payload, scheduler::require_lease, Error, Lease, Store};
use rusqlite::{params, OptionalExtension};

/// The exact classifier input and optional result for an inbox message.
pub struct TriageRecord {
    /// Digest of the persisted classifier request.
    pub request_digest: String,
    /// Digest of the completed classifier result.
    pub response_digest: Option<String>,
}

impl Store {
    /// Reads the classifier request and response for a delivered message.
    /// # Errors
    /// Returns a database error if the record cannot be read.
    pub fn triage_record(
        &self,
        session: &str,
        source_sequence: i64,
    ) -> Result<Option<TriageRecord>, Error> {
        Ok(self.connection.query_row(
            "SELECT request_digest, response_digest FROM model_triage WHERE session_id = ?1 AND source_sequence = ?2",
            params![session, source_sequence],
            |row| Ok(TriageRecord { request_digest: row.get(0)?, response_digest: row.get(1)? }),
        ).optional()?)
    }

    /// Saves the exact request before the classifier receives it.
    /// # Errors
    /// Rejects an invalid lease, unknown source message, or duplicate request.
    pub fn begin_triage(
        &mut self,
        lease: &Lease,
        source_sequence: i64,
        request: &[u8],
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let digest = save_payload(&transaction, request)?;
        let changed = transaction.execute(
            "INSERT INTO model_triage (session_id, source_sequence, request_digest)
             SELECT session_id, sequence, ?3 FROM events
             WHERE session_id = ?1 AND sequence = ?2 AND kind = 'message'
             ON CONFLICT (session_id, source_sequence) DO NOTHING",
            params![lease.session(), source_sequence, digest],
        )?;
        if changed != 1 {
            return Err(Error::TurnState);
        }
        transaction.commit()?;
        Ok(())
    }

    /// Saves a classifier result exactly once for an unresolved request.
    /// # Errors
    /// Rejects an invalid lease or a missing or already resolved request.
    pub fn finish_triage(
        &mut self,
        lease: &Lease,
        source_sequence: i64,
        response: &[u8],
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let digest = save_payload(&transaction, response)?;
        let changed = transaction.execute(
            "UPDATE model_triage SET response_digest = ?3
             WHERE session_id = ?1 AND source_sequence = ?2 AND response_digest IS NULL",
            params![lease.session(), source_sequence, digest],
        )?;
        if changed != 1 {
            return Err(Error::TurnState);
        }
        transaction.commit()?;
        Ok(())
    }
}
