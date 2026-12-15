use super::{Certificate, Error, Evidence, ExecutionRecord, ExecutionStatus, CHECK_REPORT_SCHEMA};
use crate::{
    goals::read_goal,
    history::{append_run_event, save_payload, RunEvent},
    migrations::EXECUTION_SCHEMA_VERSION,
    notifications::{record_goal_outcome, GoalOutcome},
    scheduler::require_lease,
    Error as StoreError, GoalStatus, Lease, Store, StoredGoal, Verdict,
};
use rusqlite::{params, OptionalExtension};

pub(super) struct Pending {
    pub goal: StoredGoal,
    pub action_ids: Vec<String>,
    pub evidence_digest: Option<String>,
}

pub(super) fn begin(
    store: &mut Store,
    lease: &Lease,
    goal_id: i64,
    now_ms: i64,
) -> Result<Pending, Error> {
    let transaction = store.write()?;
    require_lease(&transaction, lease, now_ms)?;
    let goal = read_goal(&transaction, goal_id)?
        .filter(|goal| goal.session == lease.session())
        .ok_or(StoreError::GoalUnavailable)?;
    if !matches!(
        goal.status,
        GoalStatus::Queued | GoalStatus::Running | GoalStatus::AwaitingVerification
    ) {
        return Err(StoreError::GoalInactive.into());
    }
    let interrupted = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM actions WHERE goal_id = ?1 AND state = 'dispatched')",
        [goal_id],
        |row| row.get::<_, bool>(0),
    )?;
    if interrupted {
        return Err(Error::ActionInFlight);
    }
    transaction.execute(
        "UPDATE goals SET status = 'awaiting_evidence' WHERE id = ?1",
        [goal_id],
    )?;
    let action_ids = {
        let mut query = transaction.prepare(
            "SELECT id FROM actions WHERE goal_id = ?1 AND attempt_number = ?2 ORDER BY id",
        )?;
        let rows = query.query_map(params![goal_id, goal.attempt], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let evidence_digest = transaction.query_row(
        "SELECT digest FROM evidence e WHERE e.goal_id = ?1 AND e.attempt_number = ?2 AND NOT EXISTS (
            SELECT 1 FROM verifications v WHERE v.goal_id = e.goal_id
                AND v.attempt_number = e.attempt_number AND v.evidence_digest = e.digest
         ) ORDER BY e.rowid DESC LIMIT 1",
        params![goal_id, goal.attempt], |row| row.get(0),
    ).optional()?;
    transaction.commit()?;
    Ok(Pending {
        goal,
        action_ids,
        evidence_digest,
    })
}

pub(super) fn save_evidence(
    store: &mut Store,
    lease: &Lease,
    evidence: &Evidence,
    bytes: &[u8],
    now_ms: i64,
) -> Result<String, Error> {
    let transaction = store.write()?;
    require_lease(&transaction, lease, now_ms)?;
    let attempt = require_pending(
        &transaction,
        lease,
        evidence.goal_id,
        &evidence.contract_digest,
    )?;

    let digest = save_payload(&transaction, bytes)?;
    transaction.execute(
        "INSERT INTO evidence (goal_id, attempt_number, digest, at_ms) VALUES (?1, ?2, ?3, ?4)",
        params![evidence.goal_id, attempt, digest, now_ms],
    )?;
    append_run_event(
        &transaction,
        lease,
        RunEvent {
            kind: "evidence_collected",
            at_ms: now_ms,
            payload_digest: &digest,
            actor: Some(&evidence.collector.id),
            goal_id: Some(evidence.goal_id),
            action_id: None,
        },
    )?;
    transaction.commit()?;
    Ok(digest)
}

pub(super) fn record(
    store: &mut Store,
    lease: &Lease,
    certificate: &Certificate,
    execution: &ExecutionStatus,
    now_ms: i64,
) -> Result<(), Error> {
    let bytes = serde_json::to_vec(certificate)?;
    let execution_json = serde_json::to_string(execution)?;
    let transaction = store.write()?;
    require_lease(&transaction, lease, now_ms)?;
    let attempt = require_pending(
        &transaction,
        lease,
        certificate.goal_id,
        &certificate.contract_digest,
    )?;

    let digest = save_payload(&transaction, &bytes)?;
    let outcome = GoalOutcome::Verified(certificate.verdict, &digest);
    let verdict = match certificate.verdict {
        Verdict::Pass => "pass",
        Verdict::Fail => "fail",
        Verdict::NeedsReview => "needs_review",
    };
    transaction.execute(
        "INSERT INTO verifications (goal_id, attempt_number, evidence_digest, contract_digest, verifier_digest,
                                    verdict, certificate_digest, at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            certificate.goal_id,
            attempt,
            certificate.evidence_digest,
            certificate.contract_digest,
            certificate.verifier_digest,
            verdict,
            digest,
            now_ms
        ],
    )?;
    let verification_id = transaction.last_insert_rowid();
    transaction.execute(
        "INSERT INTO verification_executions (verification_id, schema, status_json)
         VALUES (?1, ?2, ?3)",
        params![verification_id, CHECK_REPORT_SCHEMA, execution_json],
    )?;
    let kind = if certificate.diagnostic.is_some() && certificate.verdict == Verdict::NeedsReview {
        "verification_error"
    } else {
        "verification"
    };
    append_run_event(
        &transaction,
        lease,
        RunEvent {
            kind,
            at_ms: now_ms,
            payload_digest: &digest,
            actor: None,
            goal_id: Some(certificate.goal_id),
            action_id: None,
        },
    )?;
    transaction.execute(
        "UPDATE goals SET status = ?2 WHERE id = ?1",
        params![certificate.goal_id, outcome.name()],
    )?;
    record_goal_outcome(&transaction, certificate.goal_id, outcome, now_ms)?;
    transaction.commit()?;
    Ok(())
}

