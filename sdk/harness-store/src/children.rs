use crate::{
    activations::queue_activation,
    admission::{delegation_anchor, delegation_owner_source},
    goals::{read_goal, read_status, request_cancellation_in},
    history::save_payload,
    notifications::GoalOutcome,
    scheduler::{close_run, require_lease},
    turns::append_worker_record,
    ActivationReason, Error, GoalStatus, Lease, RunOutcome, Store,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::Serialize;

/// Isolated model advice. A reply is never verification evidence.
pub const ADVISORY_KIND: &str = "delegation.advice";
/// Reserved pin for a tool-free advisory request.
pub const ADVISORY_CONTRACT: crate::ContractPin<'static> = crate::ContractPin {
    id: "harness.advisory",
    digest: "advisory-v1",
};

/// A delegated request for bounded, read-only workspace exploration.
pub const EXPLORER_KIND: &str = "delegation.explore";
/// Reserved contract for the isolated explorer gateway.
pub const EXPLORER_CONTRACT: crate::ContractPin<'static> = crate::ContractPin {
    id: "harness.explorer",
    digest: "explorer-v1",
};
/// The fixed capability pins for the explorer contract, distinct from root tools.
pub const EXPLORER_TOOLS: [crate::ToolPin<'static>; 3] = [
    crate::ToolPin {
        name: "subagent.read",
        version: "1",
    },
    crate::ToolPin {
        name: "subagent.list",
        version: "1",
    },
    crate::ToolPin {
        name: "subagent.search",
        version: "1",
    },
];

/// A delegated request to prepare a patch in isolation.
pub const IMPLEMENTATION_KIND: &str = "delegation.implement";
/// Reserved contract for the isolated implementation gateway.
pub const IMPLEMENTATION_CONTRACT: crate::ContractPin<'static> = crate::ContractPin {
    id: "harness.implementation",
    digest: "implementation-v1",
};
/// Capabilities of the implementation gateway, distinct from live workspace tools.
pub const IMPLEMENTATION_TOOLS: [crate::ToolPin<'static>; 5] = [
    EXPLORER_TOOLS[0],
    EXPLORER_TOOLS[1],
    EXPLORER_TOOLS[2],
    crate::ToolPin {
        name: "subagent.patch",
        version: "1",
    },
    crate::ToolPin {
        name: "subagent.test",
        version: "1",
    },
];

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

/// A child's durable identity and current goal status.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct ChildStatus {
    /// Isolated child session.
    pub session: String,
    /// Goal running in the child session.
    pub goal_id: i64,
    /// Current child goal status.
    pub status: GoalStatus,
    /// Delegated assignment, without the attached private context.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment: Option<String>,
    /// Reason the most recent run stopped without a scheduled continuation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suspension: Option<String>,
    /// Parent goal and attempt needed to cancel this child.
    pub parent_goal: i64,
    /// Attempt that admitted this child.
    pub parent_attempt: i64,
    /// Current attempt with a saved implementation proposal, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal_attempt: Option<i64>,
    /// Host reason for withholding a private draft, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch_issue: Option<String>,
    /// Stored proposal identity for checking its disposition without loading the diff.
    #[serde(skip)]
    pub proposal_payload: Option<String>,
    /// Parent event that imported this proposal, if already delivered.
    #[serde(skip)]
    pub proposal_sequence: Option<i64>,
    /// Advisory text already delivered to this parent, when available.
    pub reply: Option<String>,
}

/// An owner-visible projection of one delegated thread.
#[derive(Debug)]
pub struct ChildThread {
    /// Goal status and any settled reply queued for the parent.
    pub child: ChildStatus,
    /// Admitted steering, in delivery order.
    pub steering: Vec<ChildInstruction>,
}

/// One admitted instruction, without any model or tool payloads.
#[derive(Debug, Serialize)]
pub struct ChildInstruction {
    /// Text supplied by the parent.
    pub text: String,
    /// Whether the instruction entered durable history, not whether a model saw it.
    pub imported: bool,
}

/// A settled result imported into the parent session's history.
#[derive(Debug)]
pub struct ImportedChildResult {
    /// Originating child goal.
    pub child_goal: i64,
    /// Originating child attempt, as recorded at settlement.
    pub child_attempt: i64,
    /// Parent goal that admitted the child.
    pub parent_goal: i64,
    /// Parent attempt that admitted the child.
    pub parent_attempt: i64,
    /// Recorded settlement status, not the current goal status.
    pub status: String,
    /// Host reason for withholding an implementation patch, if any.
    pub patch_issue: Option<String>,
    /// Advisory reply, if settled with one.
    pub reply: Option<String>,
}

pub(crate) const MAX_INSTRUCTION_BYTES: u16 = 1024;

