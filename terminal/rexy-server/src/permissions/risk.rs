//! Fixed checks: commands that always ask, and commands that only read.

use super::{
    rules::git_without_options,
    scan::{file_name, Simple},
};
use std::path::{Component, Path, PathBuf};

/// Where a command runs, for judging the files its redirections write.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    /// Workspace root, canonical and absolute.
    pub workspace: &'a Path,
    /// Directory the command starts in, inside the workspace.
    pub directory: &'a Path,
}

const ESCALATION: [&str; 5] = ["sudo", "su", "doas", "pkexec", "run0"];
const SHELLS: [&str; 7] = ["sh", "bash", "zsh", "dash", "ksh", "fish", "pwsh"];
const INDIRECTION: [&str; 8] = [
    "eval", "source", ".", "xargs", "parallel", "watch", "env", "exec",
];
const DESTRUCTIVE: [&str; 6] = ["dd", "shred", "fdisk", "diskutil", "wipefs", "sfdisk"];
const CREDENTIALS: [&str; 13] = [
    ".ssh/",
    ".aws/",
    ".gnupg",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".docker/config.json",
    ".kube/config",
    ".config/gh/",
    ".git-credentials",
    "id_rsa",
    "id_ed25519",
    "Keychains/",
];
/// Directories outside the workspace that confined commands may write.
const TEMPORARY: [&str; 2] = ["/tmp", "/private/tmp"];
const DEVICES: [&str; 3] = ["/dev/null", "/dev/stdout", "/dev/stderr"];

/// Why a command must ask even when a rule allows it.
///
/// `moved` is true once an earlier command in the same script changed
/// directory, so relative paths no longer resolve against `place`.
#[must_use]
pub fn concern(simple: &Simple, place: Place<'_>, moved: bool) -> Option<String> {
    let Some(program) = simple.argv.first() else {
        return Some("it redirects without running a program".to_owned());
    };
    if program.contains(['$', '*', '?', '~', '`']) {
        return Some(format!("the program {program} is chosen at run time"));
    }
    let name = file_name(program);
    let arguments = &simple.argv[1..];
    program_concern(name, arguments)
        .or_else(|| credential_concern(simple))
        .or_else(|| write_concern(simple, place, moved))
}

fn program_concern(name: &str, arguments: &[String]) -> Option<String> {
    if ESCALATION.contains(&name) {
        return Some(format!("{name} runs a command with more privileges"));
    }
    if INDIRECTION.contains(&name) {
        return Some(format!("{name} runs a command Rexy cannot see"));
    }
    if DESTRUCTIVE.contains(&name) || name.starts_with("mkfs") {
        return Some(format!("{name} can destroy data"));
    }
    if SHELLS.contains(&name) || name == "osascript" && has_any(arguments, &["-e"]) {
        return Some(format!("{name} runs a script Rexy cannot see"));
    }
    let flagged = |short: char, long: &str| {
        options(arguments)
            .any(|word| word == long || (!word.starts_with("--") && word.contains(short)))
    };
    match name {
        "rm" if flagged('r', "--recursive") || flagged('R', "--recursive") => {
            Some("rm deletes directories recursively".to_owned())
        }
        "rm" | "rmdir" | "unlink" | "truncate" | "kill" | "pkill" | "killall" => {
            Some(format!("{name} can remove data or stop processes"))
        }
        "chmod" | "chown" | "chgrp" if flagged('R', "--recursive") => {
            Some(format!("{name} changes a whole directory tree"))
        }
        "find"
            if has_any(
                arguments,
                &["-exec", "-execdir", "-ok", "-okdir", "-delete"],
            ) =>
        {
            Some("find runs a command or deletes files".to_owned())
        }
        "rg" if arguments.iter().any(|word| word.starts_with("--pre")) => {
            Some("rg --pre runs a command on every file".to_owned())
        }
        "security" | "secret-tool" | "pass" | "ssh-add" | "git-credential" | "op" => {
            Some(format!("{name} can access saved credentials"))
        }
        "git" => git_concern(arguments),
        _ if sensitive_effect(name, arguments) => Some(format!(
            "{name} may change remote data, run another program or expose credentials"
        )),
        _ => None,
    }
}

