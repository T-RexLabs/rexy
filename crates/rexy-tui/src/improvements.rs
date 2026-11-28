use rexy_protocol::ImprovementCall;
use serde_json::Value;
use std::{fmt::Write as _, io};

pub(crate) fn request(input: &str) -> Result<ImprovementCall, String> {
    if input.is_empty() {
        return Ok(ImprovementCall::List);
    }
    if let Some(description) = input.strip_prefix("draft ") {
        return Ok(ImprovementCall::Draft {
            description: description.trim().into(),
        });
    }
    let parts: Vec<_> = input.split_whitespace().collect();
    let id = |text: &str| {
        text.parse::<i64>()
            .map_err(|_| "Enter a trial number.".to_owned())
    };
    match parts.as_slice() {
        ["review-draft", value] => Ok(ImprovementCall::DraftStatus { id: id(value)? }),
        ["seal", value, revision] => Ok(ImprovementCall::SealDraft { id: id(value)?, revision: (*revision).into() }),
        ["inspect", revision] => Ok(ImprovementCall::Inspect { revision: (*revision).into() }),
        ["preview", revision] => Ok(ImprovementCall::Preview { revision: (*revision).into() }),
        ["run", revision, plan] => Ok(ImprovementCall::Run { revision: (*revision).into(), plan: (*plan).into() }),
        ["cancel", value] => Ok(ImprovementCall::Cancel { id: id(value)? }),
        ["promote", value, revision] => Ok(ImprovementCall::Promote { id: id(value)?, revision: (*revision).into() }),
        ["rollback", active, epoch] => Ok(ImprovementCall::Rollback { active: (*active).into(), epoch: id(epoch)? }),
        _ => serde_json::from_str(input).map_err(|_| {
            "Use /improvements with draft, review-draft, seal, inspect, preview, run, cancel, promote, or rollback.".into()
        }),
    }
}

pub(crate) fn result(value: &Value) -> io::Result<String> {
    if let Some(plan) = value["plan"].as_str() {
        let settings = &value["configuration"];
        let candidate = settings["candidate"].as_str().unwrap_or_default();
        let provider = settings["provider"].as_str().unwrap_or_default();
        let model = settings["model"].as_str().unwrap_or_default();
        let suite = settings["suite"].as_str().unwrap_or_default();
        return Ok(format!(
            "Trial preview\n\n{provider} · {model}\n{} cases per revision\n{} model calls · {} tokens · {} ms per run\nFixture suite  {suite}\n\nRun this comparison\n/improvements run {candidate} {plan}",
            settings["cases"], settings["model_calls_per_run"], settings["tokens_per_run"], settings["duration_ms_per_run"],
        ));
    }
    if let Some(trials) = value["trials"].as_array() {
        let mut text = format!(
            "Active revision  {}\n",
            value["active"].as_str().unwrap_or_default()
        );
        let _ = writeln!(text, "Revision generation  {}", value["epoch"]);
        if let Some(previous) = value["previous"].as_str() {
            let _ = writeln!(text, "Previous revision  {previous}");
        }
        if let Some(drafts) = value["drafts"].as_array() {
            for draft in drafts {
                let _ = writeln!(
                    text,
                    "\nDraft {}  {}  ·  {}",
                    draft["id"],
                    draft["status"].as_str().unwrap_or_default(),
                    draft["description"].as_str().unwrap_or_default()
                );
            }
        }
        if let Some(candidates) = value["candidates"].as_array() {
            for candidate in candidates {
                let _ = writeln!(
                    text,
                    "\nCandidate  {}\n{}",
                    candidate["revision"].as_str().unwrap_or_default(),
                    candidate["description"].as_str().unwrap_or_default()
                );
            }
        }
        for trial in trials {
            let _ = writeln!(
                text,
                "\nTrial {}  {}\n{}",
                trial["id"],
                trial["status"].as_str().unwrap_or_default(),
                trial["candidate"].as_str().unwrap_or_default()
            );
            if let Some(reason) = trial["reason"].as_str() {
                let _ = writeln!(text, "{reason}");
            }
            if let Some(results) = trial["results"]["cases"].as_array() {
                let can_promote = trial["results"]["eligible"] == true;
                let label = if can_promote {
                    "Eligible for promotion"
                } else {
                    "Promotion unavailable"
                };
                let _ = writeln!(text, "{label}");
                for case in results {
                    let _ = writeln!(
                        text,
                        "  {}  {} → {}  ·  {} / {} tokens",
                        case["name"].as_str().unwrap_or_default(),
                        case["comparison"]["baseline"]["verdict"]
                            .as_str()
                            .unwrap_or_default(),
                        case["comparison"]["candidate"]["verdict"]
                            .as_str()
                            .unwrap_or_default(),
                        case["baseline_tokens"],
                        case["candidate_tokens"]
                    );
                }
            }
        }
        text.push_str("\nDraft a change with /improvements draft DESCRIPTION.\nReview a revision with /improvements inspect REVISION.");
        return Ok(text);
    }
    if let Some(diff) = value["diff"].as_str().filter(|diff| !diff.is_empty()) {
        let seal = value["seal"].as_str().unwrap_or_default();
        return Ok(format!(
            "Revision {}\n{seal}\n{diff}",
            value["revision"].as_str().unwrap_or_default()
        ));
    }
    Ok(serde_json::to_string_pretty(value)?)
}
