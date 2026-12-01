use super::{open_directory, open_regular, plain, valid_path, Workspace};
use cap_std::fs::Dir;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const MAX_ENTRIES: usize = 16_384;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 384 * 1024 * 1024;

pub(crate) struct Snapshot {
    #[cfg_attr(
        not(target_os = "linux"),
        expect(
            dead_code,
            reason = "Owns the staged files until result collection ends"
        )
    )]
    root: TempDir,
    path: PathBuf,
    stamp: String,
    #[cfg(target_os = "macos")]
    workspace: PathBuf,
}

impl Snapshot {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn relay_socket(&self) -> std::path::PathBuf {
        self.root.path().join("https.sock")
    }

    pub(crate) fn external_input(&self) -> std::path::PathBuf {
        self.path.join(".rexy-input")
    }

    pub(crate) fn stamp(&self) -> &str {
        &self.stamp
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn workspace(&self) -> &Path {
        &self.workspace
    }
}

impl Workspace {
    pub(crate) fn copy_external_input(
        &self,
        name: Option<&str>,
        snapshot: &Snapshot,
        stop: &impl Fn() -> bool,
    ) -> io::Result<()> {
        let destination = snapshot.external_input();
        fs::create_dir(&destination)?;
        let mut staging = Staging {
            entries: 0,
            bytes: 0,
            manifest: BTreeMap::new(),
            stop,
        };
        if let Some(name) = name {
            staging.file(&self.root, name, &destination.join(name))?;
        } else {
            staging.directory(&self.root, ".", &destination)?;
        }
        Ok(())
    }

    pub(crate) fn stage(&self, stop: &impl Fn() -> bool) -> io::Result<Snapshot> {
        let mut staging_directory = tempfile::Builder::new();
        staging_directory.prefix("rexy-stage-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            staging_directory.permissions(fs::Permissions::from_mode(0o700));
        }
        let root = staging_directory.tempdir()?;
        let path = root.path().join("workspace");
        fs::create_dir(&path)?;
        let mut staging = Staging {
            entries: 0,
            bytes: 0,
            manifest: BTreeMap::new(),
            stop,
        };
        staging.directory(&self.root, ".", &path)?;
        let stamp = staging.stamp();
        Ok(Snapshot {
            root,
            path,
            stamp,
            #[cfg(target_os = "macos")]
            workspace: self.path.clone(),
        })
    }
}

struct Staging<'a, F> {
    entries: usize,
    bytes: u64,
    manifest: BTreeMap<String, String>,
    stop: &'a F,
}

impl<F: Fn() -> bool> Staging<'_, F> {
    fn directory(&mut self, source: &Dir, prefix: &str, destination: &Path) -> io::Result<()> {
        for entry in source.entries()? {
            self.progress()?;
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let relative = if prefix == "." {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            if !valid_path(&relative) {
                continue;
            }
            let metadata = source.symlink_metadata(name)?;
            if !plain(&metadata) {
                continue;
            }
            let target = destination.join(name);
            if metadata.is_dir() && !build_output(name) {
                let child = open_directory(source, name).map_err(stage_error)?;
                fs::create_dir(&target)?;
                self.directory(&child, &relative, &target)?;
                self.manifest.insert(relative, "dir".into());
            } else if metadata.is_file() && cap_fs_ext::MetadataExt::nlink(&metadata) == 1 {
                let stamp = self.file(source, name, &target)?;
                self.manifest.insert(relative, stamp);
            }
        }
        Ok(())
    }

    fn progress(&mut self) -> io::Result<()> {
        if (self.stop)() {
            return Err(io::Error::other("Workspace staging was interrupted"));
        }
        if self.entries == MAX_ENTRIES {
            return Err(io::Error::other(
                "Workspace staging reached its entry limit",
            ));
        }
        self.entries += 1;
        Ok(())
    }

    fn file(&mut self, parent: &Dir, name: &str, destination: &Path) -> io::Result<String> {
        let (mut source, metadata) = open_regular(parent, name).map_err(stage_error)?;
        let limit = MAX_TOTAL_BYTES
            .saturating_sub(self.bytes)
            .min(MAX_FILE_BYTES);
        if metadata.len() > limit {
            return Err(io::Error::other("Workspace staging reached its byte limit"));
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        let mut digest = Sha256::new();
        let mut size = 0_u64;
        let mut buffer = [0; 16_384];
        loop {
            if (self.stop)() {
                return Err(io::Error::other("Workspace staging was interrupted"));
            }
            let count = source.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            if size > limit {
                return Err(io::Error::other("Workspace staging reached its byte limit"));
            }
            digest.update(&buffer[..count]);
            file.write_all(&buffer[..count])?;
        }

        let after = source.metadata()?;
        if size != metadata.len() || metadata.modified().ok() != after.modified().ok() {
            return Err(io::Error::other("A workspace file changed during staging"));
        }
        #[cfg(unix)]
        let executable = set_file_permissions(&file, &metadata)?;
        #[cfg(not(unix))]
        let executable = false;
        self.bytes += size;
        Ok(format!("{executable}:{:x}", digest.finalize()))
    }

    fn stamp(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(b"rexy workspace snapshot v1\0");
        for (path, stamp) in &self.manifest {
            digest.update(path.as_bytes());
            digest.update(b"\0");
            digest.update(stamp.as_bytes());
            digest.update(b"\0");
        }
        format!("{:x}", digest.finalize())
    }
}

fn build_output(name: &str) -> bool {
    matches!(name, "target" | "node_modules" | ".venv" | "__pycache__")
}

fn stage_error(error: super::Error) -> io::Error {
    io::Error::other(error.code())
}

#[cfg(unix)]
fn set_file_permissions(file: &fs::File, metadata: &cap_std::fs::Metadata) -> io::Result<bool> {
    use cap_fs_ext::OsMetadataExt;
    use std::os::unix::fs::PermissionsExt;
    let executable = metadata.mode() & 0o111 != 0;
    let mode = if executable { 0o700 } else { 0o600 };
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    Ok(executable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_binary_files_and_tracks_preimages_without_copying_private_files() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("src"))?;
        fs::create_dir(root.path().join("target"))?;
        fs::write(root.path().join("src/blob"), [0, 1, 2])?;
        fs::write(root.path().join(".env"), b"fixture private value")?;
        fs::write(root.path().join("target/build"), b"old output")?;
        fs::hard_link(root.path().join(".env"), root.path().join("alias"))?;
        let workspace = Workspace::open(root.path())?;
        let old = workspace.stage(&|| false)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let private = old
                .path()
                .parent()
                .ok_or_else(|| io::Error::other("Missing staging root"))?;
            assert_eq!(private.metadata()?.permissions().mode() & 0o077, 0);
        }
        assert_eq!(fs::read(old.path().join("src/blob"))?, [0, 1, 2]);
        for name in [".env", "alias", "target"] {
            assert!(!old.path().join(name).exists());
        }

        fs::write(root.path().join(".env"), b"updated private value")?;
        assert_eq!(workspace.stage(&|| false)?.stamp(), old.stamp());
        fs::write(root.path().join("src/blob"), [2, 1, 0])?;
        assert_ne!(workspace.stage(&|| false)?.stamp(), old.stamp());
        assert_eq!(fs::read(old.path().join("src/blob"))?, [0, 1, 2]);
        Ok(())
    }
}
