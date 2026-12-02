use harness_runtime::model::Message;
use rexy_server::task_rules::{Predicate, Rule};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

const MAX_DESCRIPTION_BYTES: usize = 256;
const MAX_PRIOR_MESSAGES: usize = 8;
const MAX_PRIOR_BYTES: usize = 1600;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RuleDraft {
    source_sequence: i64,
    predicate: Predicate,
    // Older model outputs include a caption. It has no role in admitting a check.
    #[serde(default, rename = "condition", skip_serializing)]
    _caption: Option<serde::de::IgnoredAny>,
}

impl From<RuleDraft> for Rule {
    fn from(draft: RuleDraft) -> Self {
        Self {
            condition: caption(&draft.predicate),
            source_sequence: draft.source_sequence,
            predicate: draft.predicate,
        }
    }
}

/// Describes a rule for the model and the operator.
///
/// Bundled fragments come from the rule's source, so listing them reveals
/// nothing private and lets a repair see what is missing.
pub(super) fn caption(predicate: &Predicate) -> String {
    let label = match predicate {
        Predicate::FileText { path, .. } => format!("Check contents of {path}"),
        Predicate::Cli { argv, .. } => {
            format!("Check exit status and output of {}", argv.join(" "))
        }
        Predicate::FileContains { path, fragments } => {
            let listed = fragments
                .iter()
                .map(|fragment| format!("{fragment:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            let label = format!("Check {path} contains {listed}");
            if label.len() <= MAX_DESCRIPTION_BYTES {
                label
            } else {
                format!(
                    "Check {path} contains {} required fragment(s)",
                    fragments.len()
                )
            }
        }
        Predicate::CliStatus {
            argv, exit_code, ..
        } => format!("Check {} exits with status {exit_code}", argv.join(" ")),
    };
    bounded(&label, MAX_DESCRIPTION_BYTES).into()
}

pub(super) fn schema(bundled: bool) -> Value {
    let rule = |predicate| {
        let draft = RuleDraft {
            source_sequence: 1,
            predicate,
            _caption: None,
        };
        if bundled {
            json!(draft)
        } else {
            json!(Rule::from(draft))
        }
    };
    let file = rule(Predicate::FileText {
        path: "note.txt".into(),
        expected: "Approved\n".into(),
    });
    let cli = rule(Predicate::Cli {
        argv: vec!["/tmp/check".into(), "sample".into()],
        directory: ".".into(),
        build: vec![
            "cc".into(),
            "check.c".into(),
            "-o".into(),
            "/tmp/check".into(),
        ],
        exit_code: 0,
        stdout: "sample\n".into(),
    });
    let contains = rule(Predicate::FileContains {
        path: "src/paging.rs".into(),
        fragments: vec!["total.div_ceil(per_page)".into()],
    });
    let status = rule(Predicate::CliStatus {
        argv: vec!["python3".into(), "-m".into(), "unittest".into()],
        directory: ".".into(),
        build: Vec::new(),
        exit_code: 0,
    });
    let rule_source = if bundled {
        "Use the latest user message, an earlier user message that explains the current request, or a successful workspace read from this turn as the source. Use the latest user request to decide which work is authorized."
    } else {
        "Give each rule a short condition description. Use the latest user message or a successful workspace read from this turn as the source."
    };
    json!({
        "version": 2,
        "max_rules": super::MAX_RULES,
        "examples": [file, contains, cli, status],
        "instructions": [
            "Use the fields in the relevant example for each rule. Only CLI build is optional.",
            "Use file_text only for a short file whose entire final contents you can state exactly. For a change inside a larger file, use file_contains with up to eight short exact fragments that must appear after the change.",
            "Each fragment must appear verbatim in the rule's source, such as an option name, a signature, or wording from the user's message. Do not predict code, test names, or prose you have not written; check new behavior by running the project's tests with cli_status.",
            "Use cli when the exact stdout is the requested behavior; it requires the exact stdout, including newlines. Use cli_status to require an exit status, for example that a test suite passes. Its output is not compared, so it suits checks with variable output.",
            "CLI checks need a working sandbox. When work_state.host.command.available is false, use file rules. A CLI rule must use a command that already started in this workspace's sandbox; run it with workspace.command first if you have not. That run only confirms the command exists: keep the user request as the rule's source_sequence.",
            rule_source
        ]
    })
}

pub(super) fn sources(sequence: i64, request: &[u8], messages: &[Message]) -> Map<String, Value> {
    let mut sources = Map::new();
    for message in messages
        .iter()
        .rev()
        .filter(|message| {
            message.kind == "message"
                && !message.truncated
                && (1..sequence).contains(&message.sequence)
        })
        .take(MAX_PRIOR_MESSAGES)
    {
        let excerpt = bounded(&message.text, MAX_PRIOR_BYTES);
        let value = if excerpt.len() == message.text.len() {
            json!(excerpt)
        } else {
            json!({"excerpt": excerpt, "truncated": true})
        };
        sources.insert(message.sequence.to_string(), value);
    }
    sources.insert(
        sequence.to_string(),
        json!(String::from_utf8_lossy(request)),
    );
    sources
}

fn bounded(text: &str, bytes: usize) -> &str {
    let mut end = text.len().min(bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(super) fn valid_legacy_description(rule: &Rule) -> bool {
    !rule.condition.trim().is_empty() && rule.condition.len() <= MAX_DESCRIPTION_BYTES
}
