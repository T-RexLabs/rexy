use harness_store::{Error, Store};
use rexy_protocol::WorkspaceMode;

const MODE: &str = "rexy.workspace_mode";

pub(crate) fn get(store: &Store, session: &str) -> Result<WorkspaceMode, Error> {
    match store.session_preference(session, MODE)?.as_deref() {
        None | Some("work") => Ok(WorkspaceMode::Work),
        Some("read_only") => Ok(WorkspaceMode::ReadOnly),
        Some("plan") => Ok(WorkspaceMode::Plan),
        Some(_) => Err(Error::InvalidInput("workspace mode")),
    }
}

pub(crate) fn set(store: &mut Store, session: &str, mode: WorkspaceMode) -> Result<(), Error> {
    store.set_session_preference(session, crate::app::ACTOR, MODE, mode.name())
}

pub(crate) fn writable(store: &Store, session: &str) -> bool {
    get(store, session).is_ok_and(|mode| mode == WorkspaceMode::Work)
}
