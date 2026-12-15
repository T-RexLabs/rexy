use crate::{
    goals::read_goal,
    history::{append_run_event, save_payload, RunEvent},
    notifications::{record_goal_outcome, GoalOutcome},
    require_value,
    scheduler::require_lease,
    Error, GoalStatus, Lease, Store,
};
use rusqlite::{params, OptionalExtension, Row};

/// A tool dispatch authorized by the gateway.
#[derive(Debug)]
pub struct ActionIntent<'a> {
    /// Stable action ID that the downstream tool also receives.
    pub id: &'a str,
    /// Goal on whose behalf the action runs.
    pub goal_id: i64,
    /// Authenticated goal owner.
    pub actor: &'a str,
    /// Registered tool name.
    pub tool: &'a str,
    /// Exact version selected for execution.
    pub tool_version: &'a str,
    /// Canonical, credential-free argument bytes.
    pub input: &'a [u8],
}

/// The disposition of a durable dispatch request.
#[derive(Debug, Eq, PartialEq)]
pub enum ActionStart {
    /// The intent is committed and the caller may dispatch once.
    Dispatch,
    /// The action ID already exists. Use the recorded state.
    Existing(Action),
}

/// Persistent state of a tool action.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActionState {
    /// The dispatch was committed and an outcome is outstanding.
    Dispatched,
    /// The tool confirmed success.
    Succeeded,
    /// The tool confirmed failure.
    Failed,
    /// The external effect could not be determined.
    Unknown,
}

/// A tool outcome and its credential-free payload.
#[derive(Clone, Copy, Debug)]
pub enum ActionOutcome<'a> {
    /// The tool confirmed success.
    Succeeded(&'a [u8]),
    /// The tool confirmed failure.
    Failed(&'a [u8]),
    /// The effect could not be determined.
    Unknown(&'a [u8]),
}

impl<'a> ActionOutcome<'a> {
    pub(crate) fn parts(self) -> (&'static str, &'a [u8]) {
        match self {
            Self::Succeeded(payload) => ("succeeded", payload),
            Self::Failed(payload) => ("failed", payload),
            Self::Unknown(payload) => ("unknown", payload),
        }
    }
}

/// The stored identity, inputs and result of an action.
#[derive(Debug, Eq, PartialEq)]
pub struct Action {
    /// Stable action ID.
    pub id: String,
    /// Recorded goal ID.
    pub goal_id: i64,
    /// Attempt in which the action was first dispatched.
    pub attempt: i64,
    /// Session associated with the action.
    pub session: String,
    /// Authenticated owner at dispatch.
    pub actor: String,
    /// Registered tool name.
    pub tool: String,
    /// Exact version used for dispatch.
    pub tool_version: String,
    /// Digest of the recorded arguments.
    pub input_digest: String,
    /// Persistent action state.
    pub state: ActionState,
    /// Digest of the recorded outcome, when available.
    pub result_digest: Option<String>,
}

const ACTION_COLUMNS: &str =
    "id, goal_id, session_id, actor, tool, tool_version, input_digest, state, result_digest, attempt_number";

impl Store {
    /// Commits an intent before the caller invokes an external tool.
    ///
    /// Returns the existing action for an exact replay. It never grants another
    /// dispatch for an existing action, even if the prior outcome is unknown.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale lease, invalid goal or actor, conflicting
    /// action ID, or a database failure.
    pub fn begin_action(
        &mut self,
        lease: &Lease,
        intent: &ActionIntent<'_>,
        now_ms: i64,
    ) -> Result<ActionStart, Error> {
        require_value(intent.id, "action ID")?;
        require_value(intent.tool, "tool name")?;
        require_value(intent.tool_version, "tool version")?;

        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let goal = read_goal(&transaction, intent.goal_id)?
            .filter(|goal| goal.session == lease.session() && goal.owner == intent.actor)
            .ok_or(Error::GoalUnavailable)?;
        let digest = save_payload(&transaction, intent.input)?;
        if let Some(existing) = read_action(&transaction, intent.id)? {
            let same_call = existing.goal_id == intent.goal_id
                && existing.actor == intent.actor
                && existing.tool == intent.tool
                && existing.tool_version == intent.tool_version
                && existing.input_digest == digest;
            if !same_call {
                return Err(Error::IdempotencyConflict);
            }
            return Ok(ActionStart::Existing(existing));
        }
        if action_exists(&transaction, intent.id)? {
            return Err(Error::IdempotencyConflict);
        }
        if !matches!(goal.status, GoalStatus::Queued | GoalStatus::Running) {
            return Err(Error::GoalInactive);
        }
        let pinned = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM goal_tools WHERE goal_id = ?1 AND name = ?2 AND version = ?3)",
            params![intent.goal_id, intent.tool, intent.tool_version],
            |row| row.get::<_, bool>(0),
        )?;
        if !pinned {
            return Err(Error::ToolUnapproved);
        }

        transaction.execute(
            "INSERT INTO actions (id, session_id, goal_id, dispatched_run_id, actor, tool,
                                  tool_version, input_digest, state, attempt_number)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'dispatched', ?9)",
            params![
                intent.id,
                lease.session(),
                intent.goal_id,
                lease.run_id(),
                intent.actor,
                intent.tool,
                intent.tool_version,
                digest,
                goal.attempt,
            ],
        )?;
        if goal.status == GoalStatus::Queued {
            transaction.execute(
                "UPDATE goals SET status = 'active' WHERE id = ?1",
                [intent.goal_id],
            )?;
        }
        append_run_event(
            &transaction,
            lease,
            RunEvent {
                kind: "tool_intent",
                at_ms: now_ms,
                payload_digest: &digest,
                actor: Some(intent.actor),
                goal_id: Some(intent.goal_id),
                action_id: Some(intent.id),
            },
        )?;
        transaction.commit()?;
        Ok(ActionStart::Dispatch)
    }

    /// Returns outstanding actions left by earlier runs of this session.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease is stale or the database rejects the read.
    pub fn interrupted_actions(
        &mut self,
        lease: &Lease,
        now_ms: i64,
    ) -> Result<Vec<Action>, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let sql = format!(
            "SELECT {ACTION_COLUMNS} FROM actions WHERE session_id = ?1 AND state = 'dispatched'
             AND dispatched_run_id <> ?2 AND goal_id IS NOT NULL ORDER BY dispatched_run_id, rowid"
        );
        let mut statement = transaction.prepare(&sql)?;
        let rows = statement.query_map(params![lease.session(), lease.run_id()], map_action)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records a tool result and its immutable session event in one transaction.
    ///
    /// A current worker may resolve an interrupted dispatch from a prior run.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale lease, a dispatch that is absent or already
    /// resolved, or a database failure.
    pub fn record_action_outcome(
        &mut self,
        lease: &Lease,
        id: &str,
        outcome: ActionOutcome<'_>,
        now_ms: i64,
    ) -> Result<Action, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let action = read_action(&transaction, id)?
            .filter(|action| {
                action.session == lease.session() && action.state == ActionState::Dispatched
            })
            .ok_or(Error::NoOutstandingAction)?;
        let digest = save_action_result(&transaction, id, outcome)?;
        let closed_for_review = matches!(outcome, ActionOutcome::Unknown(_))
            && transaction.execute(
                "UPDATE goals SET status = 'needs_review' WHERE id = ?1 AND status = 'active'",
                [action.goal_id],
            )? == 1;
        append_run_event(
            &transaction,
            lease,
            RunEvent {
                kind: "tool_result",
                at_ms: now_ms,
                payload_digest: &digest,
                actor: Some(&action.actor),
                goal_id: Some(action.goal_id),
                action_id: Some(id),
            },
        )?;
        if closed_for_review {
            record_goal_outcome(
                &transaction,
                action.goal_id,
                GoalOutcome::Uncertain(id),
                now_ms,
            )?;
        }
        let saved = read_action(&transaction, id)?.ok_or(Error::NoOutstandingAction)?;
        transaction.commit()?;
        Ok(saved)
    }

    /// Reads the action associated with an audit event.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn action(&self, id: &str) -> Result<Option<Action>, Error> {
        read_action(&self.connection, id)
    }
}

