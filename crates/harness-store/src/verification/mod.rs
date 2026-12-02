//! Trusted contract selection, evidence capture, and verdict recording.
//!
//! Only this coordinator can record a passing verdict through the store API.
//! Install the approved registry outside the writable candidate workspace.

#[cfg(all(test, unix))]
mod completion_tests;
mod execution;
mod persistence;
mod process;
mod protocol;
mod registry;

pub use execution::{
    CheckReport, CheckerExecution, ExecutionRecord, ExecutionStatus, CHECK_REPORT_ENV,
    CHECK_REPORT_SCHEMA,
};
pub use protocol::{
    Approval, Artifact, Certificate, Check, CheckRequest, Collector, CollectorId, Contract,
    Evidence, EvidenceBody, Observation, Subject, SCHEMA,
};
pub use registry::Registry;

use crate::{history::payload_digest, Lease, Store, Verdict};
use registry::Approved;
use std::{collections::BTreeSet, time::Duration};

const EVIDENCE_LIMIT: usize = 49_152;
const DIAGNOSTIC_LIMIT: usize = 256;

/// A failure to open the trusted registry or record verification.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The host could not read its registry.
    #[error("could not read the approved registry")]
    RegistryIo(#[source] std::io::Error),
    /// The registry is ambiguous or invalid.
    #[error("invalid approved registry {0}")]
    InvalidRegistry(&'static str),
    /// A serialized verification record was invalid.
    #[error("invalid verification record")]
    Encoding(#[from] serde_json::Error),
    /// The store rejected the verification transition.
    #[error(transparent)]
    Store(#[from] crate::Error),
    /// The database could not save or read verification.
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    /// Verification must wait for a dispatched tool to reach a recorded outcome.
    #[error("goal has an outstanding tool dispatch")]
    ActionInFlight,
    /// Stored evidence could not be bound to this goal.
    #[error("stored evidence does not match the goal")]
    EvidenceIdentity,
}

/// Verifies goals with the host's registry and a bounded external checker.
pub struct Coordinator<'a> {
    registry: &'a Registry,
    timeout: Duration,
}

impl<'a> Coordinator<'a> {
    /// Creates a coordinator with a maximum runtime for each verifier process.
    #[must_use]
    pub fn new(registry: &'a Registry, timeout: Duration) -> Self {
        Self { registry, timeout }
    }

    /// Observes one goal, checks its pinned contract, and atomically records its result.
    ///
    /// If a prior run saved evidence without a result, this run checks the same
    /// immutable evidence. A successful result requires a fresh source revision.
    ///
    /// # Errors
    ///
    /// Returns an error for an unavailable goal or transition, a stale lease,
    /// or a failure to persist the result. Verification failures are recorded as
    /// `NeedsReview` certificates.
    pub fn verify(
        &self,
        store: &mut Store,
        lease: &Lease,
        goal_id: i64,
        collector: &mut dyn Collector,
        clock: &dyn Fn() -> i64,
    ) -> Result<Certificate, Error> {
        let pending = persistence::begin(store, lease, goal_id, clock())?;
        let request_payload = store.goal_request(goal_id)?;
        let subject = Subject {
            goal_id,
            goal: &pending.goal,
            action_ids: &pending.action_ids,
            request_payload: &request_payload,
        };
        let approved = self
            .registry
            .by_digest(&pending.goal.contract_id, &pending.goal.contract_digest)
            .filter(|approved| approved.contract.goal_kind == pending.goal.kind);
        let identity = collector.identity();
        let (evidence, digest) = if let Some(digest) = pending.evidence_digest {
            let bytes = store.payload(&digest)?;
            let evidence: Evidence = serde_json::from_slice(&bytes)?;
            if payload_digest(&bytes) != digest
                || evidence.schema != SCHEMA
                || evidence.goal_id != goal_id
                || evidence.contract_digest != pending.goal.contract_digest
            {
                return Err(Error::EvidenceIdentity);
            }
            (evidence, digest)
        } else {
            let body = collect(approved, &identity, collector, &subject);
            let evidence = Evidence {
                schema: SCHEMA,
                goal_id,
                contract_digest: pending.goal.contract_digest.clone(),
                collector: identity.clone(),
                action_ids: pending.action_ids.clone(),
                observed_at_ms: clock(),
                body,
            };
            let (evidence, bytes) = bounded_evidence(evidence)?;
            let digest = persistence::save_evidence(store, lease, &evidence, &bytes, clock())?;
            (evidence, digest)
        };

        let mut execution = ExecutionStatus::NotStarted;
        let result = self.check(
            approved,
            &evidence,
            &digest,
            &identity,
            (collector, &subject),
            &mut execution,
        );
        let certificate = result.unwrap_or_else(|code| Certificate {
            schema: SCHEMA,
            goal_id,
            contract_digest: pending.goal.contract_digest,
            evidence_digest: digest,
            verifier_digest: approved.map(|entry| entry.contract.verifier_digest.clone()),
            verdict: Verdict::NeedsReview,
            checks: Vec::new(),
            diagnostic: Some(code),
        });
        persistence::record(store, lease, &certificate, &execution, clock())?;
        Ok(certificate)
    }

    fn check(
        &self,
        approved: Option<&Approved>,
        evidence: &Evidence,
        digest: &str,
        identity: &CollectorId,
        (collector, subject): (&mut dyn Collector, &Subject<'_>),
        execution: &mut ExecutionStatus,
    ) -> Result<Certificate, String> {
        let approved = approved.ok_or("unapproved_contract")?;
        if approved.contract.collector != *identity
            || approved.contract.collector != evidence.collector
        {
            return Err("collector_identity_mismatch".to_owned());
        }
        let observation = match &evidence.body {
            EvidenceBody::Observed { observation } => observation,
            EvidenceBody::Unavailable { code } => return Err(code.clone()),
        };
        if observation.evidence_schema != approved.contract.evidence_schema {
            return Err("evidence_schema_mismatch".to_owned());
        }
        if observation.source_revision.trim().is_empty() {
            return Err("missing_source_revision".to_owned());
        }

        let request = CheckRequest {
            schema: SCHEMA,
            verifier_digest: approved.contract.verifier_digest.clone(),
            evidence_digest: digest.to_owned(),
            evidence: evidence.clone(),
        };
        let bytes = serde_json::to_vec(&request).map_err(|_| "verifier_input_encoding")?;
        if !cfg!(unix) {
            return Err("verifier_platform_unsupported".to_owned());
        }
        let executable = self.registry.executable(approved)?;
        *execution = ExecutionStatus::Unconfirmed;
        let bytes = process::run(&executable, bytes, self.timeout, true)?;
        let (certificate, report) = decode_response(&bytes)?;
        validate_response(&certificate, &request, &approved.contract)?;
        *execution = match report {
            Some(checker) => {
                validate_execution(&checker, &certificate, &approved.contract)?;
                ExecutionStatus::Reported { checker }
            }
            None => ExecutionStatus::Unreported,
        };
        if certificate.verdict == Verdict::Pass {
            let current = collector
                .current_revision(subject)
                .map_err(|_| "source_revision_unavailable")?;
            if current != observation.source_revision {
                return Err("source_revision_changed".to_owned());
            }
        }
        Ok(certificate)
    }
}

fn decode_response(bytes: &[u8]) -> Result<(Certificate, Option<CheckerExecution>), &'static str> {
    if let Ok(report) = serde_json::from_slice::<CheckReport>(bytes) {
        if report.schema != CHECK_REPORT_SCHEMA {
            return Err("verifier_report_schema");
        }
        return Ok((report.certificate, Some(report.checker)));
    }
    let certificate = serde_json::from_slice(bytes).map_err(|_| "verifier_response_shape")?;
    Ok((certificate, None))
}

fn validate_execution(
    checker: &CheckerExecution,
    certificate: &Certificate,
    contract: &Contract,
) -> Result<(), &'static str> {
    let bend = contract
        .artifacts
        .iter()
        .find(|artifact| artifact.runtime_name() == "task-bend");
    let valid = match checker {
        CheckerExecution::Bend {
            artifact_digest,
            verdict,
        } => {
            bend.is_some_and(|artifact| &artifact.digest == artifact_digest)
                && verdict.map_or(certificate.verdict == Verdict::NeedsReview, |verdict| {
                    verdict == certificate.verdict
                })
        }
        CheckerExecution::Rust { verdict } => bend.is_none() && *verdict == certificate.verdict,
        CheckerExecution::Skipped => certificate.verdict == Verdict::NeedsReview,
    };
    if !valid {
        return Err("verifier_execution_mismatch");
    }
    Ok(())
}

fn collect(
    approved: Option<&Approved>,
    identity: &CollectorId,
    collector: &mut dyn Collector,
    subject: &Subject<'_>,
) -> EvidenceBody {
    match approved {
        Some(entry) if entry.contract.collector == *identity => match collector.observe(subject) {
            Ok(observation) => EvidenceBody::Observed { observation },
            Err(code) => EvidenceBody::Unavailable {
                code: bounded_code(code),
            },
        },
        Some(_) => EvidenceBody::Unavailable {
            code: "collector_identity_mismatch".to_owned(),
        },
        None => EvidenceBody::Unavailable {
            code: "unapproved_contract".to_owned(),
        },
    }
}

fn bounded_code(code: &str) -> String {
    if code.is_empty()
        || code.len() > DIAGNOSTIC_LIMIT
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return "evidence_unavailable".to_owned();
    }
    code.to_owned()
}

