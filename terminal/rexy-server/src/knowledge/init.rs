use super::roots::{Root, Roots};
use crate::workspace::Workspace;
use harness_store::Store;
use serde_json::{json, Value};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

const NAME: &str = "project";
const DIRECTORY: &str = "knowledge";
const CONFLICT: &str = "knowledge_init_config_conflict";
const EXISTS: &str = "knowledge_init_path_exists";
const STATE: &str = "knowledge_init_state_unavailable";
const UNAVAILABLE: &str = "knowledge_init_directory_unavailable";
const GIT_PROTECTED: &str = "knowledge_init_git_protected";
const WORK_REQUIRED: &str = "knowledge_init_requires_work";

pub(crate) fn init_error_message(code: &str) -> &'static str {
    match code {
        WORK_REQUIRED => "Knowledge initialization requires Work mode.",
        CONFLICT => "A configured knowledge alias or root conflicts with project at knowledge/.",
        EXISTS => "knowledge/ already exists. Configure it explicitly to use those notes.",
        GIT_PROTECTED => "knowledge/ is ignored by Git or could not be checked safely.",
        STATE => "Rexy could not read or save the private workspace knowledge registration.",
        _ => "Rexy could not create or reopen the original knowledge/ directory.",
    }
}

pub(crate) struct Knowledge {
    workspace: Arc<Workspace>,
    configured: Roots,
    state: Option<PathBuf>,
    initialized: OnceLock<Root>,
    initializing: Mutex<()>,
}

impl Knowledge {
    pub(crate) fn open(workspace: Arc<Workspace>, configured: Roots, state: &Path) -> Self {
        // A state directory inside the checkout cannot confer workspace authority.
        let state = state
            .parent()
            .zip(state.file_name())
            .and_then(|(parent, name)| {
                let parent = parent.canonicalize().ok()?;
                (!parent.starts_with(workspace.path())).then(|| parent.join(name))
            });
        let knowledge = Self {
            workspace,
            configured,
            state,
            initialized: OnceLock::new(),
            initializing: Mutex::new(()),
        };
        if let Ok(Some(root)) = knowledge.load() {
            let _ = knowledge.initialized.set(root);
        }
        knowledge
    }

    // Desktop has its own session database. Consult the default TUI registration only
    // for an explicit browse, rechecking directory identity even between previews.
    pub(super) fn desktop_view(&self, registration: &Path) -> Self {
        Self::open(
            self.workspace.clone(),
            self.configured.clone(),
            registration,
        )
    }

    pub(super) fn roots(&self) -> impl Iterator<Item = (&str, &Root)> {
        self.configured
            .0
            .iter()
            .map(|(name, root)| (name.as_str(), root))
            .chain(self.initialized.get().map(|root| (NAME, root)))
    }

    pub(super) fn discoverable_roots(&self) -> impl Iterator<Item = (&str, &Root)> {
        self.roots()
            .filter(|(_, root)| root.identity.is_none() || self.usable(root))
    }

    pub(super) fn get(&self, name: &str) -> Option<&Root> {
        self.configured.0.get(name).or_else(|| {
            if name == NAME {
                self.initialized.get()
            } else {
                None
            }
        })
    }

    fn usable(&self, root: &Root) -> bool {
        root.open(&self.workspace)
            .is_ok_and(|directory| matches!(directory.has_git_marker(), Ok(false)))
    }

    fn check_conflicts(&self) -> Result<(), &'static str> {
        let target = self.workspace.path().join(DIRECTORY);
        let overlap = self.configured.0.values().any(|root| {
            let path = self.workspace.path().join(&root.path);
            overlaps(&path, &target)
                || path
                    .canonicalize()
                    .is_ok_and(|path| overlaps(&path, &target))
        });
        if self.configured.0.len() >= 64 || self.configured.0.contains_key(NAME) || overlap {
            return Err(CONFLICT);
        }
        Ok(())
    }

    fn load(&self) -> Result<Option<Root>, &'static str> {
        self.check_conflicts()?;
        let state = self.state.as_ref().ok_or(STATE)?;
        match fs::symlink_metadata(state) {
            Ok(info) if info.is_file() => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            _ => return Err(STATE),
        }
        let file = fs::File::open(state).map_err(|_| STATE)?;
        let identity = serde_json::from_reader(file.take(128)).map_err(|_| STATE)?;
        let root = project_root(identity);
        if !self.usable(&root) {
            return Err(UNAVAILABLE);
        }
        Ok(Some(root))
    }

    pub(crate) fn init(&self, store: &Store, session: &str) -> Result<Value, &'static str> {
        if !crate::mode::writable(store, session) {
            return Err(WORK_REQUIRED);
        }
        let _guard = self.initializing.lock().map_err(|_| STATE)?;
        let git = self.workspace.has_git_marker().map_err(|_| GIT_PROTECTED)?;
        if git
            && crate::workspace_git::is_ignored(self.workspace.path(), "knowledge/", &|| false)
                != Some(false)
        {
            return Err(GIT_PROTECTED);
        }
        if let Some(root) = self.initialized.get() {
            return self.usable(root).then(|| result(false)).ok_or(UNAVAILABLE);
        }
        if let Some(root) = self.load()? {
            let _ = self.initialized.set(root);
            return Ok(result(false));
        }
        let root = self.create()?;
        let _ = self.initialized.set(root);
        Ok(result(true))
    }

    fn create(&self) -> Result<Root, &'static str> {
        let state = self.state.as_ref().ok_or(STATE)?;
        let mut pending =
            tempfile::NamedTempFile::new_in(state.parent().ok_or(STATE)?).map_err(|_| STATE)?;

        // A single exclusive mkdir refuses files, directories and dangling links.
        self.workspace
            .create_knowledge_directory(DIRECTORY)
            .map_err(|error| {
                if error.kind() == ErrorKind::AlreadyExists {
                    EXISTS
                } else {
                    UNAVAILABLE
                }
            })?;
        let directory = self
            .workspace
            .knowledge_subdirectory(DIRECTORY)
            .map_err(|_| UNAVAILABLE)?;
        let identity = directory
            .knowledge_directory_id()
            .map_err(|_| UNAVAILABLE)?;

        // Publish only after creation. Otherwise a directory left after an error
        // or interruption remains unregistered and cannot be adopted by a retry.
        serde_json::to_writer(&mut pending, &identity).map_err(|_| STATE)?;
        pending.flush().map_err(|_| STATE)?;
        pending.as_file().sync_all().map_err(|_| STATE)?;
        pending.persist_noclobber(state).map_err(|_| STATE)?;
        Ok(project_root(identity))
    }
}

fn overlaps(left: &Path, right: &Path) -> bool {
    left.components()
        .zip(right.components())
        .all(|(left, right)| left.as_os_str().eq_ignore_ascii_case(right.as_os_str()))
}

fn project_root(identity: (u64, u64)) -> Root {
    Root {
        path: DIRECTORY.into(),
        writable: true,
        identity: Some(identity),
    }
}

fn result(created: bool) -> Value {
    json!({"name": NAME, "path": DIRECTORY, "writable": true, "created": created})
}
