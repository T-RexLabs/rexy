use crate::{
    activations::queue_activation,
    goals::{read_goal, read_goal_tools},
    history::save_payload,
    require_value, ActivationReason, Error, GoalStatus, Store,
};
use crate::{scheduler::require_lease, Lease};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use std::collections::BTreeMap;

/// A workload-defined class of goal, stored as a stable string.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct GoalKind(String);

impl GoalKind {
    /// Creates an identifier. Admission and registry loading validate the name.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// Returns the stored name without changing its spelling.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn valid(&self) -> bool {
        !self.0.is_empty()
            && self.0.len() <= 128
            && self
                .0
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    }

    pub(crate) fn read(row: &Row<'_>, index: usize) -> rusqlite::Result<Self> {
        row.get(index).map(Self)
    }
}

/// The approved rule selected by the caller before admission.
#[derive(Clone, Copy, Debug)]
pub struct ContractPin<'a> {
    /// Stable contract identifier.
    pub id: &'a str,
    /// Digest of the approved revision.
    pub digest: &'a str,
}

/// An approved tool name and exact version selected at goal admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ToolPin<'a> {
    /// Registered tool name.
    pub name: &'a str,
    /// Approved version.
    pub version: &'a str,
}

/// A request to create a goal.
#[derive(Debug)]
pub struct Submission<'a> {
    /// Authenticated actor identifier.
    pub actor: &'a str,
    /// Destination session identifier.
    pub session: &'a str,
    /// Source application or transport.
    pub source: &'a str,
    /// Stable submission key scoped to the actor.
    pub idempotency_key: &'a str,
    /// Type of requested outcome.
    pub kind: GoalKind,
    /// Approved rule that will apply to the goal.
    pub contract: ContractPin<'a>,
    /// Canonical request bytes supplied by the caller.
    pub payload: &'a [u8],
}

/// The durable IDs returned for an accepted request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Admission {
    /// Request identifier.
    pub request_id: i64,
    /// Goal identifier.
    pub goal_id: i64,
}

/// A new message for an existing session.
#[derive(Debug)]
pub struct Message<'a> {
    /// Destination session ID.
    pub session: &'a str,
    /// Authenticated actor identifier.
    pub actor: &'a str,
    /// Stable ID assigned by the caller.
    pub id: &'a str,
    /// Canonical message bytes supplied by the caller.
    pub payload: &'a [u8],
}

#[derive(Clone, Copy)]
enum AdmissionAuthority<'a> {
    Trusted,
    Owner,
    ChildOf(i64),
    Delegated(i64, i64, DelegatedRole),
    Session(&'a Lease),
    SessionBrief(&'a Lease, &'a [u8], Option<i64>),
}

#[derive(Clone, Copy)]
enum DelegatedRole {
    Existing,
    Implementation,
}

impl AdmissionAuthority<'_> {
    fn parent_goal(self) -> Option<i64> {
        match self {
            Self::ChildOf(goal_id) | Self::Delegated(goal_id, _, _) => Some(goal_id),
            _ => None,
        }
    }

    fn matches_parent(self, prior: Option<(i64, i64)>) -> bool {
        match self {
            Self::Delegated(goal_id, attempt, _) => prior == Some((goal_id, attempt)),
            _ => prior.map(|(goal_id, _)| goal_id) == self.parent_goal(),
        }
    }
}

fn require_session_pins(
    connection: &Connection,
    session: &str,
    tools: &[ToolPin<'_>],
) -> Result<(), Error> {
    let mut statement =
        connection.prepare("SELECT name, version FROM session_tools WHERE session_id = ?1")?;
    let mut rows = statement.query([session])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let version: String = row.get(1)?;
        if !tools.contains(&ToolPin {
            name: &name,
            version: &version,
        }) {
            return Err(Error::IdempotencyConflict);
        }
        count += 1;
    }
    if count != tools.len() {
        return Err(Error::IdempotencyConflict);
    }
    Ok(())
}

fn validate_reserved_role(
    request: &Submission<'_>,
    authority: AdmissionAuthority<'_>,
) -> Result<(), Error> {
    let implementation_kind = request.kind.as_str() == crate::IMPLEMENTATION_KIND;
    let implementation_contract = request.contract.id == crate::IMPLEMENTATION_CONTRACT.id;
    if matches!(
        authority,
        AdmissionAuthority::Delegated(_, _, DelegatedRole::Implementation)
    ) {
        if !implementation_kind
            || !implementation_contract
            || request.contract.digest != crate::IMPLEMENTATION_CONTRACT.digest
        {
            return Err(Error::InvalidInput("implementation contract"));
        }
    } else if implementation_kind || implementation_contract {
        return Err(Error::InvalidInput(
            "implementation requires delegated admission",
        ));
    }
    Ok(())
}

