use super::{
    open_directory, open_regular, require_visible_name, walk_entries, Error, Workspace,
    MAX_SCAN_ENTRIES,
};
use cap_fs_ext::MetadataExt;
use cap_std::{ambient_authority, fs::Dir};
use std::{
    io::{ErrorKind, Read},
    path::{Component, Path},
};

impl Workspace {
    pub(crate) fn open_knowledge_directory(path: &Path) -> Result<Self, Error> {
        // Check the filesystem spelling without enumerating ambient ancestors.
        // Compare normal components because Windows canonicalize adds a verbatim prefix.
        let canonical = path.canonicalize().map_err(|_| Error::Unavailable)?;
        if !path
            .components()
            .filter(|part| matches!(part, Component::Normal(_)))
            .eq(canonical
                .components()
                .filter(|part| matches!(part, Component::Normal(_))))
        {
            return Err(Error::Unavailable);
        }
        let anchor = path.ancestors().last().ok_or(Error::InvalidPath)?;
        let relative = path.strip_prefix(anchor).map_err(|_| Error::InvalidPath)?;
        if !anchor.is_absolute() || relative.as_os_str().is_empty() {
            return Err(Error::InvalidPath);
        }
        let mut root =
            Dir::open_ambient_dir(anchor, ambient_authority()).map_err(|_| Error::Unavailable)?;
        for component in relative.components() {
            let name = component.as_os_str().to_str().ok_or(Error::InvalidPath)?;
            #[cfg(unix)]
            if anchor == Path::new("/") && matches!(name, "dev" | "proc" | "sys") {
                return Err(Error::InvalidPath);
            }
            root = open_directory(&root, name)?;
        }
        Ok(Self {
            root,
            path: path.into(),
            scoped: false,
        })
    }

    pub(crate) fn knowledge_subdirectory(&self, path: &str) -> Result<Self, Error> {
        Ok(Self {
            root: self.directory(path, &|| false)?,
            path: self.path.join(path),
            scoped: self.scoped,
        })
    }

    pub(crate) fn create_knowledge_directory(&self, name: &str) -> std::io::Result<()> {
        self.root.create_dir(name)
    }

    pub(crate) fn knowledge_directory_id(&self) -> std::io::Result<(u64, u64)> {
        let metadata = self.root.dir_metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }

    /// Walks the visible entries of an opted-in directory without consulting Git.
    /// The caller supplies the same path policy it uses for direct access.
    pub(crate) fn visit_knowledge_files(
        &self,
        scope: &str,
        stop: &impl Fn() -> bool,
        descend: &impl Fn(&str) -> bool,
        include: &impl Fn(&str) -> bool,
        mut visit: impl FnMut(&str, &Dir, &str) -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        let mut remaining = MAX_SCAN_ENTRIES;
        let directory = self.directory(scope, stop)?;
        walk_entries(
            &directory,
            scope,
            &mut remaining,
            stop,
            true,
            descend,
            &mut |directory, name, entry| {
                if entry.directory || !include(&entry.path) {
                    return Ok(true);
                }
                visit(&entry.path, directory, name)
            },
        )
    }

    /// Project collections may not cross a nested repository marker, even when
    /// creating below a parent that does not yet exist.
    pub(crate) fn knowledge_repo_path(
        &self,
        path: &str,
        missing_ok: bool,
        stop: &impl Fn() -> bool,
    ) -> Result<bool, Error> {
        let mut directory = self.root.try_clone().map_err(|_| Error::Unavailable)?;
        for part in path.split('/') {
            if stop() {
                return Err(Error::Interrupted);
            }
            match directory.symlink_metadata(part) {
                Ok(_) => {}
                Err(error) if missing_ok && error.kind() == ErrorKind::NotFound => return Ok(true),
                Err(_) => return Err(Error::Unavailable),
            }
            require_visible_name(&directory, part, stop)?;
            directory = open_directory(&directory, part)?;
            if has_git_marker(&directory)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) fn has_git_marker(&self) -> Result<bool, Error> {
        has_git_marker(&self.root)
    }
}

pub(crate) fn read_knowledge_prefix(
    directory: &Dir,
    name: &str,
    limit: usize,
) -> Result<Vec<u8>, Error> {
    let (file, _) = open_regular(directory, name)?;
    let mut bytes = Vec::new();
    file.take(limit as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Unavailable)?;
    Ok(bytes)
}

fn has_git_marker(directory: &Dir) -> Result<bool, Error> {
    match directory.symlink_metadata(".git") {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Error::Unavailable),
    }
}
