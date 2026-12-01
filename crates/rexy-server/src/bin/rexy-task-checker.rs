//! Verifies the typed observations for a qualified Rexy task.

use harness_store::{
    verification::{Certificate, Check, CheckRequest, EvidenceBody, SCHEMA},
    Verdict,
};
use rexy_server::task_rules::{Measurements, CHECK};
use sha2::{Digest, Sha256};
use std::{
    io,
    path::Path,
    process::{Command, ExitCode},
};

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
            verdict(&measurements)?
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

fn verdict(measurements: &Measurements) -> Result<Verdict, Box<dyn std::error::Error>> {
    let Some(matches) = measurements.matches() else {
        return Ok(Verdict::NeedsReview);
    };
    let bend = Path::new("./task-bend");
    if !bend.try_exists()? {
        return Ok(if matches {
            Verdict::Pass
        } else {
            Verdict::Fail
        });
    }

    // Bind each pair to the canonical typed value. The Bend checker receives
    // fixed-length hex digests, including for probe output containing NULs.
    let mut command = Command::new(bend);
    for (expected, observed) in measurements.expected.iter().zip(&measurements.observed) {
        for value in [expected, observed] {
            command.arg(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)));
        }
    }
    let output = command.env_clear().output()?;
    if !output.status.success() {
        return Err("Bend task checker failed".into());
    }
    match (output.stdout.as_slice(), matches) {
        (b"pass\n", true) => Ok(Verdict::Pass),
        (b"fail\n", false) => Ok(Verdict::Fail),
        (b"needs_review\n", _) => Ok(Verdict::NeedsReview),
        _ => Err("Bend task checker returned an invalid verdict".into()),
    }
}
