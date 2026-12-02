//! Exercises verification failures against the real subprocess boundary.
#![cfg(unix)]

use harness_store::{
    verification::{Collector, CollectorId, Coordinator, Observation, Registry, Subject},
    ActionIntent, ActionOutcome, ActionStart, ActionState, AttemptStatus, ContractPin, EventKind,
    GoalKind, Lease, Retry, RunOutcome, Store, Submission, ToolPin, Verdict,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{cell::Cell, fs, path::Path, time::Duration};

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Snapshot {
    observations: usize,
}

impl Collector for Snapshot {
    fn identity(&self) -> CollectorId {
        CollectorId {
            id: "test-collector".to_owned(),
            version: "1".to_owned(),
        }
    }

    fn observe(&mut self, _subject: &Subject<'_>) -> Result<Observation, &'static str> {
        self.observations += 1;
        Ok(Observation {
            evidence_schema: "fixture-v1".to_owned(),
            source_revision: "fixed".to_owned(),
            observations: serde_json::Map::new(),
        })
    }

    fn current_revision(&mut self, _subject: &Subject<'_>) -> Result<String, &'static str> {
        Ok("fixed".to_owned())
    }
}

fn registry(root: &Path, command: &str) -> Result<Registry, Box<dyn std::error::Error>> {
    let script = format!("#!/bin/sh\n/bin/cat >/dev/null\n{command}\n");
    let digest = format!("sha256:{:x}", Sha256::digest(script.as_bytes()));
    fs::write(root.join("checked"), script)?;
    let manifest = json!({
        "schema": 1,
        "contracts": [{
            "schema": 1, "id": "fixture", "revision": "1", "goal_kind": "fixture",
            "collector": {"id": "test-collector", "version": "1"}, "evidence_schema": "fixture-v1",
            "required_checks": ["fixture-check"], "executable": "checked", "verifier_digest": digest,
            "approval": {"owner": "fixture", "reference": "test manifest"}
        }],
        "active": [{"id": "fixture", "revision": "1"}],
    });
    fs::write(root.join("registry.json"), serde_json::to_vec(&manifest)?)?;
    Ok(Registry::open(root)?)
}

fn start(
    path: &Path,
    pin: ContractPin<'_>,
) -> Result<(Store, Lease, i64), Box<dyn std::error::Error>> {
    let mut store = Store::open(path)?;
    let admission = store.submit(
        &Submission {
            actor: "owner",
            session: "fixture",
            source: "fixture",
            idempotency_key: "goal",
            kind: GoalKind::new("fixture"),
            contract: pin,
            payload: b"resolve",
        },
        1,
    )?;
    store.activate("fixture", 1)?;
    let lease = store.claim_next(1, 40)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 1)?;
    Ok((store, lease, admission.goal_id))
}

#[test]
fn process_errors_and_forged_digests_are_recorded_for_review() -> TestResult {
    let forged = r#"printf '%s' '{"schema":1,"goal_id":1,"contract_digest":"wrong","evidence_digest":"wrong","verifier_digest":"wrong","verdict":"pass","checks":[],"diagnostic":null}'"#;
    // Cases that end on their own get a generous budget: the first launch of a freshly
    // written executable can be slow (macOS scans it), which must not read as a timeout.
    let ends = Duration::from_secs(5);
    for (command, diagnostic, timeout) in [
        (forged, "verifier_response_identity", ends),
        ("exit 19", "verifier_exit", ends),
        ("printf malformed", "verifier_response_shape", ends),
        (
            "/bin/sleep 10",
            "verifier_timeout",
            Duration::from_millis(400),
        ),
        (
            "/usr/bin/head -c 70000 /dev/zero",
            "verifier_output_limit",
            ends,
        ),
    ] {
        let dir = tempfile::tempdir()?;
        let registry = registry(dir.path(), command)?;
        let pin = registry.active_pin("fixture").ok_or("missing approval")?;
        let (mut store, lease, id) = start(&dir.path().join("db"), pin)?;
        let certificate = Coordinator::new(&registry, timeout).verify(
            &mut store,
            &lease,
            id,
            &mut Snapshot { observations: 0 },
            &|| 2,
        )?;
        assert_eq!(certificate.verdict, Verdict::NeedsReview);
        assert_eq!(certificate.diagnostic.as_deref(), Some(diagnostic));
        assert_eq!(store.verification(id)?, Some(certificate));
        assert_eq!(
            store.events("fixture", 3)?[0].kind,
            EventKind::VerificationError
        );
    }
    Ok(())
}

#[test]
fn certificate_and_notification_commit_together() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.sqlite");
    let registry = registry(dir.path(), "printf malformed")?;
    let pin = registry.active_pin("fixture").ok_or("missing approval")?;
    let (mut worker, lease, id) = start(&path, pin)?;
    let control = rusqlite::Connection::open(&path)?;
    control.execute_batch(
        "CREATE TRIGGER cut_off_outbox BEFORE INSERT ON goal_notifications
         BEGIN SELECT RAISE(ABORT, 'outbox unavailable'); END;",
    )?;
    let coordinator = Coordinator::new(&registry, Duration::from_secs(2));
    let mut collector = Snapshot { observations: 0 };
    assert!(coordinator
        .verify(&mut worker, &lease, id, &mut collector, &|| 2)
        .is_err());
    let viewer = Store::open(&path)?;
    let limit = std::num::NonZeroU16::MIN;
    assert!(viewer.verification(id)?.is_none());
    assert!(viewer.pending_notifications("owner", limit)?.is_empty());

    control.execute_batch("DROP TRIGGER cut_off_outbox;")?;
    let result = coordinator.verify(&mut worker, &lease, id, &mut collector, &|| 3)?;
    assert_eq!(result.verdict, Verdict::NeedsReview);
    drop(worker);
    assert_eq!(viewer.verification(id)?, Some(result));
    let outcomes = viewer.pending_notifications("owner", limit)?;
    let event = viewer
        .events("fixture", 0)?
        .into_iter()
        .find(|event| event.kind == EventKind::VerificationError)
        .ok_or("missing certificate audit event")?;
    assert_eq!(outcomes.len(), 1);
    assert_eq!(
        outcomes[0].certificate_digest.as_deref(),
        Some(event.payload_digest.as_str())
    );
    Ok(())
}

#[test]
fn stale_worker_cannot_record_and_replacement_uses_existing_evidence() -> TestResult {
    let dir = tempfile::tempdir()?;
    let registry = registry(dir.path(), "printf malformed")?;
    let pin = registry.active_pin("fixture").ok_or("missing approval")?;
    let (mut store, lease, id) = start(&dir.path().join("db"), pin)?;
    let coordinator = Coordinator::new(&registry, Duration::from_secs(2));
    let mut collector = Snapshot { observations: 0 };
    let steps = Cell::new(0);
    let first = coordinator.verify(&mut store, &lease, id, &mut collector, &|| {
        let step = steps.get();
        steps.set(step + 1);
        if step < 3 {
            2
        } else {
            50
        }
    });
    assert!(matches!(
        first,
        Err(harness_store::verification::Error::Store(
            harness_store::Error::StaleLease
        ))
    ));
    assert!(store.verification(id)?.is_none());
    let evidence = store.events("fixture", 2)?;
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].kind, EventKind::EvidenceCollected);

    store.reconcile(50)?;
    let next = store.claim_next(50, 100)?.ok_or("missing replacement")?;
    let result = coordinator.verify(&mut store, &next, id, &mut collector, &|| 51)?;
    assert_eq!(collector.observations, 1);
    assert_eq!(result.evidence_digest, evidence[0].payload_digest);
    assert_eq!(result.verdict, Verdict::NeedsReview);
    Ok(())
}

