use crate::{scheduler::require_lease, Error, Lease, Store};
use rusqlite::{params, OptionalExtension, Row, Transaction};
use sha2::{Digest, Sha256};

/// An unanswered question derived from a committed tool or waiting response.
pub struct PendingQuestion {
    /// Durable event identity within the session.
    pub sequence: i64,
    /// Model-authored question text.
    pub text: String,
    /// Optional choices encoded as a JSON list.
    pub choices: Option<String>,
    /// Whether a waiting response has ended the turn.
    pub blocking: bool,
}

// An answer belongs to a single request. A later owner message or final
// reply retires the question. A wait after ask_user keeps its original ID.
fn pending_question(
    connection: &rusqlite::Connection,
    session: &str,
) -> rusqlite::Result<Option<PendingQuestion>> {
    connection.query_row(
        "WITH owner_message AS (
            SELECT sequence FROM events WHERE session_id=?1 AND kind='message'
            ORDER BY sequence DESC LIMIT 1
        ), last_output AS (
            SELECT t.output_sequence AS seq,
                CASE WHEN json_valid(CAST(p.bytes AS TEXT)) THEN CAST(p.bytes AS TEXT) END AS response
            FROM model_turns t JOIN events e ON e.session_id=t.session_id AND e.sequence=t.output_sequence
            JOIN payloads p ON p.digest=e.payload_digest
            WHERE t.session_id=?1 AND t.handled=1 AND t.suppressed=0
              AND t.input_sequence > (SELECT sequence FROM owner_message)
            ORDER BY t.input_sequence DESC LIMIT 1
        ), asked AS (
            SELECT e.sequence AS seq, CAST(p.bytes AS TEXT) AS args
            FROM events e JOIN actions a ON a.id=e.action_id AND a.session_id=e.session_id
            JOIN payloads p ON p.digest=a.input_digest
            WHERE e.session_id=?1 AND e.kind='tool_result' AND e.sequence > (SELECT sequence FROM owner_message)
              AND a.tool='ask_user' AND a.state='succeeded' AND a.program_parent IS NULL
              AND a.turn_input_sequence > (SELECT sequence FROM owner_message)
            ORDER BY e.sequence DESC LIMIT 1
        ), decision AS (
            SELECT seq, json_extract(args,'$.text') AS prompt, json_extract(args,'$.choices') AS choices,
                EXISTS(SELECT 1 FROM last_output WHERE json_extract(response,'$.content.finish')='waiting') AS blocking
            FROM asked WHERE NOT EXISTS (SELECT 1 FROM last_output
                WHERE json_extract(response,'$.content.finish')='reply' AND last_output.seq > asked.seq)
            UNION ALL
            SELECT seq, json_extract(response,'$.content.text'), NULL, 1 FROM last_output
            WHERE json_extract(response,'$.content.finish')='waiting'
              AND NOT EXISTS (SELECT 1 FROM asked WHERE asked.seq < last_output.seq AND NOT EXISTS (
                 SELECT 1 FROM events WHERE session_id=?1 AND kind='related_finding'
                   AND message_id='answer:'||asked.seq AND sequence < last_output.seq))
        )
        SELECT seq,prompt,choices,blocking FROM decision
        WHERE NOT EXISTS (SELECT 1 FROM inbox WHERE session_id=?1 AND kind='request' AND message_id='answer:'||seq)
        ORDER BY seq DESC LIMIT 1",
        [session],
        |row| Ok(PendingQuestion {
            sequence: row.get(0)?,
            text: row.get(1)?,
            choices: row.get(2)?,
            blocking: row.get(3)?,
        }),
    ).optional()
}

/// A model event a worker may append to the session history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelEventKind {
    /// The context used for a model call.
    Input,
    /// The finalized response from a model call.
    Output,
}

impl ModelEventKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Input => "model_input",
            Self::Output => "model_output",
        }
    }
}

