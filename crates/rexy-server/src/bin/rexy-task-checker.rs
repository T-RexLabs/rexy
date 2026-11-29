//! Verifies the typed observations for a qualified Rexy task.

use harness_store::{
    verification::{Certificate, Check, CheckRequest, EvidenceBody, SCHEMA},
    Verdict,
};
use rexy_server::task_rules::{Measurements, CHECK};
use std::{io, process::ExitCode};

fn main() -> ExitCode {
    match check() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn check() -> Result<(), Box<dyn std::error::Error>> {
    let request: CheckRequest = serde_json::from_reader(io::stdin().lock())?;
    if request.schema != SCHEMA || request.evidence.schema != SCHEMA {
        return Err("invalid task checker protocol".into());
    }
    let verdict = match request.evidence.body {
        EvidenceBody::Observed { observation }
            if observation.evidence_schema == rexy_server::task_rules::SCHEMA =>
        {
            let measurements: Measurements =
                serde_json::from_value(serde_json::Value::Object(observation.observations))?;
            match measurements.matches() {
                Some(true) => Verdict::Pass,
                Some(false) => Verdict::Fail,
                None => Verdict::NeedsReview,
            }
        }
        _ => Verdict::NeedsReview,
    };
    serde_json::to_writer(
        io::stdout().lock(),
        &Certificate {
            schema: SCHEMA,
            goal_id: request.evidence.goal_id,
            contract_digest: request.evidence.contract_digest,
            evidence_digest: request.evidence_digest,
            verifier_digest: Some(request.verifier_digest),
            verdict,
            checks: vec![Check {
                id: CHECK.into(),
                result: verdict,
            }],
            diagnostic: None,
        },
    )?;
    Ok(())
}
