use super::{
    persistence, Certificate, CheckerExecution, Collector, CollectorId, Coordinator, Evidence,
    EvidenceBody, ExecutionStatus, Observation, Registry, Subject, SCHEMA,
};
use crate::{
    ContractPin, GoalKind, GoalStatus, Lease, Retry, RunOutcome, Store, Submission, Verdict,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{error::Error, fs, path::Path, process::Command, time::Duration};

type TestResult = Result<(), Box<dyn Error>>;

const PIN: ContractPin<'_> = ContractPin {
    id: "fixture",
    digest: "sha256:pinned",
};

fn admit(store: &mut Store, key: &str, pin: ContractPin<'_>) -> Result<i64, crate::Error> {
    let result = store.submit(
        &Submission {
            actor: "owner",
            session: "session",
            source: "test",
            idempotency_key: key,
            kind: GoalKind::new("fixture"),
            contract: pin,
            payload: b"check evidence",
        },
        1,
    )?;
    store.activate("session", 1)?;
    Ok(result.goal_id)
}

fn claim(store: &mut Store, now: i64) -> Result<Lease, Box<dyn Error>> {
    let lease = store
        .claim_next(now, 100)?
        .ok_or("missing verification lease")?;
    store.import_inbox(&lease, now)?;
    Ok(lease)
}

fn assert_oracle(input: [&str; 4], decision: &str) -> TestResult {
    if let Some(path) = std::env::var_os("HARNESS_COMPLETION_ORACLE") {
        let outcome = Command::new(path).args(input).output()?;
        assert!(outcome.status.success(), "Bend oracle failed for {input:?}");
        assert_eq!(
            std::str::from_utf8(&outcome.stdout)?.trim(),
            decision,
            "{input:?}"
        );
    }
    Ok(())
}

fn certificate(
    store: &mut Store,
    lease: &Lease,
    id: i64,
    now: i64,
) -> Result<Certificate, Box<dyn Error>> {
    persistence::begin(store, lease, id, now)?;
    let evidence = Evidence {
        schema: SCHEMA,
        goal_id: id,
        contract_digest: PIN.digest.into(),
        collector: collector_id(),
        action_ids: Vec::new(),
        observed_at_ms: now,
        body: EvidenceBody::Observed {
            observation: observation(),
        },
    };
    let bytes = serde_json::to_vec(&evidence)?;
    let evidence_digest = persistence::save_evidence(store, lease, &evidence, &bytes, now)?;
    Ok(Certificate {
        schema: SCHEMA,
        goal_id: id,
        contract_digest: PIN.digest.into(),
        evidence_digest,
        verifier_digest: Some("sha256:approved-checker".into()),
        verdict: Verdict::Pass,
        checks: vec![super::Check {
            id: "fixture-check".into(),
            result: Verdict::Pass,
        }],
        diagnostic: None,
    })
}

fn assert_rejected(
    store: &mut Store,
    lease: &Lease,
    certificate: &Certificate,
) -> Result<super::Error, Box<dyn Error>> {
    let before = store.goal(certificate.goal_id)?;
    let saved = store.verification(certificate.goal_id)?;
    let events = store.events("session", 0)?;
    let executions = store.verification_executions(certificate.goal_id)?;
    let error = persistence::record(store, lease, certificate, &ExecutionStatus::Unreported, 6)
        .err()
        .ok_or_else(|| format!("certificate was accepted: {certificate:?}"))?;
    assert_eq!(store.goal(certificate.goal_id)?, before);
    assert_eq!(store.verification(certificate.goal_id)?, saved);
    assert_eq!(store.events("session", 0)?, events);
    assert_eq!(
        store.verification_executions(certificate.goal_id)?,
        executions
    );
    Ok(error)
}

fn evidence_binding_error(error: &super::Error) -> bool {
    matches!(error, super::Error::Database(rusqlite::Error::SqliteFailure(code, _))
        if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY)
}

