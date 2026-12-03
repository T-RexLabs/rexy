use super::{open_directory, open_regular, require_visible_name, split_file, Workspace};
use cap_std::fs::{Dir, OpenOptions};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

pub(crate) const MAX_EDIT_BYTES: usize = 16 * 1024;
pub(crate) const MAX_REPLACEMENT_FILE_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Image {
    pub(crate) text: String,
    pub(crate) executable: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Patch {
    pub(crate) path: String,
    pub(crate) before: Option<Image>,
    pub(crate) after: Option<Image>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Apply {
    Applied,
    Stale,
    Interrupted(String),
}

impl Workspace {
    pub(crate) fn image(&self, path: &str) -> io::Result<Option<Image>> {
        let (directory, name) = self.target(path)?;
        image(&directory, name, MAX_EDIT_BYTES)
    }

    pub(crate) fn replacement_image(&self, path: &str) -> io::Result<Option<Image>> {
        let (directory, name) = self.target(path)?;
        image(&directory, name, MAX_REPLACEMENT_FILE_BYTES)
    }

    /// A missing ancestor is an absent creation target, not an unreadable file.
    /// Planning must not create directories, even for a reviewed proposal.
    pub(crate) fn edit_preimage(&self, path: &str, limit: usize) -> io::Result<Option<Image>> {
        let Some((directory, name)) = self.creation_target(path, false)? else {
            return Ok(None);
        };
        image(&directory, name, limit)
    }

    pub(crate) fn apply(&self, patch: &Patch, ticket: &str) -> io::Result<Apply> {
        let (directory, name) = if patch.before.is_none() && patch.after.is_some() {
            self.creation_target(&patch.path, true)?
                .ok_or_else(|| io::Error::other("Edit parent unavailable"))?
        } else {
            self.target(&patch.path)?
        };
        match image(&directory, name, MAX_REPLACEMENT_FILE_BYTES) {
            Ok(current) if current == patch.before => {}
            Ok(_) => return Ok(Apply::Stale),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => return Ok(Apply::Stale),
            Err(error) => return Err(error),
        }
        #[cfg(unix)]
        let mode = if patch.before.is_some() {
            use cap_fs_ext::OsMetadataExt;
            Some(open_regular(&directory, name).map_err(io_error)?.1.mode() & 0o777)
        } else {
            None
        };
        #[cfg(not(unix))]
        let mode = None;
        create_journal(&directory, ticket)?;
        let journal = open_directory(&directory, ticket).map_err(io_error)?;

        if let Some(after) = &patch.after {
            if let Err(error) = write_image(&journal, after, mode) {
                cleanup(&directory, &journal, ticket)?;
                return Err(error);
            }
        }
        if let Some(before) = &patch.before {
            if let Err(error) = directory.rename(name, &journal, "before") {
                cleanup(&directory, &journal, ticket)?;
                return if error.kind() == io::ErrorKind::NotFound {
                    Ok(Apply::Stale)
                } else {
                    Err(error)
                };
            }
            match image(&journal, "before", MAX_REPLACEMENT_FILE_BYTES) {
                Ok(Some(ref moved)) if moved == before => {}
                Ok(_) if restore(&journal, &directory, name).is_ok() => {
                    cleanup(&directory, &journal, ticket)?;
                    return Ok(Apply::Stale);
                }
                _ => return Ok(recovery_notice(&patch.path, ticket)),
            }
        }
        let publish = if patch.after.is_some() {
            journal.hard_link("after", &directory, name)
        } else {
            Ok(())
        };
        if let Err(error) = publish {
            if patch.before.is_some() && restore(&journal, &directory, name).is_err() {
                return Ok(recovery_notice(&patch.path, ticket));
            }
            cleanup(&directory, &journal, ticket)?;
            return if error.kind() == io::ErrorKind::AlreadyExists {
                Ok(Apply::Stale)
            } else {
                Err(error)
            };
        }

        // A program with a previously opened file can still write to the old
        // inode. Keep the journal when the lifted file changed during apply.
        if patch.before.is_some()
            && image(&journal, "before", MAX_REPLACEMENT_FILE_BYTES)
                .ok()
                .as_ref()
                != Some(&patch.before)
        {
            remove_if_present(&journal, "after")?;
            return Ok(recovery_notice(&patch.path, ticket));
        }
        cleanup(&directory, &journal, ticket)?;
        Ok(Apply::Applied)
    }

    pub(crate) fn recover_edit(&self, patch: &Patch, ticket: &str) -> io::Result<Apply> {
        let (directory, name) = self.target(&patch.path)?;
        let journal = match directory.symlink_metadata(ticket) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Apply::Interrupted(
                    "Apply was interrupted. Check the workspace before requesting another edit."
                        .into(),
                ));
            }
            Err(error) => return Err(error),
            Ok(_) => open_directory(&directory, ticket).map_err(io_error)?,
        };
        remove_if_present(&journal, "after")?;
        match journal.symlink_metadata("before") {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                cleanup(&directory, &journal, ticket)?;
            }
            Err(error) => return Err(error),
            Ok(metadata) => {
                if !metadata.is_file() || restore(&journal, &directory, name).is_err() {
                    return Ok(recovery_notice(&patch.path, ticket));
                }
                cleanup(&directory, &journal, ticket)?;
            }
        }
        Ok(Apply::Interrupted(
            "Apply was interrupted. Check the workspace before requesting another edit.".into(),
        ))
    }

    fn target<'a>(&self, path: &'a str) -> io::Result<(Dir, &'a str)> {
        let (parent, name) = split_file(path).map_err(io_error)?;
        Ok((self.directory(parent, &|| false).map_err(io_error)?, name))
    }

    fn creation_target<'a>(
        &self,
        path: &'a str,
        create: bool,
    ) -> io::Result<Option<(Dir, &'a str)>> {
        let (parent, name) = split_file(path).map_err(io_error)?;
        let mut directory = self.root.try_clone()?;
        if parent == "." {
            return Ok(Some((directory, name)));
        }
        for component in parent.split('/') {
            match directory.symlink_metadata(component) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if !create {
                        return Ok(None);
                    }
                    match directory.create_dir(component) {
                        Ok(()) => {}
                        // Concurrent creation is acceptable only if the exact
                        // name below opens as a plain directory.
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            }
            require_visible_name(&directory, component, &|| false).map_err(io_error)?;
            directory = open_directory(&directory, component).map_err(io_error)?;
        }
        Ok(Some((directory, name)))
    }
}

