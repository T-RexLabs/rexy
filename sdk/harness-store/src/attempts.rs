use crate::{
    activations::queue_activation,
    goals::{read_goal, read_status},
    history::save_payload,
    require_value,
    verification::Certificate,
    ActivationReason, AttemptStatus, Error, Store, StoredGoal,
};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

/// An explicit decision from the owner to try their goal again.
#[derive(Debug)]
pub struct Retry<'a> {
    /// Unchanged goal to try again.
    pub goal_id: i64,
    /// Authenticated owner of the goal.
    pub actor: &'a str,
    /// Idempotency key scoped to this goal.
    pub key: &'a str,
    /// Owner's reason or correction for the new attempt.
    pub reason: &'a str,
    /// Owner confirmation that a new attempt is safe after an uncertain effect.
    pub confirmed_uncertain_effects: bool,
}

/// The durable result of an owner retry request.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct RetryReceipt {
    /// Attempt number created by this request.
    pub attempt: i64,
    /// Whether this call created the attempt.
    pub accepted: bool,
}

/// An attempt and its retained verifier result, if any.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Attempt {
    /// Attempt number within the goal, starting at one.
    pub number: i64,
    /// State of this attempt.
    pub status: AttemptStatus,
    /// Time when the attempt was authorized.
    pub started_at_ms: i64,
    /// Most recent certificate for this attempt.
    pub verification: Option<Certificate>,
}

impl Store {
    /// Records an owner decision, opens another attempt, and wakes the session atomically.
    ///
    /// An exact replay returns the attempt created by the original retry request.
    /// # Errors
    /// Returns an error for invalid authority, state, or inputs, pending old work,
    /// uncertainty without owner confirmation, or storage failure.
    pub fn retry_goal(&mut self, retry: &Retry<'_>, now_ms: i64) -> Result<RetryReceipt, Error> {
        self.retry_with_authority(retry, None, now_ms)
    }

    /// Schedules repair under the current session lease after a confirmed verifier failure.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease or previous verdict is invalid, or dispatch is uncertain.
    pub fn repair_goal(
        &mut self,
        lease: &crate::Lease,
        retry: &Retry<'_>,
        previous_attempt: i64,
        now_ms: i64,
    ) -> Result<RetryReceipt, Error> {
        self.retry_with_authority(retry, Some((lease, previous_attempt)), now_ms)
    }

    fn retry_with_authority(
        &mut self,
        retry: &Retry<'_>,
        repair: Option<(&crate::Lease, i64)>,
        now_ms: i64,
    ) -> Result<RetryReceipt, Error> {
        require_value(retry.key, "retry key")?;
        require_value(retry.reason, "retry reason")?;
        if retry.key.len() > 128 || retry.reason.len() > 1_500 {
            return Err(Error::InvalidInput("retry key or reason limit"));
        }
        let transaction = self.write()?;
        if let Some((lease, _)) = repair {
            crate::scheduler::require_lease(&transaction, lease, now_ms)?;
        }
        let goal = read_goal(&transaction, retry.goal_id)?
            .filter(|goal| goal.owner == retry.actor)
            .ok_or(Error::GoalUnavailable)?;
        let original: Vec<u8> = transaction.query_row(
            "SELECT p.bytes FROM requests r LEFT JOIN inbox i ON i.session_id = r.session_id
             AND i.kind = 'request' AND i.message_id = CAST(r.id AS TEXT)
             JOIN payloads p ON p.digest = COALESCE(i.payload_digest, r.payload_digest) WHERE r.id = ?1",
            [goal.request_id],
            |row| row.get(0),
        )?;
        let payload = serde_json::to_vec(&serde_json::json!({
            "reason": retry.reason,
            "confirmed_uncertain_effects": retry.confirmed_uncertain_effects,
            "request": String::from_utf8_lossy(&original),
        }))
        .map_err(|_| Error::InvalidInput("retry payload"))?;
        let digest = save_payload(&transaction, &payload)?;
        let prior: Option<(i64, String)> = transaction.query_row(
            "SELECT a.number, i.payload_digest FROM goal_attempts a JOIN inbox i ON i.ordinal = a.retry_inbox
             WHERE a.goal_id = ?1 AND a.retry_key = ?2",
            params![retry.goal_id, retry.key], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        if let Some((attempt, prior_digest)) = prior {
            if digest != prior_digest {
                return Err(Error::IdempotencyConflict);
            }
            return Ok(RetryReceipt {
                attempt,
                accepted: false,
            });
        }
        if !goal.status.can_retry() {
            return Err(Error::GoalInactive);
        }
        let excluded_run = repair
            .map(|(lease, attempt)| {
                authorize_repair(&transaction, lease, retry.goal_id, &goal, attempt)
            })
            .transpose()?;
        let (busy, uncertain) = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE session_id = ?1 AND status = 'leased'
                            AND expires_at_ms > ?2 AND id IS NOT ?4)
                 OR EXISTS (SELECT 1 FROM model_turns WHERE session_id = ?1 AND handled = 0)
                 OR EXISTS (SELECT 1 FROM actions WHERE goal_id = ?3 AND state = 'dispatched'),
                EXISTS (SELECT 1 FROM actions WHERE goal_id = ?3 AND attempt_number = ?5 AND state = 'unknown')",
            params![goal.session, now_ms, retry.goal_id, excluded_run, goal.attempt],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
        )?;
        if busy {
            return Err(Error::RetryBusy);
        }
        if uncertain && (repair.is_some() || !retry.confirmed_uncertain_effects) {
            return Err(Error::RetryUncertain);
        }

