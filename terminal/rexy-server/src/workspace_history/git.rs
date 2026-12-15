use crate::config::workspace_identity;
use serde_json::{json, Value};
use std::{
    path::Path,
    process::{Command, Stdio},
};

pub(crate) fn observe(workspace: &Path, directory: &str) -> Option<Value> {
    let directory = workspace.join(directory).canonicalize().ok()?;
    if !directory.starts_with(workspace) {
        return None;
    }
    let output = read(
        &directory,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
            "--git-dir",
        ],
    )?;
    let mut lines = output.lines();
    let root = Path::new(lines.next()?);
    let common = Path::new(lines.next()?).canonicalize().ok()?;
    let worktree = Path::new(lines.next()?).canonicalize().ok()?;
    let branch = read(&directory, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
    let head = read(&directory, &["rev-parse", "--verify", "HEAD"]);
    Some(json!({
        "repository": workspace_identity(&common),
        "worktree": workspace_identity(&worktree),
        "root": root.strip_prefix(workspace).unwrap_or(Path::new(".")).to_string_lossy(),
        "branch": branch,
        "head": head
    }))
}

pub(crate) fn command(directory: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(directory)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_OPTIONAL_LOCKS", "0");
    command
}

fn read(directory: &Path, args: &[&str]) -> Option<String> {
    let output = command(directory).args(args).output().ok()?;
    if !output.status.success() || output.stdout.len() > 16_384 {
        return None;
    }
    Some(String::from_utf8(output.stdout).ok()?.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_nested_repositories_and_linked_worktrees() -> Result<(), crate::Failure> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        for name in ["app", "app/nested", "sibling"] {
            let path = root.join(name);
            std::fs::create_dir_all(&path)?;
            git(&path, &["init", "-q", "-b", "main"])?;
            git(
                &path,
                &[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "commit",
                    "--allow-empty",
                    "-qm",
                    "fixture",
                ],
            )?;
        }
        git(
            &root.join("app"),
            &["worktree", "add", "-qb", "topic", "../linked"],
        )?;
        let app = observe(&root, "app").ok_or("missing app metadata")?;
        let nested = observe(&root, "app/nested").ok_or("missing nested metadata")?;
        let sibling = observe(&root, "sibling").ok_or("missing sibling metadata")?;
        let linked = observe(&root, "linked").ok_or("missing linked metadata")?;
        assert_eq!(linked["repository"], app["repository"]);
        assert_ne!(linked["worktree"], app["worktree"]);
        assert_eq!(linked["head"], app["head"]);
        assert_eq!(linked["branch"], "topic");
        assert_ne!(nested["repository"], app["repository"]);
        assert_ne!(sibling["repository"], app["repository"]);
        assert_eq!(nested["root"], "app/nested");
        let first = crate::workspace::Workspace::open(&root.join("app"))?.stage(&|| false)?;
        std::fs::write(root.join("linked/change.txt"), "uncommitted")?;
        let second = crate::workspace::Workspace::open(&root.join("linked"))?.stage(&|| false)?;
        assert_ne!(first.stamp(), second.stamp());
        Ok(())
    }

    fn git(path: &Path, args: &[&str]) -> Result<(), crate::Failure> {
        let output = Command::new("git").current_dir(path).args(args).output()?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).into_owned().into())
        }
    }
}
