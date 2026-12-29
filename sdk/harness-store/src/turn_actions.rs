use crate::{
    actions::{action_exists, read_state, save_action_result},
    admission::session_owner,
    history::{append_run_event, save_payload, RunEvent},
    require_value,
    scheduler::require_lease,
    ActionOutcome, ActionState, Error, Lease, PinnedTool, Store, ToolPin,
};
use rusqlite::{params, Connection, OptionalExtension, Row};

/// A tool dispatch authorized for a model turn by its session's owner and tool pin.
pub struct TurnActionIntent<'a> {
    /// Stable action identifier.
    pub id: &'a str,
    /// Durable input sequence of the model turn supplying the call.
    pub input_sequence: i64,
    /// Authenticated session owner.
    pub actor: &'a str,
    /// Tool name and exact version.
    pub capability: ToolPin<'a>,
    /// Validated argument bytes.
    pub input: &'a [u8],
}

/// The result of recording a turn dispatch.
pub enum TurnActionStart {
    /// The intent is durable and can dispatch once.
    Dispatch,
    /// This invocation already has an action record.
    Existing(TurnAction),
}

/// A stored action authorized for a model turn.
pub struct TurnAction {
    /// Stable action identifier.
    pub id: String,
    /// Session in which the action was dispatched.
    pub session: String,
    /// Durable input sequence of the model turn supplying the call.
    pub input_sequence: i64,
    /// Authenticated session owner.
    pub actor: String,
    /// Tool name.
    pub tool: String,
    /// Exact version at dispatch.
    pub version: String,
    /// Digest of the saved argument bytes.
    pub input_digest: String,
    /// Parent action for a read dispatched by a program.
    pub program_parent: Option<String>,
    /// Operator command sequence for a direct operator action.
    pub operator_command: Option<i64>,
    /// Current execution state.
    pub state: ActionState,
}

const COLUMNS: &str =
    "id, session_id, coalesce(turn_input_sequence, 0), actor, tool, tool_version, input_digest, state, program_parent, operator_command";

