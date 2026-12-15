//! Bind an authorization to one invocation in the workspace repository.
//! Recheck immediately before launch, including after a server restart.

use super::{Repository, TIME_LIMIT};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
    time::Instant,
};

const INVALID: &str = "workspace_git_write_metadata_unavailable";
const MAX_FILE: u64 = 64 * 1024 * 1024;

pub(crate) fn write_binding(
    workspace: &Path,
    directory: &str,
    argv: &[String],
) -> Result<String, &'static str> {
    let git = workspace.join(".git");
    if !git.symlink_metadata().is_ok_and(|info| info.is_dir())
        || workspace.join(directory).canonicalize().as_deref().ok() != Some(workspace)
        || git.join("commondir").try_exists().map_err(|_| INVALID)?
    {
        return Err("workspace_git_write_requires_repository_root");
    }
    let started = Instant::now();
    let stop = || started.elapsed() >= TIME_LIMIT;
    let repo = Repository::find(workspace, ".")?;
    repo.validate(&stop)?;
    repo.check_write_config(&stop)?;

    let mut digest = Sha256::new();
    digest.update(b"rexy-host-git-v1");
    digest.update(serde_json::to_vec(&(workspace, directory, argv)).map_err(|_| INVALID)?);
    let head = git.join("HEAD");
    if head.metadata().map_err(|_| INVALID)?.len() > 4096 {
        return Err(INVALID);
    }
    let value = fs::read_to_string(head).map_err(|_| INVALID)?;
    digest.update(value.as_bytes());
    if let Some(reference) = value.trim_end().strip_prefix("ref: ") {
        if !reference.starts_with("refs/heads/") || !crate::workspace::valid_path(reference) {
            return Err(INVALID);
        }
        hash_file(&mut digest, &git.join(reference))?;
    }
    for name in ["index", "config", "config.worktree", "packed-refs"] {
        hash_file(&mut digest, &git.join(name))?;
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn hash_file(digest: &mut Sha256, path: &Path) -> Result<(), &'static str> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_FILE => {
            digest.update(meta.len().to_le_bytes());
            let file = File::open(path).map_err(|_| INVALID)?;
            let read = io::copy(&mut file.take(MAX_FILE + 1), digest).map_err(|_| INVALID)?;
            if read != meta.len() {
                return Err(INVALID);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            digest.update(u64::MAX.to_le_bytes());
        }
        _ => return Err(INVALID),
    }
    Ok(())
}

// Local configuration must not select command helpers in the writable process.
// Override hooks and filesystem monitoring on Git's own command line.
pub(super) fn supported_key(key: &str) -> bool {
    if let Some((section, name)) = key.rsplit_once('.') {
        if section.starts_with("branch.") {
            return matches!(
                name,
                "remote" | "merge" | "rebase" | "pushremote" | "description"
            );
        }
        if section.starts_with("remote.") {
            return matches!(name, "url" | "fetch" | "pushurl" | "push" | "tagopt");
        }
    }
    matches!(
        key,
        "" | "core.repositoryformatversion"
            | "core.filemode"
            | "core.bare"
            | "core.logallrefupdates"
            | "core.ignorecase"
            | "core.precomposeunicode"
            | "core.autocrlf"
            | "core.eol"
            | "core.symlinks"
            | "core.hookspath"
            | "core.fsmonitor"
            | "core.untrackedcache"
            | "user.name"
            | "user.email"
            | "user.signingkey"
            | "commit.gpgsign"
            | "pull.rebase"
            | "pull.ff"
            | "push.default"
            | "init.defaultbranch"
            | "extensions.objectformat"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn require_local_metadata_and_reject_custom_helpers() -> Result<(), crate::Failure> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let bind = |directory| {
            write_binding(
                &root,
                directory,
                &["git".into(), "add".into(), "file".into()],
            )
        };
        let git = |args: &[&str]| Command::new("git").current_dir(&root).args(args).status();
        assert!(bind(".").is_err());
        assert!(git(&["init", "-q", "-b", "main"])?.success());
        let original = bind(".")?;
        fs::create_dir(root.join("subdir"))?;
        assert!(bind("subdir").is_err());
        assert!(git(&["config", "user.name", "Operator"])?.success());
        assert_ne!(original, bind(".")?);
        assert!(git(&["config", "core.sshCommand", "helper"])?.success());
        assert!(bind(".").is_err());
        Ok(())
    }
}
