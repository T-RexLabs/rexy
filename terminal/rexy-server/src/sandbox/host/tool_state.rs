//! Private command state with read-only access to mise's operator decisions.

use std::{
    env, fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

pub(super) struct ToolState {
    pub(super) private: tempfile::TempDir,
    pub(super) read_only: Vec<PathBuf>,
}

impl ToolState {
    pub(super) fn new(working: &Path) -> io::Result<Self> {
        let home = env::home_dir();
        let setting = |name| {
            let path = PathBuf::from(env::var_os(name)?);
            if path.as_os_str().is_empty() {
                return None;
            }
            if let Ok(rest) = path.strip_prefix("~") {
                return Some(home.as_ref()?.join(rest));
            }
            Some(working.join(path))
        };
        let source = setting("MISE_STATE_DIR")
            .or_else(|| setting("XDG_STATE_HOME").map(|dir| dir.join("mise")))
            .or_else(|| home.map(|dir| dir.join(".local/state/mise")));
        Self::with_mise_state(source.as_deref())
    }

    fn with_mise_state(source: Option<&Path>) -> io::Result<Self> {
        let private = tempfile::tempdir()?;
        let scratch = private.path().join("mise-state");
        fs::create_dir(&scratch)?;
        let mut read_only = Vec::new();
        if let Some(source) = source {
            // Let mise interpret its own symlinks, hashes and ignore records.
            // Protect their targets even when the operator uses a writable temp directory.
            for name in ["trusted-configs", "ignored-configs"] {
                let target = match source.join(name).canonicalize() {
                    Ok(target) => target,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                };
                symlink(&target, scratch.join(name))?;
                read_only.push(target);
            }
        }
        Ok(Self { private, read_only })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::host::{configured_process, HostCommand};

    #[test]
    fn mise_decisions_are_visible_and_read_only_in_a_writable_workspace() -> io::Result<()> {
        if !super::super::tests::confinement() {
            return Ok(());
        }
        let workspace = tempfile::tempdir()?;
        let root = workspace.path().canonicalize()?;
        let source = root.join("operator-state");
        let trusted = source.join("trusted-configs");
        let ignored = source.join("ignored-configs");
        fs::create_dir_all(&trusted)?;
        fs::create_dir(&ignored)?;
        symlink(&root, trusted.join("project"))?;
        fs::write(ignored.join("entry"), "ignored")?;

        let state = ToolState::with_mise_state(Some(&source))?;
        let argv = [
            "/bin/sh".into(),
            "-ec".into(),
            r#"
            test -L "$MISE_STATE_DIR/trusted-configs/project"
            test "$(cat "$MISE_STATE_DIR/ignored-configs/entry")" = ignored
            if touch "$MISE_STATE_DIR/trusted-configs/grant"; then exit 1; fi
            if rm "$MISE_STATE_DIR/ignored-configs/entry"; then exit 1; fi
            touch "$MISE_STATE_DIR/private"
        "#
            .into(),
        ];
        let command = HostCommand {
            #[cfg(target_os = "macos")]
            loopback: false,
            user_config: None,
            git_write: false,
            workspace: &root,
            directory: ".",
            argv: &argv,
            network: false,
        };
        let output = configured_process(&command, &root, &state).output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!trusted.join("grant").exists());
        assert!(!source.join("private").exists());
        assert_eq!(fs::read(ignored.join("entry"))?, b"ignored");
        Ok(())
    }
}
