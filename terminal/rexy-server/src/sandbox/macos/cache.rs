use crate::workspace::Snapshot;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Seek, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const CAPACITY: u64 = 4 * 1024 * 1024 * 1024;
const KEY_BYTES: u64 = 64;
const LOCK_ATTEMPTS: u32 = 20;
const LOCK_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(10);

pub(super) struct Disk {
    path: PathBuf,
    lease: Option<Lease>,
}

struct Lease {
    // Drop the attachment directory before releasing the workspace lock.
    attachment: tempfile::TempDir,
    lock: File,
    parked: PathBuf,
    key: String,
}

impl Disk {
    pub(super) fn scratch(directory: &Path) -> io::Result<Self> {
        let path = directory.join("cache");
        create(&path)?;
        Ok(Self { path, lease: None })
    }

    pub(super) fn for_workspace(
        root: &Path,
        snapshot: &Snapshot,
        guest: &str,
        scratch: &Path,
    ) -> io::Result<Self> {
        let workspace = snapshot.workspace().canonicalize()?;
        if root.starts_with(&workspace) {
            return Err(io::Error::other(
                "The development cache must be outside the workspace.",
            ));
        }
        if snapshot.is_disposable() || snapshot.external_input().try_exists()? {
            return Self::scratch(scratch);
        }
        let metadata = fs::metadata(&workspace)?;
        let mut identity = Sha256::new();
        identity.update(workspace.as_os_str().as_encoded_bytes());
        identity.update(metadata.dev().to_le_bytes());
        identity.update(metadata.ino().to_le_bytes());
        let workspace_key = format!("{:x}", identity.finalize());
        let parked = root.join(format!("{workspace_key}.parked"));
        let lock = OpenOptions::new()
            .mode(0o600)
            .custom_flags(nofollow()?)
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(format!("{workspace_key}.lock")))?;
        validate_private(&lock.metadata()?)?;
        if !acquire(&lock)? {
            return Self::scratch(scratch);
        }

        let mut identity = Sha256::new();
        identity.update(guest);
        identity.update(snapshot.stamp());
        let key = format!("{:x}", identity.finalize());
        let mut recorded = Vec::new();
        (&lock).take(KEY_BYTES + 1).read_to_end(&mut recorded)?;
        let reusable = recorded == key.as_bytes()
            && fs::symlink_metadata(&parked).is_ok_and(|metadata| {
                validate_private(&metadata).is_ok() && metadata.len() == CAPACITY
            });
        lock.set_len(0)?;
        lock.sync_data()?;

