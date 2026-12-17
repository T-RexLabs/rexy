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

    /// Resolve credentials last. The value stays in memory for redaction,
    /// never in the command policy, arguments, or progress updates.
    pub(super) fn configure(
        &self,
        process: &mut std::process::Command,
        grant: &crate::sandbox::user_config::Grant,
    ) -> io::Result<Option<String>> {
        if let (Some(name), Some(directory)) = (&grant.config_env, &grant.directory) {
            if grant.writable_copy {
                let target = self.private.path().join("config");
                copy_config(directory, &target)?;
                process.env(name, target);
            } else {
                process.env(name, directory);
            }
        }
        if grant.directory.is_none() {
            process
                .env("HOME", self.private.path())
                .env("XDG_CONFIG_HOME", self.private.path().join(".config"));
        }
        let Some(name) = &grant.token_env else {
            return Ok(None);
        };
        let value = env::var(name)
            .ok()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| io::Error::other("Configured token is unavailable"))?;
        process.env(name, &value);
        Ok(Some(value))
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

/// Copy a small settings tree without following links. Open children relative
/// to their parent handle and bound both the entry count and the bytes read.
fn copy_config(source: &Path, target: &Path) -> io::Result<()> {
    use rustix::fs::{open, openat, Dir, Mode, OFlags};
    use std::{
        ffi::OsStr,
        io::Read,
        os::unix::{ffi::OsStrExt, fs::MetadataExt},
    };
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let root = open(source, flags | OFlags::DIRECTORY, Mode::empty())?;
    let mut pending = vec![(root, target.to_owned())];
    let mut entries = 256_u16;
    let mut bytes = 8 * 1024 * 1024_u64;
    while let Some((parent, destination)) = pending.pop() {
        fs::create_dir(&destination)?;
        for entry in Dir::read_from(&parent)? {
            let entry = entry?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            entries = entries
                .checked_sub(1)
                .ok_or_else(|| io::Error::other("Too many configuration entries"))?;
            let path = destination.join(OsStr::from_bytes(name.to_bytes()));
            let fd = openat(&parent, name, flags, Mode::empty())?;
            let file = fs::File::from(fd);
            let meta = file.metadata()?;
            if meta.is_dir() {
                pending.push((file.into(), path));
            } else if meta.is_file() && meta.nlink() == 1 {
                let mut out = fs::File::create_new(path)?;
                let written = io::copy(&mut file.take(bytes + 1), &mut out)?;
                bytes = bytes
                    .checked_sub(written)
                    .ok_or_else(|| io::Error::other("Configuration copy exceeds 8 MiB"))?;
            } else {
                return Err(io::Error::other("Unsupported configuration entry"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::host::{configured_process, HostCommand};

    #[test]
    fn configuration_copies_reject_links_and_oversized_files() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("settings");
        fs::create_dir(&source)?;
        let file = source.join("file");
        symlink("/dev/null", &file)?;
        assert!(copy_config(&source, &root.path().join("link")).is_err());
        fs::remove_file(&file)?;
        fs::File::create_new(file)?.set_len(8 * 1024 * 1024 + 1)?;
        assert!(copy_config(&source, &root.path().join("large")).is_err());
        Ok(())
    }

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
            tools: None,
            user_config: None,
            git_write: false,
            workspace: &root,
            directory: ".",
            argv: &argv,
            network: false,
        };
        let output = configured_process(&command, &root, &state)?.output()?;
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
