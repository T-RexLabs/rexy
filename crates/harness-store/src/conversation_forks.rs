use crate::{admission::session_owner, ContextRecord, Error, Event, Store};
use rusqlite::{params, OptionalExtension, Transaction};

impl Store {
    /// Starts a session with the text conversation through a saved reply.
    ///
    /// Earlier messages retain their original sequence. The new session owns
    /// its later events, delivery state, and actions.
    ///
    /// # Errors
    /// Returns an error for an unavailable source, invalid reply, conflicting
    /// target, or failed database write.
    pub fn fork_conversation(
        &mut self,
        actor: &str,
        source: &str,
        through: i64,
        target: &str,
    ) -> Result<(), Error> {
        crate::require_value(target, "session ID")?;
        if through <= 0 || source == target {
            return Err(Error::InvalidInput("fork point"));
        }

        let transaction = self.write()?;
        if session_owner(&transaction, source)?.as_deref() != Some(actor) {
            return Err(Error::GoalUnavailable);
        }
        if let Some(owner) = session_owner(&transaction, target)? {
            let same_fork = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM conversation_forks
                 WHERE session_id = ?1 AND source_session = ?2 AND through_sequence = ?3)",
                params![target, source, through],
                |row| row.get::<_, bool>(0),
            )?;
            if owner == actor && same_fork {
                return Ok(());
            }
            return Err(Error::InvalidInput("fork target already exists"));
        }

        let source_through = transaction
            .query_row(
                "SELECT t.source_through FROM model_turns t
             JOIN events e ON e.session_id = t.session_id AND e.sequence = t.output_sequence
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE t.output_sequence = ?2 AND t.suppressed = 0 AND t.session_id = COALESCE(
                 (SELECT origin_session FROM conversation_prefix
                  WHERE session_id = ?1 AND sequence = ?2), ?1
             ) AND CASE WHEN json_valid(CAST(p.bytes AS TEXT))
                        THEN json_extract(CAST(p.bytes AS TEXT), '$.content.finish') IN ('reply', 'waiting')
                        ELSE 0 END",
                params![source, through],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        let source_through =
            source_through.ok_or(Error::InvalidInput("fork point must be a saved reply"))?;

        transaction.execute(
            "INSERT INTO sessions (id, owner) VALUES (?1, ?2)",
            params![target, actor],
        )?;
        transaction.execute(
            "INSERT INTO conversation_forks VALUES (?1, ?2, ?3)",
            params![target, source, through],
        )?;
        transaction.execute(
            "INSERT INTO session_preferences (session_id, name, value)
             SELECT ?1, name, value FROM session_preferences WHERE session_id = ?2",
            params![target, source],
        )?;
        // Prefix rows reference immutable original events, including when
        // branching from a reply that was itself inherited.
        transaction.execute(
            "INSERT INTO conversation_prefix (session_id, sequence, origin_session)
             SELECT ?1, prefix.sequence, prefix.origin_session FROM conversation_prefix prefix
             JOIN events e ON e.session_id = prefix.origin_session AND e.sequence = prefix.sequence
             WHERE prefix.session_id = ?2 AND prefix.sequence <= ?3
               AND (e.kind <> 'message' OR e.sequence <= ?4)
             UNION ALL
             SELECT ?1, e.sequence, e.session_id FROM events e
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?2 AND e.sequence <= ?3 AND
                 CASE
                     WHEN e.kind = 'message' THEN e.sequence <= ?4
                     WHEN e.kind = 'model_output' AND json_valid(CAST(p.bytes AS TEXT))
                          AND NOT EXISTS (SELECT 1 FROM model_turns t WHERE t.session_id = e.session_id
                                          AND t.output_sequence = e.sequence AND t.suppressed = 1)
                         THEN json_extract(CAST(p.bytes AS TEXT), '$.content.finish') IN ('reply', 'waiting')
                     ELSE 0
                 END",
            params![target, source, through, source_through],
        )?;
        name_fork(&transaction, source, target)?;
        transaction.commit()?;
        Ok(())
    }

    /// Reads inherited conversation events, with their original session IDs.
    ///
    /// # Errors
    /// Returns an error if the history cannot be read.
    pub fn inherited_conversation_page(
        &self,
        session: &str,
        after: i64,
        limit: u32,
    ) -> Result<Vec<(String, Event)>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT e.sequence, e.schema_version, e.run_id, e.kind, e.actor, e.message_id,
                    e.at_ms, e.payload_digest, e.goal_id, e.action_id, prefix.origin_session
             FROM conversation_prefix prefix
             JOIN events e ON e.session_id = prefix.origin_session AND e.sequence = prefix.sequence
             WHERE prefix.session_id = ?1 AND prefix.sequence > ?2
             ORDER BY prefix.sequence LIMIT ?3",
        )?;
        let rows = statement.query_map(params![session, after, limit], |row| {
            Ok((row.get(10)?, Event::read(row)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Reads the latest inherited sequence, if this session is a fork.
    ///
    /// # Errors
    /// Returns an error if the fork point cannot be read.
    pub fn fork_boundary(&self, session: &str) -> Result<Option<i64>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT through_sequence FROM conversation_forks WHERE session_id = ?1",
                [session],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn inherited_context(
        &self,
        session: &str,
        limit: u32,
        bytes_per_record: u32,
    ) -> Result<Vec<ContextRecord>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT e.sequence, e.kind, substr(p.bytes, 1, ?3), length(p.bytes) > ?3
             FROM conversation_prefix prefix
             JOIN events e ON e.session_id = prefix.origin_session AND e.sequence = prefix.sequence
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE prefix.session_id = ?1 ORDER BY prefix.sequence DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![session, limit, bytes_per_record], |row| {
            Ok(ContextRecord {
                sequence: row.get(0)?,
                kind: row.get(1)?,
                bytes: row.get(2)?,
                truncated: row.get(3)?,
                delivery: false,
                goal_id: None,
                action_id: None,
                action_state: None,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn name_fork(transaction: &Transaction<'_>, source: &str, target: &str) -> Result<(), Error> {
    let title: Option<String> = transaction
        .query_row(
            "SELECT title FROM session_titles WHERE session_id = ?1",
            [source],
            |row| row.get(0),
        )
        .optional()?;
    let source_title = title.as_deref().unwrap_or(source);
    let label = "Fork of ";
    let available = 160 - label.len();
    let end = source_title
        .char_indices()
        .find(|(index, character)| index + character.len_utf8() > available)
        .map_or(source_title.len(), |(index, _)| index);
    let title = format!("{label}{}", &source_title[..end]);
    transaction.execute(
        "INSERT INTO session_titles (session_id, title) VALUES (?1, ?2)",
        params![target, title],
    )?;
    Ok(())
}
