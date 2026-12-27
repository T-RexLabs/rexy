//! Classify the original argument vector, never an unwrapped shell command.
//! Only the listed forms can request a writable Git directory.

/// Review required for one direct Git invocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Write {
    /// Local operation eligible for independent review.
    Local,
    /// Broad, destructive or integrating operation requiring operator review.
    Manual,
    /// Operator review and the host's network policy apply.
    Remote,
}

/// Returns the requested Git authority. Other commands keep normal confinement.
#[must_use]
pub fn write(command: &[String]) -> Option<Write> {
    let [program, operation, rest @ ..] = command else {
        return None;
    };
    if program != "git" {
        return None;
    }
    let args: Vec<_> = rest.iter().map(String::as_str).collect();
    let args = args.as_slice();
    match operation.as_str() {
        "add" if paths(args, &["-A", "--all", "-u", "--update", "-v", "--verbose"]) => {
            let broad = args.iter().all(|arg| arg.starts_with('-'))
                || args
                    .iter()
                    .any(|arg| matches!(*arg, "." | "./" | ":/") || arg.contains(['*', '?', '[']));
            Some(if broad { Write::Manual } else { Write::Local })
        }
        "commit" if message(args) => Some(Write::Local),
        "restore" if unstage(args) => Some(Write::Local),
        "branch" if refs(args, 1, 2) => Some(Write::Local),
        "switch"
            if refs(args, 1, 1)
                || matches!(args, ["-c" | "--create" | "--detach", tail @ ..] if refs(tail, 1, 2)) =>
        {
            Some(Write::Local)
        }
        "branch" if matches!(args, ["-d" | "-D" | "--delete" | "-f" | "--force", tail @ ..] if refs(tail, 1, 2)) => {
            Some(Write::Manual)
        }
        "switch" | "checkout" if matches!(args, ["-f" | "--force" | "--discard-changes" | "-C", tail @ ..] if refs(tail, 1, 2)) => {
            Some(Write::Manual)
        }
        "reset" if operands(args, &["--hard", "--soft", "--mixed", "--merge", "--keep"]) => {
            Some(Write::Manual)
        }
        "clean" if paths(args, &["-f", "-fd", "-df", "-fdx", "-d", "-x", "--force"]) => {
            Some(Write::Manual)
        }
        "merge"
            if operands(
                args,
                &[
                    "--ff",
                    "--ff-only",
                    "--no-ff",
                    "--no-edit",
                    "--abort",
                    "--continue",
                    "--squash",
                    "--no-commit",
                ],
            ) =>
        {
            Some(Write::Manual)
        }
        "rebase" if operands(args, &["--abort", "--onto"]) => Some(Write::Manual),
        "pull" if operands(args, &["--ff-only", "--rebase", "--no-rebase", "--no-edit"]) => {
            Some(Write::Remote)
        }
        "push"
            if operands(
                args,
                &[
                    "--force",
                    "-f",
                    "--force-with-lease",
                    "--tags",
                    "--delete",
                    "--dry-run",
                ],
            ) =>
        {
            Some(Write::Remote)
        }
        _ => None,
    }
}

/// Reject known metadata writes that ordinary host review cannot enable.
/// This classification never grants access, including for Git with global options.
#[must_use]
pub fn unsupported_write(command: &[String]) -> bool {
    let Some((program, mut args)) = command.split_first() else {
        return false;
    };
    if program != "git" || write(command).is_some() {
        return false;
    }
    while let [flag, _, rest @ ..] = args {
        if !matches!(flag.as_str(), "-c" | "-C") {
            break;
        }
        args = rest;
    }
    let Some((operation, options)) = args.split_first() else {
        return false;
    };
    if options
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        return false;
    }
    match operation.as_str() {
        "fetch" => !options
            .iter()
            .any(|arg| matches!(arg.as_str(), "--dry-run" | "--no-write-fetch-head")),
        "rebase" => options
            .iter()
            .any(|arg| matches!(arg.as_str(), "--continue" | "--skip" | "--quit")),
        _ => false,
    }
}

pub(super) fn unstage(args: &[&str]) -> bool {
    matches!(args, ["--staged" | "-S", tail @ ..] if paths(tail, &[]))
}

fn refs(args: &[&str], min: usize, max: usize) -> bool {
    (min..=max).contains(&args.len()) && operands(args, &[])
}

fn operands(args: &[&str], flags: &[&str]) -> bool {
    args.iter()
        .all(|arg| !arg.starts_with('-') || flags.contains(arg))
}

fn paths(args: &[&str], flags: &[&str]) -> bool {
    let options = args.split(|arg| *arg == "--").next().unwrap_or_default();
    !args.is_empty() && operands(options, flags)
}

/// Require explicit messages and commit the reviewed index only.
fn message(mut args: &[&str]) -> bool {
    let mut supplied = false;
    while let Some((arg, rest)) = args.split_first() {
        args = rest;
        match *arg {
            "-m" | "--message" => {
                let Some((_, tail)) = args.split_first() else {
                    return false;
                };
                args = tail;
                supplied = true;
            }
            "-s" | "--signoff" | "-q" | "--quiet" => {}
            _ if arg.starts_with("--message=") => supplied = true,
            _ => return false,
        }
    }
    supplied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_preserves_inspection_and_supported_operations() {
        for (line, blocked) in [
            ("git fetch origin main", true),
            ("git -c core.editor=true rebase --continue", true),
            ("git rebase --skip", true),
            ("git rebase --abort", false),
            ("git fetch --dry-run", false),
            ("git fetch --help", false),
            ("git log --grep fetch", false),
            ("git status", false),
            ("git add -- file", false),
            ("echo git fetch", false),
        ] {
            let argv = line
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert_eq!(unsupported_write(&argv), blocked, "{line}");
        }
    }

    #[test]
    fn only_direct_known_forms_receive_git_access() {
        for line in [
            "git status",
            "bash -c git",
            "env git add file",
            "/tmp/git commit -m x",
            "git -C other add file",
            "git -c foo=bar add file",
            "git config user.name x",
            "git commit --amend -m x",
            "git commit -am x",
            "git commit -m x -- file",
            "git restore --staged --worktree x",
            "git add --pathspec-from-file=file",
            "git push --receive-pack=x",
            "git rebase --exec=foo",
            "git rebase --continue",
            "git merge -s custom",
        ] {
            let args = line
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert_eq!(write(&args), None, "{line}");
        }
    }
}
