use crate::{
    activations::queue_activation,
    history::{append_run_event, save_payload, RunEvent},
    notifications::{record_goal_outcome, GoalOutcome},
    scheduler::require_lease,
    ActivationReason, Error, GoalKind, GoalStatus, Lease, Store,
};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};

/// A tool version pinned to an admitted goal.
#[derive(Debug, Eq, PartialEq, serde::Serialize)]
pub struct PinnedTool {
    /// Registered tool name.
    pub name: String,
    /// Approved version.
    pub version: String,
}

/// The persistent identity, contract and status of an admitted goal.
#[derive(Debug, Eq, PartialEq, serde::Serialize)]
pub struct StoredGoal {
    /// Request that created the goal.
    pub request_id: i64,
    /// Session that owns the goal.
    pub session: String,
    /// Authenticated requester that owns the goal.
    pub owner: String,
    /// Requested outcome class.
    pub kind: GoalKind,
    /// Stable contract identifier.
    pub contract_id: String,
    /// Digest of the approved revision.
    pub contract_digest: String,
    /// Current goal status.
    pub status: GoalStatus,
    /// Current attempt number, starting at one.
    pub attempt: i64,
}

impl Store {
    /// Looks up a goal by its admitted request ID within the owning session.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot read the association.
    pub fn goal_for_request(&self, session: &str, request: i64) -> Result<Option<i64>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT g.id FROM goals g JOIN requests r ON r.id = g.request_id
             WHERE r.id = ?1 AND r.session_id = ?2",
                params![request, session],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reads an admitted goal's identity, status and pinned contract.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot read the goal.
    pub fn goal(&self, goal_id: i64) -> Result<Option<StoredGoal>, Error> {
        read_goal(&self.connection, goal_id)
    }

    /// Reads the original request bytes for this goal.
    ///
    /// # Errors
    ///
    /// Returns an error if the goal is absent or its request cannot be read.
    pub fn goal_request(&self, goal_id: i64) -> Result<Vec<u8>, Error> {
        self.connection
            .query_row(
                "SELECT p.bytes FROM goals g JOIN requests r ON r.id = g.request_id
             JOIN payloads p ON p.digest = r.payload_digest WHERE g.id = ?1",
                [goal_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::GoalUnavailable)
    }

    /// Reads the actor who established this session, if it exists.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn session_owner(&self, session: &str) -> Result<Option<String>, Error> {
        crate::admission::session_owner(&self.connection, session)
    }

