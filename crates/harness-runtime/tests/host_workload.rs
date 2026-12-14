//! Exercises an independently registered goal kind through the public host APIs.
#![cfg(unix)]

use harness_runtime::{
    evaluation::{compare, Observation as TrialObservation},
    gateway::{Capability, Context, Gateway, Outcome as ToolOutcome, Tool},
    model::{self, Content, Proposal, Response, Scripted, Usage},
    verification::ContractFinalizer,
    worker::{Limits, Outcome, Worker},
};
use harness_store::{
    verification::{Collector, CollectorId, Observation, Registry, Subject},
    Store, Submission, Verdict,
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
  *'"observations":{"recorded":true}'*) set -- 1 0 ;;
  *'"observations":{"recorded":false}'*) set -- 0 1 ;;
  *) set -- 0 0 ;;
esac
if [ -x ./assertion ]; then
  verdict=$(./assertion "$@") || exit 1
else
  case "$*" in
    '1 0') verdict=pass ;;
    '0 1') verdict=fail ;;
    *) verdict=needs_review ;;
  esac
fi
printf '{"schema":1,"goal_id":%s,"contract_digest":"%s","evidence_digest":"%s","verifier_digest":"%s","verdict":"%s","checks":[{"id":"recorded","result":"%s"}],"diagnostic":null}' \
  "$goal" "$(field contract_digest)" "$(field evidence_digest)" "$(field verifier_digest)" "$verdict" "$verdict"
"#;

struct Record {
    path: PathBuf,
    use_requested_value: bool,
}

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
        let value = if self.use_requested_value {
            context.request_payload
        } else {
            b"different receipt"
        };
        if fs::write(&self.path, value).is_ok() {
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
        prompt_revision: None,
        cache_trace: None,
        update: harness_runtime::model::ModelUpdate::default(),
        native_output: None,
        schema: model::SCHEMA,
        request_id: id.to_owned(),
        model: "host-test".to_owned(),
        content,
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
            cached_input_tokens: 0,
            cache_write_tokens: None,
        },
    }
}

#[test]
fn a_host_admits_dispatches_and_verifies_its_own_workload() -> Result<(), Box<dyn std::error::Error>>
{
    run_trial(b"expected receipt", true, Verdict::Pass).map(|_| ())
}

#[test]
fn matched_trials_report_a_false_completion() -> Result<(), Box<dyn std::error::Error>> {
    let trials = compare(
        &[b"expected receipt".as_slice()],
        |input| run_trial(input, true, Verdict::Pass),
        |input| run_trial(input, false, Verdict::Fail),
    )?;
    let trial = trials.first().ok_or("missing matched trial")?;
    assert_eq!(trial.baseline.verdict, Verdict::Pass);
    assert_eq!(trial.candidate.verdict, Verdict::Fail);
    assert!(trial.candidate_false_completion());
    Ok(())
}

fn run_trial(
    input: &[u8],
    use_requested_value: bool,
    verdict: Verdict,
) -> Result<TrialObservation, Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    fs::write(root.join("checker"), CHECKER)?;
    let artifacts = if let Some(path) = std::env::var_os("HARNESS_ASSERTION_CHECKER") {
        let bytes = fs::read(path)?;
        fs::write(root.join("assertion"), &bytes)?;
        json!([{"file": "assertion", "digest": format!("sha256:{:x}", Sha256::digest(&bytes))}])
    } else {
        json!([])
    };
    let manifest = json!({
        "schema": 1,
        "contracts": [{
            "schema": 1, "id": "receipt", "revision": "1", "goal_kind": "receipt.record",
            "collector": {"id": "receipt-state", "version": "1"}, "evidence_schema": "receipt-v1",
            "required_checks": ["recorded"], "executable": "checker",
            "verifier_digest": format!("sha256:{:x}", Sha256::digest(CHECKER.as_bytes())),
            "artifacts": artifacts,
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
            payload: input,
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
    gateway.register(Record {
        path: receipt.clone(),
        use_requested_value,
    })?;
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
    assert_eq!(fs::read(receipt)? == input, use_requested_value);
    drop(store);
    let store = Store::open(&database)?;
    let goal = store.goal(id)?.ok_or("missing goal")?;
    assert_eq!(goal.kind.as_str(), "receipt.record");
    let certificate = store.verification(id)?.ok_or("missing verification")?;
    assert_eq!(certificate.verdict, verdict, "{:?}", certificate.diagnostic);
    assert_eq!(goal.status, verdict.goal_status());
    assert_eq!(certificate.contract_digest, pin.digest);
    assert_eq!(store.goal_tools(id)?[0].version, RECORD.version);
    let events = store.events("request", 0)?;
    let count_event = |kind| events.iter().filter(|event| event.kind == kind).count();
    Ok(TrialObservation {
        verdict: certificate.verdict,
        completion_claimed: true,
        model_calls: count_event(harness_store::EventKind::ModelInput),
        tool_actions: count_event(harness_store::EventKind::ToolIntent),
    })
}