#[test]
fn completion_laws_bind_goal_contract_and_evidence_in_sqlite() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut store = Store::open(directory.path().join("store.sqlite"))?;
    let id = admit(&mut store, "first", PIN)?;
    let other = admit(&mut store, "second", PIN)?;
    let lease = claim(&mut store, 1)?;
    let valid = certificate(&mut store, &lease, id, 2)?;
    let other_certificate = certificate(&mut store, &lease, other, 2)?;
    assert_ne!(valid.evidence_digest, other_certificate.evidence_digest);

    for unbound in [
        Certificate {
            goal_id: other,
            ..valid.clone()
        },
        Certificate {
            evidence_digest: "sha256:unknown-evidence".into(),
            ..valid.clone()
        },
    ] {
        let error = assert_rejected(&mut store, &lease, &unbound)?;
        assert!(evidence_binding_error(&error), "{error:?}");
    }
    let wrong_pin = Certificate {
        contract_digest: "sha256:wrong-contract".into(),
        ..valid.clone()
    };
    let error = assert_rejected(&mut store, &lease, &wrong_pin)?;
    assert!(matches!(
        error,
        super::Error::Store(crate::Error::GoalUnavailable)
    ));
    assert_oracle(["awaiting", "unbound", "pass", "current"], "rejected")?;

    persistence::record(&mut store, &lease, &valid, &ExecutionStatus::Unreported, 4)?;
    assert_eq!(store.verification(id)?, Some(valid.clone()));
    assert_eq!(
        store.goal(id)?.ok_or("missing goal")?.status,
        GoalStatus::Completed
    );
    assert_oracle(["awaiting", "bound", "pass", "current"], "completed")?;
    let error = assert_rejected(&mut store, &lease, &valid)?;
    assert!(matches!(
        error,
        super::Error::Store(crate::Error::GoalInactive)
    ));
    assert_oracle(["outside", "bound", "pass", "current"], "rejected")
}

#[test]
fn completion_laws_reject_evidence_from_a_previous_attempt() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut store = Store::open(directory.path().join("store.sqlite"))?;
    let id = admit(&mut store, "first", PIN)?;
    let lease = claim(&mut store, 1)?;
    let previous = certificate(&mut store, &lease, id, 2)?;
    let review = Certificate {
        verdict: Verdict::NeedsReview,
        checks: Vec::new(),
        diagnostic: Some("fixture_uncertainty".into()),
        ..previous.clone()
    };
    persistence::record(&mut store, &lease, &review, &ExecutionStatus::Unreported, 2)?;
    store.finish_run(&lease, RunOutcome::Succeeded, 3)?;
    let retry = Retry {
        goal_id: id,
        actor: "owner",
        key: "retry",
        reason: "Collect fresh evidence",
        confirmed_uncertain_effects: false,
    };
    assert_eq!(store.retry_goal(&retry, 4)?.attempt, 2);
    let lease = claim(&mut store, 4)?;
    let current = certificate(&mut store, &lease, id, 5)?;
    assert_ne!(current.evidence_digest, previous.evidence_digest);
    let error = assert_rejected(&mut store, &lease, &previous)?;
    assert!(evidence_binding_error(&error), "{error:?}");
    assert_oracle(["awaiting", "unbound", "pass", "current"], "rejected")?;
    persistence::record(
        &mut store,
        &lease,
        &current,
        &ExecutionStatus::Unreported,
        7,
    )?;
    assert_eq!(store.verification(id)?, Some(current));
    assert_eq!(
        store.goal(id)?.ok_or("missing goal")?.status,
        GoalStatus::Completed
    );
    assert_eq!(store.attempts(id)?[0].verification.as_ref(), Some(&review));
    Ok(())
}

fn collector_id() -> CollectorId {
    CollectorId {
        id: "fixture-collector".into(),
        version: "1".into(),
    }
}

fn observation() -> Observation {
    Observation {
        evidence_schema: "fixture-v1".into(),
        source_revision: "original".into(),
        observations: serde_json::Map::new(),
    }
}

struct Snapshot(Result<&'static str, &'static str>);

impl Collector for Snapshot {
    fn identity(&self) -> CollectorId {
        collector_id()
    }

