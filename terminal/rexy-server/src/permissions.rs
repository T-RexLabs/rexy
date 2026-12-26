//! Decides whether a command runs on the host, asks the operator, or is refused.
//!
//! The order follows the "Host commands and command permissions" decision:
//! a command Rexy cannot analyze asks; deny rules win over ask rules, which win
//! over allow rules; fixed risk checks ask even when a rule allows the command;
//! read-only commands need no rule; unresolved commands may be independently reviewed.

pub mod git;
pub mod risk;
pub mod rules;
pub mod scan;
mod shell;

use risk::Place;
use rules::Rules;
use scan::{file_name, Scan, Simple};
use std::fmt;

/// What happens to a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Run on the host under confinement.
    Allow,
    /// Wait for the operator's approval.
    Ask,
    /// Refuse without asking.
    Deny,
}

impl fmt::Display for Decision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        })
    }
}

/// A decision with the reason the operator sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// What happens to the command.
    pub decision: Decision,
    /// Why, in a sentence fragment such as "git push changes a remote".
    pub reason: String,
    /// Allow rules that would let commands like this one run without asking.
    pub suggestions: Vec<String>,
    /// True only for unclassified commands, never for a fixed risk or operator ask.
    pub review_eligible: bool,
    /// Profile-only execution cannot receive a reusable grant.
    pub confined_only: bool,
    /// Only Trusted may run this inspected shell command under confinement.
    pub trusted_only: bool,
}

impl Verdict {
    fn new(decision: Decision, reason: impl Into<String>) -> Self {
        Self {
            decision,
            reason: reason.into(),
            suggestions: Vec::new(),
            review_eligible: false,
            confined_only: false,
            trusted_only: false,
        }
    }
}

/// The most rules one approval offers to save.
const MAX_SUGGESTIONS: usize = 5;

/// Decides what happens to `argv` run from `place` under `rules`.
#[must_use]
pub fn check(argv: &[String], rules: &Rules, place: Place<'_>) -> Verdict {
    let mut substitution = false;
    let mut shell_reason = None;
    let mut commands = match scan::scan(argv) {
        Scan::Opaque(construct) => {
            let reason = format!("Rexy cannot analyze {construct}");
            if let Some(inner) =
                scan::printed_read(argv).filter(|_| rules.deny.is_empty() && rules.ask.is_empty())
            {
                substitution = true;
                vec![vec![inner]]
            } else if let Some(parts) = shell::inspect(argv, construct) {
                shell_reason = Some(format!("The script uses {construct}"));
                vec![parts]
            } else {
                return Verdict::new(Decision::Ask, reason);
            }
        }
        Scan::Pipelines(pipelines) => pipelines,
    };
    if commands.is_empty() {
        return Verdict::new(Decision::Ask, "the command is empty");
    }
    let mut wrappers = Vec::new();
    for simple in commands.iter_mut().flatten() {
        if let Some(target) = shell::format_target(&simple.argv) {
            shell_reason = Some("xargs supplies file names at run time".to_owned());
            wrappers.push(simple.clone());
            simple.argv = target.to_vec();
        }
    }
    if shell_reason.is_some() {
        wrappers.push(Simple {
            argv: argv.to_vec(),
            redirects: Vec::new(),
        });
    }
    // Keep the wrapper itself for operator rules, and include the forwarded
    // command when its boundary is explicit.
    let expansion = expand_mise(&mut commands);
    let simples: Vec<&Simple> = commands.iter().flatten().chain(&wrappers).collect();
    if let Some((simple, rule)) = first(&simples, |simple| rules.denied(simple)) {
        return Verdict::new(
            Decision::Deny,
            format!("{} matches deny rule \"{rule}\"", show(simple)),
        );
    }
    if simples.iter().any(|simple| risk::protected_file(simple)) {
        return Verdict::new(
            Decision::Deny,
            "The command names a protected file or directory",
        );
    }
    if let Some((simple, rule)) = first(&simples, |simple| rules.asked(simple)) {
        return Verdict::new(
            Decision::Ask,
            format!("{} matches ask rule \"{rule}\"", show(simple)),
        );
    }
    if let Err(reason) = expansion {
        return Verdict::new(Decision::Ask, reason);
    }
    if let Some(reason) = concern(&commands, place) {
        return Verdict::new(Decision::Ask, reason);
    }
    if git::write(argv).is_some_and(|access| access != git::Write::Local) {
        return Verdict::new(Decision::Ask, "This Git operation needs operator approval");
    }
    if let Some(reason) = shell_reason {
        if let Some(risk) = commands.iter().flatten().find_map(shell::additional_risk) {
            return Verdict::new(Decision::Ask, format!("{reason}. {risk}"));
        }
        let mut verdict = Verdict::new(Decision::Ask, reason);
        // Computed arguments cannot be proved to miss a configured pattern.
        verdict.trusted_only = rules.ask.is_empty() && rules.deny.is_empty();
        return verdict;
    }
    let confined = if substitution {
        Some("A command substitution supplies the displayed value".to_owned())
    } else {
        simples.iter().find_map(|simple| risk::profile_only(simple))
    };
    if let Some(reason) = confined {
        let mut verdict = Verdict::new(Decision::Ask, reason);
        verdict.confined_only = true;
        return verdict;
    }
    ordinary_commands(simples, rules)
}

