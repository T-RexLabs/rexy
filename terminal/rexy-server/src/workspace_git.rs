use crate::workspace;
use harness_runtime::gateway::{
    escaped_prefix, Capability, ConcurrentRead, Outcome, ReadContext, TurnContext, TurnTool,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    cell::Cell,
    collections::BTreeSet,
    path::Path,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

mod repository;
mod write;
pub(crate) use write::write_binding;

use repository::{capture, Capture, Repository};

pub(crate) const PIN: Capability<'static> = Capability {
    name: "workspace.git",
    version: "1",
};

const MAX_COUNT: usize = 40;
/// Escaped bytes of Git output in one result, leaving the rest of the gateway payload limit for the envelope.
const OUTPUT_ESCAPED_BYTES: usize = 60 * 1024;
const TIME_LIMIT: Duration = Duration::from_secs(3);
const INTERRUPTED: &str = "workspace_git_interrupted";
const FAILED: &str = "workspace_git_failed";
const COMMIT_FORMAT: &str = "--format=%H %cI %<(160,trunc)%s";

pub(crate) struct Git(pub(crate) Arc<workspace::Workspace>);

pub(crate) fn ignored_untracked_paths(
    root: &Path,
    stop: &impl Fn() -> bool,
) -> Option<BTreeSet<String>> {
    let repository = Repository::find(root, ".").ok()?;
    let start = Instant::now();
    let stopping = || stop() || start.elapsed() >= TIME_LIMIT;
    repository.validate(&stopping).ok()?;
    repository.check_config(true, &stopping).ok()?;
    let mut command = repository.command();
    command.args([
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
    ]);
    let result = repository::capture_bounded(command, &stopping, 1024 * 1024).ok()?;
    if !result.success || result.limited || result.text.contains('\u{fffd}') {
        return None;
    }
    Some(
        result
            .text
            .split('\0')
            .map(|path| path.trim_end_matches('/'))
            .filter(|path| workspace::valid_path(path))
            .map(str::to_owned)
            .collect(),
    )
}

/// Checks a prospective path as well as an existing untracked path.
pub(crate) fn is_ignored(root: &Path, path: &str, stop: &impl Fn() -> bool) -> Option<bool> {
    let repository = Repository::find(root, ".").ok()?;
    let start = Instant::now();
    let stopping = || stop() || start.elapsed() >= TIME_LIMIT;
    repository.validate(&stopping).ok()?;
    repository.check_config(true, &stopping).ok()?;
    let mut command = repository.command();
    command.args(["check-ignore", "-q", "--", path]);
    let result = repository::capture_bounded(command, &stopping, 1024).ok()?;
    match result.code {
        Some(0) if !result.limited => Some(true),
        Some(1) if !result.limited => Some(false),
        _ => None,
    }
}

impl TurnTool for Git {
    fn capability(&self) -> Capability<'_> {
        PIN
    }

    fn description(&self) -> &'static str {
        "Inspect local Git repositories in the workspace. Use log for recent work and commits, status for working tree and index changes, diff for changes, show for a specific commit, or branches and tags for refs. A file selects one patch for diff or show. All inspection operations are read-only. For authorized changes use direct git argv through workspace.command when host execution is available. Large status results group untracked directories under a trailing slash. Output is limited to 48 KiB; truncated=true means more exists, so narrow with file, revision, count, or skip."
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object","required":["operation"],"additionalProperties":false,"properties":{
            "operation":{"enum":["status","log","diff","show","branches","tags"],"type":"string"},
            "directory":{"type":"string","description":"Workspace-relative directory to locate the repository. Defaults to ."},
            "revision":{"type":"string","description":"Local ref or commit for log, show, or the diff base. log and show default to HEAD."},
            "file":{"type":"string","description":"One literal repository-relative file to show as a patch, for diff or show."},
            "staged":{"type":"boolean","description":"Compare the index for diff."},
            "count":{"type":"integer","minimum":1,"maximum":MAX_COUNT,"description":"Maximum entries for log, branches, or tags. Defaults to 12."},
            "skip":{"type":"integer","minimum":0,"maximum":10000,"description":"Number of entries to skip in log."}
        }})
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        Request::parse(arguments).map(|_| ())
    }

    fn concurrent_read(&self) -> Option<&dyn ConcurrentRead> {
        Some(self)
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        context.run_read(self, arguments)
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed(INTERRUPTED))
    }
}

