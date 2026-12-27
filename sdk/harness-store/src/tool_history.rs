use crate::{Error, Store};
use rusqlite::{params, OptionalExtension};
use std::collections::HashSet;

/// An indexed operation in saved session history.
pub struct ToolObservation {
    /// Sequence of the result event within the same session.
    pub sequence: i64,
    /// Name of the capability that was called.
    pub tool: String,
    /// Bounded prefix of its validated arguments.
    pub arguments: Vec<u8>,
    /// Whether the saved arguments extend beyond the prefix.
    pub arguments_clipped: bool,
    /// Recorded outcome of the original call.
    pub state: String,
}

/// A bounded slice of one immutable tool outcome.
pub struct ToolResultPage {
    /// Name of the capability that produced the result.
    pub tool: String,
    /// Saved outcome of that capability call.
    pub state: String,
    /// Size in bytes of the complete saved result.
    pub size: u32,
    /// Payload bytes beginning at the requested offset.
    pub bytes: Vec<u8>,
}

/// A recent successful tool result with its original arguments.
pub struct SavedToolObservation {
    /// Sequence of the result event within the session.
    pub sequence: i64,
    /// Bytes of the saved tool arguments, within the requested limit.
    pub arguments: Vec<u8>,
    /// Bytes of the saved tool output, within the requested limit.
    pub output: Vec<u8>,
}

pub(crate) const RESULTS: &str = "FROM events e
    JOIN actions a ON a.id = e.action_id AND a.session_id = e.session_id
    LEFT JOIN goals g ON g.id = a.goal_id
    WHERE e.session_id = ?1 AND e.kind = 'tool_result' AND a.tool <> ?2
      AND (a.turn_input_sequence IS NOT NULL OR a.operator_command IS NOT NULL OR a.attempt_number = g.current_attempt)";

const RECENT: &str = "AND e.sequence > COALESCE((
    SELECT output_sequence FROM model_turns WHERE session_id = ?1
    AND handled = 1 AND followup = 0 ORDER BY input_sequence DESC LIMIT 1 OFFSET 2
), 0)";

impl Store {
    /// Returns the most recent potential workspace change or command result after a request.
    /// # Errors
    /// Returns an error if storage cannot read the action history.
    pub fn latest_development_result(
        &self,
        session: &str,
        source: i64,
    ) -> Result<Option<i64>, Error> {
        Ok(self.connection.query_row(
            "SELECT MAX(e.sequence) FROM events e JOIN actions a ON a.id = e.action_id
             AND a.session_id = e.session_id WHERE e.session_id = ?1 AND e.sequence > ?2
             AND e.kind = 'tool_result' AND a.tool IN ('workspace.edit','workspace.apply_patch',
             'workspace.replace','workspace.command','workspace.command_result','workspace.command_stop')",
            params![session, source], |row| row.get(0),
        )?)
    }