    /// Reports whether the session has received the brief that created a goal.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn goal_brief_delivered(&self, goal_id: i64) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM goals g JOIN requests r ON r.id = g.request_id
                 JOIN inbox i ON i.session_id = r.session_id AND i.kind = 'request'
                 AND i.message_id = CAST(r.id AS TEXT)
             WHERE g.id = ?1 AND i.consumed_sequence IS NOT NULL)",
            [goal_id],
            |row| row.get(0),
        )?)
    }

    /// Reads the goal ID associated with an actor's submission key.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn goal_for_key(&self, actor: &str, key: &str) -> Result<Option<i64>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT g.id FROM goals g JOIN requests r ON r.id = g.request_id
             WHERE r.actor = ?1 AND r.idempotency_key = ?2",
                params![actor, key],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Lists goals of the selected kind that can be verified under this session.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn verifiable_goals(
        &self,
        session: &str,
        kind: &GoalKind,
        contract: &str,
    ) -> Result<Vec<i64>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT g.id FROM goals g JOIN requests r ON r.id = g.request_id
             WHERE r.session_id = ?1 AND g.kind = ?2 AND g.contract_id = ?3
             AND g.status IN ('queued', 'active', 'awaiting_evidence') ORDER BY g.id",
        )?;
        let rows =
            statement.query_map(params![session, kind.as_str(), contract], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Lists goals in this session that can enter verification.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn pending_verifications(&self, session: &str) -> Result<Vec<i64>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT g.id FROM goals g JOIN requests r ON r.id = g.request_id
             WHERE r.session_id = ?1 AND g.status IN ('queued', 'active', 'awaiting_evidence')
             ORDER BY g.id",
        )?;
        let rows = statement.query_map([session], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Returns the goal IDs admitted in this session.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read the goal IDs.
    pub fn session_goals(&self, session: &str) -> Result<Vec<i64>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT g.id FROM goals g JOIN requests r ON r.id = g.request_id
             WHERE r.session_id = ?1 ORDER BY g.id",
        )?;
        let rows = statement.query_map([session], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Reads the approved tools for a goal, ordered by name.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot read the tool pins.
    pub fn goal_tools(&self, goal_id: i64) -> Result<Vec<PinnedTool>, Error> {
        read_goal_tools(&self.connection, goal_id)
    }

    /// Lists goals in this session that can accept new tool work.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot read the goals.
    pub fn runnable_goals(&self, session: &str) -> Result<Vec<i64>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT g.id FROM goals g JOIN requests r ON r.id = g.request_id
             WHERE r.session_id = ?1 AND g.status IN ('queued', 'active') ORDER BY g.id",
        )?;
        let rows = statement.query_map([session], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records an owner's cancellation request and wakes the session.
    ///
    /// Returns false when this goal already has a cancellation request.
    ///
    /// # Errors
    ///
    /// Returns an error if the actor does not own the goal, if the goal has
    /// reached a different terminal state, or if the database rejects the write.
    pub fn request_cancellation(
        &mut self,
        goal_id: i64,
        actor: &str,
        now_ms: i64,
    ) -> Result<bool, Error> {
        let transaction = self.write()?;
        let changed = request_cancellation_in(&transaction, goal_id, actor, now_ms)?;
        transaction.commit()?;
        Ok(changed)
    }

    /// Finalizes cancellation requests with no outstanding tool dispatches.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease is stale or the database rejects the write.
    pub fn finish_cancellations(&mut self, lease: &Lease, now_ms: i64) -> Result<usize, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let goals = {
            let mut statement = transaction.prepare(
                "SELECT g.id, r.actor, g.cancel_requested_at_ms FROM goals g
                 JOIN requests r ON r.id = g.request_id
                 WHERE g.status = 'cancelling' AND r.session_id = ?1 AND NOT EXISTS (
                     SELECT 1 FROM actions a WHERE a.goal_id = g.id AND a.state = 'dispatched'
                 ) ORDER BY g.id",
            )?;
            let rows = statement.query_map([lease.session()], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        for (goal_id, actor, requested_at_ms) in &goals {
            let digest = save_payload(&transaction, requested_at_ms.to_string().as_bytes())?;
            append_run_event(
                &transaction,
                lease,
                RunEvent {
                    kind: "goal_cancelled",
                    at_ms: now_ms,
                    payload_digest: &digest,
                    actor: Some(actor),
                    goal_id: Some(*goal_id),
                    action_id: None,
                },
            )?;
            transaction.execute(
                "UPDATE goals SET status = 'cancelled' WHERE id = ?1",
                [goal_id],
            )?;
            record_goal_outcome(&transaction, *goal_id, GoalOutcome::Cancelled, now_ms)?;
        }
        transaction.commit()?;
        Ok(goals.len())
    }
}

pub(crate) fn request_cancellation_in(
    transaction: &Transaction<'_>,
    goal_id: i64,
    actor: &str,
    now_ms: i64,
) -> Result<bool, Error> {
    let goal = read_goal(transaction, goal_id)?
        .filter(|goal| goal.owner == actor)
        .ok_or(Error::GoalUnavailable)?;
    match goal.status {
        GoalStatus::Cancelling | GoalStatus::Cancelled => return Ok(false),
        GoalStatus::Completed | GoalStatus::Failed => return Err(Error::GoalInactive),
        _ => {}
    }

    transaction.execute(
        "UPDATE goals SET status = 'cancelling', cancel_requested_at_ms = ?2 WHERE id = ?1",
        params![goal_id, now_ms],
    )?;
    queue_activation(
        transaction,
        &goal.session,
        now_ms,
        ActivationReason::Cancellation,
    )?;
    Ok(true)
}

pub(crate) fn read_goal_tools(
    connection: &Connection,
    goal_id: i64,
) -> Result<Vec<PinnedTool>, Error> {
    let mut statement = connection
        .prepare("SELECT name, version FROM goal_tools WHERE goal_id = ?1 ORDER BY name")?;
    let rows = statement.query_map([goal_id], |row| {
        Ok(PinnedTool {
            name: row.get(0)?,
            version: row.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn read_goal(connection: &Connection, id: i64) -> Result<Option<StoredGoal>, Error> {
    let goal = connection
        .query_row(
            "SELECT g.request_id, r.session_id, r.actor, g.kind, g.contract_id,
                    g.contract_digest, g.status, g.current_attempt
             FROM goals g JOIN requests r ON r.id = g.request_id WHERE g.id = ?1",
            [id],
            |row| {
                Ok(StoredGoal {
                    request_id: row.get(0)?,
                    session: row.get(1)?,
                    owner: row.get(2)?,
                    kind: GoalKind::read(row, 3)?,
                    contract_id: row.get(4)?,
                    contract_digest: row.get(5)?,
                    status: read_status(row, 6)?,
                    attempt: row.get(7)?,
                })
            },
        )
        .optional()?;
    Ok(goal)
}

pub(crate) fn read_status(row: &Row<'_>, index: usize) -> rusqlite::Result<GoalStatus> {
    match row.get_ref(index)?.as_str()? {
        "queued" => Ok(GoalStatus::Queued),
        "active" => Ok(GoalStatus::Running),
        "awaiting_evidence" => Ok(GoalStatus::AwaitingVerification),
        "completed" => Ok(GoalStatus::Completed),
        "failed" => Ok(GoalStatus::Failed),
        "needs_review" => Ok(GoalStatus::NeedsReview),
        "cancelling" => Ok(GoalStatus::Cancelling),
        "cancelled" => Ok(GoalStatus::Cancelled),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}
