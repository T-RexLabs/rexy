//! Local Rexy state and configuration paths shared by the client and server.

use std::{env, io, path::PathBuf};

/// Returns the local Rexy state directory for the current platform.
///
/// # Errors
/// Returns an error if the required home or application data directory is unavailable.
pub fn default_state_dir() -> io::Result<PathBuf> {
    if cfg!(windows) {
        return env::var_os("LOCALAPPDATA")
            .map(|path| PathBuf::from(path).join("Rexy"))
            .ok_or_else(|| io::Error::other("set LOCALAPPDATA or pass --state-dir"));
    }
    if let Some(state) = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Ok(state.join("rexy"));
    }
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("set HOME or pass --state-dir"))?;
    let subdir = if cfg!(target_os = "macos") {
        "Library/Application Support/Rexy"
    } else {
        ".local/state/rexy"
    };
    Ok(home.join(subdir))
}

/// Returns the default server settings path in the current process environment.
/// This does not inspect the file or resolve the environment of a running server.
pub fn default_server_config_path() -> Option<PathBuf> {
    let directory = if cfg!(windows) {
        PathBuf::from(env::var_os("APPDATA")?)
    } else {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?
    };
    Some(directory.join("rexy").join("init.lua"))
}