/// These are reasons to stop for review. Argument inspection cannot prove
/// what arbitrary software does. The OS still enforces the resource limits.
fn sensitive_effect(name: &str, arguments: &[String]) -> bool {
    if READ_ONLY.contains(&name) {
        return false;
    }
    if arguments.iter().any(|arg| arg.starts_with("update="))
        || (has_any(arguments, &["update"]) && !has_any(arguments, &["--dry-run"]))
    {
        return true;
    }
    if (name == "curl" || arguments.iter().any(|arg| arg == "api"))
        && (sensitive_http_options(name, arguments) || local_options(arguments))
    {
        return true;
    }
    arguments.iter().any(|arg| {
        let word = arg.split('=').next().unwrap_or_default();
        matches!(
            word,
            "publish"
                | "unpublish"
                | "deploy"
                | "push"
                | "delete"
                | "remove"
                | "destroy"
                | "edit"
                | "create"
                | "merge"
                | "upload"
                | "apply"
                | "close"
                | "reopen"
                | "comment"
                | "approve"
                | "review"
                | "invite"
                | "revoke"
                | "rerun"
                | "cancel"
                | "dispatch"
                | "transfer"
                | "uninstall"
                | "--export-secret-keys"
                | "login"
                | "logout"
                | "token"
                | "export-credentials"
                | "--show-token"
                | "--show-password"
                | "--show-secrets"
                | "--force"
                | "--exec"
                | "--wrapper"
                | "--script-shell"
                | "-toolexec"
                | "--upload-file"
        )
    })
}

/// An explicit read method alone adds no authority. Keep inspecting every
/// option, including repeated methods, uploads and request bodies.
fn sensitive_http_options(name: &str, arguments: &[String]) -> bool {
    let mut method_seen = false;
    for (index, arg) in arguments.iter().enumerate() {
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
        let method = match flag {
            "--method" | "--request" | "-X" => {
                inline.or_else(|| arguments.get(index + 1).map(String::as_str))
            }
            _ if arg.starts_with("-X") => arg.strip_prefix("-X"),
            _ => {
                if matches!(
                    flag,
                    "--field" | "--raw-field" | "--input" | "--form" | "--json"
                ) || flag.starts_with("--data")
                    || ["-F", "-d", "-T"]
                        .iter()
                        .any(|prefix| flag.starts_with(prefix))
                    || (name != "curl" && flag.starts_with("-f"))
                {
                    return true;
                }
                continue;
            }
        };
        if method_seen || !matches!(method, Some("GET" | "HEAD")) {
            return true;
        }
        method_seen = true;
    }
    false
}

/// Words before `--`, where options appear.
fn options(arguments: &[String]) -> impl Iterator<Item = &str> {
    arguments
        .iter()
        .map(String::as_str)
        .take_while(|word| *word != "--")
        .filter(|word| word.starts_with('-') && *word != "-")
}

fn has_any(arguments: &[String], words: &[&str]) -> bool {
    arguments.iter().any(|word| words.contains(&word.as_str()))
}

fn local_options(arguments: &[String]) -> bool {
    arguments
        .iter()
        .any(|arg| arg == "--config" || arg.starts_with("--config="))
        || (has_any(arguments, &["update"]) && has_any(arguments, &["--dry-run"]))
}

/// These commands can run under confinement but cannot acquire CLI grants.
pub(super) fn profile_only(simple: &Simple) -> Option<String> {
    let (program, arguments) = simple.argv.split_first()?;
    let name = file_name(program);
    if local_options(arguments) {
        return Some(format!("{name} uses a configuration option or dry run"));
    }
    let flags: &[&str] = match name {
        "node" | "bun" => &["-e", "--eval", "-p", "--print"],
        "ruby" | "perl" => &["-e", "-E"],
        "php" => &["-r"],
        "deno" => &["eval"],
        _ if name.starts_with("python") => &["-c"],
        _ => return None,
    };
    has_any(arguments, flags).then(|| format!("{name} runs code given on the command line"))
}

