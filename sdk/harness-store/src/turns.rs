use crate::{
    activations::queue_activation,
    history::{append_run_event, save_worker_payload, RunEvent},
    scheduler::{close_run, require_lease},
    ActivationReason, Error, Lease, RunOutcome, Store,
};
use rusqlite::{params, OptionalExtension, Row};

/// Current execution activity for an advisory work review.
pub struct ReviewActivity {
    /// Rejected replies for this owner request, including previous runs.
    pub rejections: u32,
    /// True on the first follow-up after a rejected reply.
    pub retrying: bool,
    /// Responses in this run since the latest progress or rejection.
    pub calls: u32,
    /// Last applied edit or review boundary in the current interval.
    pub boundary: i64,
    /// Most recent distinct applied edit in this run after the review boundary.
    pub edit: Option<i64>,
    /// First confirmed process failure in the interval.
    pub first_failure: Option<i64>,
    /// First confirmed successful process exit in the interval.
    pub first_success: Option<i64>,
    /// Most recent confirmed process failure.
    pub failed: Option<i64>,
    /// Most recent confirmed successful process exit.
    pub passed: Option<i64>,
    /// Latest model output in this interval, for retaining its complete tool batch.
    pub latest: Option<i64>,
    /// First request after reopening a suspended work review.
    pub resumed: bool,
}

/// Stable task IDs from the worker's advisory review of one session goal.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ReviewProgress {
    /// Original owner message for the goal.
    pub goal: i64,
    /// Active tasks still awaiting completion at the first rejection.
    pub pending: Vec<usize>,
    /// Active tasks with accepted completion observations.
    pub done: std::collections::BTreeSet<usize>,
}

impl ReviewProgress {
    fn advance(&mut self, current: Self) -> bool {
        // Freeze the first set so adding, renaming or cycling tasks cannot
        // replenish retries. Only newly completed work earns another turn.
        if self.goal != current.goal || !self.done.is_subset(&current.done) {
            return false;
        }
        let advanced = self
            .pending
            .iter()
            .any(|id| current.done.contains(id) && !self.done.contains(id));
        if advanced {
            self.done = current.done;
        }
        advanced
    }
}

/// A handled work update or the first handled turn for an owner request.
pub struct PlanUpdate {
    /// Stable source message in the same session.
    pub source: i64,
    /// Saved response sequence.
    pub sequence: i64,
    /// Worker attempt that produced the response.
    pub run: i64,
    /// Original progress JSON, independent of the model context window.
    /// Absent if the request selected a goal without a plan update.
    pub progress: Option<String>,
}

impl Store {
    /// Read committed plan updates in turn order, excluding rejected or superseded replies.
    /// Include each new request once even if the model only replies with text.
    /// # Errors
    /// Returns an error if the session history cannot be read.
    pub fn plan_updates(&self, session: &str, after: i64) -> Result<(i64, Vec<PlanUpdate>), Error> {
        let mut query = self.connection.prepare_cached(
            "SELECT t.input_sequence, t.output_sequence, e.run_id,
              CASE WHEN json_valid(CAST(p.bytes AS TEXT))
                THEN CASE WHEN json_extract(CAST(p.bytes AS TEXT), '$.content.finish')='work'
                     THEN json_extract(CAST(p.bytes AS TEXT), '$.content.progress') END END
             FROM model_turns t JOIN events e ON e.session_id=t.session_id AND e.sequence=t.output_sequence
             JOIN payloads p ON p.digest=e.payload_digest
             WHERE t.session_id=?1 AND t.input_sequence>?2 AND t.handled=1 AND t.suppressed=0
               AND e.kind='model_output' ORDER BY t.input_sequence"
        )?;
        let mut owner = self.connection.prepare_cached(
            "SELECT max(sequence) FROM events WHERE session_id=?1 AND sequence<?2 AND sequence>?3
             AND kind='message' AND actor=(SELECT owner FROM sessions WHERE id=?1)",
        )?;
        let mut cursor = after;
        let mut updates = Vec::new();
        let mut rows = query.query(params![session, after])?;
        while let Some(row) = rows.next()? {
            let progress: Option<String> = row.get(3)?;
            // A work response needs its original request even on a later turn.
            // Other turns only need to surface a newly handled owner message.
            let since = if progress.is_some() { 0 } else { cursor };
            cursor = row.get(0)?;
            let source: Option<i64> =
                owner.query_row(params![session, cursor, since], |r| r.get(0))?;
            if let Some(source) = source {
                updates.push(PlanUpdate {
                    source,
                    sequence: row.get(1)?,
                    run: row.get(2)?,
                    progress,
                });
            }
        }
        Ok((cursor, updates))
    }
}

/// How the worker will handle the stored provider response.
#[derive(Clone, Copy)]
enum Handling {
    Process,
    Retry,
    Superseded,
}

/// The latest durable model call and subsequent handling state.
#[derive(Debug, Eq, PartialEq)]
pub struct ModelTurn {
    /// Sequence of the event with the exact model request.
    pub input_sequence: i64,
    /// Most recent context event included in the model request.
    pub source_through: i64,
    /// Owner message selected when this request was assembled, if recorded.
    pub owner_source: Option<i64>,
    /// Sequence of the finalized response, if the provider returned one.
    pub output_sequence: Option<i64>,
    /// Whether the worker handled every proposal from this response.
    pub handled: bool,
    /// Whether a handled tool turn needs another model call.
    pub followup: bool,
}

/// A model-authored proposal that the host has asked the model to revise.
pub struct PendingTaskDraft {
    /// Saved response event sequence, used as the revision identity.
    pub sequence: i64,
    /// Exact saved model response; never contains reviewer-only probes.
    pub response: Vec<u8>,
    /// Saved rejection that permits the proposal to be revised.
    pub rejection: Vec<u8>,
}

/// Identity of a deferred qualification against the captured pre-change workspace.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct TaskQualification {
    /// User request that authorizes work.
    pub source_sequence: i64,
    /// Model response that triggered qualification (proposal or first work action).
    pub proposal_sequence: i64,
    /// Identity of the immutable workspace baseline.
    pub baseline_revision: String,
    /// True when the host, rather than the work model, owns the plan.
    pub host_owned: bool,
}

/// One bounded context record from the durable event log.
#[derive(Debug)]
pub struct ContextRecord {
    /// Sequence used to bind the projection to the event log.
    pub sequence: i64,
    /// Model-facing event kind. Validated owner replies use `user_answer`.
    pub kind: String,
    /// Goal affected by this record.
    pub goal_id: Option<i64>,
    /// Prefix of the persisted payload, limited by the caller.
    pub bytes: Vec<u8>,
    /// Whether the prefix omitted part of the persisted payload.
    pub truncated: bool,
    /// Whether this record came from the inbox.
    pub delivery: bool,
    /// Action that produced this record, when present.
    pub action_id: Option<String>,
    /// Recorded disposition of the tool action.
    pub action_state: Option<String>,
}

/// The bounded history selected for a new model request.
#[derive(Debug)]
pub struct ModelContext {
    /// Events in source order.
    pub records: Vec<ContextRecord>,
    /// Recent settled conversation to keep ahead of ordinary tool history.
    pub conversation: Vec<i64>,
}

/// SQL that keeps the start and end of a payload longer than `?3` bytes, with
/// a marker between them that counts the omitted bytes. The marker of a tool
/// result also names the tool that retrieves the full result.
macro_rules! clipped_payload {
    () => {
        "CASE WHEN length(p.bytes) <= ?3 THEN p.bytes ELSE CAST(
            substr(p.bytes, 1, ?3 / 2)
            || char(10) || '[... ' || (length(p.bytes) - ?3) || ' bytes omitted'
            || CASE WHEN e.kind = 'tool_result'
                    THEN '; session.tool_result can retrieve the full result' ELSE '' END
            || ' ...]' || char(10)
            || substr(p.bytes, -(?3 - ?3 / 2)) AS BLOB) END"
    };
}

// Both context paths must distinguish a validated decision from advisory
// data. Only answer_question can enqueue the reserved ID for an open question.
macro_rules! context_kind {
    () => {
        "CASE WHEN e.kind = 'related_finding'
               AND e.message_id GLOB 'answer:[1-9]*'
               AND e.message_id = 'answer:' || CAST(substr(e.message_id,8) AS INTEGER)
               AND e.actor = (SELECT owner FROM sessions WHERE id=e.session_id)
               AND EXISTS (SELECT 1 FROM related_findings f
                           WHERE f.inbox_ordinal=e.inbox_ordinal AND f.wakes=1)
               THEN 'user_answer' ELSE e.kind END"
    };
}

// A bounded child request must carry the same call identity as continuous
// conversation history. A result alone cannot reconstruct a native call.
macro_rules! context_payload {
    () => {
        concat!(
            "CASE WHEN e.kind = 'tool_intent' THEN CAST(json_object(
                        'name', a.tool, 'arguments', CAST(substr(p.bytes, 1, ?3) AS TEXT),
                        'turn_input_sequence', a.turn_input_sequence,
                        'origin', CASE WHEN a.operator_command IS NOT NULL THEN 'operator'
                                       WHEN a.turn_input_sequence IS NOT NULL THEN 'model' ELSE 'goal' END
                    ) AS BLOB) ELSE ",
            clipped_payload!(),
            " END"
        )
    };
}