#[test]
fn retries_preserve_earlier_certificates_even_for_identical_observations() -> TestResult {
    let dir = tempfile::tempdir()?;
    let registry = registry(dir.path(), "printf malformed")?;
    let pin = registry.active_pin("fixture").ok_or("missing approval")?;
    let path = dir.path().join("db");
    let (mut store, lease, id) = start(&path, pin)?;
    let coordinator = Coordinator::new(&registry, Duration::from_secs(2));
    let mut collector = Snapshot { observations: 0 };
    let first = coordinator.verify(&mut store, &lease, id, &mut collector, &|| 2)?;
    let retry = Retry {
        goal_id: id,
        actor: "owner",
        key: "retry-1",
        reason: "Check the same data again.",
        confirmed_uncertain_effects: false,
    };
    let mut other = Store::open(&path)?;
    assert!(matches!(
        other.retry_goal(&retry, 2),
        Err(harness_store::Error::RetryBusy)
    ));
    store.finish_run(&lease, RunOutcome::Succeeded, 2)?;
    let receipt = other.retry_goal(&retry, 2)?;
    assert_eq!(receipt.attempt, 2);
    assert!(receipt.accepted);
    assert!(!other.retry_goal(&retry, 2)?.accepted);
    assert!(other.verification(id)?.is_none());
    let lease = store
        .claim_next(2, 10)?
        .ok_or("retry did not wake the session")?;
    let activations = store.activations("fixture")?;
    assert_eq!(
        activations[1].reason,
        harness_store::ActivationReason::GoalRetry
    );
    assert_eq!(activations[1].run_id, Some(lease.run_id()));
    assert_eq!(store.import_inbox(&lease, 2)?, 1);
    assert_eq!(store.import_inbox(&lease, 2)?, 0);
    let second = coordinator.verify(&mut store, &lease, id, &mut collector, &|| 2)?;
    assert_eq!(collector.observations, 2);
    assert_eq!(second.evidence_digest, first.evidence_digest);
    let attempts = store.attempts(id)?;
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].verification.as_ref(), Some(&first));
    assert_eq!(attempts[0].status, AttemptStatus::NeedsReview);
    assert_eq!(attempts[1].verification.as_ref(), Some(&second));
    assert_eq!(store.verification(id)?, Some(second));
    let retries = store
        .events("fixture", 0)?
        .into_iter()
        .filter(|event| event.kind == EventKind::GoalRetry)
        .collect::<Vec<_>>();
    assert_eq!(retries.len(), 1);
    assert_eq!(retries[0].goal_id, Some(id));
    assert_eq!(retries[0].actor.as_deref(), Some("owner"));
    Ok(())
}