        let prefix = format!("{workspace_key}.attach-");
        // Allocate before cleaning up: neither the name nor the inode of a
        // surviving attachment may be recycled into this launch.
        let attachment = tempfile::Builder::new()
            .prefix(&prefix)
            .rand_bytes(24)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?;
        let path = attachment.path().join("disk");
        if reusable {
            fs::rename(&parked, &path)?;
        } else {
            create(&path)?;
            remove_if_present(&parked)?;
        }
        // The legacy fixed attachment name must never point to a new disk.
        remove_if_present(&root.join(format!("{workspace_key}.img")))?;
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if entry.path() != attachment.path()
                && entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(prefix.as_bytes())
            {
                remove_if_present(&entry.path())?;
            }
        }
        Ok(Self {
            path,
            lease: Some(Lease {
                attachment,
                lock,
                parked,
                key,
            }),
        })
    }

    pub(super) fn confirm(&mut self) -> io::Result<()> {
        if let Some(lease) = &mut self.lease {
            // Only a collected launch may park its image. Publish the receipt
            // last; an interrupted publication is a cold miss.
            fs::rename(lease.attachment.path().join("disk"), &lease.parked)?;
            lease.lock.rewind()?;
            lease.lock.write_all(lease.key.as_bytes())?;
            lease.lock.sync_data()?;
        }
        Ok(())
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

/// Takes the workspace cache lock, or reports that another launch holds it.
///
/// A process spawned concurrently elsewhere in the server can briefly inherit
/// the lock descriptor before its exec closes it. A short bounded wait keeps
/// that window from forcing a cold scratch disk; a real holder still falls back.
fn acquire(lock: &File) -> io::Result<bool> {
    for attempt in 0..LOCK_ATTEMPTS {
        match lock.try_lock() {
            Ok(()) => return Ok(true),
            Err(TryLockError::WouldBlock) if attempt + 1 < LOCK_ATTEMPTS => {
                std::thread::sleep(LOCK_RETRY_DELAY);
            }
            Err(TryLockError::WouldBlock) => return Ok(false),
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
    Ok(false)
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn create(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(path)?
        .set_len(CAPACITY)
}

fn nofollow() -> io::Result<i32> {
    i32::try_from(rustix::fs::OFlags::NOFOLLOW.bits()).map_err(io::Error::other)
}

fn validate_private(metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.is_file()
        && metadata.nlink() == 1
        && metadata.permissions().mode().trailing_zeros() >= 6
    {
        Ok(())
    } else {
        Err(io::Error::other(
            "Expected a private regular development cache file.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

    fn marker(path: &Path) -> io::Result<[u8; 4]> {
        let mut bytes = [0; 4];
        File::open(path)?.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    #[test]
    fn disposable_snapshot_neither_reads_nor_updates_workspace_cache() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let cache = root.path().join("cache");
        let project = root.path().join("project");
        fs::create_dir(&cache)?;
        fs::create_dir(&project)?;
        let workspace = Workspace::open(&project)?;
        let ordinary = workspace.stage(&|| false)?;
        let disposable = workspace.stage(&|| false)?.into_disposable();
        assert_eq!(ordinary.stamp(), disposable.stamp());

        let scratch = tempfile::tempdir_in(root.path())?;
        {
            let mut cached = Disk::for_workspace(&cache, &ordinary, "guest", scratch.path())?;
            OpenOptions::new()
                .write(true)
                .open(cached.path())?
                .write_all(b"warm")?;
            cached.confirm()?;
        }
        {
            let mut isolated = Disk::for_workspace(&cache, &disposable, "guest", scratch.path())?;
            assert_eq!(isolated.path().parent(), Some(scratch.path()));
            assert_eq!(marker(isolated.path())?, [0; 4]);
            OpenOptions::new()
                .write(true)
                .open(isolated.path())?
                .write_all(b"test")?;
            isolated.confirm()?;
        }
        let cached = Disk::for_workspace(&cache, &ordinary, "guest", scratch.path())?;
        assert_eq!(marker(cached.path())?, *b"warm");
        Ok(())
    }

    #[test]
    fn cache_reuse_requires_the_same_guest_workspace_and_snapshot() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let cache = root.path().join("cache");
        let project = root.path().join("project");
        let second = root.path().join("second");
        for directory in [&cache, &project, &second] {
            fs::create_dir(directory)?;
        }
        fs::write(project.join("input"), "original")?;
        fs::write(second.join("input"), "original")?;
        let workspace = Workspace::open(&project)?;
        let snapshot = workspace.stage(&|| false)?;
        {
            let scratch = tempfile::tempdir_in(root.path())?;
            let mut disk = Disk::for_workspace(&cache, &snapshot, "guest", scratch.path())?;
            OpenOptions::new()
                .write(true)
                .open(disk.path())?
                .write_all(b"warm")?;
            disk.confirm()?;
        }

        let reuse_scratch = tempfile::tempdir_in(root.path())?;
        let reused = Disk::for_workspace(&cache, &snapshot, "guest", reuse_scratch.path())?;
        assert_eq!(marker(reused.path())?, *b"warm");
        let old_path = reused.path().to_owned();

        {
            let scratch = tempfile::tempdir_in(root.path())?;
            let competing = Disk::for_workspace(&cache, &snapshot, "guest", scratch.path())?;
            assert_ne!(competing.path(), reused.path());
            assert_eq!(marker(competing.path())?, [0; 4]);
        }

        {
            let scratch = tempfile::tempdir_in(root.path())?;
            let other = Workspace::open(&second)?.stage(&|| false)?;
            let separate = Disk::for_workspace(&cache, &other, "guest", scratch.path())?;
            assert_ne!(separate.path(), reused.path());
            assert_eq!(marker(separate.path())?, [0; 4]);
        }

        // Model abrupt broker death: the lease releases, but filesystem
        // cleanup does not run. An earlier VM might already have the disk
        // open, or it might still try to open the original pathname.
        let mut retained = fs::File::open(&old_path)?;
        let old_inode = retained.metadata()?.ino();
        let Lease {
            attachment, lock, ..
        } = reused
            .lease
            .ok_or_else(|| io::Error::other("Missing workspace cache lease"))?;
        let _abandoned = attachment.keep();
        drop(lock);
        drop(reuse_scratch);
        assert_eq!(marker(&old_path)?, *b"warm");

        {
            let scratch = tempfile::tempdir_in(root.path())?;
            let mut replacement = Disk::for_workspace(&cache, &snapshot, "guest", scratch.path())?;
            assert_ne!(replacement.path(), old_path);
            assert_ne!(fs::metadata(replacement.path())?.ino(), old_inode);
            assert_eq!(fs::metadata(replacement.path())?.len(), CAPACITY);
            assert!(!old_path.try_exists()?);
            let mut bytes = [0; 4];
            retained.read_exact(&mut bytes)?;
            assert_eq!(bytes, *b"warm");
            drop(retained);
            assert_eq!(marker(replacement.path())?, [0; 4]);
            OpenOptions::new()
                .write(true)
                .open(replacement.path())?
                .write_all(b"warm")?;
            replacement.confirm()?;
        }

        fs::write(project.join("input"), "changed")?;
        let edited = workspace.stage(&|| false)?;
        let scratch = tempfile::tempdir_in(root.path())?;
        let cold = Disk::for_workspace(&cache, &edited, "guest", scratch.path())?;
        assert_ne!(cold.path(), old_path);
        assert!(!old_path.try_exists()?);
        assert_eq!(marker(cold.path())?, [0; 4]);
        Ok(())
    }
}
