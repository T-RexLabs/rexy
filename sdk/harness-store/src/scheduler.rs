use crate::{
    history::{append_session_event, save_payload, RunEvent},
    Error, Store,
};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};

/// Authority to append to one session while the run holds its lease.
pub struct Lease {
    session: String,
    run_id: i64,
    token: String,
}

impl Lease {
    /// Returns the leased session identifier.
    #[must_use]
    pub fn session(&self) -> &str {
        &self.session
    }

    /// Returns the run identifier.
    #[must_use]
    pub fn run_id(&self) -> i64 {
        self.run_id
    }
}

/// The recorded outcome of a run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunOutcome {
    /// The run paused at a boundary.
    Suspended,
    /// The run finished its work.
    Succeeded,
    /// The run ended after an error.
    Failed,
    /// The run ended after a cancellation.
    Cancelled,
}

impl RunOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Suspended => "suspended",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Recorded timestamps for a claimed session run.
#[derive(Debug, Eq, PartialEq)]
pub struct RunTiming {
    /// Run ID, matching the ID on its audit events.
    pub run_id: i64,
    /// Time the scheduler made work eligible, if the activation time was saved.
    pub ready_at_ms: Option<i64>,
    /// Time the scheduler granted the lease.
    pub started_at_ms: i64,
    /// Time the run ended, or its expiry time for a lost lease.
    pub ended_at_ms: Option<i64>,
    /// Whether the scheduler closed this run at lease expiry.
    pub lease_expired: bool,
}

/// Selects which durable sessions a worker may claim. This does not grant tool access.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ClaimScope {
    /// Accept either kind of session, preserving the unpartitioned worker behavior.
    #[default]
    All,
    /// Accept sessions that are not linked to another goal as child sessions.
    Root,
    /// Accept only sessions with a durable child link.
    Child,
    /// Accept only isolated advisory children with the reserved contract.
    Advisory,
    /// Accept only read-only explorer children with the reserved contract.
    Explorer,
    /// Accept only implementation sub-agents with the reserved contract.
    Implementation,
}

impl ClaimScope {
    fn child_filter(self) -> Option<bool> {
        match self {
            Self::All => None,
            Self::Root => Some(false),
            Self::Child | Self::Advisory | Self::Explorer | Self::Implementation => Some(true),
        }
    }

    fn child_contract(self) -> Option<(&'static str, crate::ContractPin<'static>)> {
        match self {
            Self::Advisory => Some((crate::ADVISORY_KIND, crate::ADVISORY_CONTRACT)),
            Self::Explorer => Some((crate::EXPLORER_KIND, crate::EXPLORER_CONTRACT)),
            Self::Implementation => {
                Some((crate::IMPLEMENTATION_KIND, crate::IMPLEMENTATION_CONTRACT))
            }
            Self::All | Self::Root | Self::Child => None,
        }
    }
}

impl Store {
    /// Restrict this connection's child claims to goals admitted after this call.
    /// Hosts can start workers without opting into recovery of earlier assignments.
    ///
    /// # Errors
    /// Returns an error if the latest goal cannot be read.
    pub fn skip_existing_children(&mut self) -> Result<(), Error> {
        self.child_claim_floor =
            self.connection
                .query_row("SELECT max(id) FROM goals", [], |row| row.get(0))?;
        Ok(())
    }