fn validate_submission<'a>(
    request: &Submission<'_>,
    tools: &[ToolPin<'a>],
) -> Result<BTreeMap<&'a str, &'a str>, Error> {
    if !request.kind.valid() {
        return Err(Error::InvalidInput("goal kind"));
    }
    for (value, field) in [
        (request.session, "session ID"),
        (request.actor, "actor ID"),
        (request.source, "request source"),
        (request.idempotency_key, "idempotency key"),
        (request.contract.id, "contract ID"),
        (request.contract.digest, "contract digest"),
    ] {
        require_value(value, field)?;
    }
    let mut pins = BTreeMap::new();
    for tool in tools {
        require_value(tool.name, "tool name")?;
        require_value(tool.version, "tool version")?;
        if pins.insert(tool.name, tool.version).is_some() {
            return Err(Error::InvalidInput("duplicate tool name"));
        }
    }
    Ok(pins)
}

fn admission_owner_source(
    transaction: &rusqlite::Transaction<'_>,
    authority: AdmissionAuthority<'_>,
    request: &Submission<'_>,
) -> Result<Option<i64>, Error> {
    let AdmissionAuthority::SessionBrief(_, _, Some(source)) = authority else {
        return Ok(None);
    };
    let valid = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE session_id = ?1
            AND sequence = ?2 AND kind = 'message' AND actor = ?3)",
        params![request.session, source, request.actor],
        |row| row.get::<_, bool>(0),
    )?;
    if !valid {
        return Err(Error::InvalidInput("goal owner source"));
    }
    Ok(Some(source))
}

impl Store {
    /// Records the request, queued goal and inbox item in one transaction.
    ///
    /// Call [`Self::activate`] after commit for prompt delivery.
    /// [`Self::reconcile`] also discovers submissions that missed activation.
    ///
    /// # Errors
    ///
    /// Returns an error for missing identifiers, a key conflict or a database failure.
    pub fn submit(&mut self, request: &Submission<'_>, now_ms: i64) -> Result<Admission, Error> {
        self.submit_with_tools(request, &[], now_ms)
    }