/// A committed session event type.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// The scheduler granted a session claim.
    RunStarted,
    /// The claim ended at an orderly boundary or was closed after expiry.
    RunEnded,
    /// An admitted goal request.
    Request,
    /// An owner's decision to reopen a goal in another attempt.
    GoalRetry,
    /// An outcome recorded by the harness for a linked child goal.
    ChildResult,
    /// Advisory context sent to this session.
    RelatedFinding,
    /// An imported inbox message.
    Message,
    /// A scheduled timer occurrence delivered through the inbox.
    Timer,
    /// Model call context.
    ModelInput,
    /// Finalized model response.
    ModelOutput,
    /// A recorded model request is being tried again after interruption.
    ModelRetry,
    /// An unanswered model request was replaced.
    ModelReplaced,
    /// The runtime replaced the older model context with a checkpoint.
    ContextCompacted,
    /// A provider rejected an unanswered input because its context was too large.
    ContextOverflow,
    /// Automatic workspace memory was saved for this source message.
    MemoryCaptured,
    /// An action committed for dispatch.
    ToolIntent,
    /// A tool outcome or recovery observation.
    ToolResult,
    /// The gateway rejected a proposed tool call before dispatch.
    ToolRejected,
    /// An ordinary work reply lacked the required advisory quality review.
    WorkReviewRequired,
    /// Qualification started against a pinned pre-change baseline.
    TaskQualificationStarted,
    /// The host declined a goal proposed by the model.
    GoalProposalRejected,
    /// The worker ended its run at a limit or a recoverable error.
    RunSuspended,
    /// A cancelled goal with no outstanding dispatches.
    GoalCancelled,
    /// A target observation saved for verification.
    EvidenceCollected,
    /// The approved checker or the coordinator recorded a verdict.
    Verification,
    /// Verification could not establish a trusted result.
    VerificationError,
    /// A goal owner appended a correction to the historical record.
    GoalCorrection,
}