impl Store {
    /// Reads the immutable proposal for the exact parent and sub-agent attempts.
    /// This grants no authority to publish the patch. A mismatched scope returns `None`.
    ///
    /// # Errors
    /// Returns an error if the database rejects the read.
    pub fn implementation_proposal(
        &self,
        parent: &ParentLink,
        actor: &str,
        child_goal: i64,
        child_attempt: i64,
    ) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.connection.query_row(
            "SELECT payload.bytes FROM implementation_proposals proposal
             JOIN child_results result ON result.inbox_ordinal = proposal.result_inbox
             JOIN child_sessions link ON link.child_goal = result.child_goal
             JOIN goals parent ON parent.id = link.parent_goal
             JOIN requests request ON request.id = parent.request_id
             JOIN sessions session ON session.id = request.session_id
             JOIN goals child ON child.id = result.child_goal
             JOIN payload_records payload ON payload.digest = proposal.payload_digest
             WHERE request.session_id = ?1 AND session.owner = ?2 AND request.actor = ?2
               AND parent.id = ?3 AND link.parent_attempt = ?4 AND parent.current_attempt = ?4
               AND result.child_goal = ?5 AND result.child_attempt = ?6 AND child.current_attempt = ?6
               AND result.status = 'needs_review' AND child.status = 'needs_review'",
            params![parent.session, actor, parent.goal_id, parent.attempt, child_goal, child_attempt],
            |row| row.get(0),
        ).optional()?)
    }

    /// Reads result provenance for one imported event in the given session.
    /// Callers must authorize access to the parent session before displaying it.
    ///
    /// # Errors
    /// Returns an error if the database rejects the read.
    pub fn imported_child_result(
        &self,
        session: &str,
        sequence: i64,
    ) -> Result<Option<ImportedChildResult>, Error> {
        Ok(self.connection.prepare_cached(
            "SELECT result.child_goal, result.child_attempt, link.parent_goal,
                    link.parent_attempt, result.status,
                    CASE WHEN result.status = 'needs_review'
                           AND json_extract(CAST(p.bytes AS TEXT), '$.advisory') = 1
                         THEN json_extract(CAST(p.bytes AS TEXT), '$.reply') END,
                    json_extract(CAST(p.bytes AS TEXT), '$.patch_issue')
             FROM events e
             JOIN inbox i ON i.ordinal = e.inbox_ordinal AND i.session_id = e.session_id
                         AND i.consumed_sequence = e.sequence AND i.payload_digest = e.payload_digest
             JOIN child_results result ON result.inbox_ordinal = i.ordinal
             JOIN child_sessions link ON link.child_goal = result.child_goal
                                     AND link.parent_goal = e.goal_id
             JOIN goals parent ON parent.id = link.parent_goal
             JOIN requests r ON r.id = parent.request_id AND r.session_id = e.session_id
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE e.session_id = ?1 AND e.sequence = ?2 AND e.kind = 'child_result'",
        )?.query_row(params![session, sequence], |row| {
            Ok(ImportedChildResult {
                child_goal: row.get(0)?,
                child_attempt: row.get(1)?,
                parent_goal: row.get(2)?,
                parent_attempt: row.get(3)?,
                status: row.get(4)?,
                reply: row.get(5)?,
                patch_issue: row.get(6)?,
            })
        }).optional()?)
    }

    /// Reads the immutable request of a first-attempt explorer session.
    ///
    /// An explorer gateway reads its scope here rather than from a tool call or
    /// from the session's most recent message.
    ///
    /// # Errors
    /// Returns an error if the database rejects the read.
    pub fn explorer_request(&self, session: &str) -> Result<Option<Vec<u8>>, Error> {
        self.delegated_request(session, EXPLORER_KIND, EXPLORER_CONTRACT)
    }

    /// Reads the first-attempt implementation request for model policy selection.
    /// Tool dispatch and settlement still require the exact worker lease.
    /// # Errors
    /// Returns an error if the database rejects the read.
    pub fn implementation_request(&self, session: &str) -> Result<Option<Vec<u8>>, Error> {
        self.delegated_request(session, IMPLEMENTATION_KIND, IMPLEMENTATION_CONTRACT)
    }

    fn delegated_request(
        &self,
        session: &str,
        kind: &str,
        contract: crate::ContractPin<'_>,
    ) -> Result<Option<Vec<u8>>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT p.bytes FROM child_sessions c JOIN goals g ON g.id = c.child_goal
             JOIN requests r ON r.id = g.request_id AND r.session_id = c.session_id
             JOIN payloads p ON p.digest = r.payload_digest
             WHERE c.session_id = ?1 AND g.kind = ?2 AND g.contract_id = ?3
               AND g.contract_digest = ?4 AND g.current_attempt = 1",
                params![session, kind, contract.id, contract.digest],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Resolves an active implementation assignment from the worker's lease.
    /// Returns the goal ID and immutable request, not any authority to publish changes.
    /// # Errors
    /// Returns an error if the lease is not live or the database read fails.
    pub fn implementation_assignment(
        &self,
        lease: &Lease,
        now_ms: i64,
    ) -> Result<Option<(i64, Vec<u8>)>, Error> {
        let snapshot = self.connection.unchecked_transaction()?;
        require_lease(&snapshot, lease, now_ms)?;
        Self::read_implementation_assignment(&snapshot, lease.session())
    }

    fn read_implementation_assignment(
        snapshot: &Connection,
        session: &str,
    ) -> Result<Option<(i64, Vec<u8>)>, Error> {
        Ok(snapshot
            .query_row(
                "SELECT g.id, p.bytes FROM child_sessions c
                 JOIN goals g ON g.id = c.child_goal
                 JOIN goals parent ON parent.id = c.parent_goal
                 JOIN requests r ON r.id = g.request_id AND r.session_id = c.session_id
                 JOIN payloads p ON p.digest = r.payload_digest
                 WHERE c.session_id = ?1 AND g.kind = ?2 AND g.contract_id = ?3
                   AND g.contract_digest = ?4 AND g.current_attempt = 1
                   AND g.status IN ('queued', 'active')
                   AND parent.current_attempt = c.parent_attempt",
                params![
                    session,
                    IMPLEMENTATION_KIND,
                    IMPLEMENTATION_CONTRACT.id,
                    IMPLEMENTATION_CONTRACT.digest,
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Loads the last successful private patch from this exact implementation assignment.
    ///
    /// # Errors
    /// Returns an error if the assignment or its recorded action history is unavailable.
    pub fn implementation_patch(
        &self,
        lease: &Lease,
        now_ms: i64,
    ) -> Result<Option<Vec<u8>>, Error> {
        let snapshot = self.connection.unchecked_transaction()?;
        require_lease(&snapshot, lease, now_ms)?;
        let (goal, _) = Self::read_implementation_assignment(&snapshot, lease.session())?
            .ok_or(Error::GoalUnavailable)?;
        // A successor can use a completed patch, but cannot turn an interrupted
        // dispatch into a new successful patch during reconciliation.
        Ok(snapshot
            .query_row(
                "SELECT p.bytes FROM child_sessions c
             JOIN sessions s ON s.id = c.session_id
             JOIN actions a ON a.session_id = s.id AND a.actor = s.owner
             JOIN events i ON i.session_id = s.id AND i.action_id = a.id
                 AND i.kind = 'tool_intent' AND i.payload_digest = a.input_digest
                 AND i.run_id = a.dispatched_run_id AND i.actor = a.actor
             JOIN events e ON e.session_id = s.id AND e.action_id = a.id
                 AND e.kind = 'tool_result' AND e.payload_digest = a.result_digest
                 AND e.run_id = i.run_id AND e.actor = a.actor AND e.sequence > i.sequence
             JOIN payloads p ON p.digest = a.result_digest
             WHERE c.child_goal = ?1 AND a.tool = 'subagent.patch' AND a.tool_version = '1'
                 AND a.turn_input_sequence IS NOT NULL AND a.operator_command IS NULL
                 AND a.program_parent IS NULL AND a.state = 'succeeded'
             ORDER BY e.sequence DESC LIMIT 1",
                [goal],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reads the immutable parent link for a child goal.
    ///
    /// # Errors
    /// Returns an error if the database cannot read the relationship.
    pub fn child_parent(&self, goal_id: i64) -> Result<Option<ParentLink>, Error> {
        read_parent_link(&self.connection, goal_id)
    }

    /// Resolve a delegated session to the parent message that owns its assignment.
    /// Legacy goals without an owner source have no message association.
    ///
    /// # Errors
    /// Returns an error if the database cannot read the relationship.
    pub fn delegating_message(&self, session: &str) -> Result<Option<(String, i64)>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT r.session_id, g.owner_source FROM child_sessions c
             JOIN goals g ON g.id=c.parent_goal JOIN requests r ON r.id=g.request_id
             WHERE c.session_id=?1 AND g.owner_source IS NOT NULL",
                [session],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Checks whether a session is reserved for delegated execution, even after settlement.
    ///
    /// # Errors
    /// Returns an error if the database cannot read the relationship.
    pub fn is_delegated_session(&self, session: &str) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM child_sessions WHERE session_id = ?1)",
            [session],
            |row| row.get(0),
        )?)
    }

    /// Whether the latest owner message has child assignments to control.
    ///
    /// # Errors
    /// Returns an error if the child links cannot be read.
    pub fn current_request_has_children(&self, session: &str) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM requests r JOIN goals g ON g.request_id=r.id
                JOIN child_sessions c ON c.parent_goal=g.id WHERE r.session_id=?1
                AND g.owner_source = (SELECT max(sequence) FROM events
                  WHERE session_id=?1 AND kind='message' AND actor=r.actor))",
            [session],
            |row| row.get(0),
        )?)
    }

    /// Lists children admitted by the owning session's current parent attempt.
    ///
    /// # Errors
    /// Returns an error if the parent scope is unavailable to the actor or the read fails.
    pub fn children_for_parent(
        &self,
        parent: &ParentLink,
        actor: &str,
    ) -> Result<Vec<ChildStatus>, Error> {
        // Check the parent and read its children from the same snapshot.
        let snapshot = self.connection.unchecked_transaction()?;
        require_parent_scope(&snapshot, parent, actor)?;
        query_children(
            &snapshot,
            &parent.session,
            actor,
            Some(parent.goal_id),
            None,
            None,
        )
    }

    /// Reads admitted steering and settled findings without opening the delegated session.
    ///
    /// # Errors
    /// Returns an error if the exact current parent scope or child is unavailable,
    /// or if the database rejects the read.
    pub fn child_thread(
        &self,
        parent: &ParentLink,
        actor: &str,
        child_goal: i64,
    ) -> Result<ChildThread, Error> {
        let snapshot = self.connection.unchecked_transaction()?;
        require_parent_scope(&snapshot, parent, actor)?;
        let child = query_children(
            &snapshot,
            &parent.session,
            actor,
            Some(parent.goal_id),
            Some(child_goal),
            None,
        )?
        .pop()
        .ok_or(Error::GoalUnavailable)?;
        let steering = read_child_steering(&snapshot, parent, &child)?;
        Ok(ChildThread { child, steering })
    }

    /// Lists up to 32 recent children of the actor's current parent attempts.
    ///
    /// # Errors
    /// Returns an error when the database cannot read the relationships.
    pub fn recent_children(&self, session: &str, actor: &str) -> Result<Vec<ChildStatus>, Error> {
        query_children(&self.connection, session, actor, None, None, None)
    }

    /// Lists assignments linked to one original owner message.
    /// # Errors
    /// Returns an error if the child history cannot be read.
    pub fn children_for_request(
        &self,
        session: &str,
        actor: &str,
        source: i64,
    ) -> Result<Vec<ChildStatus>, Error> {
        query_children(&self.connection, session, actor, None, None, Some(source))
    }

    /// Requests cancellation of a child in the owning session's current parent attempt.
    ///
    /// Returns false if cancellation was already requested.
    /// # Errors
    /// Returns an error if the scope or child is unavailable to the actor, the child
    /// ended without cancellation, or the database rejects the write.
    pub fn cancel_child(
        &mut self,
        parent: &ParentLink,
        actor: &str,
        child_goal: i64,
        now_ms: i64,
    ) -> Result<bool, Error> {
        let transaction = self.write()?;
        require_parent_scope(&transaction, parent, actor)?;
        let changed =
            Self::cancel_linked_child_in(&transaction, parent, actor, child_goal, now_ms)?;
        transaction.commit()?;
        Ok(changed)
    }

    /// Requests cancellation only for a child linked to the saved owner turn's anchor.
    ///
    /// Returns false if the child is already cancelling or cancelled.
    /// # Errors
    /// Returns an error if the lease, saved turn, or child link is invalid, the child
    /// ended without cancellation, or the database rejects the write.
    pub fn cancel_turn_child(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        actor: &str,
        child_goal: i64,
        now_ms: i64,
    ) -> Result<bool, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let session = lease.session();
        let source = delegation_owner_source(&transaction, session, input_sequence, actor)?;
        let (goal_id, attempt) = delegation_anchor(&transaction, session, actor, source)?
            .ok_or(Error::GoalUnavailable)?;
        let parent = ParentLink {
            session: session.to_owned(),
            goal_id,
            attempt,
        };
        let changed =
            Self::cancel_linked_child_in(&transaction, &parent, actor, child_goal, now_ms)?;
        transaction.commit()?;
        Ok(changed)
    }

    /// Queues an instruction for an open first-attempt sub-agent of this turn.
    /// An exact replay returns false without enqueuing a second message.
    ///
    /// # Errors
    /// Returns an error for an unauthorized or inactive target, conflicting replay,
    /// invalid instruction, exhausted steering budget, or failed write.
    pub fn steer_turn_child(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        actor: &str,
        child_goal: i64,
        instruction: &str,
        now_ms: i64,
    ) -> Result<bool, Error> {
        if instruction.trim().is_empty() || instruction.len() > usize::from(MAX_INSTRUCTION_BYTES) {
            return Err(Error::InvalidInput("sub-agent steering instruction"));
        }
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let session = lease.session();
        let source = delegation_owner_source(&transaction, session, input_sequence, actor)?;
        let (parent_goal, parent_attempt) =
            delegation_anchor(&transaction, session, actor, source)?
                .ok_or(Error::GoalUnavailable)?;
        let (target, status) =
            steering_target(&transaction, child_goal, parent_goal, parent_attempt)?;
        let replay: Option<Vec<u8>> = transaction
            .query_row(
                "SELECT p.bytes FROM child_steering s JOIN inbox i ON i.ordinal = s.inbox_ordinal
                 JOIN payloads p ON p.digest = i.payload_digest
                 WHERE s.child_goal = ?1 AND s.child_attempt = 1
                   AND s.parent_session = ?2 AND s.parent_input = ?3",
                params![child_goal, session, input_sequence],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(bytes) = replay {
            return if bytes == instruction.as_bytes() {
                Ok(false)
            } else {
                Err(Error::IdempotencyConflict)
            };
        }
        if !matches!(status.as_str(), "queued" | "active") {
            return Err(Error::GoalInactive);
        }
        let message = crate::Message {
            session: &target,
            id: &format!("harness:steer:{child_goal}:{input_sequence}"),
            actor,
            payload: instruction.as_bytes(),
        };
        enqueue_steering(
            &transaction,
            &message,
            child_goal,
            (session, input_sequence),
            now_ms,
        )?;
        transaction.commit()?;
        Ok(true)
    }

    /// Adds a child of the saved model input's owner source to the wait.
    /// Siblings and replays share the first call's deadline.
    ///
    /// # Errors
    /// Returns an error for an invalid lease, target, or conflicting wait.
    pub fn wait_for_turn_child(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        actor: &str,
        child_goal: i64,
        now_ms: i64,
    ) -> Result<i64, Error> {
        const WAIT_MS: i64 = 30_000;
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let session = lease.session();
        let source = delegation_owner_source(&transaction, session, input_sequence, actor)?;
        let (parent_goal, parent_attempt) =
            delegation_anchor(&transaction, session, actor, source)?
                .ok_or(Error::GoalUnavailable)?;
        let child_attempt: i64 = transaction
            .query_row(
                "SELECT g.current_attempt FROM child_sessions c JOIN goals g ON g.id = c.child_goal
                 WHERE c.child_goal = ?1 AND c.parent_goal = ?2 AND c.parent_attempt = ?3",
                params![child_goal, parent_goal, parent_attempt],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::GoalUnavailable)?;
        let deadline = now_ms.saturating_add(WAIT_MS);
        transaction.execute(
            "INSERT INTO child_waits (session_id, input_sequence, child_goal, child_attempt, deadline_ms)
             VALUES (?1, ?2, ?3, ?4, COALESCE((
                 SELECT MIN(deadline_ms) FROM child_waits WHERE session_id = ?1 AND input_sequence = ?2
             ), ?5))
             ON CONFLICT (session_id, input_sequence, child_goal) DO NOTHING",
            params![session, input_sequence, child_goal, child_attempt, deadline],
        )?;
        let deadline = transaction
            .query_row(
                "SELECT deadline_ms FROM child_waits WHERE session_id = ?1 AND input_sequence = ?2
                 AND child_goal = ?3 AND child_attempt = ?4",
                params![session, input_sequence, child_goal, child_attempt],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::IdempotencyConflict)?;
        transaction.commit()?;
        Ok(deadline)
    }

    /// Releases the lease while any requested child result still needs to be imported.
    /// Each result can advance the timeout activation so the worker can import it.
    ///
    /// # Errors
    /// Returns an error if the lease is stale or the store cannot suspend the run.
    pub fn suspend_for_turn_child(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        now_ms: i64,
    ) -> Result<bool, Error> {
        // Ordinary tool follow-ups have no wait. Avoid taking a writer lock
        // on every model step. Recheck the deadline under the lease below.
        if !self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM child_waits
             WHERE session_id = ?1 AND input_sequence = ?2 AND deadline_ms > ?3)",
            params![lease.session(), input_sequence, now_ms],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(false);
        }
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let Some((deadline, arrived)) = transaction
            .query_row(
                "SELECT MIN(w.deadline_ms), MAX(EXISTS (
                     SELECT 1 FROM child_results r JOIN inbox i ON i.ordinal = r.inbox_ordinal
                     WHERE r.child_goal = w.child_goal AND r.child_attempt = w.child_attempt
                       AND i.session_id = w.session_id
                 ))
                 FROM child_waits w JOIN model_turns t USING (session_id, input_sequence)
                 WHERE w.session_id = ?1 AND w.input_sequence = ?2 AND w.deadline_ms > ?3
                   AND t.handled = 1 AND t.followup = 1 AND t.suppressed = 0
                   AND NOT EXISTS (
                       SELECT 1 FROM events e WHERE e.session_id = w.session_id
                         AND e.sequence > t.source_through AND e.kind = 'message'
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM child_results r JOIN inbox i ON i.ordinal = r.inbox_ordinal
                       WHERE r.child_goal = w.child_goal AND r.child_attempt = w.child_attempt
                         AND i.session_id = w.session_id AND i.consumed_sequence IS NOT NULL
                   )
                 GROUP BY w.session_id, w.input_sequence",
                params![lease.session(), input_sequence, now_ms],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()?
        else {
            return Ok(false);
        };
        append_worker_record(
            &transaction,
            lease,
            "run_suspended",
            b"subagent_wait",
            now_ms,
        )?;
        close_run(&transaction, lease, RunOutcome::Suspended, now_ms)?;
        // A result committed after the worker's inbox import must wake it immediately.
        let ready_at = if arrived { now_ms } else { deadline };
        queue_activation(
            &transaction,
            lease.session(),
            ready_at,
            ActivationReason::WorkerDeferred,
        )?;
        transaction.commit()?;
        Ok(true)
    }

    fn cancel_linked_child_in(
        transaction: &Transaction<'_>,
        parent: &ParentLink,
        actor: &str,
        child_goal: i64,
        now_ms: i64,
    ) -> Result<bool, Error> {
        if read_parent_link(transaction, child_goal)?.as_ref() != Some(parent) {
            return Err(Error::GoalUnavailable);
        }
        // A settled delegated reply is already final for this worker, even though
        // the parent must review it and no verifier has certified the goal.
        if transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM child_results cr JOIN goals g ON g.id = cr.child_goal
             WHERE cr.child_goal = ?1 AND cr.child_attempt = g.current_attempt
             AND cr.status = 'needs_review'
             AND ((g.kind, g.contract_id, g.contract_digest) = (?2, ?3, ?4)
               OR (g.kind, g.contract_id, g.contract_digest) = (?5, ?6, ?7)
               OR (g.kind, g.contract_id, g.contract_digest) = (?8, ?9, ?10)))",
            params![
                child_goal,
                ADVISORY_KIND,
                ADVISORY_CONTRACT.id,
                ADVISORY_CONTRACT.digest,
                EXPLORER_KIND,
                EXPLORER_CONTRACT.id,
                EXPLORER_CONTRACT.digest,
                IMPLEMENTATION_KIND,
                IMPLEMENTATION_CONTRACT.id,
                IMPLEMENTATION_CONTRACT.digest,
            ],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(Error::GoalInactive);
        }
        request_cancellation_in(transaction, child_goal, actor, now_ms)
    }

    /// Delivers an advisory or explorer reply for parent review. Only a verifier can complete a goal.
    ///
    /// Returns false if there is no open child with a reply under this lease.
    ///
    /// # Errors
    /// Returns an error if the lease is stale or the transaction fails.
    pub fn complete_child_reply(&mut self, lease: &Lease, now_ms: i64) -> Result<bool, Error> {
        self.settle_child_reply(lease, None, None, None, now_ms)
    }

    /// Settles an implementation reply and its server-generated plan together.
    /// This records a proposal; it does not authorize applying the plan.
    ///
    /// # Errors
    /// Returns an error for a stale lease, empty plan, or transaction failure.
    pub fn complete_implementation_reply(
        &mut self,
        lease: &Lease,
        child_goal: i64,
        plan: &[u8],
        now_ms: i64,
    ) -> Result<bool, Error> {
        if plan.is_empty() {
            return Err(Error::InvalidInput("empty implementation proposal"));
        }
        self.settle_child_reply(lease, Some(child_goal), Some(plan), None, now_ms)
    }

    /// Settles an implementation reply when no patch was prepared.
    /// # Errors
    /// Returns an error for a stale lease or transaction failure.
    pub fn complete_implementation_without_patch(
        &mut self,
        lease: &Lease,
        child_goal: i64,
        now_ms: i64,
    ) -> Result<bool, Error> {
        self.settle_child_reply(lease, Some(child_goal), None, None, now_ms)
    }

    /// Deliver a host diagnostic in place of a draft that cannot be published.
    /// The original model reply and tool results stay in the private history.
    ///
    /// # Errors
    /// Returns an error for a stale lease or transaction failure.
    pub fn withhold_implementation_patch(
        &mut self,
        lease: &Lease,
        child_goal: i64,
        code: &str,
        detail: &str,
        now_ms: i64,
    ) -> Result<bool, Error> {
        self.settle_child_reply(lease, Some(child_goal), None, Some((code, detail)), now_ms)
    }

    fn settle_child_reply(
        &mut self,
        lease: &Lease,
        implementation_goal: Option<i64>,
        proposal: Option<&[u8]>,
        issue: Option<(&str, &str)>,
        now_ms: i64,
    ) -> Result<bool, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let Some((goal_id, reply)) =
            saved_child_reply(&transaction, lease.session(), implementation_goal)?
        else {
            return Ok(false);
        };

        transaction.execute(
            "UPDATE goals SET status = 'needs_review' WHERE id = ?1",
            [goal_id],
        )?;
        // An advisory reply belongs in the parent inbox, not in certificate-backed notifications.
        deliver_result(
            &transaction,
            goal_id,
            GoalOutcome::ChildReply(
                issue.map_or(&reply, |(_, detail)| detail),
                issue.map(|(code, _)| code),
            ),
            now_ms,
        )?;
        if let Some(plan) = proposal {
            let digest = save_payload(&transaction, plan)?;
            let inserted = transaction.execute(
                "INSERT INTO implementation_proposals (result_inbox, payload_digest)
                 SELECT inbox_ordinal, ?2 FROM child_results
                 WHERE child_goal = ?1 AND child_attempt = 1 AND status = 'needs_review'",
                params![goal_id, digest],
            )?;
            if inserted != 1 {
                return Err(Error::GoalUnavailable);
            }
        }
        transaction.commit()?;
        Ok(true)
    }
}