    /// Reads a bounded tool result recorded in the given session.
    ///
    /// # Errors
    /// Returns an error if storage cannot read the result.
    pub fn recorded_tool_output(
        &self,
        session: &str,
        sequence: i64,
        limit: u32,
    ) -> Result<Option<(Vec<u8>, bool)>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT substr(p.bytes, 1, ?3), length(p.bytes) > ?3
                 FROM events e JOIN payloads p ON p.digest = e.payload_digest
                 WHERE e.session_id = ?1 AND e.sequence = ?2 AND e.kind = 'tool_result'",
                params![session, sequence, limit],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Finds the latest saved result for the exact tool name and argument bytes.
    /// The result belongs to this session and can be loaded by sequence.
    /// # Errors
    /// Returns an error if storage cannot read the history.
    pub fn find_tool_result(
        &self,
        session: &str,
        lookup_tool: &str,
        tool: &str,
        arguments: &[u8],
    ) -> Result<Option<i64>, Error> {
        Ok(self
            .connection
            .query_row(
                &format!(
                    "SELECT e.sequence {RESULTS} AND a.tool = ?3 AND a.input_digest = ?4
                      ORDER BY e.sequence DESC LIMIT 1"
                ),
                params![
                    session,
                    lookup_tool,
                    tool,
                    crate::history::payload_digest(arguments)
                ],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Checks the latest follow-ups for a loop within one delivery and run.
    /// A batch with even one new observation breaks the loop. Compare against
    /// one preceding window too, so alternating calls cannot evade detection.
    /// A new command receipt ID alone does not change an observation.
    ///
    /// # Errors
    /// Returns an error if the handled turns or their actions cannot be read.
    pub fn repeated_followups(
        &self,
        lease: &crate::Lease,
        through: i64,
        limit: u32,
    ) -> Result<bool, Error> {
        self.connection
            .query_row(
                "WITH turns AS MATERIALIZED (
                 SELECT t.input_sequence AS input
                 FROM model_turns t JOIN events e
                   ON e.session_id=t.session_id AND e.sequence=t.output_sequence
                 WHERE t.session_id=?1 AND e.run_id=?2 AND t.source_through=?3
                   AND t.handled=1 AND t.followup=1 AND t.suppressed=0
                   AND t.input_sequence > coalesce((
                       SELECT max(input_sequence) FROM model_turns
                       WHERE session_id=?1 AND source_through=?3 AND suppressed=1
                   ), 0)
                 ORDER BY t.input_sequence DESC LIMIT 2 * ?4
             ), recent AS (
                 SELECT input FROM turns ORDER BY input DESC LIMIT ?4
             ), observations AS (
                 SELECT a.tool, a.tool_version, a.input_digest, a.state, t.input,
                        CASE WHEN a.tool IN ('workspace.command','workspace.command_result') AND json_valid(CAST(p.bytes AS TEXT))
                             THEN json_remove(CAST(p.bytes AS TEXT),'$.command_id','$.timing')
                             ELSE a.result_digest END AS result
                 FROM turns t JOIN actions a ON a.session_id=?1 AND a.turn_input_sequence=t.input
                 LEFT JOIN payloads p ON a.tool IN ('workspace.command','workspace.command_result') AND p.digest=a.result_digest
                 WHERE a.program_parent IS NULL
             )
             SELECT CASE WHEN ?4 > 0 AND (SELECT count(*) FROM recent) = ?4 THEN NOT EXISTS (
                 SELECT 1 FROM observations GROUP BY tool, tool_version, input_digest, state, result
                 HAVING min(input) >= (SELECT min(input) FROM recent)
             ) ELSE 0 END",
                params![lease.session(), lease.run_id(), through, limit],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// Finds recent observations in the current turn that repeat an earlier result.
    /// # Errors
    /// Returns an error if storage cannot read the history.
    pub fn repeated_tool_results(
        &self,
        session: &str,
        lookup_tool: &str,
    ) -> Result<Vec<(String, i64)>, Error> {
        let mut statement = self.connection.prepare(
            "WITH recent AS (
                 SELECT t.input_sequence FROM model_turns t
                 WHERE t.session_id = ?1 AND t.handled = 1 AND t.suppressed = 0 AND t.followup = 1
                 AND t.input_sequence > COALESCE((
                     SELECT MAX(s.input_sequence) FROM model_turns s
                     WHERE s.session_id = ?1 AND s.handled = 1 AND s.followup = 0
                 ), 0)
                 ORDER BY t.input_sequence DESC LIMIT 3
             )
             SELECT a.tool, MAX(previous.sequence)
             FROM actions a
             JOIN actions prior ON prior.session_id = a.session_id AND prior.tool = a.tool
                 AND prior.tool_version = a.tool_version AND prior.input_digest = a.input_digest
                 AND prior.result_digest = a.result_digest
             JOIN events previous ON previous.action_id = prior.id AND previous.session_id = a.session_id
                 AND previous.kind = 'tool_result'
             WHERE a.session_id = ?1 AND a.turn_input_sequence IN (SELECT input_sequence FROM recent)
                 AND ((a.program_parent IS NULL AND prior.program_parent IS NULL)
                      OR a.tool IN ('workspace.read', 'workspace.search', 'workspace.list'))
                 AND a.tool <> ?2 AND prior.turn_input_sequence < a.turn_input_sequence
                 AND a.state = 'succeeded' AND prior.state = 'succeeded'
             GROUP BY a.tool, a.tool_version, a.input_digest ORDER BY MAX(previous.sequence) DESC LIMIT 5",
        )?;
        let rows = statement.query_map(params![session, lookup_tool], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Indexes recent operations without copying their full results.
    ///
    /// The index spans active work and up to two recently settled exchanges.
    /// Repeated calls with the same pinned capability and arguments use the
    /// most recent observation. History lookup operations are omitted.
    ///
    /// # Errors
    /// Returns an error if storage cannot read the history.
    pub fn tool_observations(
        &self,
        session: &str,
        lookup_tool: &str,
    ) -> Result<Vec<ToolObservation>, Error> {
        let mut statement = self.connection.prepare(&format!(
            "WITH recent AS (
                 SELECT e.sequence, a.tool, a.tool_version, a.input_digest, a.state
                 {RESULTS} {RECENT} AND a.program_parent IS NULL
                 ORDER BY e.sequence DESC LIMIT 128
             )
             SELECT r.sequence, r.tool, substr(p.bytes, 1, 180), length(p.bytes) > 180,
                    r.state, r.tool_version, r.input_digest
             FROM recent r JOIN payloads p ON p.digest = r.input_digest ORDER BY r.sequence DESC"
        ))?;
        let mut rows = statement.query(params![session, lookup_tool])?;
        let mut seen = HashSet::new();
        let mut observations = Vec::new();
        while let Some(row) = rows.next()? {
            let tool: String = row.get(1)?;
            let version: String = row.get(5)?;
            let arguments: String = row.get(6)?;
            if seen.insert((tool.clone(), version, arguments)) {
                observations.push(ToolObservation {
                    sequence: row.get(0)?,
                    tool,
                    arguments: row.get(2)?,
                    arguments_clipped: row.get(3)?,
                    state: row.get(4)?,
                });
            }
        }
        Ok(observations)
    }

    /// Reads the complete outputs of one tool's successful turn calls, oldest first.
    ///
    /// # Errors
    /// Returns an error if storage cannot read the outputs.
    pub fn succeeded_tool_outputs(&self, session: &str, tool: &str) -> Result<Vec<Vec<u8>>, Error> {
        self.succeeded_tool_outputs_since(session, tool, 0)
    }

    /// Reads successful tool results after a request boundary, oldest first.
    /// # Errors
    /// Returns an error if storage cannot read the outputs.
    pub fn succeeded_tool_outputs_since(
        &self,
        session: &str,
        tool: &str,
        after: i64,
    ) -> Result<Vec<Vec<u8>>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT output.bytes
             FROM events e JOIN actions a ON a.id = e.action_id AND a.session_id = e.session_id
             JOIN payloads output ON output.digest = e.payload_digest
             WHERE e.session_id = ?1 AND a.tool = ?2 AND e.kind = 'tool_result'
             AND a.turn_input_sequence IS NOT NULL AND a.state = 'succeeded' AND e.sequence > ?3
             ORDER BY e.sequence",
        )?;
        let rows = statement.query_map(params![session, tool, after], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Reads bounded arguments and outputs for one tool in the recent exchanges.
    /// Results are ordered newest first. Oversized records carry byte prefixes.
    ///
    /// # Errors
    /// Returns an error if storage cannot read the history.
    pub fn recent_tool_outputs(
        &self,
        session: &str,
        tool: &str,
        limit: u32,
        bytes_per_payload: u32,
    ) -> Result<Vec<SavedToolObservation>, Error> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT e.sequence, substr(input.bytes, 1, ?4), substr(output.bytes, 1, ?4)
             FROM events e JOIN actions a ON a.id = e.action_id AND a.session_id = e.session_id
             JOIN payloads input ON input.digest = a.input_digest
             JOIN payloads output ON output.digest = e.payload_digest
             WHERE e.session_id = ?1 AND a.tool = ?2 AND e.kind = 'tool_result'
             AND a.turn_input_sequence IS NOT NULL AND a.state = 'succeeded' {RECENT}
             ORDER BY e.sequence DESC LIMIT ?3"
        ))?;
        let rows =
            statement.query_map(params![session, tool, limit, bytes_per_payload], |row| {
                Ok(SavedToolObservation {
                    sequence: row.get(0)?,
                    arguments: row.get(1)?,
                    output: row.get(2)?,
                })
            })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Returns the original sequence named by a successful history lookup.
    /// The caller must validate that result separately before suggesting it.
    /// # Errors
    /// Returns an error if session history cannot be read.
    pub fn lookup_target(
        &self,
        session: &str,
        lookup_tool: &str,
        sequence: i64,
    ) -> Result<Option<i64>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT json_extract(CAST(p.bytes AS TEXT), '$.sequence')
             FROM events e JOIN actions a ON a.id=e.action_id AND a.session_id=e.session_id
             JOIN payloads p ON p.digest=e.payload_digest
             WHERE e.session_id=?1 AND e.sequence=?2 AND e.kind='tool_result'
               AND a.tool=?3 AND a.state='succeeded' AND json_valid(CAST(p.bytes AS TEXT))",
                params![session, sequence, lookup_tool],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Reads a result by its session-local event sequence and byte offset.
    ///
    /// # Errors
    /// Returns an error if storage cannot read the result.
    pub fn tool_result_page(
        &self,
        session: &str,
        lookup_tool: &str,
        sequence: i64,
        offset: u32,
        limit: u32,
    ) -> Result<Option<ToolResultPage>, Error> {
        Ok(self
            .connection
            .query_row(
                &format!(
                    "SELECT r.tool, r.state, length(p.bytes), substr(p.bytes, ?4 + 1, ?5)
                 FROM (SELECT a.tool, a.state, e.payload_digest {RESULTS} AND e.sequence = ?3) r
                 JOIN payloads p ON p.digest = r.payload_digest"
                ),
                params![session, lookup_tool, sequence, offset, limit],
                |row| {
                    Ok(ToolResultPage {
                        tool: row.get(0)?,
                        state: row.get(1)?,
                        size: row.get(2)?,
                        bytes: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }
}
