use rexy_protocol::{ImprovementCall, ImprovementSuggestion};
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
            .map_err(|_| "Enter the item number.".to_owned())
    };
    match parts.as_slice() {
        ["review-suggestion", value] => Ok(ImprovementCall::ReviewSuggestion { id: id(value)? }),
        ["review-draft", value] => Ok(ImprovementCall::DraftStatus { id: id(value)? }),
        ["seal", value, revision] => Ok(ImprovementCall::SealDraft { id: id(value)?, revision: (*revision).into() }),
        ["inspect", revision] => Ok(ImprovementCall::Inspect { revision: (*revision).into() }),
        ["preview", revision] => Ok(ImprovementCall::Preview { revision: (*revision).into() }),
        ["run", revision, plan] => Ok(ImprovementCall::Run { revision: (*revision).into(), plan: (*plan).into() }),
        ["review-trial", value] => Ok(ImprovementCall::ReviewTrial { id: id(value)? }),
        ["cancel", value] => Ok(ImprovementCall::Cancel { id: id(value)? }),
        ["promote", value, revision] => Ok(ImprovementCall::Promote { id: id(value)?, revision: (*revision).into() }),
        ["rollback", active, epoch] => Ok(ImprovementCall::Rollback { active: (*active).into(), epoch: id(epoch)? }),
        _ => serde_json::from_str(input).map_err(|_| {
            "Use /improvements with review-suggestion, draft, review-draft, seal, inspect, preview, run, review-trial, cancel, promote, or rollback.".into()
        }),
    }
}

pub(crate) struct SuggestionReview {
    pub(crate) id: i64,
    pub(crate) can_draft: bool,
}

pub(crate) fn suggestion_review(value: &Value) -> io::Result<(String, SuggestionReview)> {
    let suggestion: ImprovementSuggestion = serde_json::from_value(value["suggestion"].clone())?;
    let argv = serde_json::to_string(&suggestion.argv)?;
    let [first, second, third] = suggestion.commands;
    let mut text = format!(
        "Repeated command failures\n\n{argv}\nWorking directory  {}\n\nThe command exited with an error three times. See command records #{first}, #{second}, and #{third}.\n\nSuggested change\nDocument how to find the correct command and check its prerequisites.",
        suggestion.directory,
    );
    if let Some(setup) = value["setup"].as_str() {
        let _ = write!(text, "\n\nDrafting unavailable\n{setup}");
    }
    if value["trial"].is_object() {
        text.push('\n');
        write_trial(&mut text, &value["trial"], true);
    }
    if let Some(reason) = value["automation"].as_str() {
        let _ = write!(text, "\n\nAutomatic trial needs review\n{reason}");
    }
    let draft = &value["draft"];
    if let Some(status) = draft["status"].as_str() {
        let _ = write!(text, "\n\nGuidance draft · {status}");
        if let Some(reason) = draft["reason"].as_str() {
            let _ = write!(text, "\n{reason}");
        }
        if status == "ready" {
            let _ = write!(text, "\n{}", result(draft)?);
        }
    }
    let can_draft =
        value["setup"].is_null() && !matches!(draft["status"].as_str(), Some("running" | "ready"));
    Ok((
        text,
        SuggestionReview {
            id: suggestion.id,
            can_draft,
        },
    ))
}

fn write_suggestions(text: &mut String, suggestions: &Value) -> io::Result<()> {
    let Some(suggestions) = suggestions.as_array() else {
        return Ok(());
    };
    if suggestions.is_empty() {
        text.push_str("No pending suggestions.\n");
        return Ok(());
    }
    text.push_str("Suggestions\n");
    for suggestion in suggestions {
        let suggestion: ImprovementSuggestion = serde_json::from_value(suggestion.clone())?;
        let command = suggestion.argv.first().map_or("Command", String::as_str);
        let id = suggestion.id;
        let _ = writeln!(text, "\n#{id}  {command} exited with an error three times\n/improvements review-suggestion {id}");
    }
    Ok(())
}