fn git_concern(arguments: &[String]) -> Option<String> {
    let mut argv = vec!["git"];
    argv.extend(arguments.iter().map(String::as_str));
    let argv = git_without_options(&argv);
    let global = &arguments[..arguments.len() + 1 - argv.len()];
    if has_any(global, &["-c", "--config-env"]) {
        return Some("git -c can make Git run any command".to_owned());
    }
    let (subcommand, rest) = match argv.get(1..) {
        Some([subcommand, rest @ ..]) => (*subcommand, rest),
        _ => return None,
    };
    let has = |words: &[&str]| rest.iter().any(|word| words.contains(word));
    let discards = match subcommand {
        "credential" | "credential-store" | "credential-cache" | "credential-osxkeychain" => {
            return Some("Git can access saved credentials".to_owned())
        }
        "push" => return Some("git push changes a remote".to_owned()),
        "merge" | "rebase" | "pull" => return Some(format!("git {subcommand} integrates history")),
        "commit" if has(&["--amend"]) => true,
        "reset" => has(&["--hard", "--merge", "--keep"]),
        "clean" => !has(&["-n", "--dry-run"]),
        "checkout" => has(&["--", "-f", "--force", "."]),
        "switch" => has(&["-f", "--force", "--discard-changes", "-C", "--force-create"]),
        "restore" if super::git::unstage(rest) => false,
        "restore" | "filter-branch" | "filter-repo" => true,
        "branch" => {
            has(&["-D"]) || (has(&["-d", "--delete", "-m", "--move"]) && has(&["-f", "--force"]))
        }
        "stash" => has(&["drop", "clear"]),
        "update-ref" => has(&["-d"]),
        "reflog" => has(&["expire", "delete"]),
        "gc" => rest.iter().any(|word| word.starts_with("--prune")),
        "submodule" if has(&["foreach"]) => {
            return Some("git submodule foreach runs a command".to_owned())
        }
        "bisect" if has(&["run"]) => return Some("git bisect run runs a command".to_owned()),
        _ => false,
    };
    discards.then(|| format!("git {subcommand} can discard work"))
}

fn credential_concern(simple: &Simple) -> Option<String> {
    let words = simple
        .argv
        .iter()
        .chain(simple.redirects.iter().map(|redirect| &redirect.target));
    for word in words {
        if let Some(fragment) = CREDENTIALS.iter().find(|fragment| word.contains(*fragment)) {
            return Some(format!("it touches credentials ({fragment})"));
        }
    }
    None
}

/// File names protected by both the command scanner and host launcher.
#[must_use]
pub fn protected_name(name: &std::ffi::OsStr) -> bool {
    let lower = name.to_string_lossy().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".env"
            | ".envrc"
            | ".git-credentials"
            | ".netrc"
            | ".npmrc"
            | ".pypirc"
            | "credentials.json"
            | "secrets.json"
            | "secrets.yaml"
            | "secrets.yml"
            | "id_rsa"
            | "id_ed25519"
    ) || lower.starts_with(".env.")
        || lower.starts_with(".env-")
        || [".env", ".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
}

/// Direct references to protected data are never eligible for automatic or
/// manual command approval. Workspace file tools enforce their own path policy.
#[must_use]
pub fn protected_file(simple: &Simple) -> bool {
    simple
        .argv
        .iter()
        .skip(1)
        .chain(simple.redirects.iter().map(|redirect| &redirect.target))
        .any(|word| {
            let path = word.split_once('=').map_or(word.as_str(), |(_, path)| path);
            Path::new(path).components().any(|component| {
                let Component::Normal(name) = component else {
                    return false;
                };
                protected_name(name)
            })
        })
}

fn write_concern(simple: &Simple, place: Place<'_>, moved: bool) -> Option<String> {
    let mut targets: Vec<&str> = simple
        .redirects
        .iter()
        .filter(|redirect| redirect.writes)
        .map(|redirect| redirect.target.as_str())
        .collect();
    if simple
        .argv
        .first()
        .is_some_and(|program| file_name(program) == "tee")
    {
        targets.extend(
            simple.argv[1..]
                .iter()
                .map(String::as_str)
                .filter(|word| !word.starts_with('-')),
        );
    }
    targets
        .into_iter()
        .find(|target| !writable(target, place, moved))
        .map(|target| {
            if target.contains(['$', '~', '*', '?', '`']) {
                "The shell computes the output path at run time".to_owned()
            } else {
                format!("it writes {target}, outside the workspace")
            }
        })
}