impl ConcurrentRead for Git {
    fn execute_read(&self, context: &ReadContext<'_>, arguments: &Value) -> Outcome {
        let now = Instant::now();
        let next_check = Cell::new(now);
        let cancelled = Cell::new(false);
        let stop = || {
            let now = Instant::now();
            if now >= next_check.get() {
                next_check.set(now + Duration::from_millis(20));
                cancelled.set(context.pause_requested() || crate::now_ms() >= context.deadline_ms);
            }
            cancelled.get()
        };
        match Request::parse(arguments).and_then(|request| inspect(&self.0, &request, &stop)) {
            Ok(result) => Outcome::Succeeded(result),
            Err(code) => Outcome::Failed(code),
        }
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Status,
    Log,
    Diff,
    Show,
    Branches,
    Tags,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    operation: Operation,
    directory: Option<String>,
    revision: Option<String>,
    file: Option<String>,
    staged: Option<bool>,
    count: Option<usize>,
    skip: Option<usize>,
}

impl Request {
    fn parse(arguments: &Value) -> Result<Self, &'static str> {
        use Operation::{Branches, Diff, Log, Show, Tags};

        const INVALID: &str = "invalid_workspace_git_arguments";
        let request: Self = serde_json::from_value(arguments.clone()).map_err(|_| INVALID)?;
        if request.directory() != "." && !workspace::valid_path(request.directory()) {
            return Err("invalid_workspace_path");
        }
        if let Some(file) = &request.file {
            if !workspace::valid_path(file) || !matches!(request.operation, Diff | Show) {
                return Err("invalid_workspace_path");
            }
        }
        if request.revision.as_deref().is_some_and(|revision| {
            !valid_revision(revision) || !matches!(request.operation, Diff | Log | Show)
        }) || request.staged.is_some() && request.operation != Diff
            || request
                .skip
                .is_some_and(|skip| skip > 10_000 || request.operation != Log)
            || request.count.is_some_and(|count| {
                !(1..=MAX_COUNT).contains(&count)
                    || !matches!(request.operation, Log | Branches | Tags)
            })
        {
            return Err(INVALID);
        }
        Ok(request)
    }

    fn directory(&self) -> &str {
        self.directory.as_deref().unwrap_or(".")
    }

    fn count(&self) -> usize {
        self.count.unwrap_or(12)
    }

    fn command(&self, command: &mut Command) {
        let revision = format!("{}^{{commit}}", self.revision.as_deref().unwrap_or("HEAD"));
        match self.operation {
            Operation::Status => {
                status_command(command, "--untracked-files=all");
            }
            Operation::Log => {
                command
                    .args([
                        "log",
                        COMMIT_FORMAT,
                        "--no-patch",
                        "--no-notes",
                        "--no-show-signature",
                        "--no-decorate",
                        "--no-color",
                    ])
                    .arg(format!("--max-count={}", self.count() + 1))
                    .arg(format!("--skip={}", self.skip.unwrap_or_default()))
                    .args(["--end-of-options", &revision, "--"]);
            }
            Operation::Diff | Operation::Show => self.diff_command(command, &revision),
            Operation::Branches | Operation::Tags => {
                let prefix = if self.operation == Operation::Branches {
                    "refs/heads"
                } else {
                    "refs/tags"
                };
                command
                    .args([
                        "for-each-ref",
                        "--format=%(objectname) %(refname:short)",
                        "--sort=refname",
                    ])
                    .arg(format!("--count={}", self.count() + 1))
                    .arg(prefix);
            }
        }
    }

    fn diff_command(&self, command: &mut Command, revision: &str) {
        if self.operation == Operation::Show {
            command.args([
                "show",
                COMMIT_FORMAT,
                "--no-notes",
                "--no-show-signature",
                "--no-decorate",
            ]);
        } else {
            command.arg("diff");
            if self.staged == Some(true) {
                command.arg("--cached");
            }
        }
        command.args([
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--ignore-submodules=all",
        ]);
        match &self.file {
            Some(_) => command.args(["--patch", "--unified=3"]),
            None if self.operation == Operation::Show => command.arg("--no-patch"),
            None => command.args(["--numstat", "-z"]),
        };
        if self.operation == Operation::Show || self.revision.is_some() {
            command.args(["--end-of-options", revision]);
        }
        command.arg("--");
        if let Some(file) = &self.file {
            let mut pattern = String::new();
            for ch in file.chars() {
                if matches!(ch, '*' | '?' | '[' | ']') {
                    pattern.push('\\');
                }
                pattern.push(ch);
            }
            // A literal pathspec also recurses if it names a directory. Exclude
            // its descendants to keep each patch limited to one requested path.
            command
                .arg(format!(":(top,literal){file}"))
                .arg(format!(":(top,glob,exclude){pattern}/**"));
        }
    }
}

fn status_command(command: &mut Command, untracked: &str) {
    command.args([
        "status",
        "--porcelain=v1",
        "-z",
        "--branch",
        "--no-renames",
        untracked,
        "--ignore-submodules=all",
        "--",
    ]);
}

fn valid_revision(revision: &str) -> bool {
    revision.len() <= 160
        && revision
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && !revision.contains("..")
        && revision
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._-^~".contains(&byte))
}