pub(crate) fn result(value: &Value) -> io::Result<String> {
    if value["trial"].is_object() {
        let mut text = String::new();
        write_trial(&mut text, &value["trial"], true);
        return Ok(text);
    }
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
    if let Some(setup) = value["setup"].as_str() {
        let mut text = String::new();
        write_suggestions(&mut text, &value["suggestions"])?;
        let _ = write!(text, "\nDrafting and trials\n{setup}");
        return Ok(text);
    }
    if let Some(trials) = value["trials"].as_array() {
        let mut text = String::new();
        write_suggestions(&mut text, &value["suggestions"])?;
        let _ = writeln!(
            text,
            "\nActive revision  {}",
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
            write_trial(&mut text, trial, false);
        }
        if let Some(decisions) = value["decisions"].as_array() {
            for decision in decisions {
                let action = if decision["trial"].is_number() {
                    "Activated"
                } else {
                    "Rolled back"
                };
                let _ = writeln!(text, "\n{action}  ·  generation {}", decision["generation"]);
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

pub(crate) fn draft_result(request: &ImprovementCall, value: &Value) -> Option<String> {
    if !matches!(
        request,
        ImprovementCall::Draft { .. } | ImprovementCall::DraftStatus { .. }
    ) {
        return None;
    }
    let id = value["id"].as_i64()?;
    let (label, detail) = match value["status"].as_str()? {
        "running" => (
            "Drafting",
            "Rexy is preparing the proposed guidance. This view updates automatically.",
        ),
        "ready" => (
            "Ready for review",
            "Review the proposed changes below. Press Enter to seal the draft.",
        ),
        "failed" => ("Draft failed", "Rexy could not prepare the draft."),
        "interrupted" => ("Draft interrupted", "Start a new draft when you are ready."),
        _ => return None,
    };
    let mut text = format!("Draft #{id} · {label}\n\n{detail}");
    if let Some(reason) = value["reason"].as_str() {
        let _ = write!(text, "\n\n{reason}");
    }
    if value["status"] == "ready" {
        let diff = value["diff"].as_str().filter(|diff| !diff.is_empty());
        let _ = write!(
            text,
            "\n\n{}",
            diff.unwrap_or("The draft contains no changes.")
        );
    }
    Some(text)
}

fn write_trial(text: &mut String, trial: &Value, full: bool) {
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
        if let Some(diff) = trial["results"]["diff"]
            .as_str()
            .filter(|diff| full && !diff.is_empty())
        {
            let _ = writeln!(text, "\nChange reviewed\n{diff}");
        }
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
            if !full {
                continue;
            }
            for side in ["baseline", "candidate"] {
                let evidence = &case[format!("{side}_evidence")];
                let observation = &case["comparison"][side];
                if evidence.is_null() {
                    continue;
                }
                let completion = evidence["completion"].as_str().unwrap_or("unobserved");
                let false_claim = completion == "claimed" && observation["verdict"] != "pass";
                let claim = if false_claim {
                    "claimed, check failed"
                } else {
                    completion
                };
                let _ = writeln!(
                    text,
                    "    {side}  {} calls, {} actions, {} ms · completion {claim}",
                    observation["model_calls"], observation["tool_actions"], evidence["elapsed_ms"]
                );
                if let Some(records) = evidence["records"].as_array() {
                    for record in records {
                        let reference = record["reference"].as_str().unwrap_or_default();
                        let kind = record["kind"].as_str().unwrap_or_default();
                        let detail = record["detail"].as_str().unwrap_or_default();
                        let _ = writeln!(text, "      {reference}  {kind}  {detail}");
                    }
                }
            }
        }
    }
}

type Shortcut = (crossterm::event::KeyCode, &'static str, ImprovementCall);

#[derive(Default)]
pub(crate) struct Actions {
    shortcuts: Vec<Shortcut>,
    pub(crate) watched_draft: Option<i64>,
    pub(crate) watched_training: Option<i64>,
}

impl Actions {
    pub(crate) fn for_reply(request: &ImprovementCall, value: &Value) -> Self {
        use crossterm::event::KeyCode::{Char, Enter};
        use ImprovementCall::{Draft, DraftStatus, List, ReviewSuggestion, ReviewTrial};

        let mut actions = Vec::new();
        if let Some(id) = value["training"].as_i64() {
            let running = value["status"] == "running";
            actions.push((
                Char('r'),
                "R Refresh",
                ImprovementCall::TrainingStatus { id },
            ));
            if running {
                actions.push((
                    Char('c'),
                    "C Cancel training",
                    ImprovementCall::TrainingCancel { id },
                ));
            }
            return Self {
                shortcuts: actions,
                watched_training: running.then_some(id),
                ..Self::default()
            };
        }
        if value["training_runs"].is_array() {
            if let Some(id) = value["training_runs"][0]["id"].as_i64() {
                actions.push((
                    Enter,
                    "Enter Review latest",
                    ImprovementCall::TrainingStatus { id },
                ));
            }
            actions.push((Char('r'), "R Refresh", ImprovementCall::TrainingList));
            return Self {
                shortcuts: actions,
                ..Self::default()
            };
        }
        if let Some((label, action)) = next_step(value) {
            actions.push((Enter, label, action));
        } else if let Some(id) = value["suggestions"][0]["id"].as_i64() {
            actions.push((Enter, "Enter Review suggestion", ReviewSuggestion { id }));
        }
        actions.extend(trial_actions(value));
        if !value["suggestion"].is_object() {
            let refresh = match request {
                DraftStatus { id } => DraftStatus { id: *id },
                ReviewTrial { id } => ReviewTrial { id: *id },
                Draft { .. } => value["id"].as_i64().map_or(List, |id| DraftStatus { id }),
                _ => List,
            };
            actions.push((Char('r'), "R Refresh", refresh));
        }
        let watched_draft = (matches!(request, Draft { .. } | DraftStatus { .. })
            && value["status"] == "running")
            .then(|| value["id"].as_i64())
            .flatten();
        Self {
            shortcuts: actions,
            watched_draft,
            watched_training: None,
        }
    }

    pub(crate) fn request(&self, code: crossterm::event::KeyCode) -> Option<ImprovementCall> {
        let code = match code {
            crossterm::event::KeyCode::Char(key) => {
                crossterm::event::KeyCode::Char(key.to_ascii_lowercase())
            }
            other => other,
        };
        self.shortcuts
            .iter()
            .find(|(key, _, _)| *key == code)
            .map(|(_, _, action)| action.clone())
    }

    pub(crate) fn hints(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.shortcuts.iter().map(|(_, title, _)| *title)
    }
}

fn next_step(value: &Value) -> Option<(&'static str, ImprovementCall)> {
    use ImprovementCall::{Preview, ReviewTrial, Run, SealDraft};

    let suggestion_trial = value["trial"]["id"]
        .as_i64()
        .filter(|_| value["suggestion"].is_object());
    if let Some(id) = suggestion_trial {
        return Some(("Enter Review trial", ReviewTrial { id }));
    }
    let draft = if value["draft"].is_object() {
        &value["draft"]
    } else {
        value
    };
    if draft["status"] == "ready" {
        return Some((
            "Enter Seal draft",
            SealDraft {
                id: draft["id"].as_i64()?,
                revision: draft["revision"].as_str()?.into(),
            },
        ));
    }
    if let Some(plan) = value["plan"].as_str() {
        return Some((
            "Enter Run comparison",
            Run {
                revision: value["configuration"]["candidate"].as_str()?.into(),
                plan: plan.into(),
            },
        ));
    }
    if value["can_preview"] == true {
        return Some((
            "Enter Preview trial",
            Preview {
                revision: value["revision"].as_str()?.into(),
            },
        ));
    }
    None
}

fn trial_actions(value: &Value) -> Vec<Shortcut> {
    use crossterm::event::KeyCode::Char;
    use ImprovementCall::{Cancel, Inspect, List, Promote, ReviewTrial, Rollback};

    let mut actions = Vec::new();
    let latest = if value["trial"].is_object() {
        &value["trial"]
    } else {
        &value["trials"][0]
    };
    let report = &latest["results"];
    if value["trial"].is_object() && !value["suggestion"].is_object() {
        for (key, label, neighbor) in [('[', "[ Older", "older"), (']', "] Newer", "newer")] {
            if let Some(id) = value[neighbor].as_i64() {
                actions.push((Char(key), label, ReviewTrial { id }));
            }
        }
        actions.push((Char('t'), "T All trials", List));
    } else if let Some(id) = value["trials"][0]["id"].as_i64() {
        actions.push((Char('t'), "T Browse trials", ReviewTrial { id }));
    }

    if let (Some(active), Some(generation)) = (value["active"].as_str(), value["epoch"].as_i64()) {
        if let (Some(id), Some(revision)) = (latest["id"].as_i64(), latest["candidate"].as_str()) {
            if report["eligible"] == true
                && report["identity"]["generation"] == generation
                && report["identity"]["baseline"] == active
            {
                actions.push((
                    Char('a'),
                    "A Activate",
                    Promote {
                        id,
                        revision: revision.into(),
                    },
                ));
            }
            if latest["status"] == "running" {
                actions.push((Char('c'), "C Cancel trial", Cancel { id }));
            }
        }
        if value["previous"].is_string() {
            actions.push((
                Char('b'),
                "B Roll back",
                Rollback {
                    active: active.into(),
                    epoch: generation,
                },
            ));
        }
    }
    if let Some(revision) = latest["candidate"]
        .as_str()
        .or_else(|| value["candidates"][0]["revision"].as_str())
    {
        actions.push((
            Char('i'),
            "I Inspect revision",
            Inspect {
                revision: revision.into(),
            },
        ));
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode;
    use serde_json::json;

    #[test]
    fn drafting_shows_progress_then_the_review_action() {
        let request = ImprovementCall::DraftStatus { id: 1 };
        let initial = ImprovementCall::Draft {
            description: "Use plain language".into(),
        };
        let running = json!({"id":1,"status":"running","review":"/improvements review-draft 1"});
        let text = draft_result(&initial, &running).unwrap_or_default();
        assert!(text.contains("Draft #1 · Drafting"));
        assert!(!text.contains("review-draft"));
        let actions = Actions::for_reply(&initial, &running);
        assert_eq!(actions.watched_draft, Some(1));
        assert!(actions.request(KeyCode::Enter).is_none());
        let ready =
            json!({"id":1,"status":"ready","revision":"candidate","diff":"+Use plain language"});
        assert!(
            draft_result(&request, &ready).is_some_and(|text| text.contains("+Use plain language"))
        );
        let actions = Actions::for_reply(&request, &ready);
        assert_eq!(actions.watched_draft, None);
        assert!(
            matches!(actions.request(KeyCode::Enter), Some(ImprovementCall::SealDraft { id: 1, revision }) if revision == "candidate")
        );
        let failed = json!({"id":1,"status":"failed","reason":"Provider unavailable"});
        assert!(draft_result(&request, &failed)
            .is_some_and(|text| text.contains("Provider unavailable")));
        assert_eq!(Actions::for_reply(&request, &failed).watched_draft, None);
    }

    #[test]
    fn review_keys_use_the_displayed_candidate_and_current_generation() {
        let draft = json!({"draft":{"id":7,"revision":"candidate","status":"ready"}});
        let actions = Actions::for_reply(&ImprovementCall::ReviewSuggestion { id: 2 }, &draft);
        assert!(matches!(actions.request(KeyCode::Enter),
            Some(ImprovementCall::SealDraft { id: 7, revision }) if revision == "candidate"));

        let mut automatic = draft;
        automatic["suggestion"] = json!({"id":2});
        automatic["trial"] = json!({"id":11,"candidate":"candidate","status":"completed"});
        let actions = Actions::for_reply(&ImprovementCall::ReviewSuggestion { id: 2 }, &automatic);
        assert!(matches!(
            actions.request(KeyCode::Enter),
            Some(ImprovementCall::ReviewTrial { id: 11 })
        ));

        let preview = json!({"plan":"reviewed-plan","configuration":{"candidate":"candidate"}});
        let actions = Actions::for_reply(
            &ImprovementCall::Preview {
                revision: "candidate".into(),
            },
            &preview,
        );
        assert!(matches!(actions.request(KeyCode::Enter),
            Some(ImprovementCall::Run { revision, plan }) if revision == "candidate" && plan == "reviewed-plan"));

        let mut review = json!({
            "active":"baseline","previous":"prior","epoch":6,
            "trials":[{"id":11,"candidate":"candidate","status":"completed",
                "results":{"eligible":true,"identity":{"generation":6,"baseline":"baseline"}}}]
        });
        let actions = Actions::for_reply(&ImprovementCall::List, &review);
        assert!(matches!(actions.request(KeyCode::Char('A')),
            Some(ImprovementCall::Promote { id: 11, revision }) if revision == "candidate"));
        assert!(matches!(actions.request(KeyCode::Char('b')),
            Some(ImprovementCall::Rollback { active, epoch: 6 }) if active == "baseline"));
        review["epoch"] = json!(7);
        let actions = Actions::for_reply(&ImprovementCall::List, &review);
        assert!(actions.request(KeyCode::Char('a')).is_none());
    }
}