const CONTEXT_SELECT: &str = concat!(
    "SELECT e.sequence, ", context_kind!(), ",
      COALESCE(e.goal_id, CASE WHEN e.kind = 'request' THEN (
          SELECT g.id FROM goals g WHERE g.request_id = CAST(e.message_id AS INTEGER)
      ) END),
      ",
    context_payload!(),
    ", length(p.bytes) > ?3,
      delivery.sequence IS NOT NULL, e.action_id, a.state
      FROM events e JOIN payloads p ON p.digest = e.payload_digest
      LEFT JOIN context_deliveries delivery ON delivery.session_id = e.session_id AND delivery.sequence = e.sequence
      LEFT JOIN actions a ON a.id = e.action_id
      LEFT JOIN goals action_goal ON action_goal.id = a.goal_id
      WHERE e.session_id = ?1 AND a.program_parent IS NULL AND (
         (e.kind = 'tool_intent' AND a.turn_input_sequence IS NOT NULL AND EXISTS (
             SELECT 1 FROM child_sessions c WHERE c.session_id = e.session_id))
         OR e.kind IN (
         'request', 'message', 'timer', 'goal_retry', 'child_result', 'model_output', 'tool_result',
         'tool_rejected', 'goal_proposal_rejected', 'related_finding', 'work_review_required'
      )) AND (e.kind <> 'tool_result' OR a.turn_input_sequence IS NOT NULL OR a.operator_command IS NOT NULL
             OR a.attempt_number = action_goal.current_attempt)
      AND NOT EXISTS (SELECT 1 FROM model_turns t WHERE t.session_id = e.session_id
                      AND t.output_sequence = e.sequence AND t.suppressed = 1)"
);