    fn observe(&mut self, _: &Subject<'_>) -> Result<Observation, &'static str> {
        Ok(observation())
    }

    fn current_revision(&mut self, _: &Subject<'_>) -> Result<String, &'static str> {
        self.0.map(str::to_owned)
    }
}

fn registry(root: &Path, verdict: &str, report: bool) -> Result<Registry, Box<dyn Error>> {
    let report = u8::from(report);
    let script = format!(
        r#"#!/bin/sh
set -eu
input=$(/bin/cat)
field() {{ printf '%s' "$input" | /usr/bin/sed -nE 's/.*"'"$1"'":"([^"]+)".*/\1/p'; }}
goal=$(printf '%s' "$input" | /usr/bin/sed -nE 's/.*"goal_id":([0-9]+).*/\1/p')
if [ "{report}" = "1" ]; then
    test "$REXY_CHECK_REPORT" = "1"
    printf '{{"schema":1,"checker":{{"engine":"rust","verdict":"{verdict}"}},"certificate":'
fi
printf '{{"schema":1,"goal_id":%s,"contract_digest":"%s","evidence_digest":"%s","verifier_digest":"%s","verdict":"{verdict}","checks":[{{"id":"fixture-check","result":"{verdict}"}}],"diagnostic":null}}' \
  "$goal" "$(field contract_digest)" "$(field evidence_digest)" "$(field verifier_digest)"
if [ "{report}" = "1" ]; then printf '}}'; fi
"#
    );
    let verifier_digest = format!("sha256:{:x}", Sha256::digest(script.as_bytes()));
    fs::write(root.join("checker"), script)?;
    let manifest = json!({
        "schema": 1,
        "contracts": [{
            "schema": 1, "id": "fixture", "revision": "1", "goal_kind": "fixture",
            "collector": collector_id(), "evidence_schema": "fixture-v1", "required_checks": ["fixture-check"],
            "executable": "checker", "verifier_digest": verifier_digest,
            "approval": {"owner": "owner", "reference": "test manifest"}
        }],
        "active": [{"id": "fixture", "revision": "1"}]
    });
    fs::write(root.join("registry.json"), serde_json::to_vec(&manifest)?)?;
    Ok(Registry::open(root)?)
}

#[test]
fn completion_laws_distinguish_passing_failing_and_unconfirmed_evidence() -> TestResult {
    for (reported, revision, expected, diagnostic) in [
        ("pass", Ok("original"), "completed", None),
        (
            "pass",
            Ok("changed"),
            "needs_review",
            Some("source_revision_changed"),
        ),
        (
            "pass",
            Err("unavailable"),
            "needs_review",
            Some("source_revision_unavailable"),
        ),
        ("fail", Ok("original"), "failed", None),
        ("needs_review", Ok("original"), "needs_review", None),
    ] {
        let directory = tempfile::tempdir()?;
        let registry = registry(directory.path(), reported, false)?;
        let pin = registry.active_pin("fixture").ok_or("missing approval")?;
        let mut store = Store::open(directory.path().join("store.sqlite"))?;
        let id = admit(&mut store, "first", pin)?;
        let lease = claim(&mut store, 1)?;
        let result = Coordinator::new(&registry, Duration::from_secs(2)).verify(
            &mut store,
            &lease,
            id,
            &mut Snapshot(revision),
            &|| 2,
        )?;
        let decision = match store.goal(id)?.ok_or("missing goal")?.status {
            GoalStatus::Completed => "completed",
            GoalStatus::Failed => "failed",
            GoalStatus::NeedsReview => "needs_review",
            other => return Err(format!("unexpected goal status: {other:?}").into()),
        };
        assert_eq!(decision, expected, "{reported}, {revision:?}");
        assert_eq!(result.diagnostic.as_deref(), diagnostic);
        assert_eq!(store.verification(id)?, Some(result));
        assert_eq!(
            store.verification_executions(id)?[0].execution,
            ExecutionStatus::Unreported
        );
        let source = if revision == Ok("original") {
            "current"
        } else {
            "unconfirmed"
        };
        assert_oracle(["awaiting", "bound", reported, source], decision)?;
    }
    Ok(())
}

#[test]
fn recovered_execution_uses_pending_evidence_and_rejects_a_stale_pass() -> TestResult {
    let directory = tempfile::tempdir()?;
    let registry = registry(directory.path(), "pass", true)?;
    let pin = registry.active_pin("fixture").ok_or("missing approval")?;
    let database = directory.path().join("store.sqlite");
    let mut store = Store::open(&database)?;
    let id = admit(&mut store, "interrupted", pin)?;
    let lease = claim(&mut store, 1)?;
    persistence::begin(&mut store, &lease, id, 2)?;
    let evidence = Evidence {
        schema: SCHEMA,
        goal_id: id,
        contract_digest: pin.digest.into(),
        collector: collector_id(),
        action_ids: Vec::new(),
        observed_at_ms: 2,
        body: EvidenceBody::Observed {
            observation: observation(),
        },
    };
    let bytes = serde_json::to_vec(&evidence)?;
    let pending = persistence::save_evidence(&mut store, &lease, &evidence, &bytes, 2)?;
    assert!(store.verification_executions(id)?.is_empty());
    drop(store);

    let mut store = Store::open(&database)?;
    store.reconcile(102)?;
    let lease = claim(&mut store, 102)?;
    let result = Coordinator::new(&registry, Duration::from_secs(2)).verify(
        &mut store,
        &lease,
        id,
        &mut Snapshot(Ok("changed")),
        &|| 103,
    )?;
    assert_eq!(result.verdict, Verdict::NeedsReview);
    assert_eq!(result.evidence_digest, pending);
    assert_eq!(
        result.diagnostic.as_deref(),
        Some("source_revision_changed")
    );
    drop(store);

    let records = Store::open_read_only(&database)?.verification_executions(id)?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].certificate, result);
    assert_eq!(
        records[0].execution,
        ExecutionStatus::Reported {
            checker: CheckerExecution::Rust {
                verdict: Verdict::Pass
            }
        }
    );
    Ok(())
}

