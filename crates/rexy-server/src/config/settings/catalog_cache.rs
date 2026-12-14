use rexy_protocol::ChatGptModel;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const FRESH_SECONDS: u64 = 24 * 60 * 60;
const RETRY_DELAY: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: usize = 64;
const MAX_MODELS: usize = 1024;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

type Slots = HashMap<PathBuf, Arc<Slot>>;
static SLOTS: OnceLock<Mutex<Slots>> = OnceLock::new();
static DISK_WRITE: Mutex<()> = Mutex::new(());

#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct Data {
    pub(super) models: Vec<ChatGptModel>,
    pub(super) windows: BTreeMap<String, u32>,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    fetched_at: u64,
    data: Data,
}

#[derive(Default)]
struct State {
    entry: Option<Arc<Entry>>,
    loading: bool,
    failed_at: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Slot {
    state: Mutex<State>,
    completed: Condvar,
}

#[derive(Default)]
pub(super) struct View {
    entry: Option<Arc<Entry>>,
    pub(super) stale: bool,
    pub(super) failed: bool,
    pub(super) pending: bool,
}

impl View {
    pub(super) fn data(&self) -> Option<&Data> {
        self.entry.as_ref().map(|entry| &entry.data)
    }
}

impl State {
    fn view(&self) -> View {
        View {
            stale: self
                .entry
                .as_ref()
                .is_some_and(|entry| !entry.fresh() || self.failed_at.is_some()),
            failed: self.failed_at.is_some(),
            pending: self.loading,
            entry: self.entry.clone(),
        }
    }

    fn should_refresh(&self, force: bool) -> bool {
        if force {
            return true;
        }
        if let Some(at) = self.failed_at {
            return at.elapsed() >= RETRY_DELAY;
        }
        self.entry.as_ref().is_none_or(|entry| !entry.fresh())
    }
}

impl Entry {
    fn fresh(&self) -> bool {
        unix_seconds()
            .checked_sub(self.fetched_at)
            .is_some_and(|age| age < FRESH_SECONDS)
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn slot(path: &Path) -> Option<Arc<Slot>> {
    let mut slots = SLOTS.get_or_init(Mutex::default).lock().ok()?;
    if let Some(slot) = slots.get(path) {
        return Some(slot.clone());
    }
    if slots.len() >= MAX_CONNECTIONS {
        let idle = slots
            .iter()
            .find(|(_, slot)| Arc::strong_count(slot) == 1)?
            .0
            .clone();
        slots.remove(&idle);
    }
    let entry = read_entry(path).map(Arc::new);
    let slot = Arc::new(Slot {
        state: Mutex::new(State {
            entry,
            ..State::default()
        }),
        completed: Condvar::new(),
    });
    slots.insert(path.to_owned(), slot.clone());
    Some(slot)
}

pub(super) enum FetchError {
    Transient,
    Unavailable,
}

impl Slot {
    pub(super) fn snapshot(&self) -> View {
        self.state
            .lock()
            .map_or_else(|_| View::default(), |state| state.view())
    }

    pub(super) fn wait(&self, timeout: Duration) -> View {
        let Ok(state) = self.state.lock() else {
            return View::default();
        };
        self.completed
            .wait_timeout_while(state, timeout, |state| state.loading)
            .map_or_else(|_| View::default(), |(state, _)| state.view())
    }

    pub(super) fn refresh(
        &self,
        path: &Path,
        force: bool,
        timeout: Duration,
        fetch: impl FnOnce() -> Result<Data, FetchError>,
    ) -> View {
        let Ok(mut state) = self.state.lock() else {
            return View::default();
        };
        if state.loading {
            return self
                .completed
                .wait_timeout_while(state, timeout, |state| state.loading)
                .map_or_else(|_| View::default(), |(state, _)| state.view());
        }
        if !state.should_refresh(force) {
            return state.view();
        }
        state.loading = true;
        drop(state);
        self.fetch(path, fetch)
    }

    pub(super) fn start(
        self: &Arc<Self>,
        path: PathBuf,
        force: bool,
        fetch: impl FnOnce() -> Result<Data, FetchError> + Send + 'static,
    ) -> View {
        let Ok(mut state) = self.state.lock() else {
            return View::default();
        };
        if state.loading || !state.should_refresh(force) {
            return state.view();
        }
        state.loading = true;
        let slot = self.clone();
        // A slot is marked before spawning; repeated requests join the same
        // lookup, and the slot registry bounds the number of background jobs.
        let spawned = std::thread::Builder::new().spawn(move || slot.fetch(&path, fetch));
        if spawned.is_err() {
            state.loading = false;
            state.failed_at = Some(Instant::now());
        }
        state.view()
    }

    fn fetch(&self, path: &Path, fetch: impl FnOnce() -> Result<Data, FetchError>) -> View {
        let result = fetch().map(|mut data| {
            data.models.retain(|model| valid_id(&model.id));
            data.models.truncate(MAX_MODELS);
            for model in &mut data.models {
                model.label = model
                    .label
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(256)
                    .collect();
            }
            let ids: std::collections::HashSet<_> =
                data.models.iter().map(|model| model.id.as_str()).collect();
            data.windows.retain(|id, _| ids.contains(id.as_str()));
            Arc::new(Entry {
                fetched_at: unix_seconds(),
                data,
            })
        });
        match &result {
            Ok(entry) => {
                let _ = write_entry(path, entry);
            }
            Err(FetchError::Unavailable) => {
                let _ = fs::remove_file(path);
            }
            Err(FetchError::Transient) => {}
        }

        let Ok(mut state) = self.state.lock() else {
            return View::default();
        };
        state.loading = false;
        state.failed_at = result.is_err().then(Instant::now);
        match result {
            Ok(entry) => state.entry = Some(entry),
            Err(FetchError::Unavailable) => state.entry = None,
            Err(FetchError::Transient) => {}
        }
        self.completed.notify_all();
        state.view()
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id != rexy_protocol::AUTO_MODEL
        && !id.chars().any(|ch| ch.is_control() || ch.is_whitespace())
}

fn read_entry(path: &Path) -> Option<Entry> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let entry: Entry = serde_json::from_slice(&bytes).ok()?;
    let data = &entry.data;
    let valid_models = data.models.iter().all(|model| {
        valid_id(&model.id)
            && model.label.chars().count() <= 256
            && !model.label.chars().any(char::is_control)
    });
    let valid_windows = data.windows.len() <= MAX_MODELS
        && data
            .windows
            .iter()
            .all(|(id, tokens)| *tokens > 0 && data.models.iter().any(|model| model.id == *id));
    (bytes.len() as u64 <= MAX_BYTES
        && data.models.len() <= MAX_MODELS
        && entry.fetched_at <= unix_seconds()
        && valid_models
        && valid_windows)
        .then_some(entry)
}

fn write_entry(path: &Path, entry: &Entry) -> io::Result<()> {
    let _writer = DISK_WRITE
        .lock()
        .map_err(|_| io::Error::other("catalog writer unavailable"))?;
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::other("missing catalog directory"))?;
    crate::config::create_state_dir(directory)?;
    let bytes = serde_json::to_vec(entry)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("model catalog exceeds cache size"));
    }
    let mut pending = tempfile::NamedTempFile::new_in(directory)?;
    pending.write_all(&bytes)?;
    pending.persist(path)?;
    prune(directory, path);
    Ok(())
}