fn create_journal(parent: &Dir, ticket: &str) -> io::Result<()> {
    #[cfg(unix)]
    {
        use cap_std::fs::DirBuilderExt;
        let mut builder = cap_std::fs::DirBuilder::new();
        builder.mode(0o700);
        parent.create_dir_with(ticket, &builder)
    }
    #[cfg(not(unix))]
    {
        parent.create_dir(ticket)
    }
}

fn image(directory: &Dir, name: &str, limit: usize) -> io::Result<Option<Image>> {
    match directory.symlink_metadata(name) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    require_visible_name(directory, name, &|| false).map_err(io_error)?;
    let (source, metadata) = open_regular(directory, name).map_err(io_error)?;
    let mut bytes = Vec::new();
    source.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "File exceeds the edit size limit",
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| io::Error::other("File is not UTF-8 text"))?;
    if !supported_text(&text) {
        return Err(io::Error::other("File is not supported text"));
    }
    #[cfg(unix)]
    let executable = {
        use cap_fs_ext::OsMetadataExt;
        metadata.mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = {
        let _ = metadata;
        false
    };
    Ok(Some(Image { text, executable }))
}

pub(crate) fn valid_text(text: &str) -> bool {
    text.len() <= MAX_EDIT_BYTES && supported_text(text)
}

fn supported_text(text: &str) -> bool {
    text.chars()
        .all(|ch| !ch.is_control() || matches!(ch, '\n' | '\r' | '\t'))
}

