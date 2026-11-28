//! Exercises an independently registered goal kind through the public host APIs.
#![cfg(unix)]

use harness_runtime::{
    gateway::{Capability, Context, Gateway, Outcome as ToolOutcome, Tool},
    model::{self, Content, Proposal, Response, Scripted, Usage},
    verification::ContractFinalizer,
    worker::{Limits, Outcome, Worker},
};
use harness_store::{
    verification::{Collector, CollectorId, Observation, Registry, Subject},
    GoalStatus, Store, Submission, Verdict,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, time::Duration};

const RECORD: Capability<'static> = Capability {
    name: "receipt.record",
    version: "1",
};
const CHECKER: &str = r#"#!/bin/sh
input=$(/bin/cat)
field() { printf '%s' "$input" | /usr/bin/sed -nE 's/.*"'"$1"'":"([^"]+)".*/\1/p'; }
goal=$(printf '%s' "$input" | /usr/bin/sed -nE 's/.*"goal_id":([0-9]+).*/\1/p')
case "$input" in
  *'"observations":{"recorded":true}'*) verdict=pass ;;
  *) verdict=fail ;;
esac
printf '{"schema":1,"goal_id":%s,"contract_digest":"%s","evidence_digest":"%s","verifier_digest":"%s","verdict":"%s","checks":[{"id":"recorded","result":"%s"}],"diagnostic":null}' \
  "$goal" "$(field contract_digest)" "$(field evidence_digest)" "$(field verifier_digest)" "$verdict" "$verdict"
"#;

struct Record(PathBuf);

impl Tool for Record {
    fn capability(&self) -> Capability<'_> {
        RECORD
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        if arguments.as_object().is_some_and(serde_json::Map::is_empty) {
            Ok(())
        } else {
            Err("expected_empty_object")
        }
    }

    fn execute(&mut self, context: &Context<'_>, _: &Value) -> ToolOutcome {
        if fs::write(&self.0, context.request_payload).is_ok() {
            ToolOutcome::Succeeded(json!({"saved": true}))
        } else {
            ToolOutcome::Failed("could_not_record")
        }
    }
}

struct ReceiptState(PathBuf);

impl Collector for ReceiptState {
    fn identity(&self) -> CollectorId {
        CollectorId {
            id: "receipt-state".to_owned(),
            version: "1".to_owned(),
        }
    }

    fn observe(&mut self, subject: &Subject<'_>) -> Result<Observation, &'static str> {
        let observed = fs::read(&self.0).map_err(|_| "receipt_unavailable")?;
        Ok(Observation {
            evidence_schema: "receipt-v1".to_owned(),
            source_revision: format!("{:x}", Sha256::digest(&observed)),
            observations: serde_json::Map::from_iter([(
                "recorded".to_owned(),
                json!(observed == subject.request_payload),
            )]),
        })
    }

    fn current_revision(&mut self, _: &Subject<'_>) -> Result<String, &'static str> {
        let observed = fs::read(&self.0).map_err(|_| "receipt_unavailable")?;
        Ok(format!("{:x}", Sha256::digest(observed)))
    }
}

fn response(id: &str, content: Content) -> Response {
    Response {
        schema: model::SCHEMA,
        request_id: id.to_owned(),
        model: "host-test".to_owned(),
        content,
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
}

#[test]
fn a_host_admits_dispatches_and_verifies_its_own_workload() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    fs::write(root.join("checker"), CHECKER)?;
    let manifest = json!({
        "schema": 1,
        "contracts": [{
            "schema": 1, "id": "receipt", "revision": "1", "goal_kind": "receipt.record",
            "collector": {"id": "receipt-state", "version": "1"}, "evidence_schema": "receipt-v1",
            "required_checks": ["recorded"], "executable": "checker",
            "verifier_digest": format!("sha256:{:x}", Sha256::digest(CHECKER.as_bytes())),
            "approval": {"owner": "test host", "reference": "fixture"}
        }],
        "active": [{"id": "receipt", "revision": "1"}]
    });
    fs::write(root.join("registry.json"), serde_json::to_vec(&manifest)?)?;
    let registry = Registry::open(root)?;
    let (pin, contract) = registry.checked_contract("receipt", None)?;
    let database = root.join("host.sqlite");
    let mut store = Store::open(&database)?;
    let admission = store.submit_with_tools(
        &Submission {
            actor: "owner",
            session: "request",
            source: "host-test",
            idempotency_key: "first",
            kind: contract.goal_kind.clone(),
            contract: pin,
            payload: b"expected receipt",
        },
        &[RECORD],
        1,
    )?;
    store.activate("request", 1)?;
    let id = admission.goal_id;
    let mut provider = Scripted::new(
        "host-test",
        [
            response(
                "action",
                Content::Tools {
                    calls: vec![Proposal {
                        goal_id: id,
                        name: RECORD.name.to_owned(),
                        arguments: json!({}),
                    }],
                },
            ),
            response(
                "reply",
                Content::Reply {
                    text: "Recorded.".to_owned(),
                },
            ),
        ],
    );
    let receipt = root.join("receipt");
    let mut gateway = Gateway::new();
    gateway.register(Record(receipt.clone()))?;
    let mut finalizer = ContractFinalizer::new(&registry, Duration::from_secs(2));
    finalizer.register(ReceiptState(receipt.clone()))?;
    assert_eq!(
        Worker::new(Limits::default())?.run_next_with(
            &mut store,
            &mut provider,
            &mut gateway,
            &|| 2,
            Some(&mut finalizer)
        )?,
        Outcome::Finished
    );
    assert_eq!(fs::read(receipt)?, b"expected receipt");
    drop(store);
    let store = Store::open(&database)?;
    let goal = store.goal(id)?.ok_or("missing goal")?;
    assert_eq!(goal.kind.as_str(), "receipt.record");
    assert_eq!(goal.status, GoalStatus::Completed);
    let certificate = store.verification(id)?.ok_or("missing verification")?;
    assert_eq!(certificate.verdict, Verdict::Pass);
    assert_eq!(certificate.contract_digest, pin.digest);
    assert_eq!(store.goal_tools(id)?[0].version, RECORD.version);
    Ok(())
}
