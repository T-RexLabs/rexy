use crate::{Error, Store};
use rusqlite::{params, Connection, Row};
use serde::Serialize;

/// The work that first made a session eligible to run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationReason {
    /// A pending wake-up retained from an earlier schema.
    Legacy,
    /// An ordinary request or message in the inbox.
    Inbox,
    /// A scheduled timer occurrence.
    Timer,
    /// A recorded child goal result.
    ChildResult,
    /// A new attempt authorized by the goal owner.
    GoalRetry,
    /// A goal cancellation request.
    Cancellation,
    /// An explicit request to resume a worker.
    WorkerResume,
    /// The worker deferred its unfinished work.
    WorkerDeferred,
    /// An expired claim needs a replacement worker.
    LeaseExpired,
    /// A dispatched action still needs an outcome.
    UnfinishedAction,
}

impl ActivationReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::Inbox => "inbox",
            Self::Timer => "timer",
            Self::ChildResult => "child_result",
            Self::GoalRetry => "goal_retry",
            Self::Cancellation => "cancellation",
            Self::WorkerResume => "worker_resume",
            Self::WorkerDeferred => "worker_deferred",
            Self::LeaseExpired => "lease_expired",
            Self::UnfinishedAction => "unfinished_action",
        }
    }

    fn requires_inbox(self) -> bool {
        matches!(
            self,
            Self::Inbox | Self::Timer | Self::ChildResult | Self::GoalRetry
        )
    }

    fn read(row: &Row<'_>, column: usize) -> rusqlite::Result<Self> {
        match row.get_ref(column)?.as_str()? {
            "legacy" => Ok(Self::Legacy),
            "inbox" => Ok(Self::Inbox),
            "timer" => Ok(Self::Timer),
            "child_result" => Ok(Self::ChildResult),
            "goal_retry" => Ok(Self::GoalRetry),
            "cancellation" => Ok(Self::Cancellation),
            "worker_resume" => Ok(Self::WorkerResume),
            "worker_deferred" => Ok(Self::WorkerDeferred),
            "lease_expired" => Ok(Self::LeaseExpired),
            "unfinished_action" => Ok(Self::UnfinishedAction),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

/// How the scheduler handled a wake-up.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationStatus {
    /// Waiting for a run to claim it.
    Pending,
    /// Used to start a run.
    Claimed,
    /// A run already in progress handled the waiting work.
    Satisfied,
}

impl ActivationStatus {
    fn read(row: &Row<'_>, column: usize) -> rusqlite::Result<Self> {
        match row.get_ref(column)?.as_str()? {
            "pending" => Ok(Self::Pending),
            "claimed" => Ok(Self::Claimed),
            "satisfied" => Ok(Self::Satisfied),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

/// One recorded scheduler wake-up.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Activation {
    /// Stable activation identifier.
    pub id: i64,
    /// Time this activation became eligible, in Unix milliseconds.
    pub ready_at_ms: i64,
    /// Source of the first wake-up for this pending activation.
    pub reason: ActivationReason,
    /// The current state of the activation.
    pub status: ActivationStatus,
    /// Run that claimed it, if any.
    pub run_id: Option<i64>,
}

impl Store {
    /// Lists activations for a session in creation order.
    /// # Errors
    /// Returns an error if the database rejects the read.
    pub fn activations(&self, session: &str) -> Result<Vec<Activation>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT a.id, a.ready_at_ms, a.reason, a.status, r.id
             FROM activations a LEFT JOIN runs r ON r.activation_id = a.id
             WHERE a.session_id = ?1 ORDER BY a.id",
        )?;
        let rows = statement.query_map([session], |row| {
            Ok(Activation {
                id: row.get(0)?,
                ready_at_ms: row.get(1)?,
                reason: ActivationReason::read(row, 2)?,
                status: ActivationStatus::read(row, 3)?,
                run_id: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Requests a wake-up for a session with waiting inbox work.
    /// Returns whether a new activation was recorded.
    /// # Errors
    /// Returns an error if the database rejects the update.
    pub fn activate(&mut self, session: &str, now_ms: i64) -> Result<bool, Error> {
        queue_activation(&self.connection, session, now_ms, ActivationReason::Inbox)
    }

    /// Queues unhandled work that lacks a pending activation.
    /// Returns the number of new activations.
    /// # Errors
    /// Returns an error if the database rejects the update.
    pub fn reconcile(&mut self, now_ms: i64) -> Result<usize, Error> {
        Ok(self.connection.execute(
            "WITH work(session_id, priority) AS (
                 SELECT session_id, 0 FROM runs WHERE status = 'leased' AND expires_at_ms <= ?1
                 UNION ALL
                 SELECT a.session_id, 1 FROM actions a JOIN runs r ON r.id = a.dispatched_run_id
                 WHERE a.state = 'dispatched' AND (r.status <> 'leased' OR r.expires_at_ms <= ?1)
                 UNION ALL
                 SELECT r.session_id, 2 FROM requests r
                 JOIN goals g ON g.request_id = r.id WHERE g.status = 'cancelling'
                 UNION ALL
                 SELECT session_id, 3 FROM wakeable_inbox WHERE consumed_sequence IS NULL
             )
             INSERT INTO activations (session_id, ready_at_ms, reason)
             SELECT work.session_id, ?1, CASE MIN(priority)
                 WHEN 0 THEN ?2 WHEN 1 THEN ?3 WHEN 2 THEN ?4 ELSE ?5 END
             FROM work
             WHERE NOT EXISTS (
                 SELECT 1 FROM activations a WHERE a.session_id = work.session_id AND a.status = 'pending'
             )
             GROUP BY work.session_id
             ORDER BY work.session_id
             ON CONFLICT (session_id) WHERE status = 'pending' DO NOTHING",
            params![
                now_ms, ActivationReason::LeaseExpired.as_str(),
                ActivationReason::UnfinishedAction.as_str(), ActivationReason::Cancellation.as_str(),
                ActivationReason::Inbox.as_str(),
            ],
        )?)
    }
}

pub(crate) fn queue_activation(
    connection: &Connection,
    session: &str,
    now_ms: i64,
    reason: ActivationReason,
) -> Result<bool, Error> {
    let count = connection.execute(
        "INSERT INTO activations (session_id, ready_at_ms, reason)
         SELECT ?1, ?2, ?3 FROM sessions WHERE id = ?1
         AND (NOT ?4 OR EXISTS (
             SELECT 1 FROM wakeable_inbox WHERE session_id = ?1 AND consumed_sequence IS NULL
         ))
         AND NOT EXISTS (
             SELECT 1 FROM activations WHERE session_id = ?1 AND status = 'pending'
         )
         ON CONFLICT (session_id) WHERE status = 'pending' DO NOTHING",
        params![session, now_ms, reason.as_str(), reason.requires_inbox()],
    )?;
    if count == 1 {
        return Ok(true);
    }
    // A delayed retry must not hold back new work: pull the pending wake-up forward.
    let advanced = connection.execute(
        "UPDATE activations SET ready_at_ms = ?2
         WHERE session_id = ?1 AND status = 'pending' AND ready_at_ms > ?2
         AND (NOT ?3 OR EXISTS (
             SELECT 1 FROM wakeable_inbox WHERE session_id = ?1 AND consumed_sequence IS NULL
         ))",
        params![session, now_ms, reason.requires_inbox()],
    )?;
    Ok(advanced == 1)
}