fn query_children(
    connection: &Connection,
    session: &str,
    actor: &str,
    parent: Option<i64>,
    child: Option<i64>,
    owner_source: Option<i64>,
) -> Result<Vec<ChildStatus>, Error> {
    let mut statement = connection.prepare(
        "SELECT c.session_id, c.child_goal,
            CASE WHEN g.status = 'queued' AND EXISTS (
                 SELECT 1 FROM runs WHERE session_id = c.session_id AND status = 'leased'
            ) THEN 'active' ELSE g.status END,
            c.parent_goal, c.parent_attempt,
            CASE WHEN json_extract(CAST(p.bytes AS TEXT), '$.advisory') = 1
                 THEN json_extract(CAST(p.bytes AS TEXT), '$.reply') END,
            CASE WHEN proposal.result_inbox IS NOT NULL AND g.status = 'needs_review'
                 THEN result.child_attempt END,
            CASE WHEN g.status = 'queued' AND NOT EXISTS (
                 SELECT 1 FROM activations WHERE session_id = c.session_id AND status = 'pending'
            ) THEN (
                SELECT CAST(reason.bytes AS TEXT)
                FROM events stop JOIN payloads reason ON reason.digest = stop.payload_digest
                WHERE stop.session_id = c.session_id AND stop.kind = 'run_suspended'
                  AND stop.run_id = (SELECT id FROM runs WHERE session_id = c.session_id
                                     ORDER BY id DESC LIMIT 1)
                ORDER BY stop.sequence DESC LIMIT 1
            ) END,
            CASE WHEN r.source = 'harness.delegation' AND json_valid(CAST(brief.bytes AS TEXT))
                 THEN substr(json_extract(CAST(brief.bytes AS TEXT), '$.question'), 1, 512) END,
            proposal.payload_digest, i.consumed_sequence,
            json_extract(CAST(p.bytes AS TEXT), '$.patch_issue')
         FROM child_sessions c JOIN goals g ON g.id = c.child_goal
         JOIN requests assignment ON assignment.id = g.request_id
         JOIN payloads brief ON brief.digest = assignment.payload_digest
         JOIN goals anchor ON anchor.id = c.parent_goal AND anchor.current_attempt = c.parent_attempt
         JOIN requests r ON r.id = anchor.request_id
         LEFT JOIN child_results result ON result.child_goal = c.child_goal
             AND result.child_attempt = g.current_attempt AND result.status = 'needs_review'
         LEFT JOIN inbox i ON i.ordinal = result.inbox_ordinal AND i.session_id = r.session_id
         LEFT JOIN implementation_proposals proposal ON proposal.result_inbox = i.ordinal
         LEFT JOIN payloads p ON p.digest = i.payload_digest
         WHERE r.session_id = ?1 AND r.actor = ?2 AND (?3 IS NULL OR c.parent_goal = ?3)
           AND (?4 IS NULL OR c.child_goal = ?4)
           AND (?5 IS NULL OR anchor.owner_source = ?5)
          ORDER BY c.child_goal DESC LIMIT CASE WHEN ?3 IS NULL THEN 32 ELSE -1 END",
    )?;
    let rows = statement.query_map(
        params![session, actor, parent, child, owner_source],
        |row| {
            Ok(ChildStatus {
                session: row.get(0)?,
                goal_id: row.get(1)?,
                status: read_status(row, 2)?,
                parent_goal: row.get(3)?,
                parent_attempt: row.get(4)?,
                reply: row.get(5)?,
                proposal_attempt: row.get(6)?,
                proposal_payload: row.get(9)?,
                proposal_sequence: row.get(10)?,
                patch_issue: row.get(11)?,
                assignment: row.get(8)?,
                suspension: row
                    .get::<_, Option<String>>(7)?
                    .and_then(|value| value.lines().next().map(str::to_owned)),
            })
        },
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn read_child_steering(
    connection: &Connection,
    parent: &ParentLink,
    child: &ChildStatus,
) -> Result<Vec<ChildInstruction>, Error> {
    let mut statement = connection.prepare(
        "SELECT CAST(p.bytes AS TEXT), i.consumed_sequence IS NOT NULL
         FROM child_steering s JOIN goals g ON g.id = s.child_goal
         JOIN inbox i ON i.ordinal = s.inbox_ordinal AND i.session_id = ?3
         JOIN payloads p ON p.digest = i.payload_digest
         WHERE s.child_goal = ?1 AND s.child_attempt = g.current_attempt AND s.parent_session = ?2
         ORDER BY i.ordinal LIMIT 4",
    )?;
    let rows = statement.query_map(
        params![child.goal_id, parent.session, child.session],
        |row| {
            Ok(ChildInstruction {
                text: row.get(0)?,
                imported: row.get(1)?,
            })
        },
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn steering_target(
    connection: &Connection,
    child_goal: i64,
    parent_goal: i64,
    parent_attempt: i64,
) -> Result<(String, String), Error> {
    connection
        .query_row(
            "SELECT c.session_id, g.status FROM child_sessions c JOIN goals g ON g.id = c.child_goal
             WHERE c.child_goal = ?1 AND c.parent_goal = ?2 AND c.parent_attempt = ?3
               AND g.current_attempt = 1
               AND (g.kind, g.contract_id, g.contract_digest) IN
                   ((?4, ?5, ?6), (?7, ?8, ?9), (?10, ?11, ?12))",
            params![
                child_goal,
                parent_goal,
                parent_attempt,
                ADVISORY_KIND,
                ADVISORY_CONTRACT.id,
                ADVISORY_CONTRACT.digest,
                EXPLORER_KIND,
                EXPLORER_CONTRACT.id,
                EXPLORER_CONTRACT.digest,
                IMPLEMENTATION_KIND,
                IMPLEMENTATION_CONTRACT.id,
                IMPLEMENTATION_CONTRACT.digest,
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(Error::GoalUnavailable)
}

fn enqueue_steering(
    transaction: &Transaction<'_>,
    message: &crate::Message<'_>,
    child_goal: i64,
    (parent_session, parent_input): (&str, i64),
    now_ms: i64,
) -> Result<(), Error> {
    const MAX_STEERS: i64 = 4;
    let count: i64 = transaction.query_row(
        "SELECT count(*) FROM child_steering WHERE child_goal = ?1 AND child_attempt = 1",
        [child_goal],
        |row| row.get(0),
    )?;
    if count >= MAX_STEERS {
        return Err(Error::InvalidInput("sub-agent steering budget exhausted"));
    }
    let digest = save_payload(transaction, message.payload)?;
    let ordinal: i64 = transaction.query_row(
        "INSERT INTO inbox (session_id, kind, message_id, actor, payload_digest, arrived_at_ms)
         VALUES (?1, 'message', ?2, ?3, ?4, ?5) RETURNING ordinal",
        params![message.session, message.id, message.actor, digest, now_ms],
        |row| row.get(0),
    )?;
    transaction.execute(
        "INSERT INTO child_steering (child_goal, child_attempt, parent_session, parent_input, inbox_ordinal)
         VALUES (?1, 1, ?2, ?3, ?4)",
        params![child_goal, parent_session, parent_input, ordinal],
    )?;
    queue_activation(
        transaction,
        message.session,
        now_ms,
        ActivationReason::Inbox,
    )?;
    Ok(())
}

fn saved_child_reply(
    connection: &Connection,
    session: &str,
    implementation_goal: Option<i64>,
) -> Result<Option<(i64, String)>, Error> {
    Ok(connection
        .query_row(
            "SELECT g.id, CASE WHEN json_valid(CAST(p.bytes AS TEXT)) THEN
                 CASE WHEN json_extract(CAST(p.bytes AS TEXT), '$.content.finish') = 'reply'
                      AND json_type(CAST(p.bytes AS TEXT), '$.content.text') = 'text'
                      THEN json_extract(CAST(p.bytes AS TEXT), '$.content.text') END END
             FROM child_sessions c JOIN goals g ON g.id = c.child_goal
             JOIN inbox i ON i.session_id = c.session_id AND i.kind = 'request'
                 AND i.message_id = CAST(g.request_id AS TEXT)
             JOIN model_turns t ON t.session_id = c.session_id
                 AND t.input_sequence > i.consumed_sequence
             JOIN events input ON input.session_id = t.session_id AND input.sequence = t.input_sequence
             JOIN payloads projected ON projected.digest = input.payload_digest
             JOIN events e ON e.session_id = t.session_id AND e.sequence = t.output_sequence
             JOIN payloads p ON p.digest = e.payload_digest
             WHERE c.session_id = ?1 AND g.status IN ('queued', 'active')
                 AND ((?8 IS NULL AND (g.kind, g.contract_id, g.contract_digest) IN
                         ((?2, ?3, ?4), (?5, ?6, ?7)))
                      OR (g.id = ?8 AND (g.kind, g.contract_id, g.contract_digest) = (?9, ?10, ?11)
                          AND EXISTS (SELECT 1 FROM goals parent WHERE parent.id = c.parent_goal
                                      AND parent.current_attempt = c.parent_attempt)))
                 AND g.current_attempt = 1
                 AND t.handled = 1 AND t.suppressed = 0 AND e.kind = 'model_output'
                  AND NOT EXISTS (
                      SELECT 1 FROM child_steering s
                      JOIN inbox steer ON steer.ordinal = s.inbox_ordinal
                      JOIN payloads instruction ON instruction.digest = steer.payload_digest
                      WHERE s.child_goal = g.id AND s.child_attempt = g.current_attempt
                        AND (steer.consumed_sequence IS NULL OR steer.consumed_sequence > t.source_through
                             OR NOT EXISTS (
                                 SELECT 1 FROM json_each(
                                     CASE WHEN json_valid(CAST(projected.bytes AS TEXT))
                                          THEN CAST(projected.bytes AS TEXT) ELSE '{}' END,
                                     '$.messages'
                                 ) message
                                 WHERE typeof(message.key) = 'integer' AND CASE WHEN message.type = 'object' THEN
                                     json_type(message.value, '$.sequence') = 'integer'
                                     AND json_extract(message.value, '$.sequence') = steer.consumed_sequence
                                     AND json_extract(message.value, '$.kind') = 'message'
                                     AND json_type(message.value, '$.truncated') = 'false'
                                     AND json_type(message.value, '$.text') = 'text'
                                     AND CAST(json_extract(message.value, '$.text') AS BLOB) = instruction.bytes
                                 END
                             ))
                  )
             ORDER BY t.input_sequence DESC LIMIT 1",
            params![
                session,
                ADVISORY_KIND,
                ADVISORY_CONTRACT.id,
                ADVISORY_CONTRACT.digest,
                EXPLORER_KIND,
                EXPLORER_CONTRACT.id,
                EXPLORER_CONTRACT.digest,
                implementation_goal,
                IMPLEMENTATION_KIND,
                IMPLEMENTATION_CONTRACT.id,
                IMPLEMENTATION_CONTRACT.digest,
            ],
            |row| Ok((row.get(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?
        .and_then(|(goal_id, reply)| reply.map(|reply| (goal_id, reply))))
}

fn require_parent_scope(
    connection: &Connection,
    parent: &ParentLink,
    actor: &str,
) -> Result<(), Error> {
    read_goal(connection, parent.goal_id)?
        .filter(|goal| {
            goal.session == parent.session && goal.owner == actor && goal.attempt == parent.attempt
        })
        .ok_or(Error::GoalUnavailable)?;
    Ok(())
}

fn read_parent_link(connection: &Connection, goal_id: i64) -> Result<Option<ParentLink>, Error> {
    Ok(connection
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
    let mut payload = serde_json::json!({
        "schema": 1, "child_session": child_session, "child_goal": child_goal,
        "child_attempt": child_attempt, "parent_goal": parent_goal, "parent_attempt": parent_attempt,
        "status": outcome.status(), "contract_digest": contract,
        "certificate_digest": certificate_digest, "uncertain_action_id": uncertain_action_id,
    });
    if let GoalOutcome::ChildReply(text, issue) = outcome {
        if let Some(code) = issue {
            payload["patch_issue"] = serde_json::Value::String(code.into());
        }
        payload["advisory"] = serde_json::Value::Bool(true);
        payload["reply"] = serde_json::Value::String(text.to_owned());
    }
    let payload =
        serde_json::to_vec(&payload).map_err(|_| Error::InvalidInput("child result payload"))?;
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