/// True when confinement lets a command write the target.
fn writable(target: &str, place: Place<'_>, moved: bool) -> bool {
    if target.starts_with('&') || DEVICES.contains(&target) {
        return true;
    }
    if target.contains(['$', '~', '*', '?', '`']) {
        return false;
    }
    let path = Path::new(target);
    if moved && path.is_relative() {
        return false;
    }
    let Some(full) = lexical(&place.directory.join(path)) else {
        return false;
    };
    full.starts_with(place.workspace) || TEMPORARY.iter().any(|root| full.starts_with(root))
}

/// Resolves `.` and `..` without touching the file system.
fn lexical(path: &Path) -> Option<PathBuf> {
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !resolved.pop() {
                    return None;
                }
            }
            other => resolved.push(other),
        }
    }
    Some(resolved)
}

const READ_ONLY: [&str; 30] = [
    "ls", "cat", "head", "tail", "wc", "pwd", "echo", "printf", "grep", "egrep", "fgrep", "rg",
    "find", "which", "diff", "cmp", "stat", "du", "df", "file", "tree", "basename", "dirname",
    "realpath", "readlink", "sort", "true", "false", "cd", "jq",
];
const GIT_READ_ONLY: [&str; 9] = [
    "status",
    "log",
    "diff",
    "show",
    "rev-parse",
    "ls-files",
    "blame",
    "describe",
    "branch",
];

/// True when the command only reads, so it needs no allow rule.
///
/// The program must be written without a path, so a workspace file named `ls`
/// cannot pass as the system `ls`.
#[must_use]
pub fn read_only(simple: &Simple) -> bool {
    let Some((program, arguments)) = simple.argv.split_first() else {
        return false;
    };
    let writes = simple.redirects.iter().any(|redirect| {
        redirect.writes
            && !redirect.target.starts_with('&')
            && !DEVICES.contains(&redirect.target.as_str())
    });
    if writes {
        return false;
    }
    // These exact inventory queries do not install tools or execute project code.
    // Other arguments to these programs still require a permission decision.
    if let [flag] = arguments {
        if matches!(
            (program.as_str(), flag.as_str()),
            ("mise", "--version")
                | ("dotnet", "--list-sdks" | "--list-runtimes")
                | ("go", "version")
        ) {
            return true;
        }
    }
    if !READ_ONLY.contains(&program.as_str()) && program != "git" {
        return false;
    }
    let banned: &[&str] = match program.as_str() {
        "sort" => &["-o", "--output", "--compress-program"],
        "tree" => &["-o"],
        "file" => &["-C", "--compile"],
        "find" => &["-fprint", "-fprint0", "-fprintf", "-fls"],
        "git" => return git_read_only(arguments),
        _ => &[],
    };
    !arguments
        .iter()
        .any(|word| banned.iter().any(|flag| word.starts_with(flag)))
}

