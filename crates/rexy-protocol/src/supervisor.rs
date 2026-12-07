//! Messages between Rexy clients and the supervisor that runs workspace servers.
//!
//! A client sends one request per connection and reads one reply. The
//! supervisor starts a workspace server on demand and returns its endpoint;
//! the client then speaks the ordinary Rexy protocol to that server.

use crate::RemoteError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// Version of the supervisor messages.
pub const SUPERVISOR_VERSION: u32 = 1;
/// File name of the supervisor socket inside the run directory.
pub const SUPERVISOR_SOCKET: &str = "supervisor.sock";

/// Fixed variables a client forwards to a workspace server it starts.
const FORWARDED: [&str; 7] = [
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "OPENAI_API_PROTOCOL",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_BASE_URL",
    "XDG_CONFIG_HOME",
    "PATH",
];

/// Returns true for an environment variable that belongs to the client that
/// opens a workspace rather than to the long-lived supervisor: provider keys
/// and base URLs, the configuration location, `PATH`, and Rexy and harness
/// settings.
#[must_use]
pub fn forwarded(name: &str) -> bool {
    FORWARDED.contains(&name)
        || (name.starts_with("REXY_") && name != "REXY_EMBEDDED_SETUP")
        || name.starts_with("HARNESS_")
}

/// The client's forwarded variables.
#[must_use]
pub fn forwarded_env() -> BTreeMap<String, String> {
    std::env::vars()
        .filter(|(name, _)| forwarded(name))
        .collect()
}

/// Directory that holds the supervisor and workspace server sockets and
/// logs for a state directory. Each state directory has its own supervisor.
///
/// The directory is in the per-user runtime or temporary directory, so its
/// socket paths stay within the Unix socket path limit however long the
/// state directory path is.
///
/// # Errors
/// Returns an error when the state directory is unavailable.
pub fn run_dir(state_dir: Option<&Path>) -> io::Result<PathBuf> {
    let state = match state_dir {
        Some(path) => path.to_path_buf(),
        None => crate::state::default_state_dir()?,
    };
    let state = resolved(&state)?;
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(std::env::temp_dir);
    let digest = Sha256::digest(state.as_os_str().as_encoded_bytes());
    Ok(base.join(format!("rexy-{}", short_hex(&digest))))
}

/// Resolves symbolic links in the longest existing prefix of `path`, so the
/// result stays the same after missing directories are created.
fn resolved(path: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let mut missing = Vec::new();
    let mut existing = path.as_path();
    loop {
        if let Ok(prefix) = existing.canonicalize() {
            return Ok(missing
                .iter()
                .rev()
                .fold(prefix, |path, name| path.join(name)));
        }
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name);
                existing = parent;
            }
            _ => return Ok(path),
        }
    }
}

/// File name of a workspace server's socket, without its extension.
#[must_use]
pub fn server_name(workspace: &Path, offline: bool) -> String {
    let mut digest = Sha256::new();
    digest.update(workspace.as_os_str().as_encoded_bytes());
    digest.update([0, u8::from(offline)]);
    short_hex(&digest.finalize())
}

/// First 12 hexadecimal digits of a digest, which keeps socket paths short.
fn short_hex(digest: &impl std::fmt::LowerHex) -> String {
    let mut hex = format!("{digest:x}");
    hex.truncate(12);
    hex
}

/// Sends one request to the supervisor at `socket` and reads its reply.
///
/// # Errors
/// Returns an error when the supervisor is unreachable, belongs to another
/// user, does not answer within `timeout`, or sends an invalid reply.
#[cfg(unix)]
pub fn call(socket: &Path, request: &Request, timeout: std::time::Duration) -> io::Result<Reply> {
    let stream = std::os::unix::net::UnixStream::connect(socket)?;
    crate::local::require_same_user(&stream)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    crate::write_frame(&mut &stream, request)?;
    let frame = crate::read_frame(&mut io::BufReader::new(&stream))?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "The Rexy supervisor closed the connection",
        )
    })?;
    serde_json::from_slice(&frame).map_err(io::Error::other)
}

/// Size and modification time of a server executable. A different value
/// means the executable was replaced, for example by a new install.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Build {
    /// File size in bytes.
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch.
    pub modified_ns: u128,
}

impl Build {
    /// Reads the identity of the executable at `path`.
    ///
    /// # Errors
    /// Returns an error when the file cannot be inspected.
    pub fn of(path: &Path) -> io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        Ok(Self {
            size: metadata.len(),
            modified_ns: metadata
                .modified()?
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos(),
        })
    }
}