impl EventKind {
    fn read(row: &Row<'_>, index: usize) -> rusqlite::Result<Self> {
        match row.get_ref(index)?.as_str()? {
            "run_started" => Ok(Self::RunStarted),
            "run_ended" => Ok(Self::RunEnded),
            "request" => Ok(Self::Request),
            "goal_retry" => Ok(Self::GoalRetry),
            "child_result" => Ok(Self::ChildResult),
            "related_finding" => Ok(Self::RelatedFinding),
            "message" => Ok(Self::Message),
            "timer" => Ok(Self::Timer),
            "model_input" => Ok(Self::ModelInput),
            "model_output" => Ok(Self::ModelOutput),
            "model_retry" => Ok(Self::ModelRetry),
            "model_replaced" => Ok(Self::ModelReplaced),
            "context_compacted" => Ok(Self::ContextCompacted),
            "context_overflow" => Ok(Self::ContextOverflow),
            "memory_captured" => Ok(Self::MemoryCaptured),
            "tool_intent" => Ok(Self::ToolIntent),
            "tool_result" => Ok(Self::ToolResult),
            "tool_rejected" => Ok(Self::ToolRejected),
            "work_review_required" => Ok(Self::WorkReviewRequired),
            "task_qualification_started" => Ok(Self::TaskQualificationStarted),
            "goal_proposal_rejected" => Ok(Self::GoalProposalRejected),
            "run_suspended" => Ok(Self::RunSuspended),
            "goal_cancelled" => Ok(Self::GoalCancelled),
            "evidence_collected" => Ok(Self::EvidenceCollected),
            "verification" => Ok(Self::Verification),
            "verification_error" => Ok(Self::VerificationError),
            "goal_correction" => Ok(Self::GoalCorrection),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

/// An immutable record in a session's ordered history.
#[derive(Debug, Eq, PartialEq, serde::Serialize)]
pub struct Event {
    /// Sequence within the session, starting at one.
    pub sequence: i64,
    /// Persisted event envelope version.
    pub schema_version: i64,
    /// Run that appended the event.
    pub run_id: i64,
    /// Kind of event.
    pub kind: EventKind,
    /// Original actor for an inbox event.
    pub actor: Option<String>,
    /// Inbox message ID, when this event came from the inbox.
    pub message_id: Option<String>,
    /// Unix millisecond time at which the event was appended.
    pub at_ms: i64,
    /// Digest of the immutable payload bytes.
    pub payload_digest: String,
    /// Goal affected by this event, if recorded.
    pub goal_id: Option<i64>,
    /// Tool action affected by this event, if recorded.
    pub action_id: Option<String>,
}

impl Event {
    pub(crate) fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            sequence: row.get(0)?,
            schema_version: row.get(1)?,
            run_id: row.get(2)?,
            kind: EventKind::read(row, 3)?,
            actor: row.get(4)?,
            message_id: row.get(5)?,
            at_ms: row.get(6)?,
            payload_digest: row.get(7)?,
            goal_id: row.get(8)?,
            action_id: row.get(9)?,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RunEvent<'a> {
    pub kind: &'static str,
    pub at_ms: i64,
    pub payload_digest: &'a str,
    pub actor: Option<&'a str>,
    pub goal_id: Option<i64>,
    pub action_id: Option<&'a str>,
}

impl Store {
    /// Reads the first delivered message from the session owner.
    ///
    /// # Errors
    /// Returns an error if the session history cannot be read.
    pub fn first_user_message(&self, session: &str) -> Result<Option<Vec<u8>>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT p.bytes FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.kind = 'message' AND e.actor = (
                 SELECT owner FROM sessions WHERE id = ?1
             ) ORDER BY e.sequence LIMIT 1",
                [session],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reads the newest delivered user message and its immutable payload.
    ///
    /// # Errors
    ///
    /// Returns an error if the session history cannot be read.
    pub fn latest_user_message(&self, session: &str) -> Result<Option<(i64, Vec<u8>)>, Error> {
        self.latest_user_message_through(session, i64::MAX)
    }

    /// Reads the newest delivered owner message at or before a session boundary.
    ///
    /// # Errors
    /// Returns an error if the session history cannot be read.
    pub fn latest_user_message_through(
        &self,
        session: &str,
        through: i64,
    ) -> Result<Option<(i64, Vec<u8>)>, Error> {
        Ok(self.connection.query_row(
            "SELECT e.sequence, p.bytes FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence <= ?2 AND e.kind = 'message' AND e.actor = (
                 SELECT owner FROM sessions WHERE id = ?1
             ) ORDER BY e.sequence DESC LIMIT 1",
            params![session, through],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?)
    }

    /// Resolves the owner source for a new model delivery batch. Multiple distinct
    /// sources or a delivery without lineage leave the batch unassociated.
    /// # Errors
    /// Returns an error if session history cannot be read.
    pub fn model_delivery_owner_source(
        &self,
        session: &str,
        previous: i64,
        delivered: i64,
    ) -> Result<Option<i64>, Error> {
        let source = self.connection.query_row(
            "WITH sources AS (
                SELECT CASE WHEN e.kind = 'message' AND e.actor = s.owner THEN e.sequence
                            WHEN e.kind = 'related_finding' AND e.actor = s.owner
                              AND e.message_id GLOB 'answer:[0-9]*' THEN (
                                  SELECT max(m.sequence) FROM events m WHERE m.session_id=e.session_id
                                   AND m.kind='message' AND m.actor=s.owner
                                   AND m.sequence < CAST(substr(e.message_id,8) AS INTEGER))
                            WHEN e.kind = 'child_result' THEN (
                                SELECT parent.owner_source
                                FROM inbox i JOIN child_results cr ON cr.inbox_ordinal = i.ordinal
                                JOIN goals child ON child.id = cr.child_goal
                                  AND child.current_attempt = cr.child_attempt
                                JOIN child_sessions link ON link.child_goal = child.id
                                JOIN goals parent ON parent.id = link.parent_goal
                                  AND parent.current_attempt = link.parent_attempt
                                JOIN requests origin ON origin.id = parent.request_id
                                WHERE i.ordinal = e.inbox_ordinal AND i.session_id = e.session_id
                                  AND i.consumed_sequence = e.sequence AND i.payload_digest = e.payload_digest
                                  AND parent.id = e.goal_id AND parent.status = 'needs_review'
                                  AND origin.session_id = s.id AND origin.actor = s.owner
                                  AND origin.source = 'harness.delegation'
                                  AND parent.owner_source = (SELECT max(m.sequence) FROM events m
                                      WHERE m.session_id = s.id AND m.kind = 'message'
                                        AND m.actor = s.owner AND m.sequence <= ?3))
                            WHEN e.kind IN ('request', 'goal_retry') THEN g.owner_source END AS source
                FROM context_deliveries d
                JOIN events e ON e.session_id = d.session_id AND e.sequence = d.sequence
                JOIN sessions s ON s.id = e.session_id
                LEFT JOIN requests r ON r.session_id = e.session_id AND r.id = CASE
                    WHEN e.kind = 'request' THEN CAST(e.message_id AS INTEGER)
                    WHEN e.kind = 'goal_retry' THEN (SELECT request_id FROM goals WHERE id = e.goal_id)
                END
                LEFT JOIN goals g ON g.request_id = r.id
                WHERE d.session_id = ?1 AND d.sequence > ?2 AND d.sequence <= ?3
            )
            SELECT CASE WHEN count(*) = count(source) AND min(source) = max(source)
                        THEN min(source) END FROM sources",
            params![session, previous, delivered],
            |row| row.get(0),
        )?;
        Ok(source)
    }

    /// Reads complete owner messages after a settled boundary, in delivery order.
    /// Returns `None` if the turn is stale or a count, size or UTF-8 limit
    /// would hide part of an instruction. Tool traffic does not use this budget.
    ///
    /// # Errors
    /// Returns an error if session history cannot be read.
    pub fn bounded_owner_messages(
        &self,
        session: &str,
        after: i64,
        through: i64,
        limit: u32,
        bytes_per_message: u32,
    ) -> Result<Option<Vec<String>>, Error> {
        let mut query = self.connection.prepare(
            "SELECT e.sequence, substr(p.bytes, 1, ?3 + 1)
             FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.kind = 'message'
             AND e.actor = (SELECT owner FROM sessions WHERE id = ?1)
             ORDER BY e.sequence LIMIT ?4 + 1",
        )?;
        let mut rows = query.query(params![session, after, bytes_per_message, limit])?;
        let mut messages = Vec::new();
        while let Some(row) = rows.next()? {
            let sequence: i64 = row.get(0)?;
            if sequence > through || messages.len() == limit as usize {
                return Ok(None);
            }
            let bytes: Vec<u8> = row.get(1)?;
            if bytes.len() > bytes_per_message as usize {
                return Ok(None);
            }
            let Ok(text) = String::from_utf8(bytes) else {
                return Ok(None);
            };
            messages.push(text);
        }
        Ok(Some(messages))
    }

    /// Reports whether a turn dispatched after the request has an unresolved outcome.
    ///
    /// # Errors
    ///
    /// Returns an error if the action history cannot be read.
    pub fn unsettled_turn_actions(&self, session: &str, after: i64) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM events e JOIN actions a ON a.id = e.action_id
             WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.kind = 'tool_intent'
             AND a.state IN ('dispatched', 'unknown'))",
            params![session, after],
            |row| row.get(0),
        )?)
    }

    /// Retrieves the terminal unverified-admission decision for exactly one user request.
    ///
    /// # Errors
    /// Returns an error when the event history cannot be read.
    pub fn task_admission_decision(
        &self,
        session: &str,
        source: i64,
    ) -> Result<Option<Vec<u8>>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT p.bytes FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.kind = 'goal_proposal_rejected'
             AND CASE WHEN json_valid(CAST(p.bytes AS TEXT)) THEN
                 json_extract(CAST(p.bytes AS TEXT), '$.task_rules') = 1
                 AND json_extract(CAST(p.bytes AS TEXT), '$.source_sequence') = ?2
                 AND json_extract(CAST(p.bytes AS TEXT), '$.unverified') = 1
                 ELSE 0 END
             ORDER BY e.sequence DESC LIMIT 1",
                params![session, source],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Counts saved task proposal rejections since the current request.
    ///
    /// A proposal for a request whose task was already accepted is not a failed
    /// qualification, so it does not count.
    ///
    /// # Errors
    ///
    /// Returns an error if the session history cannot be read.
    pub fn task_rejections(&self, session: &str, after: i64) -> Result<i64, Error> {
        self.rejections(session, after, "code IS NOT 'task_already_accepted'")
    }

    /// Counts structural and qualification rejections since the current request.
    ///
    /// Records made before rejection classes existed count toward qualification;
    /// this preserves the limit on an already exhausted historical request.
    ///
    /// # Errors
    /// Returns an error if the session history cannot be read.
    pub fn task_rejection_counts(&self, session: &str, after: i64) -> Result<(i64, i64), Error> {
        Ok(self.connection.query_row(
            "SELECT count(*) FILTER (WHERE class = 'structural'),
                    count(*) FILTER (WHERE class IS NOT 'structural')
             FROM (
                 SELECT json_extract(CAST(p.bytes AS TEXT), '$.rejection_class') AS class,
                        json_extract(CAST(p.bytes AS TEXT), '$.code') AS code
                 FROM events e JOIN payloads p ON p.digest = e.payload_digest
                 WHERE e.session_id = ?1 AND e.sequence > ?2
                 AND e.kind = 'goal_proposal_rejected'
                 AND json_extract(CAST(p.bytes AS TEXT), '$.task_rules') = 1
             ) WHERE code IS NOT 'task_already_accepted'",
            params![session, after],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// Counts proposals for an already accepted task since its latest brief or repair.
    ///
    /// # Errors
    ///
    /// Returns an error if the session history cannot be read.
    pub fn repeated_task_proposals(&self, session: &str, after: i64) -> Result<i64, Error> {
        let delivered: i64 = self.connection.query_row(
            "SELECT COALESCE(MAX(sequence), 0) FROM events
             WHERE session_id = ?1 AND kind IN ('request', 'goal_retry')",
            [session],
            |row| row.get(0),
        )?;
        self.rejections(
            session,
            after.max(delivered),
            "code IS 'task_already_accepted'",
        )
    }

    fn rejections(&self, session: &str, after: i64, code: &str) -> Result<i64, Error> {
        Ok(self.connection.query_row(
            &format!(
                "SELECT count(*) FROM (
                     SELECT json_extract(CAST(p.bytes AS TEXT), '$.code') AS code
                     FROM events e JOIN payloads p ON p.digest = e.payload_digest
                     WHERE e.session_id = ?1 AND e.sequence > ?2
                     AND e.kind = 'goal_proposal_rejected'
                     AND json_extract(CAST(p.bytes AS TEXT), '$.task_rules') = 1
                 ) WHERE {code}"
            ),
            params![session, after],
            |row| row.get(0),
        )?)
    }

    /// Reports whether a user message is ready for delivery at the next boundary.
    ///
    /// # Errors
    ///
    /// Returns an error if the inbox cannot be read.
    pub fn user_message_pending(&self, session: &str) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM deliverable_inbox i
             WHERE i.session_id = ?1 AND i.consumed_sequence IS NULL AND i.kind = 'message'
             AND NOT EXISTS (SELECT 1 FROM deferred_messages d WHERE d.inbox_ordinal = i.ordinal AND d.released = 0))",
            [session],
            |row| row.get(0),
        )?)
    }

    /// Reads the arrival time of the first inbox item in a session.
    /// # Errors
    /// Returns an error if the database rejects the read.
    pub fn first_inbox_arrival(&self, session: &str) -> Result<Option<i64>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT arrived_at_ms FROM inbox WHERE session_id = ?1 ORDER BY ordinal LIMIT 1",
                [session],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reads when a delivered message entered the inbox.
    ///
    /// # Errors
    /// Returns an error if the message history cannot be read.
    pub fn message_arrival(&self, session: &str, sequence: i64) -> Result<Option<i64>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT i.arrived_at_ms FROM events e JOIN inbox i ON i.ordinal = e.inbox_ordinal
             WHERE e.session_id = ?1 AND e.sequence = ?2 AND e.kind = 'message'",
                params![session, sequence],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Queues advisory context for an owned session without requesting an activation.
    ///
    /// # Errors
    /// Returns an error for an unauthorized session or a failed write.
    pub fn enqueue_finding(
        &mut self,
        message: &crate::Message<'_>,
        now_ms: i64,
    ) -> Result<bool, Error> {
        self.queue_finding(message, now_ms, false, None)
    }

    /// Delivers a trusted host finding that wakes its owned session once.
    ///
    /// # Errors
    /// Returns an error for an unauthorized session or a failed write.
    pub fn enqueue_waking_finding(
        &mut self,
        message: &crate::Message<'_>,
        now_ms: i64,
    ) -> Result<bool, Error> {
        self.queue_finding(message, now_ms, true, None)
    }

    /// Reads the current decision from durable session history.
    /// # Errors
    /// Returns an error if session history cannot be read.
    pub fn pending_question(&self, session: &str) -> Result<Option<PendingQuestion>, Error> {
        Ok(pending_question(&self.connection, session)?)
    }

    /// Enqueues an answer at the next worker boundary if the question is still open.
    /// # Errors
    /// Returns an error on unauthorized access or storage failure.
    pub fn answer_question(
        &mut self,
        session: &str,
        actor: &str,
        sequence: i64,
        text: &str,
        now_ms: i64,
    ) -> Result<bool, Error> {
        crate::require_value(text, "answer")?;
        let payload =
            serde_json::json!({"user_answer": text, "question_sequence": sequence}).to_string();
        let id = format!("answer:{sequence}");
        self.queue_finding(
            &crate::Message {
                session,
                actor,
                id: &id,
                payload: payload.as_bytes(),
            },
            now_ms,
            true,
            Some(sequence),
        )
    }

    fn queue_finding(
        &mut self,
        message: &crate::Message<'_>,
        now_ms: i64,
        wakes: bool,
        question: Option<i64>,
    ) -> Result<bool, Error> {
        crate::require_value(message.id, "finding ID")?;
        if question.is_none() && message.id.starts_with("answer:") {
            return Err(Error::InvalidInput("reserved answer ID"));
        }
        let transaction = self.write()?;
        let authorized: bool = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM sessions WHERE id = ?1 AND owner = ?2)",
            rusqlite::params![message.session, message.actor],
            |row| row.get(0),
        )?;
        if !authorized {
            return Err(Error::GoalUnavailable);
        }
        if let Some(sequence) = question {
            // Validate and enqueue under the same write lock. Two clients cannot
            // both answer, even when the worker imports the first answer immediately.
            let superseded: bool = transaction.query_row(
                "SELECT EXISTS (SELECT 1 FROM deliverable_inbox i
                 WHERE i.session_id=?1 AND i.kind='message' AND i.consumed_sequence IS NULL
                   AND NOT EXISTS (SELECT 1 FROM deferred_messages d WHERE d.inbox_ordinal=i.ordinal AND d.released=0))",
                [message.session], |row| row.get(0))?;
            if superseded
                || pending_question(&transaction, message.session)?
                    .is_none_or(|open| open.sequence != sequence)
            {
                return Ok(false);
            }
        }
        let digest = save_payload(&transaction, message.payload)?;
        let inserted = transaction.execute(
            "INSERT INTO inbox (session_id, kind, message_id, actor, payload_digest, arrived_at_ms)
             VALUES (?1, 'request', ?2, ?3, ?4, ?5)
             ON CONFLICT (session_id, kind, message_id) DO NOTHING",
            rusqlite::params![message.session, message.id, message.actor, digest, now_ms],
        )?;
        if inserted == 1 {
            transaction.execute(
                "INSERT INTO related_findings (inbox_ordinal, wakes) VALUES (last_insert_rowid(), ?1)",
                [wakes],
            )?;
            if wakes {
                crate::activations::queue_activation(
                    &transaction,
                    message.session,
                    now_ms,
                    crate::ActivationReason::Inbox,
                )?;
            }
        }
        transaction.commit()?;
        Ok(inserted == 1)
    }

    /// Counts advisory records awaiting import for the session.
    ///
    /// # Errors
    /// Returns an error if the store cannot read the queue.
    pub fn pending_findings(&self, session: &str) -> Result<u32, Error> {
        Ok(self.connection.query_row(
            "SELECT count(*) FROM deliverable_inbox i JOIN related_findings f ON f.inbox_ordinal = i.ordinal
             WHERE i.session_id = ?1 AND i.consumed_sequence IS NULL",
            [session], |row| row.get(0),
        )?)
    }

    /// Appends waiting messages and records their delivery in one transaction.
    ///
    /// The worker calls this before a model call. Messages that arrive after
    /// the transaction are available at the next boundary.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease is stale or the database rejects the import.
    pub fn import_inbox(&mut self, lease: &Lease, now_ms: i64) -> Result<usize, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let count = transaction.execute(
            "WITH previous AS (
                 SELECT COALESCE(MAX(sequence), 0) AS sequence FROM events WHERE session_id = ?1
             )
             INSERT INTO events (session_id, sequence, schema_version, run_id, kind, actor,
                                 message_id, inbox_ordinal, at_ms, payload_digest, goal_id)
             SELECT inbox.session_id, previous.sequence + ROW_NUMBER() OVER (ORDER BY inbox.ordinal),
                    1, ?2, CASE WHEN a.retry_inbox IS NOT NULL THEN 'goal_retry'
                                WHEN c.inbox_ordinal IS NOT NULL THEN 'child_result'
                                WHEN f.inbox_ordinal IS NOT NULL THEN 'related_finding'
                                ELSE inbox.kind END,
                    inbox.actor, inbox.message_id, inbox.ordinal, ?3, inbox.payload_digest,
                    COALESCE(a.goal_id, link.parent_goal, inbox.timer_goal_id)
             FROM deliverable_inbox inbox CROSS JOIN previous
             LEFT JOIN goal_attempts a ON a.retry_inbox = inbox.ordinal
             LEFT JOIN related_findings f ON f.inbox_ordinal = inbox.ordinal
             LEFT JOIN child_results c ON c.inbox_ordinal = inbox.ordinal
             LEFT JOIN child_sessions link ON link.child_goal = c.child_goal
             WHERE inbox.session_id = ?1 AND inbox.consumed_sequence IS NULL
               AND NOT EXISTS (SELECT 1 FROM deferred_messages d WHERE d.inbox_ordinal = inbox.ordinal AND d.released = 0)",
            params![lease.session(), lease.run_id(), now_ms],
        )?;
        transaction.execute(
            "UPDATE inbox
             SET consumed_sequence = (SELECT sequence FROM events WHERE inbox_ordinal = inbox.ordinal)
             WHERE session_id = ?1 AND consumed_sequence IS NULL
               AND ordinal IN (SELECT ordinal FROM deliverable_inbox
                               WHERE session_id = ?1 AND consumed_sequence IS NULL
                               AND NOT EXISTS (SELECT 1 FROM deferred_messages d
                                   WHERE d.inbox_ordinal = deliverable_inbox.ordinal AND d.released = 0))",
            [lease.session()],
        )?;
        transaction.commit()?;
        Ok(count)
    }

    /// Appends a model event and returns its committed sequence.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease is stale or the database rejects the append.
    pub fn append_model_event(
        &mut self,
        lease: &Lease,
        kind: ModelEventKind,
        payload: &[u8],
        now_ms: i64,
    ) -> Result<i64, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let digest = save_worker_payload(&transaction, kind.as_str(), payload)?;
        let sequence = append_run_event(
            &transaction,
            lease,
            RunEvent {
                kind: kind.as_str(),
                at_ms: now_ms,
                payload_digest: &digest,
                actor: None,
                goal_id: None,
                action_id: None,
            },
        )?;
        transaction.commit()?;
        Ok(sequence)
    }

    /// Reads events after the supplied sequence, ordered by delivery.
    ///
    /// Pass zero to replay from the start.
    ///
    /// # Errors
    ///
    /// Returns an error if the history cannot be read.
    pub fn events(&self, session: &str, after: i64) -> Result<Vec<Event>, Error> {
        self.read_events(session, after, -1)
    }

    /// Returns the most recent event sequence, or zero for empty history.
    ///
    /// # Errors
    /// Returns an error if storage cannot read the boundary.
    pub fn event_cursor(&self, session: &str) -> Result<i64, Error> {
        Ok(self.connection.query_row(
            "SELECT ifnull(max(sequence), 0) FROM events WHERE session_id = ?1",
            [session],
            |row| row.get(0),
        )?)
    }

    /// Reads a bounded page of events after the given sequence.
    ///
    /// # Errors
    ///
    /// Returns an error if the history cannot be read.
    pub fn events_page(&self, session: &str, after: i64, limit: u32) -> Result<Vec<Event>, Error> {
        self.read_events(session, after, i64::from(limit))
    }

    fn read_events(&self, session: &str, after: i64, limit: i64) -> Result<Vec<Event>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT sequence, schema_version, run_id, kind, actor, message_id, at_ms, payload_digest,
                    goal_id, action_id
             FROM events WHERE session_id = ?1 AND sequence > ?2 ORDER BY sequence LIMIT ?3",
        )?;
        let rows = statement.query_map(params![session, after, limit], Event::read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Loads the original bytes for a payload digest.
    ///
    /// # Errors
    ///
    /// Returns an error if the digest is absent or the payload cannot be read.
    pub fn payload(&self, digest: &str) -> Result<Vec<u8>, Error> {
        Ok(self.connection.query_row(
            "SELECT bytes FROM payloads WHERE digest = ?1",
            [digest],
            |row| row.get(0),
        )?)
    }
}

