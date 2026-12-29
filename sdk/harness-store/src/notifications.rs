use crate::{
    children::deliver_result, goals::read_status, require_value, Error, GoalStatus, Store, Verdict,
};
use rusqlite::{params, Transaction};
use serde::Serialize;
use std::num::NonZeroU16;

/// One persisted outcome addressed to a goal's requester.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct GoalNotification {
    /// Stable ID used to deduplicate deliveries and acknowledge receipt.
    pub id: i64,
    /// Goal that produced the outcome.
    pub goal_id: i64,
    /// Attempt that produced the outcome.
    pub attempt: i64,
    /// Session that owns the goal.
    pub session: String,
    /// Goal status recorded at the time of this outcome.
    pub status: GoalStatus,
    /// Digest of the contract pinned to the goal.
    pub contract_digest: String,
    /// Digest of the saved certificate for a verified outcome.
    pub certificate_digest: Option<String>,
    /// Tool dispatch that requires review after an uncertain effect.
    pub uncertain_action_id: Option<String>,
    /// Time the worker recorded the outcome, in Unix milliseconds.
    pub recorded_at_ms: i64,
}

impl Store {
    /// Returns the requester's unacknowledged outcomes, oldest ID first.
    /// Polling leaves the notifications in the outbox.
    /// # Errors
    /// Returns an error for an empty actor or a database failure.
    pub fn pending_notifications(
        &self,
        actor: &str,
        limit: NonZeroU16,
    ) -> Result<Vec<GoalNotification>, Error> {
        require_value(actor, "actor ID")?;
        let mut statement = self.connection.prepare(
            "SELECT n.id, n.goal_id, n.attempt_number, r.session_id, n.status, g.contract_digest,
                    n.certificate_digest, n.uncertain_action_id, n.recorded_at_ms
             FROM goal_notifications n JOIN goals g ON g.id = n.goal_id
             JOIN requests r ON r.id = g.request_id
             WHERE n.recipient = ?1 AND n.acknowledged_at_ms IS NULL ORDER BY n.id LIMIT ?2",
        )?;
        let notices = statement.query_map(params![actor, limit.get()], |row| {
            Ok(GoalNotification {
                id: row.get(0)?,
                goal_id: row.get(1)?,
                attempt: row.get(2)?,
                session: row.get(3)?,
                status: read_status(row, 4)?,
                contract_digest: row.get(5)?,
                certificate_digest: row.get(6)?,
                uncertain_action_id: row.get(7)?,
                recorded_at_ms: row.get(8)?,
            })
        })?;
        Ok(notices.collect::<rusqlite::Result<_>>()?)
    }

    /// Acknowledges one outcome for the requester and returns whether it changed.
    /// # Errors
    /// Returns an error for an empty actor or a database failure.
    pub fn acknowledge_notification(
        &mut self,
        actor: &str,
        id: i64,
        now_ms: i64,
    ) -> Result<bool, Error> {
        require_value(actor, "actor ID")?;
        let transaction = self.write()?;
        let updated = transaction.execute(
            "UPDATE goal_notifications SET acknowledged_at_ms = ?3
             WHERE recipient = ?1 AND id = ?2 AND acknowledged_at_ms IS NULL",
            params![actor, id, now_ms],
        )?;
        transaction.commit()?;
        Ok(updated == 1)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum GoalOutcome<'a> {
    Verified(Verdict, &'a str),
    Uncertain(&'a str),
    Cancelled,
    ChildReply(&'a str, Option<&'a str>),
}

impl<'a> GoalOutcome<'a> {
    pub(crate) fn status(self) -> GoalStatus {
        match self {
            Self::Verified(verdict, _) => verdict.goal_status(),
            Self::Uncertain(_) | Self::ChildReply(..) => GoalStatus::NeedsReview,
            Self::Cancelled => GoalStatus::Cancelled,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Verified(Verdict::Pass, _) => "completed",
            Self::Verified(Verdict::Fail, _) => "failed",
            Self::Verified(Verdict::NeedsReview, _) | Self::Uncertain(_) | Self::ChildReply(..) => {
                "needs_review"
            }
            Self::Cancelled => "cancelled",
        }
    }

    pub(crate) fn references(self) -> (Option<&'a str>, Option<&'a str>) {
        match self {
            Self::Verified(_, digest) => (Some(digest), None),
            Self::Uncertain(action) => (None, Some(action)),
            Self::Cancelled | Self::ChildReply(..) => (None, None),
        }
    }
}

// The caller persists the outcome and its audit event in this transaction.
pub(crate) fn record_goal_outcome(
    transaction: &Transaction<'_>,
    goal_id: i64,
    outcome: GoalOutcome<'_>,
    now_ms: i64,
) -> Result<(), Error> {
    let (certificate, action) = outcome.references();
    transaction.execute(
        "INSERT INTO goal_notifications
            (recipient, goal_id, attempt_number, status, certificate_digest, uncertain_action_id, recorded_at_ms)
         SELECT r.actor, g.id, g.current_attempt, ?2, ?3, ?4, ?5
         FROM goals g JOIN requests r ON r.id = g.request_id WHERE g.id = ?1
         ON CONFLICT (goal_id, attempt_number, status) DO NOTHING",
        params![goal_id, outcome.name(), certificate, action, now_ms],
    )?;
    deliver_result(transaction, goal_id, outcome, now_ms)
}