        let attempt = goal
            .attempt
            .checked_add(1)
            .ok_or(Error::InvalidInput("attempt number"))?;
        // Request delivery IDs are numeric. Retry IDs share the same inbox ordering.
        let ordinal: i64 = transaction.query_row(
            "INSERT INTO inbox (session_id, kind, message_id, actor, payload_digest, arrived_at_ms)
             VALUES (?1, 'request', ?2, ?3, ?4, ?5) RETURNING ordinal",
            params![
                goal.session,
                format!("retry:{}:{attempt}", retry.goal_id),
                retry.actor,
                digest,
                now_ms
            ],
            |row| row.get(0),
        )?;
        transaction.execute(
            "INSERT INTO goal_attempts (goal_id, number, status, started_at_ms, retry_key, retry_inbox)
             VALUES (?1, ?2, 'queued', ?3, ?4, ?5)",
            params![retry.goal_id, attempt, now_ms, retry.key, ordinal],
        )?;
        transaction.execute(
            "UPDATE goals SET current_attempt = ?2, status = 'queued' WHERE id = ?1",
            params![retry.goal_id, attempt],
        )?;
        queue_activation(
            &transaction,
            &goal.session,
            now_ms,
            ActivationReason::GoalRetry,
        )?;
        transaction.commit()?;
        Ok(RetryReceipt {
            attempt,
            accepted: true,
        })
    }

    /// Returns attempt history in chronological order with the retained certificates.
    /// # Errors
    /// Returns an error if storage cannot read or decode the history.
    pub fn attempts(&self, goal_id: i64) -> Result<Vec<Attempt>, crate::verification::Error> {
        read_attempts(&self.connection, goal_id)
    }

    /// Reads the goal and all attempt records from one consistent database snapshot.
    /// # Errors
    /// Returns an error if storage cannot read or decode the snapshot.
    pub fn inspect_goal(
        &self,
        goal_id: i64,
    ) -> Result<Option<(StoredGoal, Vec<Attempt>)>, crate::verification::Error> {
        let transaction = self.connection.unchecked_transaction()?;
        let result = if let Some(goal) = read_goal(&transaction, goal_id)? {
            Some((goal, read_attempts(&transaction, goal_id)?))
        } else {
            None
        };
        transaction.commit()?;
        Ok(result)
    }
}

fn read_attempts(
    connection: &rusqlite::Connection,
    goal_id: i64,
) -> Result<Vec<Attempt>, crate::verification::Error> {
    let mut statement = connection.prepare(
            "SELECT a.number, a.status, a.started_at_ms, (
                 SELECT p.bytes FROM verifications v JOIN payloads p ON p.digest = v.certificate_digest
                 WHERE v.goal_id = a.goal_id AND v.attempt_number = a.number ORDER BY v.id DESC LIMIT 1
             ) FROM goal_attempts a WHERE a.goal_id = ?1 ORDER BY a.number",
        )?;
    let rows = statement.query_map([goal_id], |row| {
        Ok((
            row.get(0)?,
            read_status(row, 1)?,
            row.get(2)?,
            row.get::<_, Option<Vec<u8>>>(3)?,
        ))
    })?;
    rows.map(|row| {
        let (number, status, started_at_ms, bytes) = row?;
        let verification = bytes
            .map(|bytes| serde_json::from_slice(&bytes))
            .transpose()?;
        Ok(Attempt {
            number,
            status: status.into(),
            started_at_ms,
            verification,
        })
    })
    .collect()
}

fn authorize_repair(
    transaction: &rusqlite::Transaction<'_>,
    lease: &crate::Lease,
    goal_id: i64,
    goal: &StoredGoal,
    previous_attempt: i64,
) -> Result<i64, Error> {
    if lease.session() != goal.session || goal.attempt != previous_attempt {
        return Err(Error::GoalInactive);
    }
    let failed: bool = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM verifications
         WHERE goal_id = ?1 AND attempt_number = ?2 AND verdict = 'fail')",
        params![goal_id, previous_attempt],
        |row| row.get(0),
    )?;
    if !failed {
        return Err(Error::GoalInactive);
    }
    Ok(lease.run_id())
}