    /// Admits a request with a fixed set of approved tool versions.
    ///
    /// # Errors
    ///
    /// Returns an error for missing identifiers, duplicate tool names, a key
    /// conflict, or a database failure.
    pub fn submit_with_tools(
        &mut self,
        request: &Submission<'_>,
        tools: &[ToolPin<'_>],
        now_ms: i64,
    ) -> Result<Admission, Error> {
        self.submit_request(request, tools, now_ms, AdmissionAuthority::Trusted)
    }

    /// Admits a request only to a new session or one owned by this actor.
    ///
    /// # Errors
    ///
    /// Returns an error if ownership, admission, or persistence checks fail.
    pub fn submit_owned(
        &mut self,
        request: &Submission<'_>,
        tools: &[ToolPin<'_>],
        now_ms: i64,
    ) -> Result<Admission, Error> {
        self.submit_request(request, tools, now_ms, AdmissionAuthority::Owner)
    }

    /// Admits a child goal in a new session owned by the parent goal's owner.
    ///
    /// The child result is delivered to the parent through its inbox.
    /// # Errors
    /// Returns an error for invalid ownership, a conflicting parent or session,
    /// or a database failure.
    pub fn submit_child(
        &mut self,
        parent_goal: i64,
        request: &Submission<'_>,
        tools: &[ToolPin<'_>],
        now_ms: i64,
    ) -> Result<Admission, Error> {
        self.submit_request(
            request,
            tools,
            now_ms,
            AdmissionAuthority::ChildOf(parent_goal),
        )
    }

    /// Admits and activates a child with no tool pins for a live root goal attempt.
    ///
    /// The caller supplies the approved contract and scoped child payload.
    /// # Errors
    /// Returns an error for a stale lease or attempt, unavailable parent,
    /// nested delegation, conflicting submission, or database failure.
    pub fn submit_delegated_child(
        &mut self,
        lease: &Lease,
        parent_goal: i64,
        parent_attempt: i64,
        request: &Submission<'_>,
        now_ms: i64,
    ) -> Result<Admission, Error> {
        let transaction = self.write()?;
        authorize_delegation(
            &transaction,
            lease,
            parent_goal,
            parent_attempt,
            request.actor,
            now_ms,
        )?;
        let authority =
            AdmissionAuthority::Delegated(parent_goal, parent_attempt, DelegatedRole::Existing);
        let admitted = Self::admit_in(&transaction, request, &[], now_ms, authority)?;
        transaction.commit()?;
        Ok(admitted)
    }

    /// Admits an isolated child for the owner message attributed to a saved root turn.
    ///
    /// The caller passes the durable model input sequence, not a model argument.
    /// # Errors
    /// Returns an error if the turn has no owner attribution, the lease is stale,
    /// or the child cannot be admitted.
    pub fn submit_turn_child(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        request: &Submission<'_>,
        now_ms: i64,
    ) -> Result<Admission, Error> {
        self.admit_turn_child(
            lease,
            input_sequence,
            request,
            &[],
            DelegatedRole::Existing,
            now_ms,
        )
    }

    /// Admits an explorer with exactly the reserved versioned read capabilities.
    ///
    /// The caller supplies the approved scope in the immutable request payload.
    /// The explorer gateway must enforce that scope independently of the model.
    ///
    /// # Errors
    /// Returns an error for an invalid contract, stale lease, missing owner turn,
    /// conflicting replay, or database failure.
    pub fn submit_turn_explorer(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        request: &Submission<'_>,
        now_ms: i64,
    ) -> Result<Admission, Error> {
        self.submit_turn_explorer_with_tools(
            lease,
            input_sequence,
            request,
            &crate::EXPLORER_TOOLS,
            now_ms,
        )
    }

    /// Admits an Explorer with an exact subset of the reserved tool versions.
    ///
    /// # Errors
    /// Returns an error for invalid pins or contract, a stale lease, a missing
    /// owner turn, a conflicting replay, or database failure.
    pub fn submit_turn_explorer_with_tools(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        request: &Submission<'_>,
        tools: &[ToolPin<'_>],
        now_ms: i64,
    ) -> Result<Admission, Error> {
        if request.kind.as_str() != crate::EXPLORER_KIND
            || request.contract.id != crate::EXPLORER_CONTRACT.id
            || request.contract.digest != crate::EXPLORER_CONTRACT.digest
        {
            return Err(Error::InvalidInput("explorer contract"));
        }
        for (index, tool) in tools.iter().enumerate() {
            if !crate::EXPLORER_TOOLS.contains(tool) || tools[..index].contains(tool) {
                return Err(Error::InvalidInput("explorer tool pins"));
            }
        }
        self.admit_turn_child(
            lease,
            input_sequence,
            request,
            tools,
            DelegatedRole::Existing,
            now_ms,
        )
    }

    /// Admits an implementation sub-agent from an attributed owner turn.
    /// The caller must enforce the immutable workspace and execution policy in the request.
    ///
    /// # Errors
    /// Returns an error for an invalid contract, stale lease, unauthorized turn,
    /// conflicting replay, or database failure.
    pub fn submit_turn_implementation(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        request: &Submission<'_>,
        now_ms: i64,
    ) -> Result<Admission, Error> {
        self.admit_turn_child(
            lease,
            input_sequence,
            request,
            &crate::IMPLEMENTATION_TOOLS,
            DelegatedRole::Implementation,
            now_ms,
        )
    }

    fn admit_turn_child(
        &mut self,
        lease: &Lease,
        input_sequence: i64,
        request: &Submission<'_>,
        tools: &[ToolPin<'_>],
        role: DelegatedRole,
        now_ms: i64,
    ) -> Result<Admission, Error> {
        let transaction = self.write()?;
        require_lease(&transaction, lease, now_ms)?;
        let (goal, attempt) =
            turn_parent(&transaction, lease, input_sequence, request.actor, now_ms)?;
        let authority = AdmissionAuthority::Delegated(goal, attempt, role);
        let linked = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM child_sessions WHERE session_id = ?1)",
            [request.session],
            |row| row.get::<_, bool>(0),
        )?;
        // Delegated capabilities belong to model turns, not goal actions.
        let admitted = Self::admit_in(&transaction, request, &[], now_ms, authority)?;
        if linked {
            require_session_pins(&transaction, request.session, tools)?;
        } else {
            for tool in tools {
                transaction.execute(
                    "INSERT INTO session_tools (session_id, name, version) VALUES (?1, ?2, ?3)",
                    params![request.session, tool.name, tool.version],
                )?;
            }
        }
        transaction.commit()?;
        Ok(admitted)
    }

    /// Admits an owner-authorized goal from a live worker in this session.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease, ownership, or admission checks fail.
    pub fn submit_from_session(
        &mut self,
        lease: &Lease,
        request: &Submission<'_>,
        tools: &[ToolPin<'_>],
        now_ms: i64,
    ) -> Result<Admission, Error> {
        self.submit_request(request, tools, now_ms, AdmissionAuthority::Session(lease))
    }

    /// Admits a goal from the current session and supplies a public work brief for the model.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease, ownership, or admission checks fail.
    pub fn submit_with_brief(
        &mut self,
        lease: &Lease,
        request: &Submission<'_>,
        brief: &[u8],
        now_ms: i64,
    ) -> Result<Admission, Error> {
        self.submit_request(
            request,
            &[],
            now_ms,
            AdmissionAuthority::SessionBrief(lease, brief, None),
        )
    }

    /// Admits a goal with the delivered owner message from which it was qualified.
    ///
    /// # Errors
    /// Returns an error if the source is not an owner message in this session,
    /// or if admission fails.
    pub fn submit_with_owner_brief(
        &mut self,
        lease: &Lease,
        request: &Submission<'_>,
        brief: &[u8],
        source: i64,
        now_ms: i64,
    ) -> Result<Admission, Error> {
        self.submit_request(
            request,
            &[],
            now_ms,
            AdmissionAuthority::SessionBrief(lease, brief, Some(source)),
        )
    }

    fn submit_request(
        &mut self,
        request: &Submission<'_>,
        tools: &[ToolPin<'_>],
        now_ms: i64,
        authority: AdmissionAuthority<'_>,
    ) -> Result<Admission, Error> {
        let transaction = self.write()?;
        let admission = Self::admit_in(&transaction, request, tools, now_ms, authority)?;
        transaction.commit()?;
        Ok(admission)
    }

    fn admit_in(
        transaction: &Transaction<'_>,
        request: &Submission<'_>,
        tools: &[ToolPin<'_>],
        now_ms: i64,
        authority: AdmissionAuthority<'_>,
    ) -> Result<Admission, Error> {
        validate_reserved_role(request, authority)?;
        let pins = validate_submission(request, tools)?;
        authorize_session(transaction, authority, request, now_ms)?;
        let owner_source = admission_owner_source(transaction, authority, request)?;
        let digest = save_payload(transaction, request.payload)?;
        if let Some(admitted) = find_submission(transaction, request, &digest)? {
            let prior = read_goal_tools(transaction, admitted.goal_id)?;
            let approved = prior
                .iter()
                .map(|pin| (pin.name.as_str(), pin.version.as_str()));
            let prior_parent: Option<(i64, i64)> = transaction
                .query_row(
                    "SELECT parent_goal, parent_attempt FROM child_sessions WHERE child_goal = ?1",
                    [admitted.goal_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if !authority.matches_parent(prior_parent) || !approved.eq(pins.into_iter()) {
                return Err(Error::IdempotencyConflict);
            }
            let prior_source: Option<i64> = transaction.query_row(
                "SELECT owner_source FROM goals WHERE id = ?1",
                [admitted.goal_id],
                |row| row.get(0),
            )?;
            if prior_source.is_some() && prior_source != owner_source {
                return Err(Error::IdempotencyConflict);
            }
            return Ok(admitted);
        }

        if let AdmissionAuthority::Delegated(goal_id, attempt, _) = authority {
            require_child_capacity(transaction, goal_id, attempt)?;
        }
        let parent = authority
            .parent_goal()
            .map(|id| child_parent(transaction, request, id))
            .transpose()?;

        transaction.execute(
            "INSERT INTO sessions (id, owner) VALUES (?1, ?2)
             ON CONFLICT (id) DO UPDATE SET owner = excluded.owner WHERE sessions.owner IS NULL",
            params![request.session, request.actor],
        )?;
        let request_id = transaction.query_row(
            "INSERT INTO requests (session_id, actor, source, idempotency_key, payload_digest, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING id",
            params![request.session, request.actor, request.source, request.idempotency_key, digest, now_ms],
            |row| row.get::<_, i64>(0),
        )?;
        let goal_id = transaction.query_row(
            "INSERT INTO goals (request_id, kind, contract_id, contract_digest, status, owner_source)
             VALUES (?1, ?2, ?3, ?4, 'queued', ?5) RETURNING id",
            params![
                request_id,
                request.kind.as_str(),
                request.contract.id,
                request.contract.digest,
                owner_source,
            ],
            |row| row.get(0),
        )?;
        if let Some((id, attempt)) = parent {
            transaction.execute(
                "INSERT INTO child_sessions (session_id, child_goal, parent_goal, parent_attempt) VALUES (?1, ?2, ?3, ?4)",
                params![request.session, goal_id, id, attempt],
            )?;
        }
        for (name, version) in pins {
            transaction.execute(
                "INSERT INTO goal_tools (goal_id, name, version) VALUES (?1, ?2, ?3)",
                params![goal_id, name, version],
            )?;
        }
        let brief_digest = save_brief(transaction, authority, digest)?;
        transaction.execute(
            "INSERT INTO inbox (session_id, kind, message_id, actor, payload_digest, arrived_at_ms)
             VALUES (?1, 'request', ?2, ?3, ?4, ?5)",
            params![
                request.session,
                request_id.to_string(),
                request.actor,
                brief_digest,
                now_ms
            ],
        )?;
        if matches!(authority, AdmissionAuthority::Delegated(..)) {
            queue_activation(
                transaction,
                request.session,
                now_ms,
                ActivationReason::Inbox,
            )?;
        }
        Ok(Admission {
            request_id,
            goal_id,
        })
    }

    /// Saves a message for import at a worker boundary.
    ///
    /// Returns whether the message was new. After commit, the caller can request
    /// activation as for [`Self::submit`].
    ///
    /// # Errors
    ///
    /// Returns an error for invalid identifiers, an unknown session, conflicting
    /// content under an existing ID or a database failure.
    pub fn enqueue(&mut self, message: &Message<'_>, now_ms: i64) -> Result<bool, Error> {
        self.enqueue_message(message, now_ms, false, false, None)
    }

    /// Saves a message only when the actor owns the session.
    ///
    /// # Errors
    ///
    /// Returns an error for an unauthorized actor, invalid message, or database failure.
    pub fn enqueue_owned(&mut self, message: &Message<'_>, now_ms: i64) -> Result<bool, Error> {
        self.enqueue_message(message, now_ms, true, false, None)
    }

    /// Admits a prompt without interrupting the current work. If no work is
    /// active, the prompt can be delivered immediately.
    /// # Errors
    /// Returns an error for invalid input, ownership, conflicts or storage failure.
    pub fn enqueue_owned_after_current(
        &mut self,
        message: &Message<'_>,
        now_ms: i64,
    ) -> Result<bool, Error> {
        self.enqueue_message(message, now_ms, true, true, None)
    }

    /// Admit the text and ordered image data URLs together under one retry identity.
    ///
    /// # Errors
    /// Returns an error on an invalid set, ownership failure, conflict or storage failure.
    pub fn enqueue_owned_with_images(
        &mut self,
        message: &Message<'_>,
        now_ms: i64,
        after_current: bool,
        images: &[String],
    ) -> Result<bool, Error> {
        if images.is_empty()
            || images.len() > 8
            || images.iter().map(String::len).sum::<usize>() > 4 * 1024 * 1024
            || images.iter().any(|url| {
                !matches!(
                    url.split_once(";base64,"),
                    Some(("data:image/png" | "data:image/jpeg" | "data:image/webp", data)) if !data.is_empty()
                )
            })
        {
            return Err(Error::InvalidInput("message images"));
        }
        let bytes =
            serde_json::to_vec(images).map_err(|_| Error::InvalidInput("message images"))?;
        self.enqueue_message(message, now_ms, true, after_current, Some(&bytes))
    }

    fn enqueue_message(
        &mut self,
        message: &Message<'_>,
        now_ms: i64,
        require_owner: bool,
        after_current: bool,
        images: Option<&[u8]>,
    ) -> Result<bool, Error> {
        require_value(message.session, "session ID")?;
        require_value(message.actor, "actor ID")?;
        require_value(message.id, "message ID")?;

        let transaction = self.write()?;
        if require_owner
            && session_owner(&transaction, message.session)?.as_deref() != Some(message.actor)
        {
            return Err(Error::GoalUnavailable);
        }
        let hold = after_current && transaction.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM runs WHERE session_id = ?1 AND status = 'leased'
             ) OR EXISTS (
                 SELECT 1 FROM runs WHERE id = (SELECT MAX(id) FROM runs WHERE session_id = ?1)
                     AND status = 'suspended'
             ) OR EXISTS (
                 SELECT 1 FROM requests r JOIN goals g ON g.request_id = r.id
                 WHERE r.session_id = ?1 AND g.status IN ('queued','running','awaiting_verification','cancelling')
             )",
            [message.session], |row| row.get::<_, bool>(0),
        )?;
        let digest = save_payload(&transaction, message.payload)?;
        let added = transaction.execute(
            "INSERT INTO inbox (session_id, kind, message_id, actor, payload_digest, arrived_at_ms)
             VALUES (?1, 'message', ?2, ?3, ?4, ?5)
             ON CONFLICT (session_id, kind, message_id) DO NOTHING",
            params![message.session, message.id, message.actor, digest, now_ms],
        )?;
        let image_digest = images
            .map(|bytes| save_payload(&transaction, bytes))
            .transpose()?;
        if added == 1 {
            if let Some(digest) = &image_digest {
                transaction.execute(
                    "INSERT INTO message_images (inbox_ordinal, payload_digest)
                     SELECT ordinal, ?3 FROM inbox WHERE session_id = ?1 AND kind = 'message' AND message_id = ?2",
                    params![message.session, message.id, digest],
                )?;
            }
        }
        if added == 1 && after_current {
            transaction.execute(
                "INSERT INTO deferred_messages (inbox_ordinal, released)
                 SELECT ordinal, ?3 FROM inbox WHERE session_id = ?1 AND kind = 'message' AND message_id = ?2",
                params![message.session, message.id, !hold],
            )?;
        }
        if added == 0 {
            let matches = transaction.query_row(
                "SELECT actor = ?3 AND payload_digest = ?4
                 AND (SELECT payload_digest FROM message_images WHERE inbox_ordinal = inbox.ordinal) IS ?6
                 AND EXISTS (SELECT 1 FROM deferred_messages d WHERE d.inbox_ordinal = inbox.ordinal) = ?5 FROM inbox
                 WHERE session_id = ?1 AND kind = 'message' AND message_id = ?2",
                params![message.session, message.id, message.actor, digest, after_current, image_digest],
                |row| row.get::<_, bool>(0),
            )?;
            if !matches {
                return Err(Error::IdempotencyConflict);
            }
        }
        transaction.commit()?;
        Ok(added == 1)
    }

    /// Lists the sessions owned by an actor, newest first.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn owned_sessions(&self, actor: &str) -> Result<Vec<String>, Error> {
        let mut statement = self
            .connection
            .prepare("SELECT id FROM sessions WHERE owner = ?1 ORDER BY rowid DESC")?;
        let rows = statement.query_map([actor], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Creates a conversation session with no goal, or confirms its existing owner.
    ///
    /// # Errors
    ///
    /// Returns an error if the owner is different or storage rejects the operation.
    pub fn open_session(&mut self, id: &str, actor: &str) -> Result<bool, Error> {
        self.open_session_with_model(id, actor, None)
    }

    /// Opens a conversation, recording the supplied model and connection only
    /// when it is new. An existing session keeps its own selection.
    ///
    /// # Errors
    /// Returns an error if ownership differs or storage rejects the operation.
    pub fn open_session_with_model(
        &mut self,
        id: &str,
        actor: &str,
        selection: Option<(&str, &str)>,
    ) -> Result<bool, Error> {
        self.open_session_with_model_and_effort(
            id,
            actor,
            selection.map(|(provider, model)| (provider, model, None)),
        )
    }

    /// Opens a conversation, inheriting a selection and its effort only when new.
    ///
    /// # Errors
    /// Returns an error if ownership differs or storage rejects the operation.
    pub fn open_session_with_model_and_effort(
        &mut self,
        id: &str,
        actor: &str,
        selection: Option<(&str, &str, Option<&str>)>,
    ) -> Result<bool, Error> {
        require_value(id, "session ID")?;
        require_value(actor, "actor ID")?;
        let transaction = self.write()?;
        let created = transaction.execute(
            "INSERT INTO sessions (id, owner) VALUES (?1, ?2) ON CONFLICT (id) DO NOTHING",
            params![id, actor],
        )? == 1;
        if session_owner(&transaction, id)?.as_deref() != Some(actor) {
            return Err(Error::GoalUnavailable);
        }
        if created {
            if let Some((provider, model, effort)) = selection {
                require_value(provider, "provider")?;
                require_value(model, "model")?;
                transaction.execute(
                    "INSERT INTO session_connections (session_id, provider) VALUES (?1, ?2)",
                    params![id, provider],
                )?;
                transaction.execute(
                    "INSERT INTO session_models (session_id, provider, model, reasoning_effort) VALUES (?1, ?2, ?3, ?4)",
                    params![id, provider, model, effort],
                )?;
            }
        }
        transaction.commit()?;
        Ok(created)
    }
}

fn save_brief(
    transaction: &rusqlite::Transaction<'_>,
    authority: AdmissionAuthority<'_>,
    digest: String,
) -> Result<String, Error> {
    match authority {
        AdmissionAuthority::SessionBrief(_, brief, _) => save_payload(transaction, brief),
        _ => Ok(digest),
    }
}

fn authorize_session(
    transaction: &Transaction<'_>,
    authority: AdmissionAuthority<'_>,
    request: &Submission<'_>,
    now_ms: i64,
) -> Result<(), Error> {
    match authority {
        AdmissionAuthority::Session(lease) | AdmissionAuthority::SessionBrief(lease, _, _) => {
            require_lease(transaction, lease, now_ms)?;
            if lease.session() != request.session
                || session_owner(transaction, request.session)?.as_deref() != Some(request.actor)
            {
                return Err(Error::GoalUnavailable);
            }
        }
        AdmissionAuthority::Owner | AdmissionAuthority::ChildOf(_) => {
            if session_owner(transaction, request.session)?
                .is_some_and(|owner| owner != request.actor)
            {
                return Err(Error::GoalUnavailable);
            }
        }
        // The live root goal or attributed owner turn was checked in this transaction.
        AdmissionAuthority::Delegated(..) | AdmissionAuthority::Trusted => {}
    }
    Ok(())
}

fn turn_parent(
    transaction: &Transaction<'_>,
    lease: &Lease,
    input_sequence: i64,
    actor: &str,
    now_ms: i64,
) -> Result<(i64, i64), Error> {
    let session = lease.session();
    let source = delegation_owner_source(transaction, session, input_sequence, actor)?;

    // The backing request records a parent relationship for human review.
    // It must never enqueue work, hold follow-ups or enter verification.
    let key = format!("harness:delegation:{session}:{source}");
    let digest = save_payload(transaction, b"{}")?;
    let created: Option<i64> = transaction
        .query_row(
            "INSERT INTO requests (session_id, actor, source, idempotency_key, payload_digest, created_at_ms)
             VALUES (?1, ?2, 'harness.delegation', ?3, ?4, ?5)
             ON CONFLICT (actor, idempotency_key) DO NOTHING RETURNING id",
            params![session, actor, key, digest, now_ms],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(request_id) = created {
        return Ok(transaction.query_row(
            "INSERT INTO goals (request_id, kind, contract_id, contract_digest, status, owner_source)
             VALUES (?1, 'delegation.anchor', 'harness.delegation', ?2, 'needs_review', ?3)
             RETURNING id, current_attempt",
            params![request_id, digest, source],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?);
    }
    delegation_anchor(transaction, session, actor, source)?.ok_or(Error::IdempotencyConflict)
}

pub(crate) fn delegation_owner_source(
    transaction: &Transaction<'_>,
    session: &str,
    input_sequence: i64,
    actor: &str,
) -> Result<i64, Error> {
    transaction
        .query_row(
            "SELECT e.sequence FROM model_turns t
             JOIN sessions s ON s.id = t.session_id AND s.owner = ?3
             JOIN events e ON e.session_id = t.session_id AND e.sequence = t.owner_source
             JOIN context_deliveries d ON d.session_id = e.session_id AND d.sequence = e.sequence
             WHERE t.session_id = ?1 AND t.input_sequence = ?2 AND t.suppressed = 0
               AND e.kind = 'message' AND e.actor = s.owner AND e.sequence <= t.source_through
               AND NOT EXISTS (SELECT 1 FROM child_sessions WHERE session_id = s.id)",
            params![session, input_sequence, actor],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(Error::GoalUnavailable)
}

pub(crate) fn delegation_anchor(
    transaction: &Transaction<'_>,
    session: &str,
    actor: &str,
    source: i64,
) -> Result<Option<(i64, i64)>, Error> {
    let key = format!("harness:delegation:{session}:{source}");
    Ok(transaction
        .query_row(
            "SELECT g.id, g.current_attempt FROM requests r JOIN goals g ON g.request_id = r.id
             WHERE r.session_id = ?1 AND r.actor = ?2 AND r.idempotency_key = ?3
               AND r.source = 'harness.delegation' AND g.kind = 'delegation.anchor'
               AND g.owner_source = ?4 AND g.status = 'needs_review' AND g.current_attempt = 1",
            params![session, actor, key, source],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn require_child_capacity(
    transaction: &Transaction<'_>,
    goal_id: i64,
    attempt: i64,
) -> Result<(), Error> {
    const MAX_OPEN_CHILDREN: i64 = 4;
    let open: i64 = transaction.query_row(
        "SELECT count(*) FROM child_sessions c JOIN goals g ON g.id = c.child_goal
         WHERE c.parent_goal = ?1 AND c.parent_attempt = ?2
           AND g.status NOT IN ('completed', 'failed', 'cancelled')",
        params![goal_id, attempt],
        |row| row.get(0),
    )?;
    if open >= MAX_OPEN_CHILDREN {
        return Err(Error::ChildCapacity);
    }
    Ok(())
}

fn authorize_delegation(
    transaction: &Transaction<'_>,
    lease: &Lease,
    goal_id: i64,
    attempt: i64,
    actor: &str,
    now_ms: i64,
) -> Result<(), Error> {
    require_lease(transaction, lease, now_ms)?;
    let active_parent = read_goal(transaction, goal_id)?.is_some_and(|goal| {
        goal.session == lease.session()
            && goal.owner == actor
            && goal.attempt == attempt
            && matches!(goal.status, GoalStatus::Queued | GoalStatus::Running)
    });
    let nested = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM child_sessions WHERE session_id = ?1)",
        [lease.session()],
        |row| row.get::<_, bool>(0),
    )?;
    let owner = session_owner(transaction, lease.session())?;
    if !active_parent || nested || owner.as_deref() != Some(actor) {
        return Err(Error::GoalUnavailable);
    }
    Ok(())
}

fn child_parent(
    connection: &Connection,
    request: &Submission<'_>,
    id: i64,
) -> Result<(i64, i64), Error> {
    let goal = read_goal(connection, id)?
        .filter(|goal| goal.owner == request.actor)
        .ok_or(Error::GoalUnavailable)?;
    if session_owner(connection, &goal.session)?.as_deref() != Some(request.actor) {
        return Err(Error::GoalUnavailable);
    }
    let exists = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE id = ?1)",
        [request.session],
        |row| row.get::<_, bool>(0),
    )?;
    if exists {
        return Err(Error::ChildSessionExists);
    }
    Ok((id, goal.attempt))
}

pub(crate) fn session_owner(
    connection: &rusqlite::Connection,
    session: &str,
) -> Result<Option<String>, Error> {
    let owner: Option<Option<String>> = connection
        .query_row(
            "SELECT owner FROM sessions WHERE id = ?1",
            [session],
            |row| row.get(0),
        )
        .optional()?;
    Ok(owner.flatten())
}

fn find_submission(
    transaction: &Transaction<'_>,
    request: &Submission<'_>,
    digest: &str,
) -> Result<Option<Admission>, Error> {
    let prior = transaction
        .query_row(
            "SELECT r.id, g.id, r.session_id = ?3 AND r.source = ?4 AND r.payload_digest = ?5
                               AND g.kind = ?6 AND g.contract_id = ?7 AND g.contract_digest = ?8
             FROM requests r JOIN goals g ON g.request_id = r.id
             WHERE r.actor = ?1 AND r.idempotency_key = ?2",
            params![
                request.actor,
                request.idempotency_key,
                request.session,
                request.source,
                digest,
                request.kind.as_str(),
                request.contract.id,
                request.contract.digest,
            ],
            |row| {
                let admission = Admission {
                    request_id: row.get(0)?,
                    goal_id: row.get(1)?,
                };
                Ok((admission, row.get::<_, bool>(2)?))
            },
        )
        .optional()?;

    match prior {
        Some((admission, true)) => Ok(Some(admission)),
        Some((_, false)) => Err(Error::IdempotencyConflict),
        None => Ok(None),
    }
}
