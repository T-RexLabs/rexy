use super::{open_directory, open_regular, plain, valid_path, Workspace};
#[cfg(target_os = "macos")]
use crate::scratch::Directory as TempDir;
use cap_std::fs::Dir;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
#[cfg(not(target_os = "macos"))]
use tempfile::TempDir;

const MAX_ENTRIES: usize = 16_384;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 384 * 1024 * 1024;

#[derive(Debug)]
enum Limit {
    Entries,
    File,
    Total,
}

impl Limit {
    fn error(self) -> io::Error {
        io::Error::new(io::ErrorKind::FileTooLarge, self)
    }

    fn code(&self) -> &'static str {
        match self {
            Self::Entries => "workspace_staging_exceeds_16384_entries",
            Self::File => "workspace_staging_file_exceeds_64_mib",
            Self::Total => "workspace_staging_total_exceeds_384_mib",
        }
    }
}

impl std::fmt::Display for Limit {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::Entries => "Workspace snapshot exceeds 16,384 entries",
            Self::File => "A snapshot file exceeds 64 MiB",
            Self::Total => "Workspace snapshot exceeds 384 MiB",
        })
    }
}

impl std::error::Error for Limit {}

pub(crate) fn staging_failure(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::FileTooLarge => error
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<Limit>())
            .map_or("workspace_staging_limit", Limit::code),
        io::ErrorKind::Interrupted => "workspace_staging_interrupted",
        io::ErrorKind::StorageFull => "workspace_staging_storage_full",
        _ => "workspace_staging_failed",
    }
}

/// Byte hashes from the same filtered copy that produced the snapshot stamp.
#[derive(serde::Serialize)]
pub(crate) struct FileDigests {
    pub(crate) sha256: BTreeMap<String, String>,
    covers_all_staged_files: bool,
}

pub(crate) struct Snapshot {
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos")),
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
    #[cfg(target_os = "macos")]
    disposable: bool,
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
    pub(crate) fn is_disposable(&self) -> bool {
        self.disposable
    }

    /// Do not share writable cache state with other runs of this workspace.
    #[cfg(target_os = "macos")]
    pub(crate) fn into_disposable(mut self) -> Self {
        self.disposable = true;
        self
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Keep launch files beside the filtered tree, outside the guest input.
    #[cfg(target_os = "macos")]
    pub(crate) fn scratch(&self) -> io::Result<tempfile::TempDir> {
        tempfile::tempdir_in(self.root.path())
    }
}

#[cfg(not(target_os = "macos"))]
fn staging_root() -> io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("rexy-stage-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir()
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
            ignored: None,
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
        self.stage_with_digests(stop, &[])
            .map(|(snapshot, _)| snapshot)
    }

    pub(crate) fn stage_with_digests(
        &self,
        stop: &impl Fn() -> bool,
        names: &[&str],
    ) -> io::Result<(Snapshot, FileDigests)> {
        #[cfg(target_os = "macos")]
        let root = TempDir::new()?;
        #[cfg(not(target_os = "macos"))]
        let root = staging_root()?;
        let path = root.path().join("workspace");
        fs::create_dir(&path)?;
        let mut staging = Staging {
            entries: 0,
            bytes: 0,
            manifest: BTreeMap::new(),
            ignored: crate::workspace_git::ignored_untracked_paths(self.path(), stop),
            stop,
        };
        staging.directory(&self.root, ".", &path)?;
        let stamp = staging.stamp();
        let files = staging.file_digests(names);
        let snapshot = Snapshot {
            root,
            path,
            stamp,
            #[cfg(target_os = "macos")]
            disposable: false,
            #[cfg(target_os = "macos")]
            workspace: self.path.clone(),
        };
        Ok((snapshot, files))
    }
}