#[test]
fn an_unknown_effect_requires_explicit_owner_confirmation() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("db"))?;
    let pin = ToolPin {
        name: "fixture.notify",
        version: "1",
    };
    let admitted = store.submit_with_tools(
        &Submission {
            actor: "owner",
            session: "fixture",
            source: "fixture",
            idempotency_key: "goal",
            kind: GoalKind::new("fixture"),
            contract: ContractPin {
                id: "fixture",
                digest: "approved",
            },
            payload: b"resolve",
        },
        &[pin],
        1,
    )?;
    store.activate("fixture", 1)?;
    let lease = store.claim_next(1, 40)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 1)?;
    let turn = store.begin_model_turn(&lease, 1, b"pending model request", 1)?;
    let intent = ActionIntent {
        id: "dispatched",
        goal_id: admitted.goal_id,
        actor: "owner",
        tool: pin.name,
        tool_version: pin.version,
        input: b"{}",
    };
    assert_eq!(
        store.begin_action(&lease, &intent, 1)?,
        ActionStart::Dispatch
    );
    store.record_action_outcome(&lease, intent.id, ActionOutcome::Unknown(b"unknown"), 2)?;
    store.finish_run(&lease, RunOutcome::Suspended, 2)?;
    let mut retry = Retry {
        goal_id: admitted.goal_id,
        actor: "other",
        key: "confirmed",
        reason: "The downstream owner checked the effect.",
        confirmed_uncertain_effects: true,
    };
    assert!(matches!(
        store.retry_goal(&retry, 3),
        Err(harness_store::Error::GoalUnavailable)
    ));
    retry.actor = "owner";
    retry.confirmed_uncertain_effects = false;
    assert!(matches!(
        store.retry_goal(&retry, 3),
        Err(harness_store::Error::RetryBusy)
    ));
    store.resume_worker("fixture", 3)?;
    let restored = store
        .claim_next(3, 40)?
        .ok_or("missing restored turn lease")?;
    store.record_model_response(&restored, turn, b"restored model response", false, 3)?;
    store.finish_model_turn(&restored, turn, false, 3)?;
    store.finish_run(&restored, RunOutcome::Succeeded, 3)?;
    assert!(matches!(
        store.retry_goal(&retry, 3),
        Err(harness_store::Error::RetryUncertain)
    ));
    retry.confirmed_uncertain_effects = true;
    assert!(store.retry_goal(&retry, 3)?.accepted);
    retry.reason = "Different decision.";
    assert!(matches!(
        store.retry_goal(&retry, 3),
        Err(harness_store::Error::IdempotencyConflict)
    ));

    let lease = store.claim_next(3, 40)?.ok_or("missing retry lease")?;
    assert_eq!(store.import_inbox(&lease, 3)?, 1);
    let history = store.events("fixture", 0)?;
    let decision = history.last().ok_or("missing retry decision")?;
    assert_eq!(decision.kind, EventKind::GoalRetry);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&store.payload(&decision.payload_digest)?)?
            ["confirmed_uncertain_effects"],
        true
    );
    let ActionStart::Existing(prior) = store.begin_action(&lease, &intent, 3)? else {
        return Err("retry may not dispatch using an earlier action ID".into());
    };
    assert_eq!(prior.attempt, 1);
    assert_eq!(prior.state, ActionState::Unknown);
    assert_eq!(
        store.attempts(admitted.goal_id)?[0].status,
        AttemptStatus::NeedsReview
    );
    Ok(())
}