fn git_read_only(arguments: &[String]) -> bool {
    let Some((subcommand, rest)) = arguments.split_first() else {
        return false;
    };
    if !GIT_READ_ONLY.contains(&subcommand.as_str())
        || rest.iter().any(|word| word.starts_with("--output"))
    {
        return false;
    }
    // `git branch NAME` creates a branch; only listing is read-only.
    subcommand != "branch"
        || rest.iter().all(|word| {
            [
                "-a",
                "-r",
                "-v",
                "-vv",
                "--all",
                "--remotes",
                "--list",
                "--show-current",
                "--verbose",
            ]
            .contains(&word.as_str())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::scan::Redirect;

    fn simple(words: &[&str]) -> Simple {
        Simple {
            argv: words.iter().map(|word| (*word).to_owned()).collect(),
            redirects: Vec::new(),
        }
    }

    fn writing(words: &[&str], target: &str) -> Simple {
        let mut simple = simple(words);
        simple.redirects.push(Redirect {
            target: target.to_owned(),
            writes: true,
        });
        simple
    }

    fn place() -> Place<'static> {
        Place {
            workspace: Path::new("/work/repo"),
            directory: Path::new("/work/repo/src"),
        }
    }

    fn asks(words: &[&str]) -> bool {
        concern(&simple(words), place(), false).is_some()
    }

    #[test]
    fn asks_for_high_risk_commands() {
        for words in [
            &["sudo", "ls"][..],
            &["rm", "-f", "out.txt"],
            &["example", "publish"],
            &["git", "credential", "fill"],
            &["security", "find-generic-password"],
            &["example", "run", "rerun", "123"],
            &["other", "api", "path", "-XDELETE"],
            &["curl", "--data=body", "url"],
            &["example", "pr", "edit", "5"],
            &["rm", "-rf", "build"],
            &["rm", "-Rf", "build"],
            &["/bin/rm", "--recursive", "x"],
            &["git", "push"],
            &["git", "-C", "..", "push", "--force"],
            &["git", "reset", "--hard", "HEAD~1"],
            &["git", "clean", "-fdx"],
            &["git", "checkout", "--", "src"],
            &["git", "branch", "-D", "topic"],
            &["git", "stash", "drop"],
            &["git", "-c", "core.pager=sh", "log"],
            &["chmod", "-R", "777", "."],
            &["dd", "if=/dev/zero", "of=x"],
            &["mkfs.ext4", "/dev/sda"],
            &["bash", "script.sh"],
            &["xargs", "rm"],
            &["find", ".", "-name", "*.o", "-delete"],
            &["rg", "--pre=sh", "x"],
            &["cat", "/home/me/.ssh/id_ed25519"],
            &["$EDITOR", "x"],
        ] {
            assert!(asks(words), "{words:?}");
        }
    }

    #[test]
    fn leaves_ordinary_commands_to_the_rules() {
        for words in [
            &["git", "clean", "-n"][..],
            &["git", "commit", "-c", "HEAD"],
            &["git", "branch", "-d", "merged"],
            &["cargo", "test"],
            &["python3", "tool.py"],
            &["find", ".", "-name", "*.rs"],
        ] {
            assert!(!asks(words), "{words:?}");
        }
    }

    #[test]
    fn asks_for_writes_outside_the_workspace() {
        let outside = [
            "/etc/hosts",
            "../../x",
            "~/.bashrc",
            "$HOME/x",
            "../../../etc/x",
        ];
        for target in outside {
            let simple = writing(&["echo", "x"], target);
            assert!(concern(&simple, place(), false).is_some(), "{target}");
        }
        let inside = [
            "out.txt",
            "../README.md",
            "/work/repo/x",
            "/tmp/log",
            "/dev/null",
            "&2",
        ];
        for target in inside {
            let simple = writing(&["echo", "x"], target);
            assert!(concern(&simple, place(), false).is_none(), "{target}");
        }
        assert!(concern(&writing(&["echo", "x"], "out.txt"), place(), true).is_some());
        assert!(concern(&simple(&["tee", "-a", "/etc/x"]), place(), false).is_some());
    }

    #[test]
    fn recognizes_read_only_commands() {
        for words in [
            &["ls", "-la"][..],
            &["rg", "TODO", "src"],
            &["git", "status", "--short"],
            &["git", "branch", "--show-current"],
            &["find", ".", "-name", "*.rs"],
        ] {
            assert!(read_only(&simple(words)), "{words:?}");
        }
        for words in [
            &["./ls"][..],
            &["/bin/cat", "x"],
            &["git", "branch", "topic"],
            &["git", "-C", "/", "status"],
            &["git", "diff", "--output=x"],
            &["sort", "-o", "x", "y"],
            &["find", ".", "-fprint", "x"],
            &["cargo", "test"],
        ] {
            assert!(!read_only(&simple(words)), "{words:?}");
        }
        assert!(!read_only(&writing(&["echo", "x"], "out.txt")));
        assert!(read_only(&writing(&["ls"], "/dev/null")));
    }
}