fn require_pending(
    connection: &rusqlite::Connection,
    lease: &Lease,
    goal_id: i64,
    digest: &str,
) -> Result<i64, Error> {
    let goal = read_goal(connection, goal_id)?
        .filter(|goal| goal.session == lease.session() && goal.contract_digest == digest)
        .ok_or(StoreError::GoalUnavailable)?;
    if goal.status != GoalStatus::AwaitingVerification {
        return Err(StoreError::GoalInactive.into());
    }
    Ok(goal.attempt)
}

impl Store {
    /// Reads verification execution history for all recorded attempts at a goal.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read or decode the records.
    pub fn verification_executions(&self, goal_id: i64) -> Result<Vec<ExecutionRecord>, Error> {
        let version = self.schema_version()?;
        if version < 4 {
            return Ok(Vec::new());
        }
        let query = if version >= EXECUTION_SCHEMA_VERSION {
            "SELECT v.id, r.session_id, v.attempt_number, v.certificate_digest, v.at_ms,
                    p.bytes, x.status_json
             FROM verifications v JOIN goals g ON g.id = v.goal_id
             JOIN requests r ON r.id = g.request_id
             JOIN payloads p ON p.digest = v.certificate_digest
             LEFT JOIN verification_executions x ON x.verification_id = v.id
             WHERE v.goal_id = ?1 ORDER BY v.id"
        } else if version >= 6 {
            "SELECT v.id, r.session_id, v.attempt_number, v.certificate_digest, v.at_ms,
                    p.bytes, NULL
             FROM verifications v JOIN goals g ON g.id = v.goal_id
             JOIN requests r ON r.id = g.request_id
             JOIN payloads p ON p.digest = v.certificate_digest
             WHERE v.goal_id = ?1 ORDER BY v.id"
        } else {
            // Certificates recorded before attempt tracking belong to attempt one.
            "SELECT v.id, r.session_id, 1, v.certificate_digest, v.at_ms,
                    p.bytes, NULL
             FROM verifications v JOIN goals g ON g.id = v.goal_id
             JOIN requests r ON r.id = g.request_id
             JOIN payloads p ON p.digest = v.certificate_digest
             WHERE v.goal_id = ?1 ORDER BY v.id"
        };
        let mut statement = self.connection.prepare(query)?;
        let mut rows = statement.query([goal_id])?;
        let mut records = Vec::new();
        while let Some(row) = rows.next()? {
            let bytes: Vec<u8> = row.get(5)?;
            let status_json: Option<String> = row.get(6)?;
            let execution = match status_json {
                Some(json) => serde_json::from_str(&json)?,
                None => ExecutionStatus::Historical,
            };
            records.push(ExecutionRecord {
                verification_id: row.get(0)?,
                session: row.get(1)?,
                attempt: row.get(2)?,
                certificate_digest: row.get(3)?,
                recorded_at_ms: row.get(4)?,
                certificate: serde_json::from_slice(&bytes)?,
                execution,
            });
        }
        Ok(records)
    }

    /// Reads the most recent verification certificate for the goal's current attempt.
    ///
    /// # Errors
    ///
    /// Returns an error if storage cannot read or decode the certificate.
    pub fn verification(&self, goal_id: i64) -> Result<Option<Certificate>, Error> {
        let bytes: Option<Vec<u8>> = self.connection.query_row(
            "SELECT p.bytes FROM verifications v JOIN payloads p ON p.digest = v.certificate_digest
             JOIN goals g ON g.id = v.goal_id AND g.current_attempt = v.attempt_number
             WHERE v.goal_id = ?1 ORDER BY v.id DESC LIMIT 1", [goal_id], |row| row.get(0),
        ).optional()?;
        Ok(bytes
            .map(|bytes| serde_json::from_slice(&bytes))
            .transpose()?)
    }

    /// Appends an owner's correction to a recorded goal outcome.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid owner, session, lease, or correction.
    pub fn append_goal_correction(
        &mut self,
        lease: &Lease,
        goal_id: i64,
        actor: &str,
        correction: &str,
        now_ms: i64,
    ) -> Result<i64, Error> {
        if correction.trim().is_empty() || correction.len() > 4_096 {
            return Err(StoreError::InvalidInput("goal correction").into());
        }
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let goal = read_goal(&transaction, goal_id)?
            .filter(|goal| goal.session == lease.session() && goal.owner == actor)
            .ok_or(StoreError::GoalUnavailable)?;
        if !matches!(
            goal.status,
            GoalStatus::Completed | GoalStatus::Failed | GoalStatus::NeedsReview
        ) {
            return Err(StoreError::GoalInactive.into());
        }
        let digest = save_payload(&transaction, correction.as_bytes())?;
        let sequence = append_run_event(
            &transaction,
            lease,
            RunEvent {
                kind: "goal_correction",
                at_ms: now_ms,
                payload_digest: &digest,
                actor: Some(actor),
                goal_id: Some(goal_id),
                action_id: None,
            },
        )?;
        transaction.commit()?;
        Ok(sequence)
    }
}
