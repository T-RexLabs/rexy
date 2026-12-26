use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const LIMIT: usize = 12;
const MAX_FILE_BYTES: u64 = 128 * 1024;
const MAX_PATH_BYTES: usize = 4 * 1024;

pub(crate) struct Store {
    directory: PathBuf,
}

impl Store {
    pub(crate) fn new(state: Option<&Path>) -> io::Result<Self> {
        let state = match state {
            Some(path) => path.to_path_buf(),
            None => rexy_protocol::state::default_state_dir()?,
        };
        Ok(Self {
            directory: state.join("recent-workspaces"),
        })
    }

    pub(crate) fn matching(&self, current: &str, prefix: &str) -> Vec<String> {
        self.read()
            .into_iter()
            .filter(|path| path != current && path.starts_with(prefix) && Path::new(path).is_dir())
            .collect()
    }

    pub(crate) fn remember(&self, workspace: &str) -> io::Result<()> {
        if !eligible(workspace) {
            return Ok(());
        }

        let mut directory = fs::DirBuilder::new();
        directory.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory.create(&self.directory)?;

        // Hold the lock across both read and replacement to preserve concurrent visits.
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.directory.join("history.lock"))?;
        lock.try_lock().map_err(io::Error::from)?;

        let mut paths = self.read();
        paths.retain(|path| path != workspace);
        paths.insert(0, workspace.into());
        paths.truncate(LIMIT);

        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        serde_json::to_writer(&mut file, &paths)?;
        file.flush()?;
        file.persist(self.path()).map_err(|error| error.error)?;
        // Release immediately even if a spawned process still has a duplicate.
        lock.unlock()
    }

    fn read(&self) -> Vec<String> {
        let mut bytes = Vec::new();
        let Ok(file) = File::open(self.path()) else {
            return Vec::new();
        };
        if file
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() as u64 > MAX_FILE_BYTES
        {
            return Vec::new();
        }
        let Ok(paths) = serde_json::from_slice::<Vec<String>>(&bytes) else {
            return Vec::new();
        };
        let mut recent = Vec::new();
        for path in paths {
            if eligible(&path) && !recent.contains(&path) {
                recent.push(path);
                if recent.len() == LIMIT {
                    break;
                }
            }
        }
        recent
    }

    fn path(&self) -> PathBuf {
        self.directory.join("history.json")
    }
}

fn eligible(path: &str) -> bool {
    // The slash composer cannot round-trip control characters or trailing whitespace.
    path.len() <= MAX_PATH_BYTES
        && path.trim_end() == path
        && !path.chars().any(char::is_control)
        && Path::new(path).is_absolute()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_persists_in_visit_order_without_duplicates() -> io::Result<()> {
        let state = tempfile::tempdir()?;
        let first = tempfile::tempdir()?;
        let second = tempfile::tempdir()?;
        let first = first.path().to_string_lossy();
        let second = second.path().to_string_lossy();
        let store = Store::new(Some(state.path()))?;
        for path in [&first, &second, &first] {
            store.remember(path)?;
        }

        let reopened = Store::new(Some(state.path()))?;
        assert_eq!(reopened.matching("", ""), [first.as_ref(), second.as_ref()]);
        assert_eq!(reopened.matching(&first, &second), [second.as_ref()]);
        Ok(())
    }

    #[test]
    fn history_omits_the_current_workspace_and_missing_directories() -> io::Result<()> {
        let state = tempfile::tempdir()?;
        let store = Store::new(Some(state.path()))?;
        let current = state.path().to_string_lossy();
        let removed = state.path().join("removed");
        store.remember(&removed.to_string_lossy())?;
        store.remember(&current)?;

        assert!(store.matching(&current, "").is_empty());
        Ok(())
    }
}
