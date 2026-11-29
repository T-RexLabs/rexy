use crate::{Error, Store};
use rusqlite::{params, OptionalExtension};

/// Local catalog metadata for a workspace session.
pub struct SessionDetails {
    /// Stable session identifier.
    pub id: String,
    /// Explicit display name.
    pub title: Option<String>,
    /// Bounded excerpt of the first user prompt.
    pub preview: Option<Vec<u8>>,
    /// Most recent recorded activity, in Unix milliseconds.
    pub activity_ms: Option<i64>,
}

/// Display projection for a page of conversation events.
pub struct ConversationView {
    /// The last delivery included in a recorded model request.
    pub source_through: i64,
    /// Reply event sequences and the delivery boundary of each request.
    pub replies: Vec<(i64, i64)>,
    /// Count of user messages awaiting a model request.
    pub waiting: usize,
    /// Bounded excerpts of messages still in the inbox.
    pub inbox: Vec<Vec<u8>>,
}

impl Store {
    /// Lists session metadata for one owner, newest activity first.
    ///
    /// # Errors
    /// Returns an error if the catalog cannot be read.
    pub fn session_details(&self, actor: &str) -> Result<Vec<SessionDetails>, Error> {
        let mut query = self.connection.prepare(
            "SELECT s.id, t.title,
                (SELECT substr(p.bytes, 1, 512) FROM deliverable_inbox i JOIN payloads p ON p.digest = i.payload_digest
                 WHERE i.session_id = s.id AND i.kind = 'message' ORDER BY i.ordinal LIMIT 1),
                NULLIF(MAX(
                    COALESCE((SELECT MAX(at_ms) FROM events WHERE session_id = s.id), 0),
                    COALESCE((SELECT MAX(arrived_at_ms) FROM inbox WHERE session_id = s.id), 0)), 0) AS activity
             FROM sessions s LEFT JOIN session_titles t ON t.session_id = s.id
             WHERE s.owner = ?1 ORDER BY activity DESC NULLS LAST, s.rowid DESC",
        )?;
        let rows = query.query_map([actor], |row| {
            Ok(SessionDetails {
                id: row.get(0)?,
                title: row.get(1)?,
                preview: row.get(2)?,
                activity_ms: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Reads an explicit title for use in the conversation header.
    ///
    /// # Errors
    /// Returns an error if the title cannot be read.
    pub fn session_title(&self, session: &str) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT title FROM session_titles WHERE session_id = ?1",
                [session],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reads bounded excerpts of the first four delivered prompts for a display title.
    ///
    /// # Errors
    /// Returns a storage error if the prompt excerpts cannot be read.
    pub fn session_title_inputs(&self, session: &str) -> Result<Vec<Vec<u8>>, Error> {
        let mut statement = self.connection.prepare_cached(
            "SELECT substr(p.bytes, 1, 512) FROM deliverable_inbox i
             JOIN payloads p ON p.digest = i.payload_digest
             WHERE i.session_id = ?1 AND i.kind = 'message' AND i.consumed_sequence IS NOT NULL
             ORDER BY i.ordinal LIMIT 4",
        )?;
        let rows = statement.query_map([session], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Saves a title on a session owned by the actor.
    ///
    /// # Errors
    /// Returns an error for an invalid title, a different owner, or a failed write.
    pub fn rename_session(&mut self, session: &str, actor: &str, title: &str) -> Result<(), Error> {
        let title = title.trim();
        if title.is_empty() || title.len() > 160 || title.chars().any(char::is_control) {
            return Err(Error::InvalidInput("session title"));
        }
        let changed = self.connection.execute(
            "INSERT INTO session_titles (session_id, title)
             SELECT id, ?3 FROM sessions WHERE id = ?1 AND owner = ?2
             ON CONFLICT(session_id) DO UPDATE SET title = excluded.title",
            params![session, actor, title],
        )?;
        if changed == 0 {
            return Err(Error::GoalUnavailable);
        }
        Ok(())
    }

    /// Derives turn boundaries and pending messages from durable records.
    ///
    /// # Errors
    /// Returns an error if the projection cannot be read.
    pub fn conversation_view(
        &self,
        session: &str,
        after: i64,
        through: i64,
    ) -> Result<ConversationView, Error> {
        let transaction = self.connection.unchecked_transaction()?;
        let source_through = transaction.query_row(
            "SELECT MAX(COALESCE(MAX(source_through), 0),
                 COALESCE((SELECT MIN(through_sequence, ?2) FROM conversation_forks
                           WHERE session_id = ?1), 0))
             FROM model_turns WHERE session_id = ?1 AND input_sequence <= ?2",
            params![session, through],
            |row| row.get(0),
        )?;
        let mut reply_query = transaction.prepare(
            "SELECT t.output_sequence, t.source_through FROM conversation_prefix prefix
             JOIN model_turns t ON t.session_id = prefix.origin_session AND t.output_sequence = prefix.sequence
             WHERE prefix.session_id = ?1 AND prefix.sequence > ?2 AND prefix.sequence <= ?3
                   AND t.suppressed = 0
             UNION ALL
             SELECT output_sequence, source_through FROM model_turns
             WHERE session_id = ?1 AND output_sequence > ?2 AND output_sequence <= ?3
                   AND suppressed = 0",
        )?;
        let replies = reply_query
            .query_map(params![session, after, through], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let waiting: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM deliverable_inbox WHERE session_id = ?1 AND kind = 'message'
             AND (consumed_sequence IS NULL OR consumed_sequence > ?2)",
            params![session, source_through],
            |row| row.get(0),
        )?;
        let mut inbox_query = transaction.prepare(
            "SELECT substr(p.bytes, 1, 256) FROM deliverable_inbox i JOIN payloads p ON p.digest = i.payload_digest
             WHERE i.session_id = ?1 AND i.kind = 'message'
             AND (i.consumed_sequence IS NULL OR i.consumed_sequence > ?2)
             ORDER BY i.ordinal LIMIT 5",
        )?;
        let inbox = inbox_query
            .query_map(params![session, source_through], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ConversationView {
            source_through,
            replies,
            waiting: usize::try_from(waiting).unwrap_or(usize::MAX),
            inbox,
        })
    }
}
