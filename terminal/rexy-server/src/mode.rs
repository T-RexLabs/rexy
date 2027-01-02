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
        Some("edit_files") => Ok(WorkspaceMode::EditFiles),
        Some(_) => Err(Error::InvalidInput("workspace mode")),
    }
}

pub(crate) fn set(store: &mut Store, session: &str, mode: WorkspaceMode) -> Result<(), Error> {
    store.set_session_preference(session, crate::app::ACTOR, MODE, mode.name())
}

pub(crate) fn set_idle(store: &mut Store, session: &str, mode: WorkspaceMode) -> Result<(), Error> {
    store.set_idle_session_preference(session, crate::app::ACTOR, MODE, mode.name())
}

pub(crate) fn writable(store: &Store, session: &str) -> bool {
    get(store, session).is_ok_and(|mode| mode == WorkspaceMode::Work)
}

pub(crate) fn edits_allowed(store: &Store, session: &str) -> bool {
    matches!(
        get(store, session),
        Ok(WorkspaceMode::Work | WorkspaceMode::Review | WorkspaceMode::EditFiles)
    )
}

/// Restrict both the offered tools and dispatch of saved calls, including extension tools.
pub(crate) fn tool_allowed(store: &Store, session: &str, name: &str) -> bool {
    match get(store, session) {
        Ok(WorkspaceMode::Review) => file_tool(name, true),
        Ok(WorkspaceMode::EditFiles) | Err(_) => false,
        Ok(_) => true,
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

pub(crate) const DELEGATION: &str = "rexy.delegation";

pub(crate) fn delegation(
    store: &Store,
    session: &str,
    default: rexy_protocol::DelegationMode,
) -> Result<rexy_protocol::DelegationMode, Error> {
    use rexy_protocol::DelegationMode;
    match store.session_preference(session, DELEGATION)?.as_deref() {
        None => Ok(default),
        Some("ask") => Ok(DelegationMode::Ask),
        Some("off") => Ok(DelegationMode::Off),
        Some("manual") => Ok(DelegationMode::Manual),
        Some("auto") => Ok(DelegationMode::Auto),
        Some(_) => Err(Error::InvalidInput("delegation mode")),
    }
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

pub(crate) fn desktop_access(mode: WorkspaceMode) -> bool {
    matches!(
        mode,
        WorkspaceMode::Plan | WorkspaceMode::Review | WorkspaceMode::EditFiles
    )
}

fn desktop_common(name: &str) -> bool {
    name == crate::program::PIN.name
        || crate::library::PINS.iter().any(|pin| pin.name == name)
        || matches!(name, "web.search" | "web.fetch")
        || crate::window_control::is_control(name)
}

pub(crate) fn chat_tool_allowed(store: &Store, session: &str, name: &str) -> bool {
    desktop_common(name) && matches!(get(store, session), Ok(WorkspaceMode::Plan))
}

pub(crate) fn desktop_tool_allowed(store: &Store, session: &str, name: &str) -> bool {
    match get(store, session) {
        Ok(WorkspaceMode::Plan) => desktop_common(name) || file_tool(name, false),
        Ok(WorkspaceMode::Review | WorkspaceMode::EditFiles) => {
            desktop_common(name) || file_tool(name, true)
        }
        _ => false,
    }
}

fn file_tool(name: &str, editing: bool) -> bool {
    crate::workspace_tools::PINS
        .iter()
        .any(|pin| pin.name == name)
        || (editing && crate::edits::PINS.iter().any(|pin| pin.name == name))
}