impl Store {
    /// Reads the latest worker model turn for this session.
    ///
    /// # Errors
    ///
    /// Returns an error if the storage read fails.
    pub fn latest_model_turn(&self, session: &str) -> Result<Option<ModelTurn>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT input_sequence, source_through, output_sequence, handled, followup, owner_source
             FROM model_turns WHERE session_id = ?1 ORDER BY input_sequence DESC LIMIT 1",
                [session],
                |row| {
                    Ok(ModelTurn {
                        input_sequence: row.get(0)?,
                        source_through: row.get(1)?,
                        output_sequence: row.get(2)?,
                        handled: row.get(3)?,
                        followup: row.get(4)?,
                        owner_source: row.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// Returns the last handled output for the same delivered input before this turn.
    /// Suppressed responses did not take effect and are skipped.
    ///
    /// # Errors
    /// Returns an error if the storage read fails.
    pub fn preceding_handled_output(
        &self,
        session: &str,
        turn: &ModelTurn,
    ) -> Result<Option<i64>, Error> {
        Ok(self.connection.query_row(
            "SELECT output_sequence FROM model_turns
             WHERE session_id = ?1 AND input_sequence < ?2 AND input_sequence > ?3
             AND source_through = ?3 AND handled = 1 AND suppressed = 0 AND output_sequence IS NOT NULL
             ORDER BY input_sequence DESC LIMIT 1",
            params![session, turn.input_sequence, turn.source_through],
            |row| row.get(0),
        ).optional()?)
    }

    /// Looks up a session-local reference without loading its payload.
    /// # Errors
    /// Returns an error if storage cannot read the event.
    pub fn event_kind(&self, session: &str, sequence: i64) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT kind FROM events WHERE session_id = ?1 AND sequence = ?2",
                params![session, sequence],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reads an event payload using its session and sequence.
    ///
    /// # Errors
    ///
    /// Returns an error if the event does not exist or storage cannot read it.
    pub fn event_payload(&self, session: &str, sequence: i64) -> Result<Vec<u8>, Error> {
        Ok(self.connection.query_row(
            "SELECT p.bytes FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence = ?2",
            params![session, sequence],
            |row| row.get(0),
        )?)
    }

    /// Selects new records in order and reserves room for unfinished deliveries.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read the events.
    pub fn model_context(
        &self,
        session: &str,
        through: i64,
        limit: u32,
        bytes_per_record: u32,
    ) -> Result<Vec<ContextRecord>, Error> {
        Ok(self
            .project_model_context(session, through, limit, bytes_per_record)?
            .records)
    }

    /// Selects the model context and identifies the recent settled conversation.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read the events.
    pub fn project_model_context(
        &self,
        session: &str,
        through: i64,
        limit: u32,
        bytes_per_record: u32,
    ) -> Result<ModelContext, Error> {
        let settled = if through > 0 {
            self.settled_model_source(session)?
        } else {
            0
        };
        let new_limit = limit - u32::from(through > settled && limit > 1);
        let mut next_query = self.connection.prepare(&format!(
            "{CONTEXT_SELECT} AND e.sequence > ?2 AND delivery.sequence IS NOT NULL
             ORDER BY e.sequence LIMIT ?4"
        ))?;
        let next_rows = next_query.query_map(
            params![session, through, bytes_per_record, new_limit],
            map_context,
        )?;
        let next = next_rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let selected =
            u32::try_from(next.len()).map_err(|_| Error::InvalidInput("context limit"))?;
        let available = limit - selected;
        if available == 0 {
            return Ok(ModelContext {
                records: next,
                conversation: Vec::new(),
            });
        }

        let active = if through > settled {
            // Keep at least one recent result when the projection has room for it.
            self.unfinished_deliveries(
                session,
                through,
                bytes_per_record,
                available.saturating_sub(1).max(1),
                settled,
            )?
        } else {
            Vec::new()
        };
        let active_count =
            u32::try_from(active.len()).map_err(|_| Error::InvalidInput("context limit"))?;
        let recent = available - active_count;
        let dialogue = self.recent_settled_conversation(
            session,
            settled,
            bytes_per_record,
            recent.saturating_sub(1),
        )?;
        let conversation: Vec<_> = dialogue.iter().map(|record| record.sequence).collect();
        let mut prior_query = self.connection.prepare(&format!(
            "{CONTEXT_SELECT} AND (e.sequence <= ?2 OR delivery.sequence IS NULL)
             ORDER BY e.sequence DESC LIMIT ?4"
        ))?;
        let prior_rows = prior_query.query_map(
            params![session, settled, bytes_per_record, recent],
            map_context,
        )?;
        let mut prior = prior_rows.collect::<rusqlite::Result<Vec<_>>>()?;
        prior.retain(|record| !conversation.contains(&record.sequence));
        prior.truncate(recent as usize - conversation.len());
        prior.extend(dialogue);
        let unused = recent
            - u32::try_from(prior.len()).map_err(|_| Error::InvalidInput("context limit"))?;
        if unused > 0 {
            prior.extend(self.inherited_context(session, unused, bytes_per_record)?);
        }
        prior.extend(active);
        prior.extend(next);
        prior.sort_unstable_by_key(|record| record.sequence);
        Ok(ModelContext {
            records: prior,
            conversation,
        })
    }

    /// Reads the full, imported steering for the current sub-agent attempt up to
    /// the delivery boundary selected for a model request. Admission bounds this
    /// history independently of the ordinary projection limits.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read the records.
    pub fn child_steering_context(
        &self,
        session: &str,
        through: i64,
    ) -> Result<Vec<ContextRecord>, Error> {
        let mut statement = self.connection.prepare_cached(&format!(
            "{CONTEXT_SELECT} AND e.kind = 'message' AND e.sequence IN (
                 SELECT i.consumed_sequence FROM child_sessions c
                 JOIN goals g ON g.id = c.child_goal
                 JOIN child_steering s ON s.child_goal = g.id AND s.child_attempt = g.current_attempt
                 JOIN inbox i ON i.ordinal = s.inbox_ordinal AND i.session_id = c.session_id
                 WHERE c.session_id = ?1 AND i.consumed_sequence <= ?2
                   AND g.status IN ('queued', 'active')
             ) ORDER BY e.sequence"
        ))?;
        let rows = statement.query_map(
            params![session, through, crate::children::MAX_INSTRUCTION_BYTES],
            map_context,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Return the owner request behind a roadmap and the preceding two exchanges.
    /// Keep only visible reply text so provider replay data cannot crowd out a plan.
    ///
    /// # Errors
    /// Returns an error when the session history cannot be read.
    pub fn roadmap_dialogue(
        &self,
        session: &str,
        source: i64,
        bytes: u32,
    ) -> Result<Vec<ContextRecord>, Error> {
        let mut query = self.connection.prepare_cached(
            "WITH prompts AS (
                SELECT sequence, kind, payload_digest FROM events
                WHERE session_id=?1 AND sequence<=?2 AND kind='message'
                  AND actor=(SELECT owner FROM sessions WHERE id=?1)
                ORDER BY sequence DESC LIMIT 3
             ), replies AS (
                SELECT e.sequence, e.kind, e.payload_digest FROM model_turns t
                JOIN events e ON e.session_id=t.session_id AND e.sequence=t.output_sequence
                WHERE t.session_id=?1 AND t.input_sequence<?2 AND t.output_sequence<?2
                  AND t.source_through >= (SELECT min(sequence) FROM prompts)
                  AND t.handled=1 AND t.followup=0 AND t.suppressed=0 AND e.kind='model_output'
                ORDER BY t.input_sequence DESC LIMIT 2
             ), dialogue AS (
                SELECT sequence, kind, p.bytes AS body FROM prompts JOIN payloads p ON p.digest=payload_digest
                UNION ALL
                SELECT sequence, kind, CAST(json_object('content',json_object('finish','reply',
                    'text',json_extract(CAST(p.bytes AS TEXT),'$.content.text'))) AS BLOB)
                FROM replies JOIN payloads p ON p.digest=payload_digest
                WHERE json_extract(CAST(p.bytes AS TEXT),'$.content.finish')='reply'
             )
             SELECT sequence, kind, NULL, body, 0, 0, NULL, NULL FROM dialogue
             WHERE length(body)<=?3 ORDER BY sequence DESC",
        )?;
        let rows = query.query_map(params![session, source, bytes], map_context)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn recent_settled_conversation(
        &self,
        session: &str,
        settled: i64,
        bytes_per_record: u32,
        limit: u32,
    ) -> Result<Vec<ContextRecord>, Error> {
        if settled == 0 || limit == 0 {
            return Ok(Vec::new());
        }
        let mut messages = self.connection.prepare(&format!(
            "{CONTEXT_SELECT} AND e.kind = 'message' AND e.sequence <= ?2
             ORDER BY e.sequence DESC LIMIT 2"
        ))?;
        let mut recent = messages
            .query_map(params![session, settled, bytes_per_record], map_context)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // Only settled replies can carry a previous plan. Model tool proposals
        // and replies retained solely for audit are not part of this history.
        let mut replies = self.connection.prepare(&format!(
            "{CONTEXT_SELECT} AND e.kind = 'model_output' AND EXISTS (
                 SELECT 1 FROM model_turns t WHERE t.session_id = e.session_id
                   AND t.output_sequence = e.sequence AND t.source_through <= ?2
                   AND t.handled = 1 AND t.followup = 0
             ) AND CASE WHEN json_valid(CAST(p.bytes AS TEXT))
                    THEN json_extract(CAST(p.bytes AS TEXT), '$.content.finish') IN ('reply', 'waiting')
                    ELSE 0 END
             ORDER BY e.sequence DESC LIMIT 2"
        ))?;
        for reply in replies.query_map(params![session, settled, bytes_per_record], map_context)? {
            recent.push(reply?);
        }
        recent.sort_unstable_by_key(|record| std::cmp::Reverse(record.sequence));
        recent.truncate(limit as usize);
        Ok(recent)
    }

    fn unfinished_deliveries(
        &self,
        session: &str,
        through: i64,
        bytes_per_record: u32,
        limit: u32,
        settled: i64,
    ) -> Result<Vec<ContextRecord>, Error> {
        // When there are too many active deliveries, keep the task's first
        // instruction and the most recent steering messages.
        let mut statement = self.connection.prepare(&format!(
            "{CONTEXT_SELECT} AND e.sequence > ?5 AND e.sequence <= ?2
             AND delivery.sequence IS NOT NULL
             ORDER BY e.sequence = (SELECT MIN(sequence) FROM context_deliveries
                 WHERE session_id = ?1 AND sequence > ?5 AND sequence <= ?2) DESC,
                 e.sequence DESC LIMIT ?4"
        ))?;
        let rows = statement.query_map(
            params![session, through, bytes_per_record, limit, settled],
            map_context,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Returns the last inbox position whose model work settled.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read the model turns.
    pub fn settled_model_source(&self, session: &str) -> Result<i64, Error> {
        self.settled_model_source_before(session, i64::MAX)
    }

    /// Returns the settled boundary preceding a particular instruction.
    /// This lets a caller recover the full owner request for an active task.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read the model turns.
    pub fn settled_model_source_before(&self, session: &str, before: i64) -> Result<i64, Error> {
        Ok(self.connection.query_row(
            "SELECT COALESCE((SELECT source_through FROM model_turns WHERE session_id = ?1
             AND handled = 1 AND followup = 0 AND input_sequence < ?2 ORDER BY input_sequence DESC LIMIT 1),
             (SELECT through_sequence FROM conversation_forks WHERE session_id = ?1), 0)",
            params![session, before],
            |row| row.get(0),
        )?)
    }

    /// Reads a bounded chronological page of model-visible conversation events.
    ///
    /// # Errors
    /// Returns an error if storage cannot read the events.
    pub fn conversation_records(
        &self,
        session: &str,
        after: i64,
        through: i64,
        limit: u32,
        bytes: u32,
    ) -> Result<Vec<ContextRecord>, Error> {
        let mut inherited_query = self.connection.prepare(concat!(
            "SELECT e.sequence, e.kind, NULL, ",
            clipped_payload!(),
            ", length(p.bytes) > ?3,
                    0, NULL, NULL
             FROM conversation_prefix prefix
             JOIN events e ON e.session_id = prefix.origin_session AND e.sequence = prefix.sequence
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE prefix.session_id = ?1 AND prefix.sequence > ?2
             ORDER BY prefix.sequence LIMIT ?4"
        ))?;
        let mut records = inherited_query
            .query_map(params![session, after, bytes, limit], map_context)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let remaining = limit.saturating_sub(u32::try_from(records.len()).unwrap_or(limit));
        if remaining == 0 {
            return Ok(records);
        }
        let mut query = self.connection.prepare(concat!(
            "SELECT e.sequence, ", context_kind!(), ", COALESCE(e.goal_id, CASE WHEN e.kind = 'request' THEN (
                       SELECT admitted.id FROM goals admitted WHERE admitted.request_id = CAST(e.message_id AS INTEGER)
                    ) END),
                    ", context_payload!(),
            ", length(p.bytes) > ?3,
                    delivery.sequence IS NOT NULL,
                    e.action_id, CASE WHEN e.kind = 'tool_result' THEN a.state END
             FROM events e JOIN payloads p ON p.digest = e.payload_digest
             LEFT JOIN context_deliveries delivery ON delivery.session_id = e.session_id AND delivery.sequence = e.sequence
             LEFT JOIN actions a ON a.id = e.action_id
             LEFT JOIN goals g ON g.id = a.goal_id
             WHERE e.session_id = ?1 AND a.program_parent IS NULL AND e.sequence > ?2 AND (
                 (delivery.sequence IS NOT NULL AND e.sequence <= ?5)
                 OR (delivery.sequence IS NULL AND e.kind IN ('tool_rejected','goal_proposal_rejected','related_finding','work_review_required'))
                 OR (e.kind IN ('tool_intent','tool_result') AND
                     (a.turn_input_sequence IS NOT NULL OR a.operator_command IS NOT NULL OR a.attempt_number = g.current_attempt))
                 OR (e.kind = 'model_output' AND EXISTS (
                     SELECT 1 FROM model_turns t WHERE t.session_id = e.session_id
                       AND t.output_sequence = e.sequence AND t.suppressed = 0)
                     AND CASE WHEN json_valid(CAST(p.bytes AS TEXT))
                         THEN (json_extract(CAST(p.bytes AS TEXT), '$.content.finish') IN ('reply', 'waiting')
                             OR json_type(CAST(p.bytes AS TEXT), '$.native_output') = 'object')
                         ELSE 0 END)
             ) ORDER BY e.sequence LIMIT ?4"
        ))?;
        let rows = query.query_map(
            params![session, after, bytes, remaining, through],
            map_context,
        )?;
        for record in rows {
            records.push(record?);
        }
        Ok(records)
    }

    /// Reads the latest handled work response of the given kind after the last ordinary reply.
    /// # Errors
    /// Returns an error if storage cannot read the model responses.
    pub fn model_work_response(
        &self,
        session: &str,
        finish: &str,
    ) -> Result<Option<(i64, Vec<u8>)>, Error> {
        let row = self.connection.query_row(
            "SELECT t.output_sequence, p.bytes, json_extract(CAST(p.bytes AS TEXT), '$.content.finish')
             FROM model_turns t JOIN events e ON e.session_id = t.session_id AND e.sequence = t.output_sequence
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE t.session_id = ?1 AND t.handled = 1 AND t.suppressed = 0 AND e.kind = 'model_output'
             AND CASE WHEN json_valid(CAST(p.bytes AS TEXT))
                      THEN json_extract(CAST(p.bytes AS TEXT), '$.content.finish') IN ('reply', ?2)
                      ELSE 0 END
             ORDER BY t.input_sequence DESC LIMIT 1",
            params![session, finish],
            |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?)),
        ).optional()?;
        Ok(row
            .filter(|(_, _, kind)| kind == finish)
            .map(|(sequence, bytes, _)| (sequence, bytes)))
    }

    /// Reads the latest handled advisory task interpretation for this user request,
    /// including after the worker reports completion and receives a repair.
    ///
    /// # Errors
    /// Returns an error if the saved model response cannot be read.
    pub fn model_work_intent(&self, session: &str, source: i64) -> Result<Option<Vec<u8>>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT p.bytes FROM model_turns t
             JOIN events e ON e.session_id = t.session_id AND e.sequence = t.output_sequence
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE t.session_id = ?1 AND t.handled = 1 AND t.suppressed = 0
             AND t.output_sequence > ?2 AND e.kind = 'model_output'
             AND CASE WHEN json_valid(CAST(p.bytes AS TEXT))
                 THEN json_extract(CAST(p.bytes AS TEXT), '$.content.finish') = 'work'
                 AND json_type(CAST(p.bytes AS TEXT), '$.content.progress.intent') = 'object'
                 ELSE 0 END
             ORDER BY t.input_sequence DESC LIMIT 1",
                params![session, source],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reads the first handled work plan for a user request so a later review
    /// cannot silently remove its original acceptance outcomes.
    /// # Errors
    /// Returns an error if storage cannot read the response.
    pub fn initial_work_plan(&self, session: &str, source: i64) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.connection.query_row(
            "SELECT p.bytes FROM model_turns t JOIN events e ON e.session_id = t.session_id
               AND e.sequence = t.output_sequence JOIN payloads p ON p.digest = e.payload_digest
             WHERE t.session_id = ?1 AND t.handled = 1 AND t.suppressed = 0
               AND t.owner_source = ?2 AND t.output_sequence > ?2 AND e.kind = 'model_output'
               AND CASE WHEN json_valid(CAST(p.bytes AS TEXT))
                 THEN json_extract(CAST(p.bytes AS TEXT), '$.content.finish') = 'work'
                 AND json_array_length(CAST(p.bytes AS TEXT), '$.content.progress.intent.steps') >= 2
                 AND json_array_length(CAST(p.bytes AS TEXT), '$.content.progress.intent.acceptance') > 0
                 ELSE 0 END
             ORDER BY t.input_sequence LIMIT 1",
            params![session, source], |row| row.get(0),
        ).optional()?)
    }

    /// Reads the accepted profile selection for a user message, including after a repair.
    ///
    /// # Errors
    /// Returns an error if the saved model response cannot be read.
    pub fn model_task_profile(&self, session: &str, source: i64) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.connection.query_row(
            "SELECT p.bytes
             FROM model_turns t JOIN events e ON e.session_id = t.session_id AND e.sequence = t.output_sequence
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE t.session_id = ?1 AND t.handled = 1 AND t.followup = 1 AND t.suppressed = 0
             AND e.kind = 'model_output'
             AND CASE WHEN json_valid(CAST(p.bytes AS TEXT)) THEN
                 json_extract(CAST(p.bytes AS TEXT), '$.content.finish') = 'task_profile'
                 AND json_extract(CAST(p.bytes AS TEXT), '$.content.source_sequence') = ?2
                 ELSE 0 END
             ORDER BY t.input_sequence DESC LIMIT 1",
            params![session, source],
            |row| row.get(0),
        ).optional()?)
    }

    /// Reads the current request's latest proposal only when it is still eligible for revision.
    ///
    /// Select the latest handled proposal before testing its rejection, so an
    /// admitted or terminated draft never exposes an earlier rejected version.
    ///
    /// # Errors
    /// Returns an error when the saved response or rejection cannot be read.
    pub fn pending_task_draft(
        &self,
        session: &str,
        source: i64,
    ) -> Result<Option<PendingTaskDraft>, Error> {
        Ok(self.connection.query_row(
            "WITH draft AS (
                 SELECT t.output_sequence AS sequence, t.followup, p.bytes
                 FROM model_turns t
                 JOIN events e ON e.session_id = t.session_id AND e.sequence = t.output_sequence
                 JOIN payloads p ON p.digest = e.payload_digest
                 WHERE t.session_id = ?1 AND t.handled = 1 AND t.suppressed = 0
                 AND e.kind = 'model_output'
                 AND CASE WHEN json_valid(CAST(p.bytes AS TEXT)) THEN
                     json_extract(CAST(p.bytes AS TEXT), '$.content.finish') = 'task_request'
                     AND json_extract(CAST(p.bytes AS TEXT), '$.content.source_sequence') = ?2
                     ELSE 0 END
                 ORDER BY t.input_sequence DESC LIMIT 1
             )
             SELECT d.sequence, d.bytes, p.bytes
             FROM draft d JOIN events e ON e.session_id = ?1 AND e.sequence > d.sequence
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE d.followup = 1 AND e.kind = 'goal_proposal_rejected'
             AND CASE WHEN json_valid(CAST(p.bytes AS TEXT)) THEN
                 json_extract(CAST(p.bytes AS TEXT), '$.task_rules') = 1
                 AND json_extract(CAST(p.bytes AS TEXT), '$.source_sequence') = ?2
                 AND (json_extract(CAST(p.bytes AS TEXT), '$.proposal_sequence') IS NULL
                      OR json_extract(CAST(p.bytes AS TEXT), '$.proposal_sequence') = d.sequence)
                 AND json_extract(CAST(p.bytes AS TEXT), '$.retrying') = 1
                 AND json_extract(CAST(p.bytes AS TEXT), '$.unverified') = 0
                 ELSE 0 END
             AND NOT EXISTS (
                 SELECT 1 FROM model_turns later JOIN events result
                   ON result.session_id = later.session_id AND result.sequence = later.output_sequence
                 JOIN payloads contents ON contents.digest = result.payload_digest
                 WHERE later.session_id = ?1 AND later.output_sequence > e.sequence
                   AND later.handled = 1 AND later.followup = 0 AND later.suppressed = 0
                   AND CASE WHEN json_valid(CAST(contents.bytes AS TEXT)) THEN
                     json_extract(CAST(contents.bytes AS TEXT), '$.content.finish') IN ('reply','waiting')
                     ELSE 0 END
             )
             ORDER BY e.sequence LIMIT 1",
             params![session, source],
             |row| Ok(PendingTaskDraft {
                 sequence: row.get(0)?,
                 response: row.get(1)?,
                 rejection: row.get(2)?,
             }),
        ).optional()?)
    }

    /// Returns the most recent qualification baseline for the current request, including settled drafts.
    ///
    /// # Errors
    /// Returns an error if the event history cannot be read.
    pub fn latest_task_qualification(
        &self,
        session: &str,
        source: i64,
    ) -> Result<Option<TaskQualification>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT json_extract(CAST(p.bytes AS TEXT), '$.proposal_sequence'),
                    json_extract(CAST(p.bytes AS TEXT), '$.baseline_revision'),
                    COALESCE(json_extract(CAST(p.bytes AS TEXT), '$.host_owned'), 0)
             FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.kind = 'task_qualification_started'
             AND json_extract(CAST(p.bytes AS TEXT), '$.source_sequence') = ?2
             ORDER BY e.sequence DESC LIMIT 1",
                params![session, source],
                |row| {
                    Ok(TaskQualification {
                        source_sequence: source,
                        proposal_sequence: row.get(0)?,
                        baseline_revision: row.get(1)?,
                        host_owned: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Returns a qualification whose proposal has not been admitted or rejected.
    ///
    /// # Errors
    /// Returns an error if the event history cannot be read.
    pub fn pending_task_qualification(
        &self,
        session: &str,
        source: i64,
    ) -> Result<Option<TaskQualification>, Error> {
        let Some(pending) = self.latest_task_qualification(session, source)? else {
            return Ok(None);
        };
        let settled: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence > ?3
             AND CASE WHEN json_valid(CAST(p.bytes AS TEXT)) THEN
                 json_extract(CAST(p.bytes AS TEXT), '$.source_sequence') = ?2
                 AND (e.kind = 'request' OR (e.kind = 'goal_proposal_rejected'
                     AND json_extract(CAST(p.bytes AS TEXT), '$.proposal_sequence') = ?3))
                 ELSE 0 END)",
            params![session, source, pending.proposal_sequence],
            |row| row.get(0),
        )?;
        Ok((!settled).then_some(pending))
    }

    /// Records the baseline before work can run. A worker-authored proposal closes its turn;
    /// a host-owned plan leaves the triggering work response open for tool dispatch.
    ///
    /// # Errors
    /// Returns an error for a stale lease, invalid turn, or storage failure.
    pub fn start_task_qualification(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        qualification: &TaskQualification,
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let matches: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM model_turns WHERE session_id = ?1
             AND input_sequence = ?2 AND output_sequence = ?3 AND handled = 0 AND suppressed = 0)",
            params![
                lease.session(),
                input_sequence,
                qualification.proposal_sequence
            ],
            |row| row.get(0),
        )?;
        if !matches
            || qualification.source_sequence <= 0
            || qualification.source_sequence >= qualification.proposal_sequence
            || qualification.baseline_revision.is_empty()
        {
            return Err(Error::TurnState);
        }
        if !qualification.host_owned {
            close_turn(&transaction, lease, input_sequence, true)?;
        }
        let payload = serde_json::json!(qualification).to_string();
        append_worker_record(
            &transaction,
            lease,
            "task_qualification_started",
            payload.as_bytes(),
            now_ms,
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Suppresses a repeated task response while its original proposal is still pending.
    ///
    /// # Errors
    /// Returns an error for a stale lease or invalid turn.
    pub fn suppress_repeated_task_proposal(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        close_turn(&transaction, lease, input_sequence, true)?;
        transaction.execute(
            "UPDATE model_turns SET suppressed = 1 WHERE session_id = ?1 AND input_sequence = ?2",
            params![lease.session(), input_sequence],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Records an asynchronous rejection after the proposing turn has already closed.
    ///
    /// # Errors
    /// Returns an error for a stale lease or storage failure.
    pub fn record_deferred_goal_rejection(
        &mut self,
        lease: &Lease,
        payload: &[u8],
        followup: bool,
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        append_worker_record(
            &transaction,
            lease,
            "goal_proposal_rejected",
            payload,
            now_ms,
        )?;
        if followup {
            transaction.execute(
                "UPDATE model_turns SET followup = 1
                 WHERE session_id = ?1 AND handled = 1 AND input_sequence = (
                     SELECT max(input_sequence) FROM model_turns WHERE session_id = ?1
                 )",
                [lease.session()],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Checks for unprojected inbox events below a prospective checkpoint.
    /// # Errors
    /// Returns an error if storage cannot read the event history.
    pub fn has_undelivered_context(
        &self,
        session: &str,
        delivered: i64,
        checkpoint: i64,
    ) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM context_deliveries WHERE session_id = ?1
             AND sequence > ?2 AND sequence <= ?3)",
            params![session, delivered, checkpoint],
            |row| row.get(0),
        )?)
    }

    /// Loads the latest durable model-context checkpoint.
    ///
    /// # Errors
    /// Returns an error if storage cannot read the checkpoint.
    pub fn context_checkpoint(&self, session: &str) -> Result<Option<Vec<u8>>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT p.bytes FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.kind = 'context_compacted'
             ORDER BY e.sequence DESC LIMIT 1",
                [session],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Saves a derived context under the current fenced lease.
    ///
    /// # Errors
    /// Returns an error for a stale lease or a database write failure.
    pub fn save_context_checkpoint(
        &mut self,
        lease: &Lease,
        payload: &[u8],
        now: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now)?;
        append_worker_record(&transaction, lease, "context_compacted", payload, now)?;
        transaction.commit()?;
        Ok(())
    }

    /// Releases an unanswered model input so context recovery can issue a replacement.
    ///
    /// # Errors
    /// Returns an error if the lease or model input is stale.
    pub fn retry_model_context(
        &mut self,
        lease: &Lease,
        input: i64,
        now: i64,
    ) -> Result<(), Error> {
        self.retire_input(lease, input, now, "context_overflow")
    }

    /// Retire an unanswered input when a newer delivery requires a fresh projection.
    /// The original input remains in history. A saved response cannot be discarded.
    /// # Errors
    /// Returns an error for a stale lease or input, or if the write fails.
    pub fn supersede_unanswered(
        &mut self,
        lease: &Lease,
        input: i64,
        now: i64,
    ) -> Result<(), Error> {
        self.retire_input(lease, input, now, "model_replaced")
    }

    fn retire_input(
        &mut self,
        lease: &Lease,
        input: i64,
        now: i64,
        reason: &'static str,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now)?;
        let retired = append_worker_record(
            &transaction,
            lease,
            reason,
            input.to_string().as_bytes(),
            now,
        )?;
        let changed = transaction.execute(
            "UPDATE model_turns SET handled = 1, followup = 1, suppressed = 1, output_sequence = ?3
             WHERE session_id = ?1 AND input_sequence = ?2 AND handled = 0 AND output_sequence IS NULL",
            params![lease.session(), input, retired],
        )?;
        if changed != 1 {
            return Err(Error::TurnState);
        }
        transaction.commit()?;
        Ok(())
    }

    /// Checks whether the unanswered model input was retired for context recovery.
    /// # Errors
    /// Returns an error if storage cannot read the retry event.
    pub fn model_context_retry_pending(&self, session: &str, input: i64) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM model_turns t JOIN events e
                 ON e.session_id = t.session_id AND e.sequence = t.output_sequence
                 WHERE t.session_id = ?1 AND t.input_sequence = ?2 AND e.kind = 'context_overflow')",
            params![session, input],
            |row| row.get(0),
        )?)
    }

    /// Checks whether the response to a model input stopped at its output limit.
    /// # Errors
    /// Returns an error if storage cannot read the response.
    pub fn model_output_reached_limit(&self, session: &str, input: i64) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM model_turns t JOIN events e
                 ON e.session_id = t.session_id AND e.sequence = t.output_sequence
                 JOIN payloads p ON p.digest = e.payload_digest
                 WHERE t.session_id = ?1 AND t.input_sequence = ?2 AND e.kind = 'model_output'
                 AND json_extract(CAST(p.bytes AS TEXT), '$.content.finish') = 'limit')",
            params![session, input],
            |row| row.get(0),
        )?)
    }

    /// Checks whether the last attempted call timed out. A missing connection
    /// prevents dispatch, so its suspension must not mask an earlier deadline.
    /// # Errors
    /// Returns an error if storage cannot read the suspension.
    pub fn model_request_timed_out(&self, session: &str, input: i64) -> Result<bool, Error> {
        let last = self
            .connection
            .query_row(
                "SELECT CAST(p.bytes AS TEXT)
             FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.kind = 'run_suspended'
               AND instr(CAST(p.bytes AS TEXT) || char(10), 'provider_connection_unavailable' || char(10)) != 1
             ORDER BY e.sequence DESC LIMIT 1",
                params![session, input],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(last.is_some_and(|text| {
            matches!(
                Suspension::parse(&text).reason,
                "provider_deadline" | DEADLINE_RETRY_SCHEDULED
            )
        }))
    }

    /// Reads bounded excerpts from the first and most recent tool outcomes
    /// after the last settled turn. Source sequences refer to full saved results.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read the outcomes.
    pub fn unfinished_tool_progress(&self, session: &str) -> Result<Vec<ContextRecord>, Error> {
        // Use the same settled boundary as the active request. Include rejected
        // tools so the model can avoid repeating an action that already failed.
        let select = "SELECT e.sequence, e.kind, e.goal_id,
                      substr(p.bytes, 1, 240), length(p.bytes) > 240, 0, e.action_id, a.state
                      FROM events e JOIN payloads p ON p.digest = e.payload_digest
                      LEFT JOIN actions a ON a.id = e.action_id
                      LEFT JOIN goals g ON g.id = a.goal_id
                      WHERE e.session_id = ?1 AND a.program_parent IS NULL AND e.sequence > COALESCE((
                          SELECT output_sequence FROM model_turns WHERE session_id = ?1
                          AND handled = 1 AND followup = 0 ORDER BY input_sequence DESC LIMIT 1
                      ), 0) AND (e.kind IN ('tool_rejected', 'goal_proposal_rejected')
                          OR (e.kind = 'tool_result' AND (a.turn_input_sequence IS NOT NULL
                              OR a.attempt_number = g.current_attempt)))";
        let mut first_query = self
            .connection
            .prepare(&format!("{select} ORDER BY e.sequence LIMIT 12"))?;
        let mut latest_query = self
            .connection
            .prepare(&format!("{select} ORDER BY e.sequence DESC LIMIT 64"))?;
        let mut results = first_query
            .query_map([session], map_context)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for item in latest_query.query_map([session], map_context)? {
            let item = item?;
            if results.iter().all(|prior| prior.sequence != item.sequence) {
                results.push(item);
            }
        }
        results.sort_unstable_by_key(|item| item.sequence);
        Ok(results)
    }

    /// Checks if a model response was kept for audit only.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read the turn.
    pub fn model_output_suppressed(&self, session: &str, output: i64) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM model_turns
              WHERE session_id = ?1 AND output_sequence = ?2 AND suppressed = 1)",
            params![session, output],
            |row| row.get(0),
        )?)
    }

    /// Records a model request before the provider receives it.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale lease, an open turn, or a database failure.
    pub fn begin_model_turn(
        &mut self,
        lease: &Lease,
        source_through: i64,
        payload: &[u8],
        now_ms: i64,
    ) -> Result<i64, Error> {
        self.begin_model_turn_for_owner_source(lease, source_through, None, payload, now_ms)
    }

    /// Records a model request and its selected owner message in one transaction.
    ///
    /// # Errors
    /// Returns an error for an invalid source, a stale lease, an open turn, or a database failure.
    pub fn begin_model_turn_for_owner_source(
        &mut self,
        lease: &Lease,
        source_through: i64,
        owner_source: Option<i64>,
        payload: &[u8],
        now_ms: i64,
    ) -> Result<i64, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        if let Some(source) = owner_source {
            let valid: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM events e JOIN sessions s ON s.id = e.session_id
                 WHERE e.session_id = ?1 AND e.sequence = ?2 AND e.sequence <= ?3
                   AND e.kind = 'message' AND e.actor = s.owner)",
                params![lease.session(), source, source_through],
                |row| row.get(0),
            )?;
            if !valid {
                return Err(Error::TurnState);
            }
        }
        let sequence = append_worker_record(&transaction, lease, "model_input", payload, now_ms)?;
        transaction.execute(
            "INSERT INTO model_turns (session_id, input_sequence, source_through, owner_source)
             VALUES (?1, ?2, ?3, ?4)",
            params![lease.session(), sequence, source_through, owner_source],
        )?;
        transaction.commit()?;
        Ok(sequence)
    }

    /// Records a response linked to its still-open model request.
    ///
    /// Set `suppress_actions` when a response exceeded its budget. This saves the
    /// response for audit and closes its turn before any proposal can be dispatched.
    /// The next run builds a fresh request for the unfinished work.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale lease, a resolved turn, or a database failure.
    pub fn record_model_response(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        payload: &[u8],
        suppress_actions: bool,
        now_ms: i64,
    ) -> Result<i64, Error> {
        self.record_model_response_with_duration(
            lease,
            input_sequence,
            payload,
            suppress_actions,
            now_ms,
            None,
        )
    }

    /// Records a model response and the duration of the successful provider attempt.
    ///
    /// Set `duration_ms` to `None` when the duration is unavailable.
    ///
    /// # Errors
    /// Returns an error for a stale lease, a resolved turn, or a database failure.
    pub fn record_model_response_with_duration(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        payload: &[u8],
        suppress_actions: bool,
        now_ms: i64,
        duration_ms: Option<u32>,
    ) -> Result<i64, Error> {
        let handling = if suppress_actions {
            Handling::Retry
        } else {
            Handling::Process
        };
        self.store_response(
            lease,
            input_sequence,
            payload,
            handling,
            now_ms,
            duration_ms,
        )
    }

    /// Retain the original reply for audit without publishing or retrying it.
    /// The host has already arranged delivery of the superseding result.
    ///
    /// # Errors
    /// Returns an error for a stale lease, a resolved turn, or a database failure.
    pub fn record_superseded_reply(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        payload: &[u8],
        now_ms: i64,
        duration_ms: Option<u32>,
    ) -> Result<i64, Error> {
        self.store_response(
            lease,
            input_sequence,
            payload,
            Handling::Superseded,
            now_ms,
            duration_ms,
        )
    }

    fn store_response(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        payload: &[u8],
        handling: Handling,
        now_ms: i64,
        duration_ms: Option<u32>,
    ) -> Result<i64, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let sequence = append_worker_record(&transaction, lease, "model_output", payload, now_ms)?;
        let changed = transaction.execute(
            "UPDATE model_turns SET output_sequence = ?3, handled = ?4, response_duration_ms = ?5,
             followup = ?6, suppressed = ?4
             WHERE session_id = ?1 AND input_sequence = ?2 AND output_sequence IS NULL",
            params![
                lease.session(),
                input_sequence,
                sequence,
                !matches!(handling, Handling::Process),
                duration_ms.filter(|ms| *ms > 0),
                matches!(handling, Handling::Retry)
            ],
        )?;
        if changed == 0 {
            return Err(Error::TurnState);
        }
        transaction.commit()?;
        Ok(sequence)
    }

    /// Reads the recorded provider duration for a saved response.
    ///
    /// # Errors
    /// Returns an error if the duration cannot be read.
    pub fn model_response_duration(
        &self,
        session: &str,
        output_sequence: i64,
    ) -> Result<Option<u32>, Error> {
        let duration = self.connection.query_row(
            "SELECT response_duration_ms FROM model_turns WHERE session_id = ?1 AND output_sequence = ?2",
            params![session, output_sequence],
            |row| row.get(0),
        ).optional()?;
        Ok(duration.flatten())
    }

    /// Records that work from this response was handled.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale lease, invalid turn, or a database failure.
    pub fn finish_model_turn(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        followup: bool,
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        close_turn(&transaction, lease, input_sequence, followup)?;
        transaction.commit()?;
        Ok(())
    }

    /// Reconsiders a reply once if the current request has only produced a plan.
    /// A tool attempt or a previous correction leaves the reply for normal handling.
    ///
    /// # Errors
    /// Returns an error for a stale lease or storage failure.
    pub fn recheck_unstarted_plan(
        &mut self,
        lease: &Lease,
        turn: &ModelTurn,
        now_ms: i64,
    ) -> Result<bool, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let started: bool = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 AND sequence > ?2
                AND kind IN ('tool_intent','tool_rejected','work_review_required'))",
            params![lease.session(), turn.source_through],
            |row| row.get(0),
        )?;
        if started {
            return Ok(false);
        }
        let payload = serde_json::json!({
            "code": "plan_without_action",
            "source_sequence": turn.source_through,
            "retrying": true,
            "detail": "You recorded an implementation plan but have not attempted a tool for this request. If the user asked to build, take the next authorized step with a tool now. If the user only wanted a plan, answer it. If work is blocked, explain the specific prerequisite."
        });
        record_work_review(
            &transaction,
            lease,
            turn.input_sequence,
            &payload,
            true,
            now_ms,
        )?;
        transaction.commit()?;
        Ok(true)
    }

    /// Counts rejected replies for one request and model calls in this run
    /// since the most recent checkpoint, rejection or applied edit.
    /// Reading the ledger keeps recovery independent of context compaction.
    ///
    /// # Errors
    /// Returns an error if the session history cannot be read.
    pub fn work_review_activity(
        &self,
        lease: &Lease,
        source: i64,
        checkpoint: i64,
    ) -> Result<ReviewActivity, Error> {
        let session = lease.session();
        let (rejections, last): (u32, i64) = self.connection.query_row(
            "SELECT count(*), coalesce(max(e.sequence), 0)
             FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.kind = 'work_review_required'
               AND json_extract(CAST(p.bytes AS TEXT), '$.source_sequence') = ?2
               AND json_extract(CAST(p.bytes AS TEXT), '$.code') = 'work_review_required'",
            params![session, source],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let since = source.max(checkpoint).max(last);
        let retrying = last > 0
            && self
                .latest_model_turn(session)?
                .and_then(|turn| turn.output_sequence)
                .is_some_and(|output| output < last);
        let edit: Option<i64> = self.connection.query_row(
            "SELECT max(e.sequence) FROM events e JOIN actions a ON a.id=e.action_id
             AND a.session_id=e.session_id JOIN payloads p ON p.digest=e.payload_digest
             WHERE e.session_id=?1 AND e.run_id=?2 AND e.sequence>?3
               AND e.kind='tool_result' AND a.state='succeeded' AND a.turn_input_sequence IS NOT NULL
               AND a.tool IN ('workspace.edit','workspace.apply_patch','workspace.replace')
               AND json_valid(CAST(p.bytes AS TEXT))
               AND json_extract(CAST(p.bytes AS TEXT),'$.state')='applied'
               AND NOT EXISTS (
                 SELECT 1 FROM actions prior JOIN events earlier ON earlier.session_id=prior.session_id
                   AND earlier.action_id=prior.id AND earlier.kind='tool_result'
                 JOIN payloads old ON old.digest=earlier.payload_digest
                 WHERE prior.session_id=?1 AND earlier.run_id=?2 AND earlier.sequence>?3
                   AND earlier.sequence<e.sequence AND prior.input_digest=a.input_digest
                   AND prior.tool=a.tool AND prior.state='succeeded'
                   AND json_valid(CAST(old.bytes AS TEXT))
                   AND json_extract(CAST(old.bytes AS TEXT),'$.state')='applied')",
            params![session, lease.run_id(), since], |row| row.get(0),
        )?;
        let boundary = edit.unwrap_or(since);
        let (calls, latest) = self.connection.query_row(
            "SELECT count(*), max(sequence) FROM events WHERE session_id=?1 AND run_id=?2
             AND kind='model_output' AND sequence>?3",
            params![session, lease.run_id(), boundary],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let resumed = calls == 0
            && edit.is_none()
            && self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM events e JOIN payloads p ON e.payload_digest=p.digest
             WHERE e.session_id=?1 AND e.sequence>?2 AND e.kind='run_suspended'
               AND CAST(p.bytes AS TEXT)='work_review_required'
               AND NOT EXISTS(SELECT 1 FROM events later WHERE later.session_id=?1
                 AND later.kind='model_output' AND later.sequence>e.sequence))",
                params![session, source],
                |row| row.get(0),
            )?;
        // A receipt, dispatch or repeated poll cannot extend the interval.
        let (first_failure, first_success, failed, passed) = self.connection.query_row(
            "WITH checks AS (
               SELECT e.sequence, json_extract(CAST(p.bytes AS TEXT),'$.state') AS status,
                      json_extract(CAST(p.bytes AS TEXT),'$.output.exit_code') AS code
               FROM events e JOIN actions a ON a.id=e.action_id AND a.session_id=e.session_id
               JOIN payloads p ON p.digest=e.payload_digest
               WHERE e.session_id=?1 AND e.run_id=?2 AND e.sequence>?3 AND e.kind='tool_result'
                 AND a.turn_input_sequence IS NOT NULL AND a.state='succeeded'
                 AND a.tool IN ('workspace.command','workspace.command_result')
                 AND json_valid(CAST(p.bytes AS TEXT))
                 AND json_type(CAST(p.bytes AS TEXT),'$.output.exit_code')='integer')
             SELECT min(sequence) FILTER (WHERE status='failed' AND code!=0),
                    min(sequence) FILTER (WHERE status='succeeded' AND code=0),
                    max(sequence) FILTER (WHERE status='failed' AND code!=0),
                    max(sequence) FILTER (WHERE status='succeeded' AND code=0) FROM checks",
            params![session, lease.run_id(), boundary],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        Ok(ReviewActivity {
            rejections,
            retrying,
            calls,
            boundary,
            edit,
            first_failure,
            first_success,
            failed,
            passed,
            latest,
            resumed,
        })
    }

    /// Last first-seen workspace result and confirmed check in this review interval.
    /// Identical pages and repeat exits for the same command do not advance either
    /// position. A poll uses the original invocation, never its own arguments.
    ///
    /// # Errors
    /// Returns an error if action history is unavailable.
    pub fn review_observations(
        &self,
        lease: &Lease,
        boundary: i64,
    ) -> Result<(Option<i64>, Option<i64>), Error> {
        self.connection.query_row(
            "WITH results AS (
                 SELECT e.sequence, a.tool, a.input_digest, e.payload_digest,
                        CAST(p.bytes AS TEXT) AS body
                 FROM events e JOIN actions a ON a.id=e.action_id AND a.session_id=e.session_id
                 JOIN payloads p ON p.digest=e.payload_digest
                 WHERE e.session_id=?1 AND e.run_id=?2 AND e.sequence>?3
                   AND e.kind='tool_result' AND a.state='succeeded' AND a.turn_input_sequence IS NOT NULL
                   AND a.tool IN ('workspace.read','workspace.list','workspace.search',
                                  'workspace.command','workspace.command_result')
                   AND json_valid(CAST(p.bytes AS TEXT))
             ), pages AS (
                 SELECT min(sequence) AS first_seen FROM results
                 WHERE (tool='workspace.read' AND json_extract(body,'$.path') IS NOT NULL
                         AND length(json_extract(body,'$.text'))>0)
                    OR (tool IN ('workspace.list','workspace.search') AND json_array_length(body,'$.items')>0)
                 GROUP BY tool, payload_digest
             ), commands AS (
                 SELECT sequence, tool, input_digest, json_extract(body,'$.command_id') AS id,
                        json_extract(body,'$.state') AS status, json_extract(body,'$.output.exit_code') AS code
                 FROM results WHERE tool IN ('workspace.command','workspace.command_result')
             ), checks AS (
                 SELECT min(c.sequence) AS first_seen FROM commands c
                 JOIN commands start ON start.tool='workspace.command' AND
                     (start.sequence=c.sequence OR (c.tool='workspace.command_result'
                         AND start.sequence<c.sequence AND start.id=c.id AND start.status='running'))
                 WHERE typeof(c.code)='integer' AND c.status='succeeded' AND c.code=0
                 GROUP BY start.input_digest
             )
             SELECT (SELECT max(first_seen) FROM pages), (SELECT max(first_seen) FROM checks)",
            params![lease.session(), lease.run_id(), boundary],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).map_err(Into::into)
    }

    /// True if the same result has not already been delivered by this tool.
    /// # Errors
    /// Returns an error if action history is unavailable.
    pub fn is_new_observation(
        &self,
        session: &str,
        source: i64,
        sequence: i64,
    ) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT count(*)=1 FROM events e JOIN actions a ON a.id=e.action_id AND a.session_id=e.session_id
             WHERE e.session_id=?1 AND e.sequence>?2 AND e.sequence<=?3 AND e.kind='tool_result'
               AND (a.tool,e.payload_digest)=(SELECT t.tool,s.payload_digest FROM events s
                    JOIN actions t ON t.id=s.action_id AND t.session_id=s.session_id
                    WHERE s.session_id=?1 AND s.sequence=?3 AND s.kind='tool_result')",
            params![session, source, sequence], |row| row.get(0),
        )?)
    }

    /// Counts responses following a checked observation in the current run.
    /// # Errors
    /// Returns an error if the session history cannot be read.
    pub fn responses_after(&self, lease: &Lease, sequence: i64) -> Result<u32, Error> {
        Ok(self.connection.query_row(
            "SELECT count(*) FROM events WHERE session_id=?1 AND run_id=?2
             AND kind='model_output' AND sequence>?3",
            params![lease.session(), lease.run_id(), sequence],
            |row| row.get(0),
        )?)
    }

    /// Suppresses a premature ordinary work reply and records the review diagnostic.
    /// Returns whether one repair may be attempted for this user request.
    /// # Errors
    /// Returns an error for a stale lease or storage failure.
    pub fn reject_work_reply(
        &mut self,
        lease: &Lease,
        input: i64,
        source: i64,
        now_ms: i64,
    ) -> Result<bool, Error> {
        self.reject_work_reply_with_detail(
            lease,
            input,
            source,
            "Complete the planned outcome review with update_plan.",
            now_ms,
        )
    }

    /// Records a bounded repair instruction without task evidence.
    /// # Errors
    /// Returns an error for a stale lease or storage failure.
    pub fn reject_work_reply_with_detail(
        &mut self,
        lease: &Lease,
        input: i64,
        source: i64,
        detail: &str,
        now_ms: i64,
    ) -> Result<bool, Error> {
        self.reject_work_reply_with_progress(lease, input, source, detail, None, now_ms)
    }

    /// Rejects a premature reply and records the repair decision with the turn.
    /// After one repair the same request must complete an original task
    /// or make a bounded intermediate change with a successful command.
    /// # Errors
    /// Returns an error for a stale lease, invalid review record or storage failure.
    pub fn reject_work_reply_with_progress(
        &mut self,
        lease: &Lease,
        input: i64,
        source: i64,
        detail: &str,
        mut progress: Option<ReviewProgress>,
        now_ms: i64,
    ) -> Result<bool, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let previous: Option<(i64, Option<String>, u32)> = transaction
            .query_row(
                "SELECT e.sequence, json_extract(CAST(p.bytes AS TEXT), '$.progress'),
                        COALESCE(json_extract(CAST(p.bytes AS TEXT), '$.partial_retries'), 0)
             FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.kind = 'work_review_required'
               AND json_extract(CAST(p.bytes AS TEXT), '$.code') = 'work_review_required'
             ORDER BY e.sequence DESC LIMIT 1",
                params![lease.session(), source],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let mut partial_retries = 0;
        let retry = match previous {
            None => true,
            // Older diagnostics lack task IDs. Preserve their original limit.
            Some((_, None, _)) => {
                progress = None;
                false
            }
            Some((after, Some(saved), used)) => {
                let mut prior: ReviewProgress =
                    serde_json::from_str(&saved).map_err(|_| Error::TurnState)?;
                partial_retries = used;
                let mut retry = false;
                if let Some(current) = progress {
                    let still_open = prior.goal == current.goal
                        && prior.done.is_subset(&current.done)
                        && current.pending.iter().any(|id| prior.pending.contains(id));
                    retry = prior.advance(current);
                    // Partial steps can extend the request twice. Neither a new
                    // plan nor a command status poll can replenish this allowance.
                    if !retry
                        && still_open
                        && used < 2
                        && changed_then_checked(&transaction, lease.session(), source, after)?
                    {
                        partial_retries += 1;
                        retry = true;
                    }
                }
                progress = Some(prior);
                retry
            }
        };
        let mut payload = serde_json::json!({
            "code": "work_review_required", "source_sequence": source, "retrying": retry,
            "detail": detail.chars().take(1024).collect::<String>()
        });
        if let Some(progress) = progress {
            payload["progress"] = serde_json::json!(progress);
            payload["partial_retries"] = partial_retries.into();
        }
        record_work_review(&transaction, lease, input, &payload, retry, now_ms)?;
        transaction.commit()?;
        Ok(retry)
    }

    /// Records a rejected goal proposal and closes the model turn atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or model turn is stale, or the write fails.
    pub fn reject_goal_proposal(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        payload: &[u8],
        now_ms: i64,
    ) -> Result<(), Error> {
        self.record_goal_rejection(lease, input_sequence, payload, true, now_ms)
    }

    /// Saves a rejection and records whether the model may revise its proposal.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or model turn is stale, or the write fails.
    pub fn record_goal_rejection(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        payload: &[u8],
        followup: bool,
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        close_turn(&transaction, lease, input_sequence, followup)?;
        append_worker_record(
            &transaction,
            lease,
            "goal_proposal_rejected",
            payload,
            now_ms,
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Logs that recovery may repeat a provider request whose outcome is unknown.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or database write fails.
    pub fn record_model_retry(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let reference = input_sequence.to_string();
        append_worker_record(
            &transaction,
            lease,
            "model_retry",
            reference.as_bytes(),
            now_ms,
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Records a proposed tool call rejected before dispatch, once per action key.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or database write fails.
    pub fn record_tool_rejection(
        &mut self,
        lease: &Lease,
        action_key: &str,
        payload: &[u8],
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let known = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM tool_rejections WHERE session_id = ?1 AND action_key = ?2)",
            params![lease.session(), action_key], |row| row.get::<_, bool>(0),
        )?;
        if known {
            return Ok(());
        }
        let sequence = append_worker_record(&transaction, lease, "tool_rejected", payload, now_ms)?;
        transaction.execute(
            "INSERT INTO tool_rejections VALUES (?1, ?2, ?3)",
            params![lease.session(), action_key, sequence],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Checks whether a proposed action already has a recorded rejection.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot read the rejection.
    pub fn tool_rejected(&self, session: &str, action_key: &str) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM tool_rejections WHERE session_id = ?1 AND action_key = ?2)",
            params![session, action_key], |row| row.get(0),
        )?)
    }

    /// Records why a worker paused and releases the run atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or database write fails.
    pub fn suspend_worker(
        &mut self,
        lease: &Lease,
        reason: &str,
        now_ms: i64,
    ) -> Result<(), Error> {
        self.pause_worker(lease, &Suspension::new(reason), now_ms, None, false)
    }

    /// Records a suspension with a credential-free explanation for the operator.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or database write fails.
    pub fn suspend_worker_with_detail(
        &mut self,
        lease: &Lease,
        suspension: &Suspension<'_>,
        now_ms: i64,
    ) -> Result<(), Error> {
        self.pause_worker(lease, suspension, now_ms, None, false)
    }

    /// Suspends a leased session and holds its queued work until explicit resume.
    /// The inbox remains intact; reconciliation cannot claim it again.
    /// # Errors
    /// Returns an error if the lease or database write fails.
    pub fn hold_worker(
        &mut self,
        lease: &Lease,
        suspension: &Suspension<'_>,
        now_ms: i64,
    ) -> Result<(), Error> {
        self.pause_worker(lease, suspension, now_ms, None, true)
    }

    /// Records a suspension and schedules the ready session again in the same transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or database write fails.
    pub fn defer_worker(&mut self, lease: &Lease, reason: &str, now_ms: i64) -> Result<(), Error> {
        self.pause_worker(lease, &Suspension::new(reason), now_ms, Some(now_ms), false)
    }

    /// Records a suspension and schedules the session to wake at `ready_at_ms`.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or database write fails.
    pub fn defer_worker_until(
        &mut self,
        lease: &Lease,
        suspension: &Suspension<'_>,
        now_ms: i64,
        ready_at_ms: i64,
    ) -> Result<(), Error> {
        self.pause_worker(lease, suspension, now_ms, Some(ready_at_ms), false)
    }

    /// Counts automatic deadline retries since delivery and completed model steps
    /// since the most recent deadline, if any. Replacement inputs do not count.
    ///
    /// # Errors
    /// Returns an error if the session history cannot be read.
    pub fn deadline_progress(
        &self,
        session: &str,
        delivery: i64,
    ) -> Result<(u32, Option<u32>), Error> {
        Ok(self.connection.query_row(
            "WITH pauses AS (
                SELECT e.sequence, CAST(p.bytes AS TEXT) || char(10) AS note
                FROM events e JOIN payloads p ON p.digest = e.payload_digest
                WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.kind = 'run_suspended'
             ), deadlines AS (
                SELECT sequence, instr(note, ?3 || char(10)) = 1 AS scheduled
                FROM pauses WHERE instr(note, ?3 || char(10)) = 1
                   OR instr(note, 'provider_deadline' || char(10)) = 1
             )
             SELECT (SELECT count(*) FROM deadlines WHERE scheduled),
                    CASE WHEN EXISTS(SELECT 1 FROM deadlines) THEN
                       (SELECT count(*) FROM model_turns WHERE session_id = ?1
                       AND input_sequence > (SELECT max(sequence) FROM deadlines)
                       AND handled = 1 AND suppressed = 0 AND output_sequence IS NOT NULL)
                    END",
            params![session, delivery, DEADLINE_RETRY_SCHEDULED],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// Counts suspensions with this reason recorded after a sequence.
    ///
    /// # Errors
    ///
    /// Returns an error if the events cannot be read.
    pub fn count_suspensions(
        &self,
        session: &str,
        after_sequence: i64,
        reason: &str,
    ) -> Result<u32, Error> {
        Ok(self.connection.query_row(
            "SELECT COUNT(*) FROM events e JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.kind = 'run_suspended'
             AND (CAST(p.bytes AS TEXT) = ?3
                  OR substr(CAST(p.bytes AS TEXT), 1, length(?3) + 1) = ?3 || char(10))",
            params![session, after_sequence, reason],
            |row| row.get(0),
        )?)
    }

    fn pause_worker(
        &mut self,
        lease: &Lease,
        suspension: &Suspension<'_>,
        now_ms: i64,
        wake_at_ms: Option<i64>,
        hold: bool,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        append_worker_record(
            &transaction,
            lease,
            "run_suspended",
            suspension.encode().as_bytes(),
            now_ms,
        )?;
        close_run(&transaction, lease, RunOutcome::Suspended, now_ms)?;
        if hold {
            transaction.execute(
                "INSERT INTO worker_pauses (session_id, requested_at_ms) VALUES (?1, ?2)
                 ON CONFLICT (session_id) DO NOTHING",
                params![lease.session(), now_ms],
            )?;
        }
        if let Some(ready_at_ms) = wake_at_ms {
            queue_activation(
                &transaction,
                lease.session(),
                ready_at_ms,
                ActivationReason::WorkerDeferred,
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Pauses scheduling and asks an active worker to stop at its next boundary.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the request.
    pub fn request_worker_pause(&mut self, session: &str, now_ms: i64) -> Result<bool, Error> {
        Ok(self.connection.execute(
            "INSERT INTO worker_pauses (session_id, requested_at_ms)
             SELECT id, ?2 FROM sessions WHERE id = ?1 AND (
                 EXISTS (SELECT 1 FROM activations WHERE session_id = ?1 AND status = 'pending')
                 OR EXISTS (SELECT 1 FROM runs WHERE session_id = ?1 AND status = 'leased')
             )
             ON CONFLICT (session_id) DO NOTHING",
            params![session, now_ms],
        )? == 1)
    }

    /// Returns whether the worker must pause this session.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn worker_pause_requested(&self, session: &str) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM worker_pauses WHERE session_id = ?1)",
            [session],
            |row| row.get(0),
        )?)
    }

    /// Wakes an existing session after a reviewed suspension.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the wake-up.
    pub fn resume_worker(&mut self, session: &str, now_ms: i64) -> Result<bool, Error> {
        let transaction = self.write()?;
        let cleared =
            transaction.execute("DELETE FROM worker_pauses WHERE session_id = ?1", [session])?;
        // An explicit retry resumes the rejected reply, never its preceding tools.
        // Leave the review history intact so a retry cannot reset the automatic budget.
        transaction.execute(
            "UPDATE model_turns SET followup = 1
             WHERE session_id = ?1 AND handled = 1 AND suppressed = 1 AND followup = 0
               AND input_sequence = (SELECT MAX(input_sequence) FROM model_turns WHERE session_id = ?1)
               AND EXISTS (
                 SELECT 1 FROM events output
                 JOIN events stop ON stop.session_id = output.session_id AND stop.run_id = output.run_id
                 JOIN payloads reason ON reason.digest = stop.payload_digest
                 WHERE output.session_id = ?1 AND output.sequence = model_turns.output_sequence
                   AND stop.sequence > output.sequence AND stop.kind = 'run_suspended'
                   AND CAST(reason.bytes AS TEXT) = 'work_review_required')",
            [session],
        )?;
        // An explicit retry after a stopped standalone plan should use the
        // original request. Older workers called these empty tool batches.
        transaction.execute(
            "UPDATE model_turns SET followup = 1
             WHERE session_id = ?1 AND handled = 1 AND followup = 0 AND suppressed = 0
             AND input_sequence = (SELECT MAX(input_sequence) FROM model_turns WHERE session_id = ?1)
             AND EXISTS (
               SELECT 1 FROM events output JOIN payloads body ON body.digest = output.payload_digest
               JOIN events stop ON stop.session_id = output.session_id AND stop.run_id = output.run_id
               JOIN payloads reason ON reason.digest = stop.payload_digest
               WHERE output.session_id = ?1 AND output.sequence = model_turns.output_sequence
               AND stop.sequence > output.sequence AND stop.kind = 'run_suspended'
               AND CAST(reason.bytes AS TEXT) IN ('empty_tool_response','repeated_plan_without_action')
               AND CASE WHEN json_valid(CAST(body.bytes AS TEXT)) THEN
                 json_extract(CAST(body.bytes AS TEXT), '$.content.finish') = 'work'
                 AND json_array_length(CAST(body.bytes AS TEXT), '$.content.calls') = 0 END)",
            [session],
        )?;
        let queued = queue_activation(
            &transaction,
            session,
            now_ms,
            ActivationReason::WorkerResume,
        )?;
        transaction.commit()?;
        Ok(cleared != 0 || queued)
    }
}

pub(crate) fn append_worker_record(
    transaction: &rusqlite::Transaction<'_>,
    lease: &Lease,
    kind: &'static str,
    payload: &[u8],
    at_ms: i64,
) -> Result<i64, Error> {
    let digest = save_worker_payload(transaction, kind, payload)?;
    append_run_event(
        transaction,
        lease,
        RunEvent {
            kind,
            at_ms,
            payload_digest: &digest,
            actor: None,
            goal_id: None,
            action_id: None,
        },
    )
}

fn map_context(row: &Row<'_>) -> rusqlite::Result<ContextRecord> {
    Ok(ContextRecord {
        sequence: row.get(0)?,
        kind: row.get(1)?,
        goal_id: row.get(2)?,
        bytes: row.get(3)?,
        truncated: row.get(4)?,
        delivery: row.get(5)?,
        action_id: row.get(6)?,
        action_state: row.get(7)?,
    })
}

// Only an applied edit followed by a fresh successful process qualifies.
// These receipts allow more work, never a completion verdict.
fn changed_then_checked(
    transaction: &rusqlite::Transaction<'_>,
    session: &str,
    source: i64,
    after: i64,
) -> Result<bool, Error> {
    Ok(transaction.query_row(
        "WITH results AS (
           SELECT e.sequence, a.tool, a.input_digest, CAST(p.bytes AS TEXT) AS body
           FROM events e JOIN actions a ON a.id=e.action_id AND a.session_id=e.session_id
           JOIN payloads p ON p.digest=e.payload_digest
           WHERE e.session_id=?1 AND e.sequence>?3 AND e.kind='tool_result'
             AND a.state='succeeded' AND a.turn_input_sequence IS NOT NULL
             AND a.tool IN ('workspace.edit','workspace.apply_patch','workspace.replace','workspace.command')
             AND json_valid(CAST(p.bytes AS TEXT))
         )
         SELECT EXISTS (
           SELECT 1 FROM results edit JOIN results cmd ON cmd.sequence>edit.sequence
           WHERE edit.tool!='workspace.command' AND json_extract(edit.body,'$.state')='applied'
             AND cmd.tool='workspace.command' AND json_extract(cmd.body,'$.state')='succeeded'
             AND json_extract(cmd.body,'$.output.exit_code')=0
             AND NOT EXISTS (
               SELECT 1 FROM actions prior
               WHERE prior.session_id=?1 AND prior.tool=edit.tool AND prior.state='succeeded'
                 AND prior.turn_input_sequence>?2 AND prior.turn_input_sequence<?3
                 AND prior.input_digest=edit.input_digest))",
        params![session,source,after],
        |row| row.get(0),
    )?)
}

