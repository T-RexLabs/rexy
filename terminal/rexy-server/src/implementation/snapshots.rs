use crate::workspace::Snapshot;
use harness_store::Store;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Keep filtered originals only for queued and running assignments. Never
/// hold the map lock while staging, doing database I/O or deleting trees.
#[derive(Default)]
pub(super) struct Snapshots(Mutex<HashMap<String, Arc<Snapshot>>>);

impl Snapshots {
    pub(super) fn retain(&self, session: &str, snapshot: Snapshot) -> bool {
        let Ok(mut entries) = self.0.lock() else {
            return false;
        };
        // Bound disk use across sessions, including assignments waiting for a worker.
        if entries.len() >= 16 || entries.contains_key(session) {
            return false;
        }
        entries.insert(session.to_owned(), Arc::new(snapshot));
        true
    }

    pub(super) fn get(&self, session: &str) -> Result<Option<Arc<Snapshot>>, &'static str> {
        let entries = self
            .0
            .lock()
            .map_err(|_| "implementation_base_unavailable")?;
        Ok(entries.get(session).cloned())
    }

    pub(super) fn release(&self, session: &str) {
        let removed = self
            .0
            .lock()
            .ok()
            .and_then(|mut entries| entries.remove(session));
        drop(removed);
    }

    pub(super) fn release_finished(&self, store: &Store) {
        let Ok(sessions) = self
            .0
            .lock()
            .map(|entries| entries.keys().cloned().collect::<Vec<_>>())
        else {
            return;
        };
        for session in sessions {
            if store.session_finished_running(&session).unwrap_or(false) {
                self.release(&session);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{workspace::Workspace, Failure};
    use harness_store::{Message, RunOutcome};

    #[test]
    fn original_lives_through_admission_and_the_last_reader() -> Result<(), Failure> {
        let project = tempfile::tempdir()?;
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path().join("sessions.db"))?;
        let tree = Workspace::open(project.path())?.stage(&|| false)?;
        let path = tree.path().to_owned();
        let snapshots = Snapshots::default();
        assert!(snapshots.retain("child", tree));
        snapshots.release_finished(&store);
        assert!(path.exists());
        store.open_session("child", "owner")?;
        store.enqueue(
            &Message {
                session: "child",
                actor: "owner",
                id: "request",
                payload: b"work",
            },
            1,
        )?;
        store.activate("child", 2)?;
        snapshots.release_finished(&store);
        assert!(path.exists());
        let lease = store.claim_next(3, 1000)?.ok_or("Missing lease")?;
        store.import_inbox(&lease, 4)?;
        snapshots.release_finished(&store);
        let reader = snapshots.get("child")?.ok_or("Missing snapshot")?;
        store.finish_run(&lease, RunOutcome::Suspended, 5)?;
        snapshots.release_finished(&store);
        assert!(snapshots.get("child")?.is_none());
        assert!(path.exists());
        drop(reader);
        assert!(!path.try_exists()?);
        Ok(())
    }
}
