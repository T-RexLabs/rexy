//! Durable request-scoped model routing evidence.

use crate::{history::save_payload, scheduler::require_lease, Error, Lease, Store};
use rusqlite::{params, OptionalExtension};

/// The classifier input and its optional resolved route.
pub struct RouteRecord {
    /// Delivered message that initiated this request.
    pub source_sequence: i64,
    /// Exact classifier input.
    pub request_digest: String,
    /// Exact route decision, if resolved.
    pub response_digest: Option<String>,
}

impl Store {
    /// Reads the route for work that has not reached a settled model boundary.
    /// # Errors
    /// Returns an error if storage cannot read the route.
    pub fn active_model_route(&self, session: &str) -> Result<Option<RouteRecord>, Error> {
        let settled = self.settled_model_source(session)?;
        Ok(self
            .connection
            .query_row(
                "SELECT source_sequence, request_digest, response_digest FROM model_routes
             WHERE session_id = ?1 AND source_sequence > ?2 ORDER BY source_sequence LIMIT 1",
                params![session, settled],
                |row| {
                    Ok(RouteRecord {
                        source_sequence: row.get(0)?,
                        request_digest: row.get(1)?,
                        response_digest: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Reads the last selected route for display, including settled work.
    /// # Errors
    /// Returns an error if storage cannot read the route.
    pub fn latest_model_route(&self, session: &str) -> Result<Option<Vec<u8>>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT p.bytes FROM model_routes r JOIN payloads p ON p.digest = r.response_digest
             WHERE r.session_id = ?1 ORDER BY r.source_sequence DESC LIMIT 1",
                [session],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Saves the classification input before any network call.
    /// # Errors
    /// Rejects stale leases, unknown messages and duplicate requests.
    pub fn begin_model_route(
        &mut self,
        lease: &Lease,
        source: i64,
        request: &[u8],
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let digest = save_payload(&transaction, request)?;
        let changed = transaction.execute(
            "INSERT INTO model_routes (session_id, source_sequence, request_digest)
             SELECT session_id, sequence, ?3 FROM events
             WHERE session_id = ?1 AND sequence = ?2 AND kind = 'message'
             ON CONFLICT (session_id, source_sequence) DO NOTHING",
            params![lease.session(), source, digest],
        )?;
        if changed != 1 {
            return Err(Error::TurnState);
        }
        transaction.commit()?;
        Ok(())
    }

    /// Resolves an existing classifier request once.
    /// # Errors
    /// Rejects stale leases and missing or already resolved requests.
    pub fn finish_model_route(
        &mut self,
        lease: &Lease,
        source: i64,
        response: &[u8],
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let digest = save_payload(&transaction, response)?;
        let changed = transaction.execute(
            "UPDATE model_routes SET response_digest = ?3
             WHERE session_id = ?1 AND source_sequence = ?2 AND response_digest IS NULL",
            params![lease.session(), source, digest],
        )?;
        if changed != 1 {
            return Err(Error::TurnState);
        }
        transaction.commit()?;
        Ok(())
    }
}