    /// Reports whether a worker has claimed this session at least once.
    ///
    /// # Errors
    /// Returns an error if the database rejects the read.
    pub fn session_has_run(&self, session: &str) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE session_id = ?1)",
            [session],
            |row| row.get(0),
        )?)
    }

    /// True once a run ended and no lease or pending activation needs its inputs.
    /// A session that has not been admitted yet still needs the prepared inputs.
    ///
    /// # Errors
    /// Returns an error if the scheduler state cannot be read.
    pub fn session_finished_running(&self, session: &str) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE session_id = ?1 AND ended_at_ms IS NOT NULL)
             AND NOT EXISTS(SELECT 1 FROM runs WHERE session_id = ?1 AND status = 'leased')
             AND NOT EXISTS(SELECT 1 FROM activations WHERE session_id = ?1 AND status = 'pending')",
            [session],
            |row| row.get(0),
        )?)
    }

    /// Lists the recorded timing of a session's runs in claim order.
    /// # Errors
    /// Returns an error if the database rejects the read.
    pub fn run_timings(&self, session: &str) -> Result<Vec<RunTiming>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT id, ready_at_ms, started_at_ms, ended_at_ms,
                    status = 'suspended' AND ended_at_ms = expires_at_ms
             FROM runs WHERE session_id = ?1 ORDER BY id",
        )?;
        let runs = statement.query_map([session], |row| {
            Ok(RunTiming {
                run_id: row.get(0)?,
                ready_at_ms: row.get(1)?,
                started_at_ms: row.get(2)?,
                ended_at_ms: row.get(3)?,
                lease_expired: row.get(4)?,
            })
        })?;
        Ok(runs.collect::<rusqlite::Result<_>>()?)
    }

    /// Ends every live lease now, so normal recovery can claim those sessions.
    ///
    /// Call this only while the caller exclusively owns the database, such as at process
    /// start under an exclusive lock. A live lease then belongs to a process that died
    /// without releasing it, and would otherwise block its session until it expires.
    /// Returns the number of leases ended.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the update.
    pub fn expire_abandoned_leases(&mut self, now_ms: i64) -> Result<usize, Error> {
        Ok(self.connection.execute(
            "UPDATE runs SET expires_at_ms = ?1 WHERE status = 'leased' AND expires_at_ms > ?1",
            [now_ms],
        )?)
    }

    /// Claims the next ready session with no live writer.
    ///
    /// If the previous run expired, the new claim suspends it and issues a new
    /// fencing token. A worker can replay the committed history after it claims.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid duration or a database failure.
    pub fn claim_next(&mut self, now_ms: i64, duration_ms: i64) -> Result<Option<Lease>, Error> {
        self.claim_next_in(ClaimScope::All, now_ms, duration_ms)
    }

    /// Claims the next eligible activation in this worker's session scope.
    ///
    /// # Errors
    /// Returns an error for an invalid duration or a database failure.
    pub fn claim_next_in(
        &mut self,
        scope: ClaimScope,
        now_ms: i64,
        duration_ms: i64,
    ) -> Result<Option<Lease>, Error> {
        self.claim_activation(scope, false, now_ms, duration_ms)
    }

    /// Claims a cancelling explorer for model-free recovery, even when paused.
    /// The caller must not run a model or dispatch new tools with this lease.
    /// # Errors
    /// Returns an error for an invalid duration or a database failure.
    pub fn claim_explorer_cancellation(
        &mut self,
        now_ms: i64,
        duration_ms: i64,
    ) -> Result<Option<Lease>, Error> {
        self.claim_activation(ClaimScope::Explorer, true, now_ms, duration_ms)
    }

    /// Claims a cancelling implementation sub-agent for model-free recovery, even when paused.
    /// The caller must not run a model or dispatch new tools with this lease.
    /// # Errors
    /// Returns an error for an invalid duration or a database failure.
    pub fn claim_implementation_cancellation(
        &mut self,
        now_ms: i64,
        duration_ms: i64,
    ) -> Result<Option<Lease>, Error> {
        self.claim_activation(ClaimScope::Implementation, true, now_ms, duration_ms)
    }

    fn claim_activation(
        &mut self,
        scope: ClaimScope,
        cancellation_only: bool,
        now_ms: i64,
        duration_ms: i64,
    ) -> Result<Option<Lease>, Error> {
        let expires_at_ms = lease_expiry(now_ms, duration_ms)?;
        let floor = self.child_claim_floor;
        let transaction = self.write()?;
        let contract = scope.child_contract();
        let activation: Option<(i64, String, i64, String)> = transaction
            .query_row(
                "SELECT a.id, a.session_id, a.ready_at_ms, a.reason FROM activations a
                 WHERE a.status = 'pending' AND a.ready_at_ms <= ?1 AND NOT EXISTS (
                     SELECT 1 FROM runs r WHERE r.session_id = a.session_id
                     AND r.status = 'leased' AND r.expires_at_ms > ?1
                 ) AND (?6 OR NOT EXISTS (
                     SELECT 1 FROM worker_pauses p WHERE p.session_id = a.session_id
                 ))
                 AND (?2 IS NULL OR ?2 = EXISTS (
                     SELECT 1 FROM child_sessions c JOIN goals g ON g.id = c.child_goal
                     WHERE c.session_id = a.session_id AND
                         (?3 IS NULL OR (g.kind = ?3 AND g.contract_id = ?4 AND g.contract_digest = ?5
                                     AND g.current_attempt = 1))
                         AND (NOT ?2 OR ?7 IS NULL OR g.id > ?7)
                         AND (NOT ?6 OR g.status = 'cancelling')
                 ))
                 ORDER BY a.ready_at_ms, a.session_id LIMIT 1",
                params![
                    now_ms,
                    scope.child_filter(),
                    contract.map(|(kind, _)| kind),
                    contract.map(|(_, pin)| pin.id),
                    contract.map(|(_, pin)| pin.digest),
                    cancellation_only,
                    floor,
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((activation_id, session, ready_at_ms, reason)) = activation else {
            return Ok(None);
        };

        end_expired_run(&transaction, &session, now_ms)?;
        let (run_id, token) = transaction.query_row(
            "INSERT INTO runs (session_id, token, started_at_ms, expires_at_ms, status, ready_at_ms, activation_id)
             VALUES (?1, lower(hex(randomblob(16))), ?2, ?3, 'leased', ?4, ?5) RETURNING id, token",
            params![session, now_ms, expires_at_ms, ready_at_ms, activation_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        append_boundary(
            &transaction,
            &session,
            run_id,
            "run_started",
            now_ms,
            &json!({
                "schema": 1, "ready_at_ms": ready_at_ms, "expires_at_ms": expires_at_ms,
                "activation_id": activation_id, "activation_reason": reason
            }),
        )?;
        transaction.execute(
            "UPDATE activations SET status = 'claimed' WHERE id = ?1",
            [activation_id],
        )?;
        transaction.commit()?;
        Ok(Some(Lease {
            session,
            run_id,
            token,
        }))
    }

    /// Extends a live lease to at least the given duration from the current time.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid duration, a stale lease or a database failure.
    pub fn renew(&mut self, lease: &Lease, now_ms: i64, duration_ms: i64) -> Result<(), Error> {
        let expires_at_ms = lease_expiry(now_ms, duration_ms)?;
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        transaction.execute(
            "UPDATE runs SET expires_at_ms = MAX(expires_at_ms, ?2) WHERE id = ?1",
            params![lease.run_id, expires_at_ms],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Ends a run and releases its session claim.
    ///
    /// A wake-up is kept if an inbox message still waits for import.
    ///
    /// # Errors
    ///
    /// Returns an error if the claim is stale or the database rejects the update.
    pub fn finish_run(
        &mut self,
        lease: &Lease,
        outcome: RunOutcome,
        now_ms: i64,
    ) -> Result<(), Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        close_run(&transaction, lease, outcome, now_ms)?;
        transaction.commit()?;
        Ok(())
    }
}

pub(crate) fn close_run(
    transaction: &Transaction<'_>,
    lease: &Lease,
    outcome: RunOutcome,
    now_ms: i64,
) -> Result<(), Error> {
    transaction.execute(
        "UPDATE runs SET status = ?2, ended_at_ms = ?3 WHERE id = ?1",
        params![lease.run_id, outcome.as_str(), now_ms],
    )?;
    append_boundary(
        transaction,
        lease.session(),
        lease.run_id(),
        "run_ended",
        now_ms,
        &json!({
            "schema": 1, "status": outcome.as_str(), "ended_at_ms": now_ms
        }),
    )?;
    if outcome == RunOutcome::Succeeded {
        // An accepted task can span successful runs while an independent
        // check schedules repairs. A follow-up waits for those goals too.
        let released = transaction.execute(
            "UPDATE deferred_messages SET released = 1
             WHERE released = 0 AND inbox_ordinal IN (
                 SELECT ordinal FROM deliverable_inbox WHERE session_id = ?1 AND consumed_sequence IS NULL
             ) AND NOT EXISTS (
                 SELECT 1 FROM requests r JOIN goals g ON g.request_id = r.id
                 WHERE r.session_id = ?1 AND g.status IN ('queued','running','awaiting_verification','cancelling')
             )",
            [lease.session()],
        )?;
        if released > 0 {
            crate::activations::queue_activation(
                transaction,
                lease.session(),
                now_ms,
                crate::activations::ActivationReason::Inbox,
            )?;
        }
    }
    transaction.execute(
        "UPDATE activations SET status = 'satisfied'
         WHERE session_id = ?1 AND status = 'pending' AND NOT EXISTS (
             SELECT 1 FROM wakeable_inbox WHERE session_id = ?1 AND consumed_sequence IS NULL
         ) AND NOT EXISTS (
             SELECT 1 FROM requests r JOIN goals g ON g.request_id = r.id
             WHERE r.session_id = ?1 AND g.status = 'cancelling'
         ) AND NOT EXISTS (
             SELECT 1 FROM actions WHERE session_id = ?1 AND state = 'dispatched'
         )",
        [&lease.session],
    )?;
    Ok(())
}

fn end_expired_run(transaction: &Transaction<'_>, session: &str, now_ms: i64) -> Result<(), Error> {
    let expired: Option<(i64, i64)> = transaction
        .query_row(
            "UPDATE runs SET status = 'suspended', ended_at_ms = expires_at_ms
         WHERE session_id = ?1 AND status = 'leased' AND expires_at_ms <= ?2
         RETURNING id, ended_at_ms",
            params![session, now_ms],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((run_id, ended_at_ms)) = expired {
        append_boundary(
            transaction,
            session,
            run_id,
            "run_ended",
            now_ms,
            &json!({
                "schema": 1, "status": "suspended", "ended_at_ms": ended_at_ms, "reason": "lease_expired"
            }),
        )?;
    }
    Ok(())
}

fn append_boundary(
    transaction: &Transaction<'_>,
    session: &str,
    run_id: i64,
    kind: &'static str,
    now_ms: i64,
    payload: &Value,
) -> Result<(), Error> {
    let bytes =
        serde_json::to_vec(payload).map_err(|_| Error::InvalidInput("run boundary payload"))?;
    let digest = save_payload(transaction, &bytes)?;
    append_session_event(
        transaction,
        session,
        run_id,
        RunEvent {
            kind,
            at_ms: now_ms,
            payload_digest: &digest,
            actor: Some("scheduler"),
            goal_id: None,
            action_id: None,
        },
    )?;
    Ok(())
}
pub(crate) fn require_lease(
    transaction: &Transaction<'_>,
    lease: &Lease,
    now_ms: i64,
) -> Result<(), Error> {
    let valid = transaction.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM runs WHERE id = ?1 AND session_id = ?2 AND token = ?3
             AND status = 'leased' AND started_at_ms <= ?4 AND expires_at_ms > ?4
         )",
        params![lease.run_id, lease.session, lease.token, now_ms],
        |row| row.get::<_, bool>(0),
    )?;
    if !valid {
        return Err(Error::StaleLease);
    }
    Ok(())
}

fn lease_expiry(now_ms: i64, duration_ms: i64) -> Result<i64, Error> {
    if duration_ms <= 0 {
        return Err(Error::InvalidInput("lease duration"));
    }
    now_ms
        .checked_add(duration_ms)
        .ok_or(Error::InvalidInput("lease expiry"))
}
