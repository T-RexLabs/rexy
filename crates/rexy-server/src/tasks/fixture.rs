use super::{collect::TaskCollector, ACTOR, CHECK, CONTRACT, SCHEMA};
use crate::{now_ms, workspace::Workspace, Failure};
use harness_store::{
    verification::{Certificate, Coordinator, Registry},
    RunOutcome, Store, Submission,
};
use rexy_server::task_rules::{Predicate, Rule, Task};
use std::{collections::BTreeMap, path::Path, sync::atomic::AtomicBool, time::Duration};

pub(crate) fn contract_digest(path: &Path) -> Result<String, Failure> {
    let registry = Registry::open(path)?;
    let (pin, contract) = registry.checked_contract(CONTRACT, None)?;
    if contract.collector.id != SCHEMA
        || contract.collector.version != "1"
        || contract.evidence_schema != SCHEMA
        || contract.required_checks != [CHECK]
        || !contract
            .artifacts
            .iter()
            .any(|artifact| artifact.runtime_name.as_deref() == Some("task-bend"))
    {
        return Err("Training requires the bundled Bend task contract".into());
    }
    Ok(pin.digest.into())
}

pub(crate) fn verify(
    registry_path: &Path,
    contract: &str,
    database: &Path,
    workspace: &Workspace,
    expected: &BTreeMap<String, String>,
    limit: Duration,
    stopping: &AtomicBool,
) -> Result<Certificate, Failure> {
    let registry = Registry::open(registry_path)?;
    let (pin, approved) = registry.checked_contract(CONTRACT, None)?;
    if pin.digest != contract {
        return Err("The training contract changed during evaluation".into());
    }
    let rules = expected
        .iter()
        .map(|(path, expected)| Rule {
            condition: format!("Match the expected contents of {path}"),
            source_sequence: 0,
            predicate: Predicate::FileText {
                path: path.clone(),
                expected: expected.clone(),
            },
            baseline: None,
        })
        .collect();
    let payload = serde_json::to_vec(&Task {
        source_sequence: 0,
        rules,
        evaluator_digest: String::new(),
        probe_policy: None,
        private_rules: Vec::new(),
        coverage: Vec::new(),
    })?;
    let mut store = Store::open(database.with_extension("checks.sqlite"))?;
    let request = Submission {
        actor: ACTOR,
        session: "training-check",
        source: "rexy-training",
        idempotency_key: "check",
        kind: approved.goal_kind.clone(),
        contract: pin,
        payload: &payload,
    };
    let now = now_ms();
    let goal = store.submit(&request, now)?.goal_id;
    store.activate(request.session, now)?;
    let lease = store
        .claim_next(now, 60_000)?
        .ok_or("Missing training check activation")?;
    store.import_inbox(&lease, now)?;
    let duration = limit.min(Duration::from_secs(10));
    let mut collector = TaskCollector {
        workspace,
        readiness: None,
        review: None,
        stopping,
        deadline_ms: now.saturating_add(i64::try_from(duration.as_millis())?),
    };
    let certificate = Coordinator::new(&registry, duration).verify(
        &mut store,
        &lease,
        goal,
        &mut collector,
        &now_ms,
    )?;
    store.finish_run(&lease, RunOutcome::Succeeded, now_ms())?;
    Ok(certificate)
}