fn read_action(connection: &rusqlite::Connection, id: &str) -> Result<Option<Action>, Error> {
    let sql = format!("SELECT {ACTION_COLUMNS} FROM actions WHERE id = ?1 AND goal_id IS NOT NULL");
    Ok(connection.query_row(&sql, [id], map_action).optional()?)
}

fn map_action(row: &Row<'_>) -> rusqlite::Result<Action> {
    Ok(Action {
        id: row.get(0)?,
        goal_id: row.get(1)?,
        session: row.get(2)?,
        actor: row.get(3)?,
        tool: row.get(4)?,
        tool_version: row.get(5)?,
        input_digest: row.get(6)?,
        state: read_state(row, 7)?,
        result_digest: row.get(8)?,
        attempt: row.get(9)?,
    })
}

pub(crate) fn read_state(row: &Row<'_>, position: usize) -> rusqlite::Result<ActionState> {
    match row.get_ref(position)?.as_str()? {
        "dispatched" => Ok(ActionState::Dispatched),
        "succeeded" => Ok(ActionState::Succeeded),
        "failed" => Ok(ActionState::Failed),
        "unknown" => Ok(ActionState::Unknown),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(crate) fn action_exists(connection: &rusqlite::Connection, id: &str) -> Result<bool, Error> {
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM actions WHERE id = ?1)",
        [id],
        |row| row.get(0),
    )?)
}

pub(crate) fn save_action_result(
    transaction: &rusqlite::Transaction<'_>,
    id: &str,
    outcome: ActionOutcome<'_>,
) -> Result<String, Error> {
    let (state, payload) = outcome.parts();
    let digest = save_payload(transaction, payload)?;
    transaction.execute(
        "UPDATE actions SET state = ?2, result_digest = ?3 WHERE id = ?1",
        params![id, state, digest],
    )?;
    Ok(digest)
}