impl Store {
    /// Check for a prior dispatch of a tool for the same owner message.
    /// Failed and interrupted dispatches count, including earlier calls in this batch.
    ///
    /// # Errors
    /// Returns an error if the dispatch history cannot be read.
    pub fn has_other_dispatch(
        &self,
        session: &str,
        owner_source: i64,
        tool: &str,
        except: &str,
    ) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM actions a JOIN model_turns t
             ON t.session_id = a.session_id AND t.input_sequence = a.turn_input_sequence
             WHERE a.session_id = ?1 AND t.owner_source = ?2 AND a.tool = ?3 AND a.id != ?4
               AND a.turn_input_sequence > ?2)",
            params![session, owner_source, tool, except],
            |row| row.get(0),
        )?)
    }

    /// Records versioned tools allowed for future turns in an owned session.
    ///
    /// Existing pins keep their original versions. Only trusted hosts can call this method.
    ///
    /// # Errors
    ///
    /// Returns an error if ownership, input validation, or persistence fails.
    pub fn pin_session_tools(
        &mut self,
        session: &str,
        actor: &str,
        tools: &[ToolPin<'_>],
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        if session_owner(&transaction, session)?.as_deref() != Some(actor) {
            return Err(Error::GoalUnavailable);
        }
        for tool in tools {
            require_value(tool.name, "tool name")?;
            require_value(tool.version, "tool version")?;
            transaction.execute(
                "INSERT INTO session_tools (session_id, name, version) VALUES (?1, ?2, ?3)
                 ON CONFLICT (session_id, name) DO NOTHING",
                params![session, tool.name, tool.version],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Adds tool pins to root sessions owned by the actor. Children retain their own scope.
    ///
    /// Existing pins keep their original versions. Only trusted hosts can call this method.
    ///
    /// # Errors
    ///
    /// Returns an error if input validation or persistence fails.
    pub fn pin_owned_session_tools(
        &mut self,
        actor: &str,
        tools: &[ToolPin<'_>],
    ) -> Result<(), Error> {
        require_value(actor, "actor ID")?;
        let transaction = self.write()?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO session_tools (session_id, name, version)
                 SELECT id, ?2, ?3 FROM sessions WHERE owner = ?1
                 AND NOT EXISTS (SELECT 1 FROM child_sessions c WHERE c.session_id = sessions.id)
                 ON CONFLICT (session_id, name) DO NOTHING",
            )?;
            for tool in tools {
                require_value(tool.name, "tool name")?;
                require_value(tool.version, "tool version")?;
                insert.execute(params![actor, tool.name, tool.version])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Lists the versioned tools allowed for a session.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot read the pins.
    pub fn session_tools(&self, session: &str) -> Result<Vec<PinnedTool>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT name, version FROM session_tools WHERE session_id = ?1 ORDER BY name",
        )?;
        let tools = statement.query_map([session], |row| {
            Ok(PinnedTool {
                name: row.get(0)?,
                version: row.get(1)?,
            })
        })?;
        Ok(tools.collect::<rusqlite::Result<_>>()?)
    }

    /// Records one tool dispatch for the current model turn before execution.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease, owner, turn, or version pin is invalid, or
    /// if the ID was used for a different invocation.
    pub fn begin_turn_action(
        &mut self,
        lease: &Lease,
        intent: &TurnActionIntent<'_>,
        now_ms: i64,
    ) -> Result<TurnActionStart, Error> {
        self.begin_session_action(lease, intent, None, now_ms)
    }

    /// Begin a leased action authorized by a model turn or matching operator request.
    /// # Errors
    /// Rejects stale leases, invalid pins and requests whose arguments differ.
    pub fn begin_session_action(
        &mut self,
        lease: &Lease,
        intent: &TurnActionIntent<'_>,
        operator: Option<i64>,
        now_ms: i64,
    ) -> Result<TurnActionStart, Error> {
        self.begin_dispatch(lease, intent, operator, None, now_ms)
    }

    /// Starts a read under a running program in this same model turn.
    /// # Errors
    /// Rejects stale parents, nested programs and mismatched turn authority.
    pub fn begin_program_read(
        &mut self,
        lease: &Lease,
        intent: &TurnActionIntent<'_>,
        parent: &str,
        now_ms: i64,
    ) -> Result<TurnActionStart, Error> {
        self.begin_dispatch(lease, intent, None, Some(parent), now_ms)
    }

    fn begin_dispatch(
        &mut self,
        lease: &Lease,
        intent: &TurnActionIntent<'_>,
        operator: Option<i64>,
        parent: Option<&str>,
        now_ms: i64,
    ) -> Result<TurnActionStart, Error> {
        require_value(intent.id, "action ID")?;
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        if session_owner(&transaction, lease.session())?.as_deref() != Some(intent.actor) {
            return Err(Error::GoalUnavailable);
        }
        let digest = save_payload(&transaction, intent.input)?;
        if let Some(existing) = read(&transaction, intent.id)? {
            let same = existing.program_parent.as_deref() == parent
                && existing.session == lease.session()
                && existing.input_sequence == intent.input_sequence
                && existing.actor == intent.actor
                && existing.tool == intent.capability.name
                && existing.version == intent.capability.version
                && existing.input_digest == digest;
            return if same {
                Ok(TurnActionStart::Existing(existing))
            } else {
                Err(Error::IdempotencyConflict)
            };
        }
        if action_exists(&transaction, intent.id)? {
            return Err(Error::IdempotencyConflict);
        }

        // New dispatches require a saved response with unsettled work.
        let inserted = if let Some(command) = operator {
            transaction.execute("INSERT INTO actions (id, session_id, operator_command, dispatched_run_id, actor, tool, tool_version, input_digest, state)
                SELECT ?1,c.session_id,c.id,?4,?5,s.name,s.version,?8,'dispatched'
                FROM operator_commands c JOIN session_tools s ON s.session_id=c.session_id
                WHERE c.session_id=?2 AND c.id=?3 AND s.name='workspace.command' AND s.name=?6 AND s.version=?7 AND c.arguments=?9",
                params![intent.id,lease.session(),command,lease.run_id(),intent.actor,intent.capability.name,intent.capability.version,digest,intent.input])?
        } else {
            transaction.execute(
                "INSERT INTO actions (id, session_id, turn_input_sequence, dispatched_run_id,
                                  actor, tool, tool_version, input_digest, state, program_parent)
             SELECT ?1, t.session_id, t.input_sequence, ?4, ?5, s.name, s.version, ?8, 'dispatched', ?9
             FROM model_turns t JOIN session_tools s ON s.session_id = t.session_id
             WHERE t.session_id = ?2 AND t.input_sequence = ?3 AND t.output_sequence IS NOT NULL
               AND t.handled = 0 AND s.name = ?6 AND s.version = ?7
               AND (?9 IS NULL OR EXISTS (
                   SELECT 1 FROM actions p WHERE p.id = ?9 AND p.program_parent IS NULL
                   AND p.session_id = ?2 AND p.turn_input_sequence = ?3 AND p.dispatched_run_id = ?4
                   AND p.actor = ?5 AND p.state = 'dispatched'
               ))",
                params![
                    intent.id,
                    lease.session(),
                    intent.input_sequence,
                    lease.run_id(),
                    intent.actor,
                    intent.capability.name,
                    intent.capability.version,
                    digest,
                    parent,
                ],
            )?
        };
        if inserted == 0 {
            return Err(Error::ToolUnapproved);
        }
        append_run_event(
            &transaction,
            lease,
            RunEvent {
                kind: "tool_intent",
                at_ms: now_ms,
                payload_digest: &digest,
                actor: Some(intent.actor),
                goal_id: None,
                action_id: Some(intent.id),
            },
        )?;
        transaction.commit()?;
        Ok(TurnActionStart::Dispatch)
    }

    /// Reads the turn action associated with an audit event.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn turn_action(&self, id: &str) -> Result<Option<TurnAction>, Error> {
        read(&self.connection, id)
    }

    /// Loads a program read by its exact parent and action identity.
    /// # Errors
    /// Returns an error if the read has no recorded outcome.
    pub fn program_read_result(&self, parent: &str, id: &str) -> Result<(i64, Vec<u8>), Error> {
        Ok(self.connection.query_row(
            "SELECT e.sequence, p.bytes FROM actions a JOIN events e
             ON e.session_id=a.session_id AND e.action_id=a.id AND e.kind='tool_result'
             JOIN payloads p ON p.digest=a.result_digest
             WHERE a.program_parent=?1 AND a.id=?2",
            params![parent, id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// Reads outstanding turn actions from earlier runs of this session.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale lease or database failure.
    pub fn interrupted_turn_actions(
        &mut self,
        lease: &Lease,
        now_ms: i64,
    ) -> Result<Vec<TurnAction>, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let sql = format!(
            "SELECT {COLUMNS} FROM actions WHERE session_id = ?1 AND state = 'dispatched'
             AND dispatched_run_id <> ?2 AND (turn_input_sequence IS NOT NULL OR operator_command IS NOT NULL)
             ORDER BY dispatched_run_id, rowid"
        );
        let mut statement = transaction.prepare(&sql)?;
        let rows = statement.query_map(params![lease.session(), lease.run_id()], map_action)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Saves a turn tool's outcome and its audit event in one transaction.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale lease, a dispatch from another session,
    /// a dispatch that already has an outcome, or a database failure.
    pub fn record_turn_action_outcome(
        &mut self,
        lease: &Lease,
        id: &str,
        outcome: ActionOutcome<'_>,
        now_ms: i64,
    ) -> Result<TurnAction, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let action = read(&transaction, id)?
            .filter(|action| {
                action.session == lease.session() && action.state == ActionState::Dispatched
            })
            .ok_or(Error::NoOutstandingAction)?;
        let digest = save_action_result(&transaction, id, outcome)?;
        append_run_event(
            &transaction,
            lease,
            RunEvent {
                kind: "tool_result",
                at_ms: now_ms,
                payload_digest: &digest,
                actor: Some(&action.actor),
                goal_id: None,
                action_id: Some(id),
            },
        )?;
        let saved = read(&transaction, id)?.ok_or(Error::NoOutstandingAction)?;
        transaction.commit()?;
        Ok(saved)
    }
}

fn read(connection: &Connection, id: &str) -> Result<Option<TurnAction>, Error> {
    let sql =
        format!("SELECT {COLUMNS} FROM actions WHERE id = ?1 AND (turn_input_sequence IS NOT NULL OR operator_command IS NOT NULL)");
    Ok(connection.query_row(&sql, [id], map_action).optional()?)
}

fn map_action(row: &Row<'_>) -> rusqlite::Result<TurnAction> {
    Ok(TurnAction {
        id: row.get(0)?,
        session: row.get(1)?,
        input_sequence: row.get(2)?,
        actor: row.get(3)?,
        tool: row.get(4)?,
        version: row.get(5)?,
        input_digest: row.get(6)?,
        state: read_state(row, 7)?,
        program_parent: row.get(8)?,
        operator_command: row.get(9)?,
    })
}