#[test]
fn unavailable_approved_binary_does_not_report_execution() -> TestResult {
    let directory = tempfile::tempdir()?;
    let registry = registry(directory.path(), "pass", true)?;
    fs::remove_file(directory.path().join("checker"))?;
    let pin = registry.active_pin("fixture").ok_or("missing approval")?;
    let mut store = Store::open(directory.path().join("store.sqlite"))?;
    let id = admit(&mut store, "missing-checker", pin)?;
    let lease = claim(&mut store, 1)?;
    let result = Coordinator::new(&registry, Duration::from_secs(2)).verify(
        &mut store,
        &lease,
        id,
        &mut Snapshot(Ok("original")),
        &|| 2,
    )?;
    assert!(result.verifier_digest.is_some());
    assert_eq!(result.verdict, Verdict::NeedsReview);
    assert_eq!(result.diagnostic.as_deref(), Some("verifier_unavailable"));
    let records = store.verification_executions(id)?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].execution, ExecutionStatus::NotStarted);
    Ok(())
}

#[test]
fn a_durable_failed_attempt_schedules_one_repair_after_lease_expiry() -> TestResult {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("repair.sqlite");
    let mut store = Store::open(&database)?;
    let seed = admit(&mut store, "seed", PIN)?;
    store.enqueue_owned(
        &crate::Message {
            session: "session",
            actor: "owner",
            id: "repair-source",
            payload: b"write a file",
        },
        1,
    )?;
    let stale_lease = claim(&mut store, 1)?;
    let (source, _) = store
        .latest_user_message("session")?
        .ok_or("missing owner message in fixture")?;
    let id = store
        .submit_with_owner_brief(
            &stale_lease,
            &Submission {
                actor: "owner",
                session: "session",
                source: "test",
                idempotency_key: "repair-case",
                kind: GoalKind::new("fixture"),
                contract: PIN,
                payload: b"private probes",
            },
            b"public work brief",
            source,
            2,
        )?
        .goal_id;
    store.import_inbox(&stale_lease, 2)?;
    let delivery = store
        .project_model_context("session", source, 32, 4096)?
        .records
        .into_iter()
        .find(|record| record.delivery && record.sequence > source)
        .ok_or("missing initial goal delivery")?;
    assert_eq!(
        store.model_delivery_owner_source("session", source, delivery.sequence)?,
        Some(source)
    );
    let mut failed = certificate(&mut store, &stale_lease, id, 3)?;
    failed.verdict = Verdict::Fail;
    failed.checks[0].result = Verdict::Fail;
    persistence::record(
        &mut store,
        &stale_lease,
        &failed,
        &ExecutionStatus::Unreported,
        3,
    )?;
    drop(store);

    let mut store = Store::open(&database)?;
    store.reconcile(102)?;
    let lease = claim(&mut store, 102)?;
    let retry = Retry {
        goal_id: id,
        actor: "owner",
        key: "repair-1",
        reason: "Repair the saved mismatch",
        confirmed_uncertain_effects: false,
    };
    assert!(store.repair_goal(&stale_lease, &retry, 1, 103).is_err());
    assert!(store
        .repair_goal(
            &lease,
            &Retry {
                goal_id: seed,
                ..retry
            },
            1,
            103
        )
        .is_err());
    assert!(store.repair_goal(&lease, &retry, 1, 104)?.accepted);
    assert!(!store.repair_goal(&lease, &retry, 1, 105)?.accepted);
    assert_eq!(store.goal_request(id)?, b"private probes");
    assert_eq!(store.attempts(id)?[0].verification.as_ref(), Some(&failed));
    store.finish_run(&lease, RunOutcome::Succeeded, 105)?;

    let _ = claim(&mut store, 106)?;
    let retries: Vec<_> = store
        .events("session", 0)?
        .into_iter()
        .filter(|event| event.kind == crate::EventKind::GoalRetry)
        .collect();
    assert_eq!(retries.len(), 1);
    let retry_sequence = retries[0].sequence;
    assert_eq!(
        store.model_delivery_owner_source("session", retry_sequence - 1, retry_sequence)?,
        Some(source)
    );
    let brief = String::from_utf8(store.payload(&retries[0].payload_digest)?)?;
    assert!(brief.contains("public work brief"));
    assert!(!brief.contains("private probes"));
    Ok(())
}
