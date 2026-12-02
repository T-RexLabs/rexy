//! Verifies the typed observations for a qualified Rexy task.

use harness_store::{
    verification::{
        Certificate, Check, CheckReport, CheckRequest, CheckerExecution, EvidenceBody,
        CHECK_REPORT_ENV, CHECK_REPORT_SCHEMA, SCHEMA,
    },
    Verdict,
};
use rexy_server::task_rules::{Measurements, CHECK};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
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
    let checker = match request.evidence.body {
        EvidenceBody::Observed { observation }
            if observation.evidence_schema == rexy_server::task_rules::SCHEMA =>
        {
            let measurements: Measurements =
                serde_json::from_value(serde_json::Value::Object(observation.observations))?;
            run_checker(&measurements)?
        }
        _ => CheckerExecution::Skipped,
    };
    let (verdict, diagnostic) = match &checker {
        CheckerExecution::Rust { verdict }
        | CheckerExecution::Bend {
            verdict: Some(verdict),
            ..
        } => (*verdict, None),
        CheckerExecution::Bend { verdict: None, .. } => (
            Verdict::NeedsReview,
            Some("bend_result_unvalidated".to_owned()),
        ),
        CheckerExecution::Skipped => (Verdict::NeedsReview, None),
    };
    let certificate = Certificate {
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
        diagnostic,
    };
    if std::env::var_os(CHECK_REPORT_ENV).is_some_and(|value| value == "1") {
        let report = CheckReport {
            schema: CHECK_REPORT_SCHEMA,
            certificate,
            checker,
        };
        serde_json::to_writer(io::stdout().lock(), &report)?;
    } else if let Some(error) = certificate.diagnostic.as_deref() {
        return Err(error.into());
    } else {
        serde_json::to_writer(io::stdout().lock(), &certificate)?;
    }
    Ok(())
}

fn run_checker(
    measurements: &Measurements,
) -> Result<CheckerExecution, Box<dyn std::error::Error>> {
    let Some(matches) = measurements.matches() else {
        return Ok(CheckerExecution::Skipped);
    };
    let bend = Path::new("./task-bend");
    if !bend.try_exists()? {
        let verdict = if matches {
            Verdict::Pass
        } else {
            Verdict::Fail
        };
        return Ok(CheckerExecution::Rust { verdict });
    }

    let artifact_digest = format!("sha256:{:x}", Sha256::digest(fs::read(bend)?));
    // Bind each pair to the canonical typed value. The Bend checker receives
    // fixed-length hex digests, including for probe output containing NULs.
    let mut command = Command::new(bend);
    for (expected, observed) in measurements.expected.iter().zip(&measurements.observed) {
        for value in [expected, observed] {
            command.arg(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)));
        }
    }
    let output = command.env_clear().output()?;
    let verdict = match (output.status.success(), output.stdout.as_slice(), matches) {
        (true, b"pass\n", true) => Some(Verdict::Pass),
        (true, b"fail\n", false) => Some(Verdict::Fail),
        (true, b"needs_review\n", _) => Some(Verdict::NeedsReview),
        _ => None,
    };
    Ok(CheckerExecution::Bend {
        artifact_digest,
        verdict,
    })
}