fn prune(directory: &Path, keep: &Path) {
    let Ok(files) = fs::read_dir(directory) else {
        return;
    };
    let mut entries: Vec<_> = files
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let stem = path.file_stem()?.to_str()?;
            if path == keep
                || path.extension()?.to_str()? != "json"
                || stem.len() != 64
                || !stem.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return None;
            }
            let metadata = file.metadata().ok()?;
            Some((metadata.modified().ok()?, path))
        })
        .collect();
    entries.sort_unstable();
    let excess = entries.len().saturating_sub(MAX_CONNECTIONS - 1);
    for (_, path) in entries.into_iter().take(excess) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account_data() -> Data {
        Data {
            models: vec![ChatGptModel {
                id: "model".into(),
                label: "Model".into(),
                reasoning_efforts: Vec::new(),
                supports_reasoning_summaries: false,
            }],
            windows: BTreeMap::from([("model".into(), 272_000)]),
        }
    }

    #[test]
    fn persists_models_and_windows_and_keeps_stale_after_forced_failure() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("connection.json");
        let slot = Slot::default();
        let fresh = slot.refresh(&path, false, Duration::ZERO, || Ok(account_data()));
        assert!(!fresh.stale);
        let restored =
            read_entry(&path).ok_or_else(|| io::Error::other("missing valid cache entry"))?;
        assert!(restored.fresh());
        assert_eq!(restored.data.windows.get("model"), Some(&272_000));

        let failed = slot.refresh(&path, true, Duration::ZERO, || Err(FetchError::Transient));
        assert!(failed.stale && failed.failed);
        assert_eq!(
            failed
                .data()
                .and_then(|data| data.models.first())
                .map(|model| model.id.as_str()),
            Some("model")
        );
        Ok(())
    }

    #[test]
    fn rejects_corrupted_disk_models_and_filters_reserved_provider_ids() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("connection.json");
        for id in ["wrong\nmodel", rexy_protocol::AUTO_MODEL] {
            let mut data = account_data();
            data.models.push(ChatGptModel {
                id: id.into(),
                label: "Bad".into(),
                reasoning_efforts: Vec::new(),
                supports_reasoning_summaries: false,
            });
            write_entry(
                &path,
                &Entry {
                    fetched_at: unix_seconds(),
                    data,
                },
            )?;
            assert!(read_entry(&path).is_none());
        }
        let slot = Slot::default();
        let view = slot.refresh(&path, false, Duration::ZERO, || {
            let mut data = account_data();
            data.models.push(ChatGptModel {
                id: rexy_protocol::AUTO_MODEL.into(),
                label: "Bad".into(),
                reasoning_efforts: Vec::new(),
                supports_reasoning_summaries: false,
            });
            Ok(data)
        });
        assert_eq!(view.data().map(|data| data.models.len()), Some(1));
        Ok(())
    }

    #[test]
    fn background_refresh_returns_immediately_and_joins_existing_fetch() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("connection.json");
        let slot = slot(&path).ok_or_else(|| io::Error::other("missing model catalog slot"))?;
        let context_reader =
            super::slot(&path).ok_or_else(|| io::Error::other("missing account windows slot"))?;
        let (release, blocked) = std::sync::mpsc::channel();
        let first = slot.start(path.clone(), false, move || {
            blocked.recv().map_err(|_| FetchError::Transient)?;
            Ok(account_data())
        });
        assert!(first.pending);
        let joined = context_reader.start(path, true, || Err(FetchError::Unavailable));
        assert!(joined.pending);
        release.send(()).map_err(io::Error::other)?;
        let complete = slot.wait(Duration::from_secs(2));
        assert!(!complete.pending);
        assert_eq!(complete.data().map(|data| data.models.len()), Some(1));
        let windows = context_reader.snapshot();
        assert_eq!(
            windows.data().and_then(|data| data.windows.get("model")),
            Some(&272_000)
        );
        Ok(())
    }
}