// The caller checks the lease within this same write transaction.
pub(crate) fn append_run_event(
    transaction: &Transaction<'_>,
    lease: &Lease,
    event: RunEvent<'_>,
) -> Result<i64, Error> {
    append_session_event(transaction, lease.session(), lease.run_id(), event)
}

// The scheduler may append lifecycle records for a run it changes in this
// transaction. All worker records must go through the lease-checked caller.
pub(crate) fn append_session_event(
    transaction: &Transaction<'_>,
    session: &str,
    run_id: i64,
    event: RunEvent<'_>,
) -> Result<i64, Error> {
    Ok(transaction.query_row(
        "INSERT INTO events (session_id, sequence, schema_version, run_id, kind, at_ms,
                             payload_digest, actor, goal_id, action_id)
         SELECT ?1, COALESCE(MAX(sequence),
             (SELECT through_sequence FROM conversation_forks WHERE session_id = ?1), 0) + 1,
             1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
         FROM events WHERE session_id = ?1 RETURNING sequence",
        params![
            session,
            run_id,
            event.kind,
            event.at_ms,
            event.payload_digest,
            event.actor,
            event.goal_id,
            event.action_id
        ],
        |row| row.get(0),
    )?)
}

pub(crate) fn save_payload(transaction: &Transaction<'_>, payload: &[u8]) -> Result<String, Error> {
    persist_payload(transaction, payload, None)
}

