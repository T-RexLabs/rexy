use crate::{GoalKind, StoredGoal, Verdict};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Version of the evidence and executable verifier envelopes.
pub const SCHEMA: u32 = 1;

/// Identity of a trusted evidence collector.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CollectorId {
    /// Stable collector name.
    pub id: String,
    /// Exact collector revision.
    pub version: String,
}

/// Approval supplied by the contract owner in the trusted registry.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    /// Identity of the person or owner role that approved the rule.
    pub owner: String,
    /// Reference to the recorded approval and its scope.
    pub reference: String,
}

/// One immutable contract revision from an approved registry.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    /// Contract manifest version.
    pub schema: u32,
    /// Stable contract name.
    pub id: String,
    /// Owner-approved revision name.
    pub revision: String,
    /// Type of goal to which this contract applies.
    pub goal_kind: GoalKind,
    /// Only this collector may supply observations.
    pub collector: CollectorId,
    /// Versioned schema for the collector's observations.
    pub evidence_schema: String,
    /// Complete set of obligations the verifier must report.
    pub required_checks: Vec<String>,
    /// Verifier executable filename relative to the trusted registry directory.
    pub executable: String,
    /// SHA-256 digest of the exact verifier executable bytes.
    pub verifier_digest: String,
    /// Additional approved executable files staged beside the verifier.
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
    /// Approval for this revision.
    pub approval: Approval,
}

/// One additional executable bound to an approved verifier revision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    /// Filename relative to the trusted registry directory.
    pub file: String,
    /// SHA-256 digest of the exact file bytes.
    pub digest: String,
    /// Filename in the verifier directory. If omitted, use the stored filename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_name: Option<String>,
}

impl Artifact {
    pub(super) fn runtime_name(&self) -> &str {
        self.runtime_name.as_deref().unwrap_or(&self.file)
    }
}

/// Identifies the saved target state to observe for a goal.
pub struct Subject<'a> {
    /// Durable goal ID.
    pub goal_id: i64,
    /// Requester, pinned contract, and session identity.
    pub goal: &'a StoredGoal,
    /// Stable action IDs from the goal's audit records.
    pub action_ids: &'a [String],
    /// Immutable bytes of the request that authorized this goal.
    pub request_payload: &'a [u8],
}

/// Typed observation data reported by a trusted collector.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    /// Version of the target-specific observation schema.
    pub evidence_schema: String,
    /// Revision of the observed target state.
    pub source_revision: String,
    /// Target-specific values the approved verifier will check.
    pub observations: Map<String, Value>,
}

/// A collector reads the target system through an approved host adapter.
pub trait Collector {
    /// Returns the identity of this adapter.
    fn identity(&self) -> CollectorId;

    /// Reads the current state associated with the goal.
    ///
    /// # Errors
    ///
    /// Returns a credential-free diagnostic if evidence is unavailable.
    fn observe(&mut self, subject: &Subject<'_>) -> Result<Observation, &'static str>;

    /// Reads the current source revision immediately before reporting a Pass.
    ///
    /// # Errors
    ///
    /// Returns a credential-free diagnostic if the source revision is unavailable.
    fn current_revision(&mut self, subject: &Subject<'_>) -> Result<String, &'static str>;
}

/// The immutable data the coordinator collected for a verification.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    /// Envelope version.
    pub schema: u32,
    /// Durable goal ID.
    pub goal_id: i64,
    /// Pinned contract digest.
    pub contract_digest: String,
    /// Collector identity.
    pub collector: CollectorId,
    /// Recorded actions for this goal.
    pub action_ids: Vec<String>,
    /// Time of collection in Unix milliseconds.
    pub observed_at_ms: i64,
    /// Observation or the collection error.
    pub body: EvidenceBody,
}

/// Outcome of evidence collection.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum EvidenceBody {
    /// The collector observed the target.
    Observed {
        /// Target snapshot.
        observation: Observation,
    },
    /// The collector could not produce an observation.
    Unavailable {
        /// Stable reason code.
        code: String,
    },
}

/// JSON sent to the approved verifier on standard input.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CheckRequest {
    /// Verifier protocol version.
    pub schema: u32,
    /// Digest of the trusted verifier executable.
    pub verifier_digest: String,
    /// Digest of the exact evidence envelope.
    pub evidence_digest: String,
    /// Immutable evidence used for this check.
    pub evidence: Evidence,
}

/// Result for one contract obligation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    /// Obligation ID from the approved contract.
    pub id: String,
    /// Result of the obligation.
    pub result: Verdict,
}

/// A response from the verifier or a diagnostic from the coordinator.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Certificate {
    /// Verifier protocol version.
    pub schema: u32,
    /// Durable goal ID.
    pub goal_id: i64,
    /// Pinned contract digest.
    pub contract_digest: String,
    /// Digest of the evidence the result refers to.
    pub evidence_digest: String,
    /// Expected verifier digest, when an approved revision was found.
    pub verifier_digest: Option<String>,
    /// Overall result.
    pub verdict: Verdict,
    /// Results of each contract obligation.
    pub checks: Vec<Check>,
    /// Bounded diagnostic when additional review is required.
    pub diagnostic: Option<String>,
}
