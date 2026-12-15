//! Explicit workspace configuration trust, local to the selected state directory.

use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub(crate) struct Entry {
    marker: PathBuf,
    workspace: PathBuf,
}

impl Entry {
    pub(crate) fn new(state: Option<&Path>, workspace: &Path) -> io::Result<Self> {
        let workspace = workspace.canonicalize()?;
        let metadata = fs::metadata(&workspace)?;
        if !metadata.is_dir() {
            return Err(io::Error::other("Choose a workspace directory."));
        }
        let mut identity = Sha256::new();
        identity.update(b"rexy-workspace-trust-v1\0");
        identity.update(workspace.as_os_str().as_encoded_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            identity.update(metadata.dev().to_le_bytes());
            identity.update(metadata.ino().to_le_bytes());
        }
        // Also distinguish a replaced directory where creation time is
        // available. Unix has device/inode identity if birth time is absent.
        if let Ok(created) = metadata.created() {
            identity.update(format!("{created:?}"));
        } else if !cfg!(unix) {
            return Err(io::Error::other("Workspace identity is unavailable."));
        }
        let root = state.map_or_else(rexy_protocol::state::default_state_dir, |path| {
            Ok(path.into())
        })?;
        let marker = root
            .join("workspace-trust")
            .join(format!("{:x}", identity.finalize()));
        Ok(Self { marker, workspace })
    }

    /// The state directory is user state, not a marker controlled by the project.
    fn external_location(&self, directory: &Path) -> io::Result<bool> {
        let absolute = std::path::absolute(directory)?;
        for ancestor in absolute.ancestors() {
            match ancestor.canonicalize() {
                Ok(path) => return Ok(!path.starts_with(&self.workspace)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(false)
    }

    pub(crate) fn trusted(&self) -> io::Result<bool> {
        let Some(directory) = self.marker.parent() else {
            return Ok(false);
        };
        if !self.external_location(directory)? {
            return Ok(false);
        }
        match directory.canonicalize() {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        }
        match fs::symlink_metadata(&self.marker) {
            Ok(metadata)
                if metadata.is_file()
                    && !metadata.file_type().is_symlink()
                    && metadata.len() == 11 =>
            {
                let mut contents = Vec::new();
                fs::File::open(&self.marker)?
                    .take(12)
                    .read_to_end(&mut contents)?;
                Ok(contents == b"trusted-v1\n")
            }
            Ok(_) => Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn remember(&self) -> io::Result<()> {
        let directory = self
            .marker
            .parent()
            .ok_or_else(|| io::Error::other("Invalid trust location"))?;
        if !self.external_location(directory)? {
            return Err(io::Error::other(
                "Store workspace trust outside the workspace.",
            ));
        }
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(directory)?;
        if !self.external_location(directory)? {
            return Err(io::Error::other(
                "Store workspace trust outside the workspace.",
            ));
        }
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(b"trusted-v1\n")?;
        file.flush()?;
        file.persist(&self.marker).map_err(|error| error.error)?;
        Ok(())
    }

    pub(crate) fn forget(&self) -> io::Result<()> {
        let Some(directory) = self.marker.parent() else {
            return Ok(());
        };
        if !self.external_location(directory)? {
            return Ok(());
        }
        match fs::remove_file(&self.marker) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_controlled_state_cannot_record_trust() -> io::Result<()> {
        let workspace = tempfile::tempdir()?;
        let state = workspace.path().join("state");
        let entry = Entry::new(Some(&state), workspace.path())?;
        assert!(entry.remember().is_err());
        assert!(!state.exists());
        fs::create_dir_all(state.join("workspace-trust"))?;
        fs::write(&entry.marker, b"trusted-v1\n")?;
        assert!(!entry.trusted()?);
        entry.forget()?;
        assert!(entry.marker.exists());
        Ok(())
    }

    #[test]
    fn trust_is_explicit_scoped_revocable_and_does_not_follow_replacement() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let state = root.path().join("state");
        let a = root.path().join("a");
        let b = root.path().join("b");
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        let entry = Entry::new(Some(&state), &a)?;
        assert!(!entry.trusted()?);
        entry.remember()?;
        assert!(Entry::new(Some(&state), &a)?.trusted()?);
        assert!(!Entry::new(Some(&state), &b)?.trusted()?);
        fs::rename(&a, root.path().join("old"))?;
        fs::create_dir(&a)?;
        assert!(!Entry::new(Some(&state), &a)?.trusted()?);
        entry.forget()?;
        assert!(!entry.trusted()?);
        entry.forget()?;
        Ok(())
    }
}