fn inspect(
    workspace: &workspace::Workspace,
    request: &Request,
    stop: &impl Fn() -> bool,
) -> Result<Value, &'static str> {
    let deadline = Instant::now() + TIME_LIMIT;
    let stop = || stop() || Instant::now() >= deadline;
    workspace
        .directory(request.directory(), &stop)
        .map_err(workspace::Error::code)?;
    let repo = Repository::find(workspace.path(), request.directory())?;
    repo.validate(&stop)?;
    let reads_worktree = matches!(request.operation, Operation::Status | Operation::Diff);
    repo.check_config(reads_worktree, &stop)?;
    let mut command = repo.command();
    request.command(&mut command);
    let mut captured = capture(command, &stop)?;
    if request.operation == Operation::Status && captured.limited {
        // Keep tracked changes and other untracked roots visible within the same deadline.
        let mut grouped = repo.command();
        status_command(&mut grouped, "--untracked-files=normal");
        captured = capture(grouped, &stop)?;
    }
    if !captured.success && !captured.limited {
        return Err(FAILED);
    }
    let (lines, mut more) = render_output(request, &captured);
    let fitted = escaped_prefix(&lines, OUTPUT_ESCAPED_BYTES);
    more |= fitted < lines.len();
    let lines = &lines[..fitted];
    Ok(json!({
        "repository": repo.root.strip_prefix(workspace.path()).ok().and_then(Path::to_str)
            .filter(|path| !path.is_empty()).unwrap_or("."),
        "output": lines,
        "truncated": captured.limited || more
    }))
}

fn render_output(request: &Request, captured: &Capture) -> (String, bool) {
    let text = &captured.text;
    let filtered = match request.operation {
        Operation::Status => records(text, |row| {
            row.starts_with("## ")
                || row.get(3..).is_some_and(|path| {
                    workspace::valid_path(path.strip_suffix('/').unwrap_or(path))
                })
        }),
        Operation::Diff if request.file.is_none() => records(text, |row| {
            row.splitn(3, '\t')
                .nth(2)
                .is_some_and(workspace::valid_path)
        }),
        Operation::Log | Operation::Branches | Operation::Tags => {
            let mut lines = text.lines();
            let output = lines
                .by_ref()
                .take(request.count())
                .collect::<Vec<_>>()
                .join("\n");
            return (visible_text(&output), lines.next().is_some());
        }
        _ => return (visible_text(text.trim_end()), false),
    };
    (visible_text(&filtered), false)
}

