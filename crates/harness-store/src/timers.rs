use crate::{
    activations::queue_activation, admission::session_owner, goals::read_goal,
    history::save_payload, require_value, ActivationReason, Error, GoalStatus, Store,
};
use rusqlite::{params, Transaction};

/// A scheduled inbox message for an existing session.
#[derive(Debug)]
pub struct Timer<'a> {
    /// Stable timer ID scoped to the session.
    pub id: &'a str,
    /// Destination session.
    pub session: &'a str,
    /// First due time in Unix milliseconds.
    pub first_due_ms: i64,
    /// Time between occurrences. An absent interval makes the timer run once.
    pub interval_ms: Option<i64>,
    /// Message bytes delivered for each occurrence.
    pub payload: &'a [u8],
}

/// A recurring inbox message for a goal, authorized by its owner.
#[derive(Debug)]
pub struct GoalTimer<'a> {
    /// Goal that controls the lifetime of the timer.
    pub goal_id: i64,
    /// Owner of the goal.
    pub actor: &'a str,
    /// Stable timer ID scoped to the goal's session.
    pub id: &'a str,
    /// First due time in Unix milliseconds.
    pub first_due_ms: i64,
    /// Time between occurrences in milliseconds.
    pub interval_ms: i64,
    /// Message bytes delivered for each occurrence.
    pub payload: &'a [u8],
}

struct DueTimer {
    session: String,
    id: String,
    due_ms: i64,
    interval_ms: Option<i64>,
    payload_digest: String,
    goal_id: Option<i64>,
}

impl Store {
    /// Registers a timer and returns whether it was new.
    ///
    /// Repeating the registration leaves its current due time in place.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid identifiers or interval, a reused ID with
    /// different data, an unknown session or a database failure.
    pub fn schedule_timer(&mut self, timer: &Timer<'_>) -> Result<bool, Error> {
        let transaction = self.write()?;
        let added = register_timer(&transaction, timer, None)?;
        transaction.commit()?;
        Ok(added)
    }

    /// Registers a recurring timer for an owned goal.
    ///
    /// The schedule stops when the goal closes or cancellation starts. An
    /// exact repeat returns false, including after the schedule stops.
    /// # Errors
    /// Returns an error if the actor does not own both the goal and its
    /// session, a new timer is requested for an inactive goal, or the
    /// registration is invalid.
    pub fn schedule_goal_timer(&mut self, request: &GoalTimer<'_>) -> Result<bool, Error> {
        let transaction = self.write()?;
        let goal = read_goal(&transaction, request.goal_id)?
            .filter(|goal| goal.owner == request.actor)
            .ok_or(Error::GoalUnavailable)?;
        if session_owner(&transaction, &goal.session)?.as_deref() != Some(request.actor) {
            return Err(Error::GoalUnavailable);
        }
        let timer = Timer {
            id: request.id,
            session: &goal.session,
            first_due_ms: request.first_due_ms,
            interval_ms: Some(request.interval_ms),
            payload: request.payload,
        };
        let added = register_timer(&transaction, &timer, Some(request.goal_id))?;
        if added
            && !matches!(
                goal.status,
                GoalStatus::Queued | GoalStatus::Running | GoalStatus::AwaitingVerification
            )
        {
            return Err(Error::GoalInactive);
        }
        transaction.commit()?;
        Ok(added)
    }

    /// Delivers up to `limit` due timers, one occurrence per timer per call.
    ///
    /// Inbox insertion, activation and advancing the timer commit together.
    /// Recurrences use the previous due time, so delays do not shift the schedule.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the operation.
    pub fn fire_due_timers(&mut self, now_ms: i64, limit: u32) -> Result<usize, Error> {
        let transaction = self.write()?;
        let due = {
            let mut statement = transaction.prepare(
                "SELECT session_id, id, next_due_ms, interval_ms, payload_digest, goal_id FROM timers
                 WHERE next_due_ms <= ?1 ORDER BY next_due_ms, session_id, id LIMIT ?2",
            )?;
            let rows = statement.query_map(params![now_ms, limit], |row| {
                Ok(DueTimer {
                    session: row.get(0)?,
                    id: row.get(1)?,
                    due_ms: row.get(2)?,
                    interval_ms: row.get(3)?,
                    payload_digest: row.get(4)?,
                    goal_id: row.get(5)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        for timer in &due {
            let occurrence = format!("{}:{}", timer.id, timer.due_ms);
            transaction.execute(
                "INSERT INTO inbox (session_id, kind, message_id, actor, payload_digest, arrived_at_ms, timer_goal_id)
                 VALUES (?1, 'timer', ?2, 'scheduler', ?3, ?4, ?5)",
                params![timer.session, occurrence, timer.payload_digest, now_ms, timer.goal_id],
            )?;
            queue_activation(
                &transaction,
                &timer.session,
                now_ms,
                ActivationReason::Timer,
            )?;

            let next_due = timer
                .interval_ms
                .and_then(|interval| timer.due_ms.checked_add(interval));
            transaction.execute(
                "UPDATE timers SET next_due_ms = ?3 WHERE session_id = ?1 AND id = ?2",
                params![timer.session, timer.id, next_due],
            )?;
        }
        transaction.commit()?;
        Ok(due.len())
    }
}

fn register_timer(
    transaction: &Transaction<'_>,
    timer: &Timer<'_>,
    goal_id: Option<i64>,
) -> Result<bool, Error> {
    require_value(timer.session, "session ID")?;
    require_value(timer.id, "timer ID")?;
    if timer.interval_ms.is_some_and(|interval| interval <= 0) {
        return Err(Error::InvalidInput("timer interval"));
    }

    let digest = save_payload(transaction, timer.payload)?;
    let arguments = params![
        timer.session,
        timer.id,
        timer.first_due_ms,
        timer.interval_ms,
        digest,
        goal_id
    ];
    let added = transaction.execute(
        "INSERT INTO timers (session_id, id, first_due_ms, next_due_ms, interval_ms, payload_digest, goal_id)
         VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6) ON CONFLICT (session_id, id) DO NOTHING",
        arguments,
    )?;
    if added == 0 {
        let matches = transaction.query_row(
            "SELECT first_due_ms = ?3 AND interval_ms IS ?4 AND payload_digest = ?5 AND goal_id IS ?6
             FROM timers WHERE session_id = ?1 AND id = ?2",
            arguments,
            |row| row.get::<_, bool>(0),
        )?;
        if !matches {
            return Err(Error::IdempotencyConflict);
        }
    }
    Ok(added == 1)
}