fn record_work_review(
    transaction: &rusqlite::Transaction<'_>,
    lease: &Lease,
    input: i64,
    payload: &serde_json::Value,
    retry: bool,
    now_ms: i64,
) -> Result<(), Error> {
    close_turn(transaction, lease, input, retry)?;
    transaction.execute(
        "UPDATE model_turns SET suppressed = 1 WHERE session_id = ?1 AND input_sequence = ?2",
        params![lease.session(), input],
    )?;
    append_worker_record(
        transaction,
        lease,
        "work_review_required",
        payload.to_string().as_bytes(),
        now_ms,
    )?;
    Ok(())
}

fn close_turn(
    transaction: &rusqlite::Transaction<'_>,
    lease: &Lease,
    input_sequence: i64,
    followup: bool,
) -> Result<(), Error> {
    let changed = transaction.execute(
        "UPDATE model_turns SET handled = 1, followup = ?3 WHERE session_id = ?1
         AND input_sequence = ?2 AND output_sequence IS NOT NULL AND handled = 0",
        params![lease.session(), input_sequence, followup],
    )?;
    if changed == 0 {
        return Err(Error::TurnState);
    }
    Ok(())
}

/// A model deadline with an automatic wake-up, distinct from a terminal timeout.
pub const DEADLINE_RETRY_SCHEDULED: &str = "provider_deadline_retry_scheduled";