fn records(text: &str, include: impl Fn(&str) -> bool) -> String {
    text.split_inclusive('\0')
        .filter_map(|row| row.strip_suffix('\0').filter(|row| include(row)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn visible_text(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_control() && !matches!(ch, '\n' | '\t') {
                '\u{fffd}'
            } else {
                ch
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn git(root: &Path, arguments: &[&str]) -> Result<(), crate::Failure> {
        let hooks = root.join("disabled-hooks");
        let output = Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .arg("-c")
            .arg(format!("core.hooksPath={}", hooks.display()))
            .args(arguments)
            .output()?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).into_owned().into())
        }
    }

    fn query(workspace: &workspace::Workspace, args: &Value) -> Result<Value, &'static str> {
        inspect(workspace, &Request::parse(args)?, &|| false)
    }

    #[test]
    fn oversized_status_keeps_other_untracked_sources_visible() -> Result<(), crate::Failure> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        git(&root, &["init", "-qb", "main"])?;
        fs::create_dir(root.join(".pnpm-store"))?;
        fs::write(root.join("source.rs"), "")?;
        for index in 0..400 {
            fs::write(
                root.join(format!(".pnpm-store/{index}-{}", "x".repeat(160))),
                "",
            )?;
        }
        let workspace = workspace::Workspace::open(&root)?;
        let status = query(&workspace, &json!({"operation":"status"}))?;
        let output = status["output"].as_str().ok_or("missing status")?;
        assert!(output.lines().any(|line| line == "?? source.rs"));
        assert!(output.lines().any(|line| line == "?? .pnpm-store/"));
        assert_eq!(status["truncated"], false);
        Ok(())
    }

    #[test]
    fn git_inspects_refs_commits_and_changes_without_updating_the_index(
    ) -> Result<(), crate::Failure> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        git(&root, &["init", "-qb", "main"])?;
        fs::create_dir(root.join("docs"))?;
        fs::write(root.join("docs/note.txt"), "first\n")?;
        fs::write(root.join("docs/.env"), "protected fixture\n")?;
        git(&root, &["add", "-f", "docs/note.txt", "docs/.env"])?;
        git(&root, &["commit", "-qm", "Initial fixture"])?;
        fs::write(root.join("docs/note.txt"), "updated\n")?;
        git(&root, &["add", "docs/note.txt"])?;
        git(&root, &["commit", "-qm", "Improve the release notes"])?;
        git(&root, &["branch", "next"])?;
        git(&root, &["tag", "v1"])?;
        fs::write(root.join("docs/note.txt"), "staged\n")?;
        git(&root, &["add", "docs/note.txt"])?;
        fs::write(root.join("docs/note.txt"), "working\n")?;
        fs::write(root.join("docs/.env"), "protected change\n")?;
        let index = fs::read(root.join(".git/index"))?;
        let workspace = workspace::Workspace::open(&root)?;
        let output = |args: &Value| -> Result<String, crate::Failure> {
            Ok(query(&workspace, args)?["output"]
                .as_str()
                .ok_or("Missing Git output")?
                .into())
        };

        let log = query(
            &workspace,
            &json!({"operation":"log","directory":"docs","count":1}),
        )?;
        assert_eq!(log["repository"], ".");
        assert_eq!(log["truncated"], true);
        assert!(log["output"]
            .as_str()
            .is_some_and(|s| s.contains("Improve the release notes")));
        assert!(output(&json!({"operation":"log","skip":1}))?.contains("Initial fixture"));
        assert!(output(&json!({"operation":"branches"}))?.contains(" next"));
        assert!(output(&json!({"operation":"tags"}))?.contains(" v1"));
        let status = output(&json!({"operation":"status"}))?;
        assert!(status.contains("MM docs/note.txt"), "{status}");
        assert!(!status.contains(".env"), "{status}");
        let diff = output(&json!({"operation":"diff","staged":true,"file":"docs/note.txt"}))?;
        assert!(
            diff.contains("+staged") && !diff.contains("+working"),
            "{diff}"
        );
        let diff = output(&json!({"operation":"diff","file":"docs/note.txt"}))?;
        assert!(diff.contains("+working"), "{diff}");
        assert!(output(&json!({"operation":"diff","file":"docs"}))?.is_empty());
        let commit = output(&json!({"operation":"show","revision":"v1","file":"docs/note.txt"}))?;
        assert!(
            commit.contains("Improve the release notes") && commit.contains("+updated"),
            "{commit}"
        );
        assert_eq!(fs::read(root.join(".git/index"))?, index);
        Ok(())
    }

    #[test]
    fn a_large_quote_heavy_diff_returns_the_start_and_fits_the_gateway_payload(
    ) -> Result<(), crate::Failure> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        git(&root, &["init", "-qb", "main"])?;
        fs::write(root.join("quotes.txt"), "base\n")?;
        git(&root, &["add", "quotes.txt"])?;
        git(&root, &["commit", "-qm", "Add quotes"])?;
        fs::write(root.join("quotes.txt"), "\"\n".repeat(60_000))?;
        let workspace = workspace::Workspace::open(&root)?;
        let diff = query(&workspace, &json!({"operation":"diff","file":"quotes.txt"}))?;
        assert_eq!(diff["truncated"], true);
        let output = diff["output"].as_str().ok_or("output")?;
        assert!(output.len() > 20_000 && output.contains("+\""));
        assert!(serde_json::to_vec(&diff)?.len() < harness_runtime::gateway::MAX_PAYLOAD_BYTES);
        Ok(())
    }

    #[test]
    fn git_blocks_unsafe_arguments_and_outside_metadata() -> Result<(), crate::Failure> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let checkout = root.join("checkout");
        fs::create_dir(&checkout)?;
        git(&checkout, &["init", "-qb", "main"])?;
        git(
            &checkout,
            &[
                "commit",
                "--allow-empty",
                "-qm",
                "Linked repository fixture",
            ],
        )?;
        git(&checkout, &["worktree", "add", "-qb", "topic", "../linked"])?;
        let parent = workspace::Workspace::open(&root)?;
        let child = root.join("linked");
        let local = query(&parent, &json!({"operation":"log","directory":"linked"}))?;
        assert!(local["output"]
            .as_str()
            .is_some_and(|output| output.contains("Linked repository fixture")));
        let isolated = workspace::Workspace::open(&child)?;
        assert_eq!(
            query(&isolated, &json!({"operation":"log"})),
            Err("workspace_git_metadata_outside_workspace"),
        );
        fs::write(
            checkout.join(".git/objects/info/alternates"),
            "/outside/objects\n",
        )?;
        assert_eq!(
            query(&parent, &json!({"operation":"log","directory":"checkout"})),
            Err("workspace_git_metadata_unavailable"),
        );
        for invalid in [
            json!({"operation":"diff","directory":"../sibling"}),
            json!({"operation":"show","file":".git/config"}),
            json!({"operation":"show","revision":"--ext-diff"}),
            json!({"operation":"show","revision":"HEAD:docs/.env"}),
            json!({"operation":"push"}),
        ] {
            assert!(query(&parent, &invalid).is_err());
        }
        Ok(())
    }
}
