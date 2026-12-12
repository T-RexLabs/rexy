//! Private macOS sandbox files. A killed server skips Rust destructors.
//! The kernel releases its directory locks, so the next allocation can recover
//! the abandoned directories without a timer or a process ID check.

use std::{
    fs::{self, File, TryLockError},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

const RANDOM_BYTES: usize = 24;
const PREFIX: &str = "run-";

pub(crate) struct Directory {
    // Drop in this order so the lock covers normal removal too.
    temporary: tempfile::TempDir,
    _lease: File,
}

impl Directory {
    pub(crate) fn new() -> io::Result<Self> {
        Self::in_parent(&std::env::temp_dir())
    }

    fn in_parent(parent: &Path) -> io::Result<Self> {
        // The rexy-stage- prefix also excludes this tree from workspace reads.
        let uid = rustix::process::geteuid().as_raw();
        let root = parent.join(format!("rexy-stage-v1-{uid}"));
        match fs::DirBuilder::new().mode(0o700).create(&root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }

        // Serialize creation and recovery, never VM execution. A concurrent
        // sweep must not see a new directory before its owner locks it.
        let registry = open_private(&root)?;
        registry.lock()?;
        recover(&root)?;
        let temporary = tempfile::Builder::new()
            .prefix(PREFIX)
            .rand_bytes(RANDOM_BYTES)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?;
        let lease = open_private(temporary.path())?;
        lease.try_lock()?;
        Ok(Self {
            temporary,
            _lease: lease,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        self.temporary.path()
    }
}

fn open_private(path: &Path) -> io::Result<File> {
    let flags = rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::NOFOLLOW;
    let file = File::options()
        .read(true)
        .custom_flags(i32::try_from(flags.bits()).map_err(io::Error::other)?)
        .open(path)?;
    let metadata = file.metadata()?;
    if metadata.uid() != rustix::process::geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The sandbox temporary directory must be private",
        ));
    }
    Ok(file)
}

fn recover(root: &Path) -> io::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.as_encoded_bytes().strip_prefix(PREFIX.as_bytes()) else {
            continue;
        };
        if id.len() != RANDOM_BYTES || !id.iter().all(u8::is_ascii_alphanumeric) {
            continue;
        }
        let path = entry.path();
        // A live owner can finish and remove its directory during this scan.
        match recover_one(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    Ok(())
}

fn recover_one(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Ok(());
    }
    let lease = open_private(path)?;
    match lease.try_lock() {
        Ok(()) => fs::remove_dir_all(path),
        Err(TryLockError::WouldBlock) => Ok(()),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::symlink, process::Command};

    #[test]
    fn recovers_interrupted_launch_while_another_owner_is_live() -> io::Result<()> {
        const CHILD: &str = "REXY_TEST_SCRATCH_CHILD";
        if let Some(parent) = std::env::var_os(CHILD) {
            let run = Directory::in_parent(Path::new(&parent))?;
            fs::create_dir(run.path().join("workspace"))?;
            fs::write(run.path().join("initramfs"), b"guest")?;
            // Skip Rust destructors, just as a forced server exit does.
            std::process::exit(0);
        }

        let temp = tempfile::tempdir()?;
        let live = Directory::in_parent(temp.path())?;
        let path = live.path().to_owned();
        let root = path.parent().ok_or_else(|| io::Error::other("no root"))?;
        fs::write(path.join("initramfs"), b"active")?;
        let status = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "scratch::tests::recovers_interrupted_launch_while_another_owner_is_live",
            ])
            .env(CHILD, temp.path())
            .status()?;
        assert!(status.success());
        assert_eq!(fs::read_dir(root)?.count(), 2);

        for _ in 0..3 {
            let next = Directory::in_parent(temp.path())?;
            assert_eq!(fs::read_dir(root)?.count(), 2);
            assert_eq!(fs::read(path.join("initramfs"))?, b"active");
            assert!(next.path().is_dir());
        }
        drop(live);
        assert_eq!(fs::read_dir(root)?.count(), 0);
        Ok(())
    }

    #[test]
    fn leaves_unrelated_paths_and_symlinks_alone() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let first = Directory::in_parent(temp.path())?;
        let root = first
            .path()
            .parent()
            .ok_or_else(|| io::Error::other("no root"))?
            .to_owned();
        drop(first);
        let unrelated = root.join("other");
        fs::create_dir(&unrelated)?;
        let outside = temp.path().join("rexy-vm-legacy");
        fs::create_dir(&outside)?;
        let link = root.join(format!("{PREFIX}{}", "x".repeat(RANDOM_BYTES)));
        symlink(&outside, &link)?;
        drop(Directory::in_parent(temp.path())?);
        assert!(unrelated.is_dir());
        assert!(link.is_symlink());
        assert!(outside.is_dir());

        fs::remove_dir_all(&root)?;
        symlink(&outside, &root)?;
        assert!(Directory::in_parent(temp.path()).is_err());
        assert_eq!(fs::read_dir(outside)?.count(), 0);
        Ok(())
    }
}
