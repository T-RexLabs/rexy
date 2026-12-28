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

/// A prepared prompt lookup for a sequence of session titles.
pub struct SessionTitleReader<'a>(rusqlite::CachedStatement<'a>);

impl SessionTitleReader<'_> {
    /// Reads bounded excerpts of the first four delivered prompts in inbox order.
    ///
    /// # Errors
    /// Returns a storage error if a prompt cannot be read.
    pub fn inputs(&mut self, session: &str) -> Result<Vec<Vec<u8>>, Error> {
        let rows = self.0.query_map([session], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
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
        self.session_title_reader()?.inputs(session)
    }

    /// Keeps the title query prepared across catalog entries.
    ///
    /// # Errors
    /// Returns a storage error if the statement cannot be prepared.
    pub fn session_title_reader(&self) -> Result<SessionTitleReader<'_>, Error> {
        let statement = self.connection.prepare_cached(
            "SELECT substr(p.bytes, 1, 512) FROM deliverable_inbox i
             JOIN payloads p ON p.digest = i.payload_digest
             WHERE i.session_id = ?1 AND i.kind = 'message' AND i.consumed_sequence IS NOT NULL
             ORDER BY i.ordinal LIMIT 4",
        )?;
        Ok(SessionTitleReader(statement))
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

    /// Finds the event immediately before the last `count` events through the cursor.
    /// Includes the sparse prefix inherited by a fork.
    ///
    /// # Errors
    /// Returns an error if the session history cannot be read.
    pub fn earlier_cursor(&self, session: &str, through: i64, count: u32) -> Result<i64, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT sequence FROM (
                 SELECT sequence FROM events WHERE session_id = ?1 AND sequence <= ?2
                 UNION ALL
                 SELECT sequence FROM conversation_prefix WHERE session_id = ?1 AND sequence <= ?2
             ) ORDER BY sequence DESC LIMIT 1 OFFSET ?3",
                params![session, through, count],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// Finds the recent prompt, saved reply, its prompt, and run state even when
    /// tool activity puts them outside the opening window.
    ///
    /// # Errors
    /// Returns an error if the saved events or turn links cannot be read.
    pub fn resume_events(
        &self,
        session: &str,
        through: i64,
        delivered: i64,
    ) -> Result<Vec<i64>, Error> {
        // Keep one upper bound per lookup so SQLite can seek directly to each
        // prompt. Only inherited events need a join back to the original session.
        let mut query = self.connection.prepare_cached(
            "WITH timeline AS NOT MATERIALIZED (
                 SELECT sequence, session_id AS origin, kind, payload_digest
                 FROM events WHERE session_id = ?1
                 UNION ALL
                 SELECT p.sequence, p.origin_session, e.kind, e.payload_digest
                 FROM conversation_prefix p
                 JOIN events e ON e.session_id = p.origin_session AND e.sequence = p.sequence
                 WHERE p.session_id = ?1
             ), reply AS (
                 SELECT t.sequence, m.source_through FROM timeline t
                 JOIN payloads p ON p.digest = t.payload_digest
                 LEFT JOIN model_turns m ON m.session_id = t.origin AND m.output_sequence = t.sequence
                 WHERE t.sequence <= ?2 AND t.kind = 'model_output' AND COALESCE(m.suppressed, 0) = 0
                 AND CASE WHEN json_valid(CAST(p.bytes AS TEXT))
                     THEN json_extract(CAST(p.bytes AS TEXT), '$.content.finish') IN ('reply', 'waiting') END
                 ORDER BY t.sequence DESC LIMIT 1
             ), prompts AS NOT MATERIALIZED (
                 SELECT sequence FROM timeline WHERE kind = 'message'
             ), run_states AS NOT MATERIALIZED (
                 SELECT sequence, kind FROM events WHERE session_id = ?1 AND sequence <= ?2
                   AND kind IN ('run_started', 'run_suspended', 'run_ended')
             )
             SELECT sequence FROM reply
             UNION SELECT (SELECT sequence FROM prompts WHERE sequence <= ?2 ORDER BY sequence DESC LIMIT 1)
             UNION SELECT (SELECT sequence FROM prompts WHERE sequence <= MIN(?2, ?3) ORDER BY sequence DESC LIMIT 1)
             UNION SELECT (SELECT sequence FROM prompts
                           WHERE sequence <= MIN(?2, (SELECT source_through FROM reply))
                           ORDER BY sequence DESC LIMIT 1)
             UNION SELECT MAX(sequence) FROM run_states
             UNION SELECT MAX(sequence) FROM run_states WHERE kind <> 'run_ended'",
        )?;
        let rows = query.query_map(params![session, through, delivered], |row| {
            row.get::<_, Option<i64>>(0)
        })?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// Reads the delivery boundary for each saved response in a history window.
    ///
    /// # Errors
    /// Returns an error if the model turns cannot be read.
    pub fn reply_sources(
        &self,
        session: &str,
        after: i64,
        through: i64,
    ) -> Result<Vec<(i64, i64)>, Error> {
        reply_sources(&self.connection, session, after, through)
    }

    /// Returns a reply whose work review is still pending. A live reader
    /// must keep its cursor before this event until the decision commits.
    ///
    /// # Errors
    /// Returns an error if turn history cannot be read.
    pub fn pending_reply(&self, session: &str) -> Result<Option<i64>, Error> {
        Ok(self.connection.query_row(
            "SELECT output_sequence FROM model_turns t
             JOIN events e ON e.session_id=t.session_id AND e.sequence=t.output_sequence
             JOIN payloads p ON p.digest=e.payload_digest
             WHERE t.session_id=?1 AND t.handled=0 AND e.kind='model_output'
               AND t.input_sequence=(SELECT MAX(input_sequence) FROM model_turns WHERE session_id=?1)
               AND CASE WHEN json_valid(CAST(p.bytes AS TEXT))
                        THEN json_extract(CAST(p.bytes AS TEXT),'$.content.finish')='reply' END",
            [session], |row| row.get(0),
        ).optional()?)
    }

    /// First proposal in this page that the parent may still be integrating.
    /// The next worker event after an import batch, or the end of the lease,
    /// closes this window even if the worker did not apply the proposal.
    ///
    /// # Errors
    /// Returns an error if delivery history cannot be read.
    pub fn pending_proposal_delivery(
        &self,
        session: &str,
        after: i64,
        through: i64,
    ) -> Result<Option<i64>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT e.sequence FROM events e
             JOIN implementation_proposals p ON p.result_inbox = e.inbox_ordinal
             JOIN runs r ON r.id = e.run_id AND r.status = 'leased'
             WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.sequence <= ?3
               AND e.kind = 'child_result'
               AND NOT EXISTS (
                 SELECT 1 FROM events next
                 WHERE next.session_id = e.session_id AND next.sequence > e.sequence
                   AND next.inbox_ordinal IS NULL
               )
             ORDER BY e.sequence LIMIT 1",
                params![session, after, through],
                |row| row.get(0),
            )
            .optional()?)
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
        let replies = reply_sources(&transaction, session, after, through)?;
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

fn reply_sources(
    connection: &rusqlite::Connection,
    session: &str,
    after: i64,
    through: i64,
) -> Result<Vec<(i64, i64)>, Error> {
    let mut reply_query = connection.prepare_cached(
            "SELECT t.output_sequence, t.source_through FROM conversation_prefix prefix
             JOIN model_turns t ON t.session_id = prefix.origin_session AND t.output_sequence = prefix.sequence
             WHERE prefix.session_id = ?1 AND prefix.sequence > ?2 AND prefix.sequence <= ?3
                   AND t.suppressed = 0
             UNION ALL
             SELECT output_sequence, source_through FROM model_turns
             WHERE session_id = ?1 AND output_sequence > ?2 AND output_sequence <= ?3
                   AND suppressed = 0",
        )?;
    let rows = reply_query.query_map(params![session, after, through], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
