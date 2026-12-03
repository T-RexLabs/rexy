use harness_runtime::model::Message;
use rexy_server::task_rules::{Baseline, Predicate, Rule};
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
    baseline: Baseline,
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
            baseline: Some(draft.baseline),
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
        Predicate::CliMatches {
            argv,
            exit_code,
            stdout_patterns,
            ..
        } => {
            let command = argv.join(" ");
            let listed = stdout_patterns
                .iter()
                .map(|pattern| format!("/{pattern}/"))
                .collect::<Vec<_>>()
                .join(", ");
            let label = format!("Check {command} exits {exit_code} with stdout matching {listed}");
            if label.len() <= MAX_DESCRIPTION_BYTES {
                label
            } else {
                format!(
                    "Check {command} exits {exit_code} with stdout matching {} pattern(s)",
                    stdout_patterns.len()
                )
            }
        }
    };
    bounded(&label, MAX_DESCRIPTION_BYTES).into()
}

/// One example rule of each kind, in the order the schema lists them.
///
/// The last two examples compare stderr and match output patterns; they are
/// shown only with the bundled policy.
fn examples() -> [(Predicate, Baseline); 6] {
    let python = |args: &[&str]| {
        ["env", "PYTHONPATH=src", "python3"]
            .iter()
            .chain(args)
            .map(|arg| (*arg).to_owned())
            .collect::<Vec<_>>()
    };
    [
        (
            Predicate::FileText {
                path: "note.txt".into(),
                expected: "Approved\n".into(),
            },
            Baseline::Fails,
        ),
        (
            Predicate::FileContains {
                path: "README.md".into(),
                fragments: vec!["## Command line".into()],
            },
            Baseline::Fails,
        ),
        (
            Predicate::Cli {
                argv: vec!["/tmp/check".into(), "--echo".into()],
                directory: ".".into(),
                build: ["cc", "check.c", "-o", "/tmp/check"]
                    .map(String::from)
                    .to_vec(),
                exit_code: 0,
                stdout: "sample\n".into(),
                stderr: None,
                stdin: Some("sample\n".into()),
            },
            Baseline::Fails,
        ),
        (
            Predicate::CliStatus {
                argv: python(&["-m", "unittest"]),
                directory: ".".into(),
                build: Vec::new(),
                exit_code: 0,
                stdin: None,
            },
            Baseline::Passes,
        ),
        (
            Predicate::Cli {
                argv: python(&["-m", "greet", "missing.txt"]),
                directory: ".".into(),
                build: Vec::new(),
                exit_code: 2,
                stdout: String::new(),
                stderr: Some("greet: cannot read missing.txt\n".into()),
                stdin: None,
            },
            Baseline::Fails,
        ),
        (
            Predicate::CliMatches {
                argv: python(&["-m", "outline", "--blocks"]),
                directory: ".".into(),
                build: Vec::new(),
                exit_code: 0,
                stdout_patterns: vec![r"First\s*\n\s*Second".into()],
                stdin: Some("<p>First</p><p>Second</p>".into()),
            },
            Baseline::Fails,
        ),
    ]
}

pub(super) fn schema(bundled: bool) -> Value {
    let rule = |(predicate, baseline)| {
        let draft = RuleDraft {
            source_sequence: 1,
            predicate,
            baseline,
            _caption: None,
        };
        if bundled {
            json!(draft)
        } else {
            let mut rule = Rule::from(draft);
            rule.baseline = None;
            json!(rule)
        }
    };
    let examples: Vec<Value> = examples().into_iter().map(rule).collect();
    if !bundled {
        return json!({
            "version": 2,
            "max_rules": super::MAX_RULES,
            "examples": &examples[..4],
            "instructions": [
                "Use the fields in the relevant example for each rule. Only CLI build is optional.",
                "Use file_text only for a short file whose entire final contents you can state exactly. For a change inside a larger file, use file_contains with up to eight short exact fragments that must appear after the change.",
                "Use cli when the exact stdout is the requested behavior; it requires the exact stdout, including newlines. Use cli_status to require an exit status, for example that a test suite passes.",
                "CLI checks need a working sandbox. When work_state.host.command.available is false, use file rules.",
                "Give each rule a short condition description. Use the latest user message or a successful workspace read from this turn as the source."
            ]
        });
    }
    json!({
        "version": 4,
        "max_rules": super::MAX_RULES,
        "examples": examples,
        "instructions": [
            "Each rule is one observable example of the requested result: what a user would see after the change. Do not describe code, tests, or prose you plan to write.",
            "Prefer CLI rules: run the program as a user would, with an input from the request and a varied input of your own. Give input through stdin or files that already exist in the workspace; a rule must not depend on a file you plan to create. Build is optional; keep build products in /tmp.",
            "Use cli with the exact stdout only when the request determines the whole output, and add stderr when the request specifies an error message. When the request states a property of the output but leaves its formatting open, for example that items appear on separate lines, use cli_matches with regular expressions that must each match somewhere in stdout. Match only what the request requires: allow spacing, blank lines, and wording it leaves open, for example with \\s*.",
            "Use cli_status with baseline passes to keep the project's existing test suite passing. Use the exact command that already exited 0 with workspace.command in this workspace, including any environment it needs, for example env PYTHONPATH=src.",
            "Use file_contains only for text the user asked to appear in a file, such as a heading; each fragment must appear verbatim in the rule's source. Use file_text only for a short file whose entire contents the request determines.",
            "Set baseline on every rule. Use fails when the rule checks the requested change, which is missing now. Use passes for existing behavior that must keep working. Rexy runs every rule on the current workspace before accepting it and rejects a rule whose result differs from its baseline. At least one rule must use fails.",
            "CLI checks need a working sandbox. When work_state.host.command.available is false, use file rules. Run a CLI rule's program with workspace.command first so you know how it starts in this workspace; keep the user request as the rule's source_sequence.",
            "Use the latest user message, an earlier user message that explains the current request, or a successful workspace read from this turn as the source. Use the latest user request to decide which work is authorized."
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
