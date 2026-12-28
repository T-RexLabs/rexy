use harness_store::{Error, Store};
use rexy_protocol::WorkspaceMode;

const MODE: &str = "rexy.workspace_mode";
const VERIFICATION: &str = "rexy.task_verification";

pub(crate) fn get(store: &Store, session: &str) -> Result<WorkspaceMode, Error> {
    match store.session_preference(session, MODE)?.as_deref() {
        None | Some("work") => Ok(WorkspaceMode::Work),
        Some("read_only") => Ok(WorkspaceMode::ReadOnly),
        Some("plan") => Ok(WorkspaceMode::Plan),
        Some("review") => Ok(WorkspaceMode::Review),
        Some(_) => Err(Error::InvalidInput("workspace mode")),
    }
}

pub(crate) fn set(store: &mut Store, session: &str, mode: WorkspaceMode) -> Result<(), Error> {
    store.set_session_preference(session, crate::app::ACTOR, MODE, mode.name())
}

pub(crate) fn writable(store: &Store, session: &str) -> bool {
    get(store, session).is_ok_and(|mode| mode == WorkspaceMode::Work)
}

pub(crate) fn edits_allowed(store: &Store, session: &str) -> bool {
    matches!(
        get(store, session),
        Ok(WorkspaceMode::Work | WorkspaceMode::Review)
    )
}

/// Restrict both the offered tools and dispatch of saved calls, including extension tools.
pub(crate) fn tool_allowed(store: &Store, session: &str, name: &str) -> bool {
    match get(store, session) {
        Ok(WorkspaceMode::Review) => crate::workspace_tools::PINS
            .iter()
            .chain(&crate::edits::PINS)
            .any(|pin| pin.name == name),
        Ok(_) => true,
        Err(_) => false,
    }
}

/// Whether the session asked for independent task verification in default Work.
pub(crate) fn verification_requested(store: &Store, session: &str) -> bool {
    store
        .session_preference(session, VERIFICATION)
        .is_ok_and(|value| value.as_deref() == Some("on"))
}

pub(crate) fn set_verification(
    store: &mut Store,
    session: &str,
    enabled: bool,
) -> Result<(), Error> {
    let value = if enabled { "on" } else { "off" };
    store.set_session_preference(session, crate::app::ACTOR, VERIFICATION, value)
}

const PROFILE: &str = "rexy.command_profile";

pub(crate) fn profile(
    store: &Store,
    session: &str,
) -> Result<rexy_protocol::PermissionProfile, Error> {
    use rexy_protocol::PermissionProfile;
    match store.session_preference(session, PROFILE)?.as_deref() {
        None | Some("restricted") => Ok(PermissionProfile::Restricted),
        Some("standard") => Ok(PermissionProfile::Standard),
        Some("trusted") => Ok(PermissionProfile::Trusted),
        Some(_) => Err(Error::InvalidInput("command profile")),
    }
}

pub(crate) fn set_profile(
    store: &mut Store,
    session: &str,
    profile: rexy_protocol::PermissionProfile,
) -> Result<(), Error> {
    store.set_session_preference(session, crate::app::ACTOR, PROFILE, profile.name())
}