fn write_image(directory: &Dir, after: &Image, mode: Option<u32>) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(mode.unwrap_or(if after.executable { 0o755 } else { 0o644 }));
    }
    let mut file = directory.open_with("after", &options)?;
    file.write_all(after.text.as_bytes())?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use cap_std::fs::PermissionsExt;
        file.set_permissions(cap_std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    file.sync_all()
}

fn restore(journal: &Dir, directory: &Dir, name: &str) -> io::Result<()> {
    let metadata = journal.symlink_metadata("before")?;
    if !super::plain(&metadata) || !metadata.is_file() {
        return Err(io::Error::other("The journal contains a non-regular file"));
    }
    journal.hard_link("before", directory, name)
}

fn cleanup(parent: &Dir, journal: &Dir, ticket: &str) -> io::Result<()> {
    remove_if_present(journal, "after")?;
    remove_if_present(journal, "before")?;
    parent.remove_dir(ticket)
}

fn remove_if_present(directory: &Dir, name: &str) -> io::Result<()> {
    match directory.remove_file(name) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn recovery_notice(path: &str, ticket: &str) -> Apply {
    let directory = path
        .rsplit_once('/')
        .map_or(String::new(), |(dir, _)| format!("{dir}/"));
    Apply::Interrupted(format!(
        "Check {path}. An original file was preserved in {directory}{ticket}/before."
    ))
}

fn io_error(error: super::Error) -> io::Error {
    io::Error::other(error.code())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn approved_creation_and_deletion_use_the_same_preimage_checks() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let workspace = Workspace::open(root.path())?;
        let image = Image {
            text: "hello".into(),
            executable: false,
        };
        let mut patch = Patch {
            path: "sample.txt".into(),
            before: None,
            after: Some(image.clone()),
        };
        let ticket = "rexy-edit-fixture";
        assert_eq!(workspace.apply(&patch, ticket)?, Apply::Applied);
        assert_eq!(workspace.image("sample.txt")?, Some(image.clone()));
        assert_eq!(workspace.apply(&patch, ticket)?, Apply::Stale);

        patch.before = Some(image);
        patch.after = None;
        assert_eq!(workspace.apply(&patch, ticket)?, Apply::Applied);
        assert!(!root.path().join("sample.txt").exists());
        assert!(!root.path().join(ticket).exists());
        Ok(())
    }

    #[test]
    fn interrupted_lift_recovers_the_original_without_replaying_the_edit() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("test.txt"), b"original")?;
        let workspace = Workspace::open(root.path())?;
        let before = workspace.image("test.txt")?;
        let patch = Patch {
            path: "test.txt".into(),
            before,
            after: Some(Image {
                text: "proposed".into(),
                executable: false,
            }),
        };
        let ticket = "rexy-edit-fixture";
        let journal = root.path().join(ticket);
        fs::create_dir(&journal)?;
        fs::write(journal.join("after"), b"proposed")?;
        fs::rename(root.path().join("test.txt"), journal.join("before"))?;
        assert!(matches!(
            workspace.recover_edit(&patch, ticket)?,
            Apply::Interrupted(_)
        ));
        assert_eq!(fs::read(root.path().join("test.txt"))?, b"original");
        assert!(!journal.exists());
        Ok(())
    }

    #[test]
    fn recovery_preserves_concurrent_workspace_content_and_the_original() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let workspace = Workspace::open(root.path())?;
        let ticket = "rexy-edit-fixture";
        let journal = root.path().join(ticket);
        fs::create_dir(&journal)?;
        fs::write(journal.join("before"), b"original")?;
        fs::write(journal.join("after"), b"proposed")?;
        fs::write(root.path().join("test.txt"), b"concurrent save")?;
        let patch = Patch {
            path: "test.txt".into(),
            before: Some(Image {
                text: "original".into(),
                executable: false,
            }),
            after: Some(Image {
                text: "proposed".into(),
                executable: false,
            }),
        };
        assert!(
            matches!(workspace.recover_edit(&patch, ticket)?, Apply::Interrupted(detail) if detail.contains(ticket))
        );
        assert_eq!(fs::read(root.path().join("test.txt"))?, b"concurrent save");
        assert_eq!(fs::read(journal.join("before"))?, b"original");
        Ok(())
    }
}