/// Why a run paused, with an optional credential-free explanation.
///
/// The durable `run_suspended` payload is the reason, then a newline and the detail.
/// A payload without a newline is a bare reason, as older runs recorded it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Suspension<'a> {
    /// Stable reason code.
    pub reason: &'a str,
    /// Single-line explanation shown to the operator.
    pub detail: Option<&'a str>,
}

impl<'a> Suspension<'a> {
    /// A suspension with only a reason code.
    #[must_use]
    pub const fn new(reason: &'a str) -> Self {
        Self {
            reason,
            detail: None,
        }
    }

    /// A suspension that also explains itself.
    #[must_use]
    pub const fn with_detail(reason: &'a str, detail: &'a str) -> Self {
        Self {
            reason,
            detail: Some(detail),
        }
    }

    fn encode(&self) -> String {
        match self.detail {
            Some(detail) => format!("{}\n{}", self.reason, detail.replace(['\n', '\r'], " ")),
            None => self.reason.to_owned(),
        }
    }

    /// Splits a recorded payload into its reason and optional detail.
    #[must_use]
    pub fn parse(payload: &'a str) -> Self {
        match payload.split_once('\n') {
            Some((reason, detail)) => Self::with_detail(reason, detail),
            None => Self::new(payload),
        }
    }
}

#[cfg(test)]
mod review_tests {
    use super::ReviewProgress;

    #[test]
    fn only_new_completions_from_the_initial_backlog_extend_repairs() {
        let snapshot = |goal, pending: &[usize], done: &[usize]| ReviewProgress {
            goal,
            pending: pending.to_vec(),
            done: done.iter().copied().collect(),
        };
        let mut saved = snapshot(12, &[1, 2, 3], &[0]);
        assert!(!saved.advance(snapshot(12, &[1, 2], &[0])));
        assert!(!saved.advance(snapshot(12, &[1, 2, 3], &[0, 4])));
        assert!(!saved.advance(snapshot(88, &[2, 3], &[0, 1])));
        assert!(saved.advance(snapshot(12, &[2, 3, 4], &[0, 1])));
        assert!(!saved.advance(snapshot(12, &[1, 3, 4], &[0, 2])));
        assert!(!saved.advance(snapshot(12, &[2, 3], &[0, 1, 4])));
        assert!(saved.advance(snapshot(12, &[3], &[0, 1, 2])));
        assert!(!saved.advance(snapshot(12, &[3], &[0, 1, 2])));
    }
}
