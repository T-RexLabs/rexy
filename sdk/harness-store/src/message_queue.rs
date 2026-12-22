use crate::{admission::session_owner, history::save_payload, Error, Store};
use rusqlite::{params, OptionalExtension};
use std::collections::BTreeMap;

/// An owned message that the worker can still import.
pub struct QueuedMessage {
    /// Stable ordinal in the session's inbox.
    pub ordinal: i64,
    /// Revision of the current message text.
    pub revision: i64,
    /// Current message bytes.
    pub payload: Vec<u8>,
    /// Whether this prompt is held until current work ends.
    pub deferred: bool,
}

impl Store {
    /// Look up the selected user events, including inherited history, in one query.
    /// Keep the newest complete sets within the byte limit. An empty set marks
    /// an older attachment that did not fit. Text-only events have no entry.
    ///
    /// # Errors
    /// Returns an error on unreadable storage or malformed image records.
    pub fn message_images(
        &self,
        session: &str,
        sequences: &[i64],
        mut remaining: usize,
    ) -> Result<BTreeMap<i64, Vec<String>>, Error> {
        let mut sets = BTreeMap::new();
        if sequences.is_empty() {
            return Ok(sets);
        }
        let mut query = self.connection.prepare_cached(
            "SELECT e.sequence, i.payload_digest FROM json_each(?2) s
             JOIN events e ON e.sequence = s.value AND e.session_id = COALESCE(
                (SELECT origin_session FROM conversation_prefix WHERE session_id = ?1 AND sequence = s.value), ?1)
             JOIN message_images i ON i.inbox_ordinal = e.inbox_ordinal
             WHERE e.kind = 'message' ORDER BY e.sequence DESC",
        )?;
        let ids = serde_json::to_string(sequences).map_err(|_| Error::InvalidInput("sequences"))?;
        let mut rows = query.query(params![session, ids])?;
        while let Some(row) = rows.next()? {
            let sequence = row.get(0)?;
            if remaining > 0 {
                let bytes = self.payload(&row.get::<_, String>(1)?)?;
                let images: Vec<String> = serde_json::from_slice(&bytes)
                    .map_err(|_| Error::InvalidInput("message images"))?;
                if let Some(left) = remaining.checked_sub(images.iter().map(String::len).sum()) {
                    remaining = left;
                    sets.insert(sequence, images);
                    continue;
                }
                remaining = 0;
            }
            sets.insert(sequence, Vec::new());
        }
        Ok(sets)
    }

    /// Lists the actor's unimported messages in delivery order.
    ///
    /// # Errors
    /// Returns an error if the actor does not own the session or storage cannot read the queue.
    pub fn queued_messages(
        &self,
        session: &str,
        actor: &str,
        limit: u32,
    ) -> Result<Vec<QueuedMessage>, Error> {
        if session_owner(&self.connection, session)?.as_deref() != Some(actor) {
            return Err(Error::GoalUnavailable);
        }
        let mut statement = self.connection.prepare(
            "SELECT i.ordinal, i.revision, p.bytes, EXISTS (SELECT 1 FROM deferred_messages d WHERE d.inbox_ordinal = i.ordinal AND d.released = 0)
             FROM deliverable_inbox i JOIN payloads p ON p.digest = i.payload_digest
             WHERE i.session_id = ?1 AND i.actor = ?2 AND i.kind = 'message'
               AND i.consumed_sequence IS NULL ORDER BY i.ordinal LIMIT ?3",
        )?;
        let rows = statement.query_map(params![session, actor, limit], |row| {
            Ok(QueuedMessage {
                ordinal: row.get(0)?,
                revision: row.get(1)?,
                payload: row.get(2)?,
                deferred: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Revises the text of an unimported message, or withdraws it for a missing payload.
    ///
    /// Returns false if delivery or another revision took precedence.
    ///
    /// # Errors
    /// Returns an error if the actor does not own the session or storage cannot save the revision.
    pub fn revise_queued_message(
        &mut self,
        session: &str,
        actor: &str,
        ordinal: i64,
        revision: i64,
        payload: Option<&[u8]>,
        now_ms: i64,
    ) -> Result<bool, Error> {
        let transaction = self.write()?;
        if session_owner(&transaction, session)?.as_deref() != Some(actor) {
            return Err(Error::GoalUnavailable);
        }
        let current: Option<i64> = transaction
            .query_row(
                "SELECT revision FROM deliverable_inbox
             WHERE session_id = ?1 AND actor = ?2 AND ordinal = ?3
               AND kind = 'message' AND consumed_sequence IS NULL",
                params![session, actor, ordinal],
                |row| row.get(0),
            )
            .optional()?;
        if current != Some(revision) {
            return Ok(false);
        }

        if payload.is_some()
            && transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM message_images WHERE inbox_ordinal = ?1)",
                [ordinal],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Err(Error::InvalidInput(
                "withdraw the image prompt and send a new one",
            ));
        }

        // Keep the admission payload for idempotent retries. Import reads the
        // latest revision in the same write transaction that marks delivery.
        let digest = payload
            .map(|bytes| save_payload(&transaction, bytes))
            .transpose()?;
        transaction.execute(
            "INSERT INTO message_revisions (inbox_ordinal, revision, payload_digest, at_ms)
             VALUES (?1, ?2 + 1, ?3, ?4)",
            params![ordinal, revision, digest, now_ms],
        )?;
        transaction.commit()?;
        Ok(true)
    }
}
