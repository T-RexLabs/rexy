//! Bridges the harness checker protocol to the approved Bend file checker.

use harness_store::{
    verification::{Certificate, Check, CheckRequest, EvidenceBody, SCHEMA},
    Verdict,
};
use std::{
    io,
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
        return Err("invalid file checker protocol".into());
    }
    let verdict = match request.evidence.body {
        EvidenceBody::Observed { observation } => {
            let digest = |name| {
                observation
                    .observations
                    .get(name)
                    .and_then(serde_json::Value::as_str)
                    .filter(|text| {
                        text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                    .ok_or("invalid file digest")
            };
            let output = Command::new("./file-check")
                .args([digest("expected")?, digest("observed")?])
                .output()?;
            if !output.status.success() {
                return Err("Bend checker failed".into());
            }
            match std::str::from_utf8(&output.stdout)?.trim() {
                "pass" => Verdict::Pass,
                "fail" => Verdict::Fail,
                _ => return Err("invalid Bend verdict".into()),
            }
        }
        EvidenceBody::Unavailable { .. } => Verdict::NeedsReview,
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
                id: "content_matches".into(),
                result: verdict,
            }],
            diagnostic: None,
        },
    )?;
    Ok(())
}
