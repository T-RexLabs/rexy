use crate::{
    sources::{Measurement, Signal},
    work::{requested_output, OutputKind},
};
use std::fmt::Write as _;

pub fn findings(signals: &[Signal]) -> String {
    if signals.is_empty() {
        return "Current sources are unavailable.".into();
    }
    let mut report = String::new();
    for signal in signals {
        let _ = writeln!(report, "- **{}** — {}  ", signal.service, signal.summary);
        let links = signal
            .evidence
            .iter()
            .map(|record| format!("[{}]({})", record.caption, record.reference))
            .collect::<Vec<_>>()
            .join(" · ");
        if !links.is_empty() {
            let _ = writeln!(report, "  {links}");
        }
    }
    report
}

pub fn follow_up(text: &str, signals: &[Signal], previous: Option<&str>) -> Option<String> {
    let lower = text.to_lowercase();
    let words: Vec<_> = lower.split(|ch: char| !ch.is_alphanumeric()).collect();
    let requested = requested_output(text);
    if requests_fresh_read(text) {
        return None;
    }
    let named: Vec<_> = signals
        .iter()
        .filter(|signal| words.contains(&signal.service.as_str()))
        .collect();
    let scoped = if named.is_empty() {
        signals.iter().collect()
    } else {
        named
    };
    if words.contains(&"how")
        && (words.contains(&"measure")
            || previous
                .is_some_and(|reply| reply.contains("Measure the same error rate and latency")))
    {
        return measurement_steps(&scoped);
    }
    let actions = requested == Some(OutputKind::Checklist)
        || words.contains(&"what") && words.contains(&"do")
        || ["fix", "mitigate", "rollback", "next", "recommend"]
            .iter()
            .any(|word| words.contains(word));
    let explain = ["explain", "why", "cause", "errors", "latency", "what"]
        .iter()
        .any(|word| words.contains(word));
    if actions {
        return Some(next_steps(
            &scoped,
            requested == Some(OutputKind::Checklist),
        ));
    }
    if explain {
        let mut answer = String::new();
        for signal in scoped {
            let _ = writeln!(answer, "**{}** — {}  ", signal.service, signal.summary);
            if let Some(record) = signal
                .evidence
                .iter()
                .find(|record| matches!(record.value, Measurement::Logs { .. }))
            {
                let _ = writeln!(answer, "[Read the observed log entries]({}). The logs can locate where the error was reported. They cannot establish why the dependency failed on their own.\n", record.reference);
            }
        }
        return Some(answer);
    }
    None
}

pub fn requests_fresh_read(text: &str) -> bool {
    requested_output(text) == Some(OutputKind::InvestigationRevision)
        || text
            .to_lowercase()
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|word| {
                matches!(
                    word,
                    "again" | "recheck" | "refresh" | "current" | "now" | "latest"
                )
            })
}

fn measurement_steps(signals: &[&Signal]) -> Option<String> {
    let procedure = |signal: &&Signal| {
        let requests = signal
            .evidence
            .iter()
            .find(|record| matches!(record.value, Measurement::Requests { .. }))?;
        let latency = signal
            .evidence
            .iter()
            .find(|record| matches!(record.value, Measurement::Trend { .. }))?;
        Some(format!(
            "To measure recovery for **{}**:\n\n1. Open [request metrics]({}) and select the first full measurement window after the mitigation. Use the same environment, route filters, and window length as the incident.\n2. Divide failed requests by total requests for that window. Compare the rate with both the incident and its baseline.\n3. Open the [latency trend]({}) for the same window and compare p95 latency with its baseline. If traffic is sparse, wait for another full window before judging recovery.",
            signal.service, requests.reference, latency.reference
        ))
    };
    signals
        .iter()
        .filter(|signal| signal.fresh && !signal.recovered)
        .find_map(procedure)
        .or_else(|| {
            signals
                .iter()
                .filter(|signal| signal.fresh)
                .find_map(procedure)
        })
}

fn next_steps(signals: &[&Signal], checklist: bool) -> String {
    let mut lines = Vec::new();
    for signal in signals
        .iter()
        .copied()
        .filter(|signal| signal.fresh && !signal.recovered)
    {
        if let Some((dependency, code, reference)) = signal.evidence.iter().find_map(|record| {
            if let Measurement::Logs {
                count,
                dependency,
                code,
                ..
            } = &record.value
            {
                if *count > 0 {
                    return Some((dependency, code, &record.reference));
                }
            }
            None
        }) {
            lines.push(format!("Check **{dependency}** upstream logs for **{code}** during the {} spike. Start from the [observed log sample]({reference}).", signal.service));
        } else {
            lines.push(format!(
                "Check upstream logs for {} during the measured spike.",
                signal.service
            ));
        }
        if let Some(record) = signal
            .evidence
            .iter()
            .find(|record| matches!(record.value, Measurement::Change { .. }))
        {
            lines.push(format!("Compare the [release timeline]({}) with the first errors. Ask the service owner to confirm a safe mitigation if the timing and logs agree.", record.reference));
        }
    }
    if lines.is_empty() {
        return "The selected measurements are within baseline. Recheck the latest window if new errors are reported.".into();
    }
    lines.push("Measure the same error rate and latency after any mitigation.".into());
    let marker = if checklist { "- [ ]" } else { "-" };
    lines
        .iter()
        .map(|line| format!("{marker} {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}