struct Staging<'a, F> {
    entries: usize,
    bytes: u64,
    manifest: BTreeMap<String, String>,
    ignored: Option<BTreeSet<String>>,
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
            if !valid_path(&relative)
                || self
                    .ignored
                    .as_ref()
                    .is_some_and(|ignored| ignored.contains(&relative))
            {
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
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Workspace staging was interrupted",
            ));
        }
        if self.entries == MAX_ENTRIES {
            return Err(Limit::Entries.error());
        }
        self.entries += 1;
        Ok(())
    }

    fn file(&mut self, parent: &Dir, name: &str, destination: &Path) -> io::Result<String> {
        let (mut source, metadata) = open_regular(parent, name).map_err(stage_error)?;
        let check_size = |size| {
            if size > MAX_FILE_BYTES {
                Err(Limit::File.error())
            } else if size > MAX_TOTAL_BYTES.saturating_sub(self.bytes) {
                Err(Limit::Total.error())
            } else {
                Ok(())
            }
        };
        check_size(metadata.len())?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        let mut digest = Sha256::new();
        let mut size = 0_u64;
        let mut buffer = [0; 16_384];
        loop {
            if (self.stop)() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Workspace staging was interrupted",
                ));
            }
            let count = source.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            check_size(size)?;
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

    fn file_digests(&self, names: &[&str]) -> FileDigests {
        let sha256: BTreeMap<_, _> = names
            .iter()
            .filter_map(|&name| {
                // Directory entries have no executable flag or content digest.
                let (_, hash) = self.manifest.get(name)?.split_once(':')?;
                Some((name.to_owned(), hash.to_owned()))
            })
            .collect();
        let covers_all_staged_files = !sha256.is_empty()
            && self
                .manifest
                .values()
                .filter(|stamp| *stamp != "dir")
                .count()
                == sha256.len();
        FileDigests {
            sha256,
            covers_all_staged_files,
        }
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

pub(super) fn build_output(name: &str) -> bool {
    matches!(
        name,
        "target" | "node_modules" | ".pnpm-store" | ".venv" | "__pycache__"
    )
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
    fn skips_ignored_artifacts_in_git_workspaces_and_keeps_source_files(
    ) -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let path = root.path().canonicalize()?;
        let git = |args: &[&str]| {
            crate::workspace_history::git::command(&path)
                .args(args)
                .status()
        };
        assert!(git(&["init", "-q"])?.success());
        fs::create_dir(path.join("build"))?;
        fs::create_dir(path.join("generated"))?;
        fs::write(path.join(".gitignore"), "/build/\n/generated/\n")?;
        fs::File::create(path.join("build/oversized"))?.set_len(MAX_FILE_BYTES + 1)?;
        fs::write(path.join("generated/tracked"), b"versioned input")?;
        fs::write(path.join("generated/untracked"), b"ignored output")?;
        assert!(git(&["add", "--force", "generated/tracked"])?.success());
        fs::write(path.join("new-source.rs"), b"unignored working file")?;
        let snapshot = Workspace::open(&path)?.stage(&|| false)?;
        assert!(!snapshot.path().join("build").exists());
        assert!(!snapshot.path().join("generated/untracked").exists());
        assert_eq!(
            fs::read(snapshot.path().join("generated/tracked"))?,
            b"versioned input"
        );
        assert_eq!(
            fs::read(snapshot.path().join("new-source.rs"))?,
            b"unignored working file"
        );
        Ok(())
    }

    #[test]
    fn skips_pnpm_store_and_reports_oversized_source() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join(".pnpm-store"))?;
        let large = root.path().join(".pnpm-store/blob");
        fs::File::create(&large)?.set_len(MAX_FILE_BYTES + 1)?;
        let workspace = Workspace::open(root.path())?;
        let snapshot = workspace.stage(&|| false)?;
        assert!(!snapshot.path().join(".pnpm-store").exists());
        fs::rename(large, root.path().join("input.bin"))?;
        let error = workspace
            .stage(&|| false)
            .err()
            .ok_or_else(|| io::Error::other("expected file limit"))?;
        assert!(error.to_string().contains("64 MiB"), "{error}");
        assert_eq!(
            staging_failure(&error),
            "workspace_staging_file_exceeds_64_mib"
        );
        assert_eq!(
            staging_failure(&Limit::Entries.error()),
            "workspace_staging_exceeds_16384_entries"
        );
        assert_eq!(
            staging_failure(&Limit::Total.error()),
            "workspace_staging_total_exceeds_384_mib"
        );
        Ok(())
    }

    #[test]
    fn named_hashes_bind_original_bytes_and_exclude_unrequested_files() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let input = root.path().join("input.csv");
        let original = [b'x'; 8192];
        fs::write(&input, original)?;
        fs::write(root.path().join(".env"), b"secret")?;
        fs::create_dir(root.path().join("data"))?;
        let workspace = Workspace::open(root.path())?;
        let names = ["input.csv", "data", ".env", "missing.txt"];
        let (snapshot, files) = workspace.stage_with_digests(&|| false, &names)?;
        assert!(files.covers_all_staged_files);
        assert_eq!(snapshot.stamp(), workspace.stage(&|| false)?.stamp());

        fs::write(root.path().join("other.csv"), b"unrelated")?;
        fs::write(&input, b"changed")?;
        let (_, updated) = workspace.stage_with_digests(&|| false, &names)?;
        assert!(!updated.covers_all_staged_files);
        assert_eq!(updated.sha256.len(), 1);
        assert_ne!(files.sha256, updated.sha256);
        assert_eq!(
            files.sha256,
            BTreeMap::from([(
                "input.csv".to_owned(),
                format!("{:x}", Sha256::digest(original))
            )])
        );
        Ok(())
    }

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
