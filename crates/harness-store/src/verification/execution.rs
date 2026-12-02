use super::Certificate;
use crate::Verdict;
use serde::{Deserialize, Serialize};

/// Negotiates an execution report with a compatible verifier.
pub const CHECK_REPORT_ENV: &str = "REXY_CHECK_REPORT";
/// Execution report schema. The certificate protocol remains independent.
pub const CHECK_REPORT_SCHEMA: u32 = 1;

/// Result and provenance returned by a verifier that supports execution reports.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CheckReport {
    /// Schema of this report.
    pub schema: u32,
    /// Result bound to the exact observation.
    pub certificate: Certificate,
    /// What the verifier executed for this certificate.
    pub checker: CheckerExecution,
}

/// Engine status reported by an approved verifier.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "engine", rename_all = "snake_case", deny_unknown_fields)]
pub enum CheckerExecution {
    /// The approved Bend artifact was invoked.
    Bend {
        /// Digest of the staged artifact.
        artifact_digest: String,
        /// Validated Bend result, if the child returned one.
        verdict: Option<Verdict>,
    },
    /// The verifier decided the result in Rust.
    Rust {
        /// Result returned by the Rust checker.
        verdict: Verdict,
    },
    /// The verifier stopped before selecting an engine.
    Skipped,
}

/// Evidence available about one verifier execution.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExecutionStatus {
    /// The certificate predates execution recording.
    Historical,
    /// The coordinator did not reach verifier execution.
    NotStarted,
    /// The process or response failed before the coordinator could validate it.
    Unconfirmed,
    /// The approved verifier returned a certificate without an engine report.
    Unreported,
    /// The coordinator validated a report from the approved verifier.
    Reported {
        /// Engine and result from the report.
        checker: CheckerExecution,
    },
}

/// Read-only execution history for one recorded verification.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct ExecutionRecord {
    /// Stable database ID of the verification.
    pub verification_id: i64,
    /// Session that owns the goal.
    pub session: String,
    /// Attempt that produced the observation.
    pub attempt: i64,
    /// Digest of the immutable certificate payload.
    pub certificate_digest: String,
    /// Time when the certificate and execution status were recorded.
    pub recorded_at_ms: i64,
    /// Certificate with the goal, contract, evidence, and verifier identities.
    pub certificate: Certificate,
    /// Evidence of what ran, independent of the final certificate verdict.
    pub execution: ExecutionStatus,
}
