use crate::{
    activations::queue_activation, history::save_payload, notifications::GoalOutcome,
    ActivationReason, Error, Store,
};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::Serialize;

/// The parent goal and attempt associated with a child session at admission.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct ParentLink {
    /// Parent session to which results are delivered.
    pub session: String,
    /// ID of the goal that requested the child work.
    pub goal_id: i64,
    /// Parent attempt recorded when the child was admitted.
    pub attempt: i64,
}

impl Store {
    /// Reads the immutable parent link for a child goal.
    ///
    /// # Errors
    /// Returns an error if the database cannot read the relationship.
    pub fn child_parent(&self, goal_id: i64) -> Result<Option<ParentLink>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT r.session_id, c.parent_goal, c.parent_attempt FROM child_sessions c
             JOIN goals g ON g.id = c.parent_goal JOIN requests r ON r.id = g.request_id
             WHERE c.child_goal = ?1",
                [goal_id],
                |row| {
                    Ok(ParentLink {
                        session: row.get(0)?,
                        goal_id: row.get(1)?,
                        attempt: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }
}

// The caller records the child outcome under its lease in this same transaction.
pub(crate) fn deliver_result(
    transaction: &Transaction<'_>,
    child_goal: i64,
    outcome: GoalOutcome<'_>,
    now_ms: i64,
) -> Result<(), Error> {
    let link = transaction
        .query_row(
            "SELECT c.session_id, c.parent_goal, c.parent_attempt, r.session_id,
                child.current_attempt, child.contract_digest
         FROM child_sessions c JOIN goals child ON child.id = c.child_goal
         JOIN goals parent ON parent.id = c.parent_goal JOIN requests r ON r.id = parent.request_id
         WHERE c.child_goal = ?1",
            [child_goal],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((child_session, parent_goal, parent_attempt, parent_session, child_attempt, contract)) =
        link
    else {
        return Ok(());
    };
    let status = outcome.name();
    let already_recorded = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM child_results WHERE child_goal = ?1 AND child_attempt = ?2 AND status = ?3)",
        params![child_goal, child_attempt, status], |row| row.get::<_, bool>(0),
    )?;
    if already_recorded {
        return Ok(());
    }

    let (certificate_digest, uncertain_action_id) = outcome.references();
    let payload = serde_json::to_vec(&serde_json::json!({
        "schema": 1, "child_session": child_session, "child_goal": child_goal,
        "child_attempt": child_attempt, "parent_goal": parent_goal, "parent_attempt": parent_attempt,
        "status": outcome.status(), "contract_digest": contract,
        "certificate_digest": certificate_digest, "uncertain_action_id": uncertain_action_id,
    })).map_err(|_| Error::InvalidInput("child result payload"))?;
    let digest = save_payload(transaction, &payload)?;
    let ordinal: i64 = transaction.query_row(
        "INSERT INTO inbox (session_id, kind, message_id, actor, payload_digest, arrived_at_ms)
         VALUES (?1, 'request', ?2, 'harness', ?3, ?4) RETURNING ordinal",
        params![
            parent_session,
            format!("child:{child_goal}:{child_attempt}:{status}"),
            digest,
            now_ms
        ],
        |row| row.get(0),
    )?;
    transaction.execute(
        "INSERT INTO child_results (child_goal, child_attempt, status, inbox_ordinal) VALUES (?1, ?2, ?3, ?4)",
        params![child_goal, child_attempt, status, ordinal],
    )?;
    queue_activation(
        transaction,
        &parent_session,
        now_ms,
        ActivationReason::ChildResult,
    )?;
    Ok(())
}