fn bounded_evidence(mut evidence: Evidence) -> Result<(Evidence, Vec<u8>), Error> {
    let bytes = serde_json::to_vec(&evidence)?;
    if bytes.len() <= EVIDENCE_LIMIT {
        return Ok((evidence, bytes));
    }
    evidence.body = EvidenceBody::Unavailable {
        code: "evidence_size_limit".to_owned(),
    };
    let bytes = serde_json::to_vec(&evidence)?;
    if bytes.len() <= EVIDENCE_LIMIT {
        return Ok((evidence, bytes));
    }
    evidence.action_ids.clear();
    evidence.body = EvidenceBody::Unavailable {
        code: "evidence_identity_limit".to_owned(),
    };
    let bytes = serde_json::to_vec(&evidence)?;
    Ok((evidence, bytes))
}

fn validate_response(
    result: &Certificate,
    request: &CheckRequest,
    contract: &Contract,
) -> Result<(), &'static str> {
    if result.schema != SCHEMA
        || result.goal_id != request.evidence.goal_id
        || result.evidence_digest != request.evidence_digest
        || result.contract_digest != request.evidence.contract_digest
        || result.verifier_digest.as_deref() != Some(request.verifier_digest.as_str())
    {
        return Err("verifier_response_identity");
    }
    if result
        .diagnostic
        .as_ref()
        .is_some_and(|message| message.len() > DIAGNOSTIC_LIMIT)
    {
        return Err("verifier_diagnostic_limit");
    }
    let ids: BTreeSet<_> = result.checks.iter().map(|check| &check.id).collect();
    let required: BTreeSet<_> = contract.required_checks.iter().collect();
    if ids != required || ids.len() != result.checks.len() {
        return Err("verifier_check_set");
    }
    let overall = if result
        .checks
        .iter()
        .any(|check| check.result == Verdict::NeedsReview)
    {
        Verdict::NeedsReview
    } else if result
        .checks
        .iter()
        .any(|check| check.result == Verdict::Fail)
    {
        Verdict::Fail
    } else {
        Verdict::Pass
    };
    if overall != result.verdict {
        return Err("verifier_verdict_mismatch");
    }
    Ok(())
}