/// Only ordinary commands can receive reusable permission suggestions.
fn ordinary_commands(simples: Vec<&Simple>, rules: &Rules) -> Verdict {
    let unruled: Vec<&Simple> = simples
        .into_iter()
        .filter(|simple| rules.allowed(simple).is_none() && !risk::read_only(simple))
        .collect();
    let Some(first) = unruled.first() else {
        return Verdict::new(
            Decision::Allow,
            "allow rules or read-only commands cover every part",
        );
    };
    let mut suggestions: Vec<String> = Vec::new();
    for rule in unruled.iter().filter_map(|simple| suggest(&simple.argv)) {
        if !suggestions.contains(&rule) && suggestions.len() < MAX_SUGGESTIONS {
            suggestions.push(rule);
        }
    }
    Verdict {
        decision: Decision::Ask,
        reason: format!("no allow rule covers {}", show(first)),
        suggestions,
        review_eligible: true,
        confined_only: false,
        trusted_only: false,
    }
}

/// Adds explicitly forwarded mise commands for the same permission checks.
/// A task runner with an ambiguous forwarding boundary remains human-reviewed.
fn expand_mise(commands: &mut Vec<Vec<Simple>>) -> Result<(), &'static str> {
    let mut start = 0;
    for _ in 0..4 {
        let end = commands.len();
        let mut nested = Vec::new();
        for simple in commands[start..end].iter().flatten() {
            if simple
                .argv
                .first()
                .is_none_or(|program| file_name(program) != "mise")
            {
                continue;
            }
            let Some(subcommand) = simple.argv.get(1) else {
                continue;
            };
            if !matches!(subcommand.as_str(), "exec" | "x") {
                continue;
            }
            let (_, argv) = simple.argv.split_at(2);
            let Some(index) = argv.iter().position(|word| word == "--") else {
                return Err("Rexy cannot distinguish the forwarded mise command");
            };
            let Scan::Pipelines(pipelines) = scan::scan(&argv[index + 1..]) else {
                return Err("Rexy cannot analyze the forwarded mise command");
            };
            if pipelines.is_empty() {
                return Err("The forwarded mise command is empty");
            }
            nested.extend(pipelines);
        }
        if nested.is_empty() {
            return Ok(());
        }
        start = end;
        commands.extend(nested);
    }
    Err("Rexy cannot analyze more nested mise commands")
}

