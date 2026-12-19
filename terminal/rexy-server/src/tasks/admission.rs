use harness_runtime::model::{task_profile::CoverageItem, Content, Message, Response};
use harness_store::Store;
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

/// Fills fields a proposal may leave out: a rule's source is the request that
/// authorized the task, and a CLI rule expects success. Neither default makes
/// a rule weaker than the one written out in full; it still has to pass its
/// baseline and the review.
pub(super) fn with_defaults(proposal: &Value, request: i64) -> Value {
    let mut proposal = proposal.clone();
    for rule in proposal.as_array_mut().into_iter().flatten() {
        let Some(rule) = rule.as_object_mut() else {
            continue;
        };
        rule.entry("source_sequence").or_insert(json!(request));
        let Some(predicate) = rule.get_mut("predicate").and_then(Value::as_object_mut) else {
            continue;
        };
        if matches!(
            predicate.get("kind").and_then(Value::as_str),
            Some("cli" | "cli_status" | "cli_matches")
        ) {
            predicate.entry("exit_code").or_insert(json!(0));
        }
    }
    proposal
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
            "limits": {
                "argv_arguments": super::MAX_RULE_ARG_COUNT,
                "argv_bytes": super::MAX_RULE_ARG_BYTES,
                "build_arguments": super::MAX_RULE_ARG_COUNT,
                "build_bytes": super::MAX_RULE_ARG_BYTES,
                "value_bytes": super::MAX_VALUE,
                "max_fragments_or_patterns": super::MAX_FRAGMENTS
            },
            "examples": &examples[..4],
            "instructions": [
                "Use the fields in the relevant example for each rule. Only CLI build is optional. Follow limits: argv and build each allow at most 32 arguments and 1600 total UTF-8 bytes.",
                "Use file_text only for a short file whose entire final contents you can state exactly. For a change inside a larger file, use file_contains with up to eight short exact fragments that must appear after the change.",
                "Use cli when the exact stdout is the requested behavior; it requires the exact stdout, including newlines. Use cli_status to require an exit status, for example that a test suite passes.",
                "CLI checks need the independent verification sandbox. When work_state.host.verification.available is false, report the limitation. Use file rules only for requested file contents.",
                "Give each rule a short condition description. Use the latest user message or a successful workspace read from this turn as the source."
            ]
        });
    }
    json!({
        "version": 5,
        "max_rules": super::MAX_RULES,
            "limits": {
                "argv_arguments": super::MAX_RULE_ARG_COUNT,
                "argv_bytes": super::MAX_RULE_ARG_BYTES,
                "build_arguments": super::MAX_RULE_ARG_COUNT,
                "build_bytes": super::MAX_RULE_ARG_BYTES,
                "value_bytes": super::MAX_VALUE,
                "max_fragments_or_patterns": super::MAX_FRAGMENTS
            },
        "coverage": {
            "required_for_profiles": ["new_application", "standards_implementation"],
            "max_requirements": MAX_REQUIREMENTS,
            "example": {"requirement_id":"r1","requirement":"Requested behavior family","reference_sequence":1,"reference":"User request","rule_indices":[0]},
            "requirement_identity": "Use a unique short requirement_id (ASCII letters, digits, underscores and hyphens, at most 48 bytes). Preserve IDs when descriptions change.",
            "source_read_excerpt": "For a saved workspace.read or web.fetch, include excerpt with exact source text."
        },
        "examples": examples,
        "instructions": [
            "Each rule is one observable example of the requested result: what a user would see after the change. Do not describe code, tests, or prose you plan to write. For a greenfield service, prove requested behavior with a bounded local client probe in the independent guest, not just a successful build, help output, or empty test suite. A build failure on the unchanged workspace can establish a failing baseline when the requested program does not yet exist.",
            "Respect limits for every rule, including at most 32 arguments and 1600 combined UTF-8 bytes for argv and build separately. Split long checks into bounded rules without dropping requirements.",
            "Prefer CLI rules: run the program as a user would, with an input from the request and a varied input of your own. Give input through stdin or files that already exist in the workspace; a rule must not depend on a file you plan to create. Build is optional; keep build products in /tmp.",
            "Choose the CLI rule kind by asking whether the request determines every character of the output. Use cli with the exact stdout only when it does, for example a count, a value the request gives, or output the request quotes; add stderr when the request specifies an error message. Otherwise use cli_matches: the request states a property, such as items on separate lines, an order, or a value that must appear, and leaves spacing, punctuation, blank lines, or wording open. Give one to eight non-empty valid regular expressions that must each match somewhere in stdout and allow what the request leaves open, for example \\s* between items. Do not guess formatting the program has not printed yet.",
            "Use cli_status with baseline passes to keep the project's existing test suite passing. Use the exact command that already exited 0 with workspace.command in the verification environment (verification=true), including any environment it needs, for example env PYTHONPATH=src.",
            "Use file_contains only for text the user asked to appear in a file, such as a heading; each fragment must appear verbatim in the rule's source. Use file_text only for a short file whose entire contents the request determines.",
            "Set baseline on every rule. Use fails when the rule checks the requested change, which is missing now. Use passes for behavior that already works and must keep working, including behavior the request says to keep unchanged, such as a default. Rexy runs every rule on the current workspace before accepting it and rejects a rule whose result differs from its baseline. At least one rule must use fails.",
            "CLI checks need the independent verification sandbox. When work_state.host.verification.available is false, report the limitation. Use file rules only for requested file contents. Run a CLI rule's program with workspace.command, verification=true and preview=false first, so you know whether it is available in the independent verification environment; keep the user request as the rule's source_sequence.",
            "Use the latest user message, an earlier user message that explains the current request, or a successful workspace read from this turn as the source. Use the latest user request to decide which work is authorized. If it confirms an earlier assistant scope, cite that user confirmation and use the approved scope; never cite an assistant reply as an authority source."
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

/// Select explicit relative paths from the current user message only. Never
/// expand a basename, glob or directory into a list of workspace files.
pub(super) fn named_paths(request: &str) -> Vec<&str> {
    let mut names = Vec::new();
    for word in request.split_whitespace() {
        let word = word.trim_end_matches(['.', ',', ':', ';', '!', '?', ')', ']']);
        let word = word.trim_start_matches(['(', '[']);
        let path = word.trim_matches(['`', '"', '\'']);
        let path = path.strip_prefix("./").unwrap_or(path);
        if path.contains(['.', '/']) && crate::workspace::valid_path(path) && !names.contains(&path)
        {
            names.push(path);
            if names.len() == super::MAX_RULES {
                break;
            }
        }
    }
    names
}

/// Provides the reviewer with the ordered dialogue that explains a request.
/// Assistant replies are context, not eligible sources for any rule.
pub(super) fn conversation(
    sequence: i64,
    messages: &[Message],
    sources: &Map<String, Value>,
) -> Vec<Value> {
    let mut turns: Vec<_> = messages
        .iter()
        .rev()
        .filter(|message| !message.truncated && (1..sequence).contains(&message.sequence))
        .filter_map(|message| match message.kind.as_str() {
            "message" if sources.contains_key(&message.sequence.to_string()) => {
                Some(user_turn(message.sequence))
            }
            "model_output" => assistant_turn(message),
            _ => None,
        })
        .take(MAX_PRIOR_MESSAGES)
        .collect();
    turns.reverse();
    turns.push(user_turn(sequence));
    turns
}

fn user_turn(sequence: i64) -> Value {
    json!({"role": "user", "source_sequence": sequence})
}

fn assistant_turn(message: &Message) -> Option<Value> {
    let response: Response = serde_json::from_str(&message.text).ok()?;
    let (Content::Reply { text } | Content::Waiting { text, .. }) = response.content else {
        return None;
    };
    let excerpt = bounded(&text, MAX_PRIOR_BYTES);
    Some(json!({
        "role": "assistant",
        "sequence": message.sequence,
        "text": excerpt,
        "truncated": excerpt.len() < text.len(),
    }))
}

fn bounded(text: &str, bytes: usize) -> &str {
    let mut end = text.len().min(bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

const MAX_REQUIREMENTS: usize = 24;
const MAX_EXCERPT: usize = 512;

/// Verifies the shape of a coverage matrix, not the semantic adequacy of a check.
pub(super) fn validate_coverage(
    items: &[CoverageItem],
    rules: usize,
) -> Result<(), super::Rejection> {
    let reject = |detail: &str| super::Rejection {
        class: super::RejectionClass::Qualification,
        code: "task_review_insufficient_coverage",
        detail: Some(detail.into()),
    };
    if items.is_empty() || items.len() > MAX_REQUIREMENTS {
        return Err(reject("Broad tasks need a coverage array with one to 24 material requirement families before rule qualification."));
    }
    let mut names = std::collections::HashSet::new();
    let mut identities = std::collections::HashSet::new();
    let mut covered = std::collections::HashSet::new();
    for item in items {
        if item.requirement_id.as_ref().is_some_and(|id| {
            id.is_empty()
                || id.len() > 48
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                || !identities.insert(id)
        }) || item.requirement.trim().is_empty()
            || item.requirement.len() > MAX_DESCRIPTION_BYTES
            || item.requirement.chars().any(char::is_control)
            || !names.insert(item.requirement.trim())
            || item.reference.trim().is_empty()
            || item.reference.len() > MAX_DESCRIPTION_BYTES
            || item.reference.chars().any(char::is_control)
            || item.reference_sequence <= 0
            || item
                .excerpt
                .as_ref()
                .is_some_and(|excerpt| excerpt.is_empty() || excerpt.len() > MAX_EXCERPT)
            || item.rule_indices.is_empty()
            || item.rule_indices.len() > rules
            || item
                .rule_indices
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != item.rule_indices.len()
            || item.rule_indices.iter().any(|index| *index >= rules)
        {
            return Err(reject("Each distinct requirement needs a saved source reference and at least one valid zero-based rule position. Keep labels and exact excerpts bounded. Supplied requirement IDs must be unique, at most 48 ASCII letters, digits, underscores or hyphens."));
        }
        covered.extend(item.rule_indices.iter().copied());
    }
    if covered.len() != rules {
        return Err(reject(
            "Map every proposed rule to at least one material requirement family.",
        ));
    }
    Ok(())
}

/// Obtains reference metadata from actual saved reads; it never makes a web page a rule authority.
pub(super) fn coverage_references(
    store: &Store,
    session: &str,
    source: i64,
    items: &[CoverageItem],
    sources: &Map<String, Value>,
) -> Result<Vec<Value>, super::Rejection> {
    let mut references = Vec::new();
    for item in items {
        let sequence = item.reference_sequence;
        if sequence <= source {
            if let Some(value) = sources.get(&sequence.to_string()) {
                let text = value.as_str().or_else(|| value["excerpt"].as_str());
                if item
                    .excerpt
                    .as_ref()
                    .is_some_and(|excerpt| !text.is_some_and(|text| text.contains(excerpt)))
                {
                    return Err("task_coverage_source_unavailable".into());
                }
                continue;
            }
        }
        let page = store
            .tool_result_page(session, "session.tool_result", sequence, 0, 65_536)
            .map_err(|_| "task_coverage_source_unavailable")?
            .filter(|page| {
                page.state == "succeeded"
                    && matches!(page.tool.as_str(), "web.fetch" | "workspace.read")
            })
            .ok_or("task_coverage_source_unavailable")?;
        let value: Value =
            serde_json::from_slice(&page.bytes).map_err(|_| "task_coverage_source_unavailable")?;
        let text = value["text"]
            .as_str()
            .ok_or("task_coverage_source_unavailable")?;
        if !item
            .excerpt
            .as_ref()
            .is_some_and(|excerpt| text.contains(excerpt))
        {
            return Err(super::Rejection {
                class: super::RejectionClass::Qualification,
                code: "task_coverage_source_unavailable",
                detail: Some("For non-user references, cite an exact short excerpt from the successful saved web.fetch or workspace.read result. The reference is not an authority source.".into()),
            });
        }
        if references
            .iter()
            .any(|reference: &Value| reference["sequence"] == sequence)
        {
            continue;
        }
        references.push(json!({
            "sequence": sequence,
            "tool": page.tool,
            "header": bounded(text, 512),
            "truncated": value["truncated"] == true || !value["next"].is_null() || usize::try_from(page.size).is_ok_and(|size| size > page.bytes.len()),
        }));
    }
    Ok(references)
}

/// One independent reviewer's explanation of how a prior family maps to the revision.
/// Empty targets mean the reviewer determined that the old family is redundant or outside scope.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reconciliation {
    prior_index: usize,
    current_indices: Vec<usize>,
    reason: String,
}

/// Checks the complete reconciliation of the immutable prior and current proposal arrays.
/// The reviewer, not this structural check, judges whether a semantic change is justified.
pub(super) fn validate_reconciliation(
    prior: &[CoverageItem],
    current: &[CoverageItem],
    reconciliation: &[Reconciliation],
) -> Result<(), super::Rejection> {
    let reject = || {
        super::Rejection {
        class: super::RejectionClass::Qualification,
        code: "task_review_insufficient_coverage",
        detail: Some("The independent review did not reconcile every prior requirement with the revised coverage. Explain each retained, split, merged or removed family before accepting the task.".into()),
    }
    };
    if reconciliation.len() != prior.len() {
        return Err(reject());
    }
    let mut covered = std::collections::HashSet::new();
    for entry in reconciliation {
        let Some(previous) = prior.get(entry.prior_index) else {
            return Err(reject());
        };
        if !covered.insert(entry.prior_index)
            || entry.reason.trim().is_empty()
            || entry.reason.len() > 480
            || entry.reason.chars().any(char::is_control)
            || entry
                .current_indices
                .iter()
                .any(|index| *index >= current.len())
            || entry
                .current_indices
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != entry.current_indices.len()
        {
            return Err(reject());
        }
        // An existing stable ID cannot silently be assigned to another lineage.
        if let Some(id) = &previous.requirement_id {
            if let Some(index) = current
                .iter()
                .position(|item| item.requirement_id.as_ref() == Some(id))
            {
                if !entry.current_indices.contains(&index) {
                    return Err(reject());
                }
            }
        }
    }
    Ok(())
}

/// The reviewer may refine rules, but it must retain all proposed requirement identities.
pub(super) fn reviewed_coverage(
    proposed: &[CoverageItem],
    reviewed: &[CoverageItem],
    rules: usize,
) -> Result<(), super::Rejection> {
    validate_coverage(reviewed, rules)?;
    let same = |item: &CoverageItem, other: &CoverageItem| {
        item.requirement_id == other.requirement_id
            && item.requirement == other.requirement
            && item.reference_sequence == other.reference_sequence
            && item.reference == other.reference
            && item.excerpt == other.excerpt
    };
    if proposed.len() != reviewed.len()
        || proposed
            .iter()
            .any(|item| !reviewed.iter().any(|other| same(item, other)))
    {
        return Err(super::Rejection {
            class: super::RejectionClass::Qualification,
            code: "task_review_insufficient_coverage",
            detail: Some("The reviewer changed or omitted a requirement family. Reconcile the full scope and propose mapped checks; partial coverage cannot be accepted.".into()),
        });
    }
    Ok(())
}

pub(super) fn valid_legacy_description(rule: &Rule) -> bool {
    !rule.condition.trim().is_empty() && rule.condition.len() <= MAX_DESCRIPTION_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_paths_are_bounded_and_do_not_expand_scope() {
        assert_eq!(
            named_paths("Use `./data/input.csv`, data/input.csv and (a.txt). Skip ../b.txt /c.txt https://example.org and prose."),
            ["data/input.csv", "a.txt"]
        );
        assert_eq!(
            named_paths("a.b b.c c.d d.e e.f f.g g.h h.i i.j").len(),
            super::super::MAX_RULES
        );
    }

    fn coverage_item(name: &str, rule: usize) -> CoverageItem {
        CoverageItem {
            requirement_id: None,
            requirement: name.into(),
            reference_sequence: 2,
            reference: "User request".into(),
            excerpt: None,
            rule_indices: vec![rule],
        }
    }

    #[test]
    fn broad_scope_requires_valid_mapping_and_cannot_drop_a_requirement() {
        let proposed = [
            coverage_item("Read records", 0),
            coverage_item("Write records", 1),
        ];
        assert!(validate_coverage(&proposed, 2).is_ok());
        assert!(validate_coverage(&[], 2).is_err());
        assert!(validate_coverage(&proposed, 3).is_err());
        assert!(validate_coverage(&[coverage_item("Read records", 2)], 2).is_err());
        assert!(reviewed_coverage(&proposed, &[coverage_item("Read records", 0)], 1).is_err());
        let reviewed = [
            CoverageItem {
                rule_indices: vec![0, 2],
                ..proposed[0].clone()
            },
            proposed[1].clone(),
        ];
        assert!(reviewed_coverage(&proposed, &reviewed, 3).is_ok());
    }

    #[test]
    fn live_irc_revision_reconciles_renamed_families_without_name_equality() {
        let prior = [
            "TCP service, client registration, welcome numerics and connection liveness",
            "Nickname uniqueness and protocol error responses",
            "Multi-client channel membership, names, topics and departure",
            "Private and channel message routing",
            "Go executable using the standard library, managed with mise",
        ]
        .map(|name| coverage_item(name, 0));
        let current = [
            "Mise-managed Go toolchain and build, run and test tasks; standard-library-only dependency graph",
            "TCP service, registration, welcome numerics and connection liveness",
            "Registration state restrictions, duplicate and invalid nicknames, nickname changes, QUIT, unexpected disconnects and nickname reuse",
            "Channel creation, joining, membership, NAMES, topic setting and retrieval, departure and empty-channel cleanup",
            "Private and channel message routing with case-insensitive identifiers",
            "Channel modes, user modes, invitations, operator privileges, kicking and access controls",
            "Core IRC discovery and information commands including WHO, WHOIS, LIST and MOTD",
            "Protocol parsing including fragmented and combined CRLF lines, mixed-case commands and trailing parameters; command validation and numeric error replies",
        ].map(|name| coverage_item(name, 0));

        // The old equality guard would reject every original family.
        assert!(prior
            .iter()
            .all(|old| current.iter().all(|new| new.requirement != old.requirement)));
        let mapping = [vec![1], vec![2, 7], vec![3], vec![4], vec![0]];
        let reconciliation: Vec<_> = mapping
            .into_iter()
            .enumerate()
            .map(|(prior_index, current_indices)| Reconciliation {
                prior_index,
                current_indices,
                reason: "Expanded behavior family with equivalent scope.".into(),
            })
            .collect();
        assert!(validate_reconciliation(&prior, &current, &reconciliation).is_ok());
        assert!(validate_reconciliation(&prior, &current, &reconciliation[..4]).is_err());
    }

    #[test]
    fn stable_id_is_not_a_description_or_a_verdict() {
        let mut old = coverage_item("Read records", 0);
        old.requirement_id = Some("read".into());
        let mut renamed = coverage_item("Retrieve records by identifier", 0);
        renamed.requirement_id = old.requirement_id.clone();
        let other = coverage_item("Write records", 1);
        let prior = [old];
        let current = [renamed, other];
        let mut entry = Reconciliation {
            prior_index: 0,
            current_indices: vec![0],
            reason: "Same read requirement with a clearer description.".into(),
        };
        assert!(validate_coverage(&current, 2).is_ok());
        assert!(validate_reconciliation(&prior, &current, &[entry.clone()]).is_ok());
        entry.current_indices = vec![1];
        assert!(validate_reconciliation(&prior, &current, &[entry.clone()]).is_err());
        entry.current_indices = vec![2];
        assert!(validate_reconciliation(&prior, &current, &[entry.clone()]).is_err());
        entry.current_indices = vec![0, 0];
        assert!(validate_reconciliation(&prior, &current, &[entry.clone()]).is_err());
        let mut duplicate = current[1].clone();
        duplicate.requirement_id = Some("read".into());
        assert!(validate_coverage(&[current[0].clone(), duplicate], 2).is_err());
        // A stable ID alone is insufficient: the reviewer must actually reconcile the prior draft.
        assert!(validate_reconciliation(&prior, &current, &[]).is_err());
    }

    #[test]
    fn reconciliation_allows_a_reviewed_merge_and_justified_removal() {
        let prior = [
            coverage_item("Read records", 0),
            coverage_item("List records", 1),
            coverage_item("An out-of-scope export", 2),
        ];
        let current = [coverage_item("Read and list records", 0)];
        let mut entries = [
            Reconciliation {
                prior_index: 0,
                current_indices: vec![0],
                reason: "Merged with listing.".into(),
            },
            Reconciliation {
                prior_index: 1,
                current_indices: vec![0],
                reason: "Merged with reading.".into(),
            },
            Reconciliation {
                prior_index: 2,
                current_indices: vec![],
                reason: "Export was never authorized.".into(),
            },
        ];
        assert!(validate_reconciliation(&prior, &current, &entries).is_ok());
        entries[2].reason.clear();
        assert!(validate_reconciliation(&prior, &current, &entries).is_err());
    }

    fn message(sequence: i64, kind: &str, text: String) -> Message {
        Message {
            sequence,
            kind: kind.into(),
            goal_id: None,
            text,
            truncated: false,
            action_id: None,
            action_state: None,
        }
    }

    fn reply(sequence: i64, text: &str) -> Message {
        message(
            sequence,
            "model_output",
            json!({
                "schema": 1, "request_id": "fixture", "model": "fixture",
                "content": {"finish": "reply", "text": text},
                "usage": {"input_tokens": 1, "output_tokens": 1}
            })
            .to_string(),
        )
    }

    #[test]
    fn reviewer_sees_confirmed_scope_without_granting_authority_to_assistant_text() {
        let messages = [
            message(2, "message", "Build a local service".into()),
            reply(3, "Should we include a local client test and a build?"),
            message(4, "tool_result", "not conversation".into()),
            message(5, "message", "Yes, build it".into()),
            reply(6, "Unconfirmed future scope"),
        ];
        let sources = sources(5, b"Yes, build it", &messages);
        assert_eq!(
            sources,
            json!({"2": "Build a local service", "5": "Yes, build it"})
                .as_object()
                .cloned()
                .unwrap_or_default()
        );
        assert_eq!(
            conversation(5, &messages, &sources),
            vec![
                json!({"role":"user","source_sequence":2}),
                json!({"role":"assistant","sequence":3,"text":"Should we include a local client test and a build?","truncated":false}),
                json!({"role":"user","source_sequence":5}),
            ]
        );
    }

    #[test]
    fn reviewer_context_is_bounded_and_skips_truncated_or_nonreply_messages() {
        let mut truncated = reply(1, "Do not expose this incomplete reply");
        truncated.truncated = true;
        let text = "é".repeat(MAX_PRIOR_BYTES);
        let messages = [
            truncated,
            message(2, "model_output", "invalid response".into()),
            reply(3, &text),
        ];
        let sources = sources(4, b"Continue", &messages);
        let context = conversation(4, &messages, &sources);
        assert_eq!(context.len(), 2);
        assert_eq!(context[0]["truncated"], true);
        assert_eq!(
            context[0]["text"].as_str().map(str::len),
            Some(MAX_PRIOR_BYTES)
        );
        assert!(!sources.contains_key("3"));
    }

    #[test]
    fn a_proposal_without_a_rule_source_or_exit_code_gets_the_request_and_success() {
        let proposal = json!([
            {"baseline":"fails","predicate":{"kind":"cli_matches","argv":["./outline"],"directory":".","stdout_patterns":["a\\s*\\nb"]}},
            {"baseline":"passes","source_sequence":7,"predicate":{"kind":"cli_status","argv":["./test"],"directory":".","exit_code":3}},
            {"baseline":"fails","predicate":{"kind":"file_contains","path":"README.md","fragments":["x"]}}
        ]);
        let filled = with_defaults(&proposal, 2);
        assert_eq!(filled[0]["source_sequence"], 2);
        assert_eq!(filled[0]["predicate"]["exit_code"], 0);
        assert_eq!(filled[1]["source_sequence"], 7);
        assert_eq!(filled[1]["predicate"]["exit_code"], 3);
        assert!(filled[2]["predicate"].get("exit_code").is_none());
        let rules: Vec<RuleDraft> = serde_json::from_value(filled).unwrap_or_default();
        assert_eq!(rules.len(), 3);
        assert!(serde_json::from_value::<Vec<RuleDraft>>(proposal).is_err());
    }
}