pub(crate) fn save_worker_payload(
    transaction: &Transaction<'_>,
    kind: &str,
    payload: &[u8],
) -> Result<String, Error> {
    let parts = match kind {
        "model_input" | "context_compacted" => crate::snapshots::parts(payload),
        _ => None,
    };
    persist_payload(transaction, payload, parts)
}

fn persist_payload(
    transaction: &Transaction<'_>,
    payload: &[u8],
    parts: Option<Vec<&[u8]>>,
) -> Result<String, Error> {
    let digest = payload_digest(payload);
    // The same bytes may already exist inline, including before the upgrade.
    if payload.len() >= crate::snapshots::MIN_SNAPSHOT
        && transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM payloads WHERE digest = ?1 AND bytes = ?2)",
            params![digest, payload],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Ok(digest);
    }
    let manifest = parts
        .map(|parts| crate::snapshots::manifest(transaction, &parts))
        .transpose()?;
    transaction.execute(
        "INSERT INTO payload_records (digest, bytes, chunked) VALUES (?1, ?2, ?3) ON CONFLICT (digest) DO NOTHING",
        params![digest, manifest.as_deref().unwrap_or(payload), manifest.is_some()],
    )?;
    Ok(digest)
}

pub(crate) fn payload_digest(payload: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(payload))
}