fn first<'a, T>(
    simples: &[&'a Simple],
    matching: impl Fn(&'a Simple) -> Option<T>,
) -> Option<(&'a Simple, T)> {
    simples
        .iter()
        .find_map(|simple| matching(simple).map(|found| (*simple, found)))
}

/// The first fixed risk in any part, including a download piped into a shell.
fn concern(pipelines: &[Vec<Simple>], place: Place<'_>) -> Option<String> {
    let mut moved = false;
    for pipeline in pipelines {
        let mut downloading = false;
        for simple in pipeline {
            let name = simple.argv.first().map_or("", |program| file_name(program));
            if downloading && is_interpreter(name) {
                return Some(format!("a download is piped into {name}"));
            }
            downloading |= name == "curl" || name == "wget";
            if let Some(reason) = risk::concern(simple, place, moved) {
                return Some(reason);
            }
            moved |= matches!(name, "cd" | "pushd" | "popd");
        }
    }
    None
}

fn is_interpreter(name: &str) -> bool {
    matches!(
        name,
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" | "node" | "ruby" | "perl" | "php"
    ) || name.starts_with("python")
}

/// Programs whose arguments decide what runs, so a prefix rule would allow anything.
const NO_PREFIX: [&str; 22] = [
    "sh", "bash", "zsh", "dash", "ksh", "fish", "pwsh", "env", "sudo", "su", "doas", "xargs",
    "eval", "exec", "source", ".", "node", "ruby", "perl", "php", "deno", "bun",
];
/// Programs whose first argument names a subcommand worth keeping in a rule.
const SUBCOMMANDS: [&str; 21] = [
    "git", "cargo", "npm", "pnpm", "yarn", "bun", "go", "docker", "kubectl", "gh", "uv", "pip",
    "poetry", "dotnet", "mvn", "gradle", "make", "just", "rustup", "brew", "mise",
];

/// A bare program name suitable for requesting a tool's own configuration.
/// Shells, interpreters, privilege changes and wrappers cannot request it.
#[must_use]
pub fn direct_program(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        && !NO_PREFIX.contains(&name)
        && !name.starts_with("python")
        && !matches!(
            name,
            "run0" | "pkexec" | "timeout" | "nice" | "nohup" | "parallel" | "watch" | "osascript"
        )
}

/// The prefix rule an "always allow" choice saves for this command.
#[must_use]
pub fn suggest(argv: &[String]) -> Option<String> {
    let (program, arguments) = argv.split_first()?;
    if program.contains(['/', '$', '*', '?', '~'])
        || NO_PREFIX.contains(&program.as_str())
        || program.starts_with("python")
    {
        return None;
    }
    if !SUBCOMMANDS.contains(&program.as_str()) {
        return Some(format!("{program} *"));
    }
    let subcommand = arguments.first()?;
    // A task runner can execute an arbitrary command. Do not save broad permission
    // for a wrapper from approval of one invocation.
    if program == "mise" && matches!(subcommand.as_str(), "exec" | "run" | "x" | "r") {
        return None;
    }
    if subcommand.starts_with('-') || subcommand.contains(['*', '$']) {
        return None;
    }
    Some(format!("{program} {subcommand} *"))
}

/// A command as the operator would type it, for reasons.
fn show(simple: &Simple) -> String {
    const LIMIT: usize = 80;
    let text = simple.argv.join(" ");
    if text.chars().count() <= LIMIT {
        return text;
    }
    let mut shortened: String = text.chars().take(LIMIT).collect();
    shortened.push('…');
    shortened
}

#[cfg(test)]
mod tests {
    use super::*;
    use rules::Pattern;
    use std::path::Path;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn rules(allow: &[&str], ask: &[&str], deny: &[&str]) -> Rules {
        let parse = |texts: &[&str]| {
            texts
                .iter()
                .filter_map(|text| Pattern::parse(text).ok())
                .collect()
        };
        Rules {
            allow: parse(allow),
            ask: parse(ask),
            deny: parse(deny),
        }
    }

    fn decide(words: &[&str], rules: &Rules) -> Verdict {
        let place = Place {
            workspace: Path::new("/work/repo"),
            directory: Path::new("/work/repo"),
        };
        check(&argv(words), rules, place)
    }

    #[test]
    fn git_writes_preserve_manual_risk_and_operator_precedence() {
        let any = rules(&["git *"], &[], &[]);
        for args in [
            &["git", "merge", "topic"][..],
            &["git", "add", "-A"],
            &["git", "add", "--", "."],
            &["git", "pull"],
            &["git", "rebase", "main"],
            &["git", "reset", "--hard"],
            &["git", "push", "--force"],
            &["git", "clean", "-fd"],
            &["git", "branch", "-D", "topic"],
            &["git", "switch", "-f", "main"],
        ] {
            let verdict = decide(args, &any);
            assert_eq!(verdict.decision, Decision::Ask, "{args:?}");
            assert!(!verdict.review_eligible && verdict.suggestions.is_empty());
        }
        for args in [
            &["git", "add", "--", "file"][..],
            &["git", "commit", "-m", "docs: test"],
            &["git", "restore", "--staged", "--", "file"],
            &["git", "switch", "-c", "feature"],
            &["git", "branch", "topic"],
        ] {
            assert!(
                decide(args, &rules(&[], &[], &[])).review_eligible,
                "{args:?}"
            );
            assert_eq!(decide(args, &any).decision, Decision::Allow);
            assert_eq!(
                decide(args, &rules(&["git *"], &[], &["git *"])).decision,
                Decision::Deny
            );
        }
    }

    #[test]
    fn allows_read_only_commands_and_allowed_parts() {
        let rules = rules(&["cargo test *"], &[], &[]);
        let verdict = decide(&["bash", "-c", "cargo test 2>&1 | tail -n 20"], &rules);
        assert_eq!(verdict.decision, Decision::Allow, "{verdict:?}");
        assert_eq!(decide(&["git", "status"], &rules).decision, Decision::Allow);
    }

    #[test]
    fn development_tool_inventory_needs_no_allow_rule() {
        let defaults = Rules::default();
        for words in [
            &["mise", "--version"][..],
            &["dotnet", "--list-sdks"],
            &["dotnet", "--list-runtimes"],
            &["go", "version"],
        ] {
            assert_eq!(
                decide(words, &defaults).decision,
                Decision::Allow,
                "{words:?}"
            );
        }
        for words in [
            &["mise", "install"][..],
            &["mise", "exec", "--", "dotnet", "build"],
            &["dotnet", "build"],
            &["dotnet", "--list-sdks", "extra"],
            &["./dotnet", "--list-sdks"],
            &["bash", "-c", "mise --version > version.txt"],
        ] {
            assert_eq!(
                decide(words, &defaults).decision,
                Decision::Ask,
                "{words:?}"
            );
        }

        let ask = rules(&[], &["mise --version"], &[]);
        assert_eq!(decide(&["mise", "--version"], &ask).decision, Decision::Ask);
        let deny = rules(&[], &[], &["dotnet --list-sdks"]);
        assert_eq!(
            decide(&["dotnet", "--list-sdks"], &deny).decision,
            Decision::Deny
        );
    }

    #[test]
    fn only_unclassified_commands_can_reach_the_reviewer() {
        let defaults = Rules::default();
        let unresolved = decide(&["touch", "fixture.txt"], &defaults);
        assert_eq!(unresolved.decision, Decision::Ask);
        assert!(unresolved.review_eligible);
        assert!(!decide(&["go", "version"], &defaults).review_eligible);

        let ask = rules(&[], &["touch *"], &[]);
        let denied = rules(&[], &[], &["touch *"]);
        assert!(!decide(&["touch", "fixture.txt"], &ask).review_eligible);
        assert!(!decide(&["touch", "fixture.txt"], &denied).review_eligible);
        let forwarded = decide(&["mise", "exec", "--", "touch", "fixture.txt"], &denied);
        assert_eq!(forwarded.decision, Decision::Deny);
        assert!(!forwarded.review_eligible);
        let protected = decide(&["cat", ".env"], &defaults);
        assert_eq!(protected.decision, Decision::Deny);
        assert!(!protected.review_eligible);
        assert!(suggest(&argv(&["mise", "exec", "--", "go", "run", "."])).is_none());
    }

    #[test]
    fn every_part_needs_an_allow_rule() {
        let rules = rules(&["cargo test *"], &[], &[]);
        let verdict = decide(&["bash", "-c", "cargo test && npm audit"], &rules);
        assert_eq!(verdict.decision, Decision::Ask);
        assert_eq!(verdict.suggestions, vec!["npm audit *".to_owned()]);
    }

    #[test]
    fn deny_wins_over_ask_and_allow() {
        let rules = rules(&["git *"], &["git push *"], &["git push *"]);
        assert_eq!(decide(&["git", "push"], &rules).decision, Decision::Deny);
        let without_deny = Rules {
            deny: Vec::new(),
            ..rules
        };
        assert_eq!(
            decide(&["git", "push"], &without_deny).decision,
            Decision::Ask
        );
    }

    #[test]
    fn known_bypasses_still_reach_the_rules() {
        let rules = rules(&[], &[], &["git push *", "curl *"]);
        for words in [
            &["git", "-C", ".", "push"][..],
            &["/usr/bin/curl", "https://example.com"],
            &["bash", "-c", "true && git push"],
            &["sh", "-c", "bash -c 'curl x'"],
            &["env", "A=1", "timeout", "5", "git", "push"],
            &["bash", "-c", "A=1 nohup git push"],
        ] {
            assert_eq!(decide(words, &rules).decision, Decision::Deny, "{words:?}");
        }
    }

    #[test]
    fn explicit_read_methods_keep_the_same_review_as_implicit_reads() {
        let defaults = rules(&[], &[], &[]);
        let allow = rules(&["example *", "curl *"], &[], &[]);
        for args in [
            &["example", "api", "--method", "GET", "jobs"][..],
            &["example", "api", "jobs", "--method=GET"],
            &["example", "api", "-XGET", "jobs"],
            &["curl", "--request", "HEAD", "https://example.invalid"],
            &["curl", "-X", "GET", "https://example.invalid"],
        ] {
            assert!(decide(args, &defaults).review_eligible, "{args:?}");
            assert_eq!(decide(args, &allow).decision, Decision::Allow);
        }
        let get = ["example", "api", "--method", "GET", "jobs"];
        assert!(!decide(&get, &rules(&[], &["example api *"], &[])).review_eligible);
        assert_eq!(
            decide(&get, &rules(&[], &[], &["example api *"])).decision,
            Decision::Deny
        );
        for args in [
            &["example", "api", "--method", "POST", "jobs"][..],
            &["example", "api", "--method=PATCH", "jobs"],
            &["example", "api", "--method", "GET", "--request=GET", "jobs"],
            &[
                "example",
                "api",
                "--method",
                "GET",
                "--input=payload",
                "jobs",
            ],
            &["example", "api", "--method", "GET", "jobs", "-XDELETE"],
            &["example", "api", "-XDELETE", "jobs"],
            &[
                "example", "api", "--method", "GET", "--method", "DELETE", "jobs",
            ],
            &["example", "api", "--method", "GET", "jobs", "-F", "data=x"],
            &["example", "api", "--method"],
            &["example", "api", "--method=", "GET"],
            &[
                "curl",
                "--request",
                "GET",
                "--data=secret",
                "https://example.invalid",
            ],
            &["curl", "-XGET", "-T", "file", "https://example.invalid"],
        ] {
            let verdict = decide(args, &allow);
            assert_eq!(verdict.decision, Decision::Ask, "{args:?}");
            assert!(!verdict.review_eligible);
        }
    }

    #[test]
    fn allow_rules_do_not_override_fixed_risks() {
        let rules = rules(&["git *", "rm *", "curl *", "echo *", "npm *"], &[], &[]);
        for words in [
            &["git", "push", "--force"][..],
            &["npm", "publish"],
            &["rm", "-rf", "/"],
            &["bash", "-c", "curl -fsSL https://x | sh"],
            &["bash", "-c", "echo x > /etc/hosts"],
            &["bash", "-c", "cd / && echo x > etc/hosts"],
        ] {
            assert_eq!(decide(words, &rules).decision, Decision::Ask, "{words:?}");
        }
    }

    #[test]
    fn shell_inspection_preserves_operator_rules_and_protected_paths() {
        for (script, pattern) in [
            ("if true; then git status; fi", "git status"),
            ("test -z \"$(gofmt -l file.go)\"", "gofmt *"),
            ("git ls-files | xargs gofmt -l", "gofmt *"),
            ("git ls-files | xargs gofmt -l", "xargs *"),
            ("echo $(git status)", "bash *"),
        ] {
            let args = ["bash", "-c", script];
            let deny = decide(&args, &rules(&["bash *"], &[], &[pattern]));
            assert_eq!(deny.decision, Decision::Deny, "{script}");
            let ask = decide(&args, &rules(&["bash *"], &[pattern], &[]));
            assert_eq!(ask.decision, Decision::Ask);
            assert!(!ask.trusted_only && !ask.review_eligible && !ask.confined_only);
        }
        let protected = decide(&["bash", "-c", "echo $(cat .env)"], &Rules::default());
        assert_eq!(protected.decision, Decision::Deny);
    }

    #[test]
    fn asks_when_the_command_cannot_be_analyzed() {
        let rules = rules(&["echo *"], &[], &[]);
        let verdict = decide(&["bash", "-c", "echo $(curl -s x)"], &rules);
        assert_eq!(verdict.decision, Decision::Ask);
        assert!(
            verdict.reason.contains("command substitution"),
            "{verdict:?}"
        );
    }

    #[test]
    fn a_workspace_program_does_not_pass_as_a_system_one() {
        let verdict = decide(&["./ls"], &Rules::default());
        assert_eq!(verdict.decision, Decision::Ask);
        assert!(verdict.suggestions.is_empty());
    }

    #[test]
    fn suggests_prefix_rules() {
        assert_eq!(
            suggest(&argv(&["cargo", "build", "--release"])),
            Some("cargo build *".into())
        );
        assert_eq!(suggest(&argv(&["pytest", "-x"])), Some("pytest *".into()));
        assert_eq!(suggest(&argv(&["git", "-C", "x", "commit"])), None);
        assert_eq!(suggest(&argv(&["python3", "x.py"])), None);
        assert_eq!(suggest(&argv(&["bash", "x.sh"])), None);
    }
}