/// Startup options that apply to a whole workspace server.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Conversation model override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// User settings file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<PathBuf>,
    /// Load project configuration and repository skills.
    #[serde(default)]
    pub workspace_config: bool,
}

/// A request to the supervisor.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "method", content = "params", deny_unknown_fields)]
pub enum Request {
    /// Reports the supervisor's version and whether its executable changed.
    #[serde(rename = "supervisor.hello")]
    Hello {
        /// Client's supervisor message version.
        version: u32,
    },
    /// Returns the endpoint of a workspace server, starting it when needed.
    #[serde(rename = "supervisor.open")]
    Open(Open),
    /// Lists running workspace servers.
    #[serde(rename = "supervisor.list")]
    List,
    /// Stops one workspace's servers, or every server and the supervisor.
    #[serde(rename = "supervisor.stop")]
    Stop {
        /// Workspace to stop; all workspaces when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<PathBuf>,
    },
}

/// Opens a workspace through the supervisor.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    /// Absolute workspace directory.
    pub workspace: PathBuf,
    /// Use the deterministic offline provider.
    #[serde(default)]
    pub offline: bool,
    /// Startup options for a new server.
    #[serde(default)]
    pub settings: Settings,
    /// Restart a running server for this workspace and mode first.
    #[serde(default)]
    pub restart: bool,
    /// Forwarded variables for a new server; see [`forwarded`].
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// The supervisor's reply.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    /// Answer to [`Request::Hello`].
    Hello {
        /// Supervisor message version.
        version: u32,
        /// The supervisor executable changed on disk since it started.
        stale: bool,
        /// Server executable the supervisor runs.
        executable: PathBuf,
    },
    /// The workspace server is ready at this endpoint.
    Ready {
        /// Local socket of the workspace server.
        endpoint: PathBuf,
    },
    /// The workspace server could not start until setup changes; the error
    /// carries the same code that `initialize` would return.
    Setup {
        /// Setup issue.
        error: RemoteError,
    },
    /// A server for this workspace runs with different startup options.
    Mismatch {
        /// Options of the running server.
        running: Settings,
    },
    /// Running workspace servers.
    Servers {
        /// One entry per server.
        servers: Vec<Status>,
    },
    /// The requested servers stopped.
    Stopped {
        /// Number of servers stopped.
        count: usize,
    },
    /// The request failed.
    Failed {
        /// User-facing description.
        message: String,
    },
}

/// A running workspace server.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    /// Workspace directory.
    pub workspace: PathBuf,
    /// Uses the offline provider.
    pub offline: bool,
    /// Process ID.
    pub pid: u32,
    /// Start time in milliseconds since the Unix epoch.
    pub started_at_ms: u64,
    /// Startup options.
    pub settings: Settings,
    /// Names of the forwarded variables the server received, never values.
    pub env: Vec<String>,
    /// The server executable changed on disk since this server started.
    pub stale: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_client_settings_and_credentials_are_forwarded() {
        for name in [
            "OPENAI_API_KEY",
            "ANTHROPIC_BASE_URL",
            "REXY_TASK_GATE",
            "HARNESS_OPENAI_API_KEY",
            "XDG_CONFIG_HOME",
            "PATH",
        ] {
            assert!(forwarded(name), "{name}");
        }
        for name in [
            "REXY_EMBEDDED_SETUP",
            "HOME",
            "XDG_STATE_HOME",
            "SSH_AUTH_SOCK",
        ] {
            assert!(!forwarded(name), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_state_directory_keeps_its_run_directory_once_created() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let link = root.path().join("link");
        std::os::unix::fs::symlink(root.path(), &link)?;
        let state = link.join("state");
        let before = run_dir(Some(&state))?;

        std::fs::create_dir(&state)?;

        assert_eq!(run_dir(Some(&state))?, before);
        assert_eq!(run_dir(Some(&root.path().join("state")))?, before);
        Ok(())
    }

    #[test]
    fn requests_and_replies_keep_their_wire_names() -> Result<(), serde_json::Error> {
        let request = serde_json::to_value(Request::Stop { workspace: None })?;
        assert_eq!(
            request,
            serde_json::json!({"method": "supervisor.stop", "params": {}})
        );
        let reply = serde_json::to_value(Reply::Ready {
            endpoint: "/run/ws.sock".into(),
        })?;
        assert_eq!(
            reply,
            serde_json::json!({"ready": {"endpoint": "/run/ws.sock"}})
        );
        Ok(())
    }
}