/// Measured usage for model responses stored in a session (not its inherited history).
#[derive(Debug, Eq, PartialEq)]
pub struct ConversationUsage {
    /// Number of saved model responses, including tool proposals, summaries, routing classifications and suppressed replies.
    pub responses: u64,
    /// Total positive input-token measurements.
    pub input_tokens: u64,
    /// Responses with a positive input-token measurement.
    pub input_measurements: u64,
    /// Total positive output-token measurements.
    pub output_tokens: u64,
    /// Responses with a positive output-token measurement.
    pub output_measurements: u64,
    /// Input tokens reported as cache reads.
    pub cached_input_tokens: u64,
    /// Responses containing a valid saved cache-read count.
    pub cached_input_measurements: u64,
    /// Input tokens reported as cache writes.
    pub cache_write_tokens: u64,
    /// Responses containing a valid saved cache-write count.
    pub cache_write_measurements: u64,
}

impl Store {
    /// Reads aggregate reported usage without loading response bodies.
    /// Zero or absent usage is not a measurement. Inherited replies and
    /// calls that did not save a model response are excluded.
    /// # Errors
    /// Returns an error if storage cannot read the response records.
    pub fn conversation_usage(&self, session: &str) -> Result<ConversationUsage, Error> {
        Ok(self.connection.query_row(
            "WITH responses AS (
                 SELECT CASE
                   WHEN e.kind = 'model_output' THEN CAST(p.bytes AS TEXT)
                   WHEN json_valid(CAST(p.bytes AS TEXT)) THEN
                     CASE WHEN json_type(CAST(p.bytes AS TEXT), '$.summary_response') = 'object'
                       THEN json_extract(CAST(p.bytes AS TEXT), '$.summary_response') END
                   END AS response
                 FROM events e JOIN payloads p ON p.digest = e.payload_digest
                 WHERE e.session_id = ?1 AND e.kind IN ('model_output', 'context_compacted')
                 UNION ALL
                 SELECT CAST(p.bytes AS TEXT)
                 FROM model_routes r JOIN payloads p ON p.digest = r.response_digest
                 WHERE r.session_id = ?1
             ), usage AS (
                 SELECT
                   CASE WHEN json_valid(response) THEN json_extract(response, '$.usage.input_tokens') END AS input,
                   CASE WHEN json_valid(response) THEN json_extract(response, '$.usage.output_tokens') END AS output,
                   CASE WHEN json_valid(response) THEN json_extract(response, '$.usage.cached_input_tokens') END AS cached,
                   CASE WHEN json_valid(response) THEN json_extract(response, '$.usage.cache_write_tokens') END AS written
                 FROM responses WHERE response IS NOT NULL
             ), measured AS (
                 SELECT
                   CASE WHEN typeof(input) = 'integer' AND input BETWEEN 1 AND 4294967295 THEN input END AS input,
                   CASE WHEN typeof(output) = 'integer' AND output BETWEEN 1 AND 4294967295 THEN output END AS output,
                   CASE WHEN typeof(input) = 'integer' AND input BETWEEN 1 AND 4294967295
                     AND typeof(cached) = 'integer' AND cached BETWEEN 0 AND input THEN cached END AS cached,
                   CASE WHEN typeof(input) = 'integer' AND input BETWEEN 1 AND 4294967295
                     AND typeof(written) = 'integer' AND written BETWEEN 0 AND input
                     AND (cached IS NULL OR (typeof(cached) = 'integer' AND cached BETWEEN 0 AND input - written))
                     THEN written END AS written
                 FROM usage
             )
             SELECT count(*), coalesce(sum(input), 0), count(input), coalesce(sum(output), 0), count(output),
               coalesce(sum(cached), 0), count(cached), coalesce(sum(written), 0), count(written)
             FROM measured",
            [session],
            |row| {
                let measured = |index| {
                    let value: i64 = row.get(index)?;
                    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
                };
                Ok(ConversationUsage {
                    responses: measured(0)?,
                    input_tokens: measured(1)?,
                    input_measurements: measured(2)?,
                    output_tokens: measured(3)?,
                    output_measurements: measured(4)?,
                    cached_input_tokens: measured(5)?,
                    cached_input_measurements: measured(6)?,
                    cache_write_tokens: measured(7)?,
                    cache_write_measurements: measured(8)?,
                })
            },
        )?)
    }
}
