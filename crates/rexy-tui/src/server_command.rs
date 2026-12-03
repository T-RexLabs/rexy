//! `rexy server`: manage the shared workspace servers.

use crate::supervised::{Launch, Opened};
use clap::{Args, Subcommand};
use rexy_protocol::supervisor::{self, Reply, Request, Status, SUPERVISOR_SOCKET};
use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Longest wait for a status or stop request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Subcommand)]
pub(crate) enum ServerCommand {
    /// List running workspace servers.
    Status(StateDir),
    /// Start the server for a workspace without opening the terminal client.
    Start(Target),
    /// Restart the server for a workspace, for example to apply new settings.
    Restart(Target),
    /// Stop the server for a workspace, or every server and the supervisor.
    Stop {
        /// Workspace whose servers to stop. Defaults to the current directory.
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Stop every workspace server and the supervisor.
        #[arg(long, conflicts_with = "workspace")]
        all: bool,
        #[command(flatten)]
        state: StateDir,
    },
}

#[derive(Args, Clone)]
pub(crate) struct StateDir {
    /// Directory for Rexy's databases. Each has its own supervisor.
    #[arg(long)]
    state_dir: Option<PathBuf>,
}

#[derive(Args, Clone)]
pub(crate) struct Target {
    /// Workspace directory. Defaults to the current directory.
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    #[command(flatten)]
    state: StateDir,
    /// Override the configured conversation model.
    #[arg(long, conflicts_with = "offline")]
    model: Option<String>,
    /// Load user settings from a Lua file.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Load project configuration and discover repository skills.
    #[arg(long)]
    workspace_config: bool,
    /// Use a deterministic local provider.
    #[arg(long)]
    offline: bool,
    /// Path to the Rexy server executable.
    #[arg(long)]
    server: Option<PathBuf>,
}

impl ServerCommand {
    pub(crate) fn execute(&self) -> io::Result<()> {
        match self {
            Self::Status(state) => status(state),
            Self::Start(target) => open(target, false),
            Self::Restart(target) => open(target, true),
            Self::Stop {
                workspace,
                all,
                state,
            } => {
                let workspace = if *all {
                    None
                } else {
                    Some(
                        workspace
                            .as_deref()
                            .unwrap_or(Path::new("."))
                            .canonicalize()?,
                    )
                };
                stop(state, workspace)
            }
        }
    }
}

fn open(target: &Target, restart: bool) -> io::Result<()> {
    let launch = Launch::new(
        target
            .server
            .clone()
            .map_or_else(super::server_executable, Ok)?,
        target.state.state_dir.as_deref(),
        &target.workspace,
        target.offline,
        target.model.clone(),
        target.config.as_deref(),
        target.workspace_config
            || (!target.offline
                && crate::trust::Entry::new(target.state.state_dir.as_deref(), &target.workspace)?
                    .trusted()?),
    )?;
    match launch.open(restart)? {
        Opened::Ready(endpoint) => {
            println!(
                "The Rexy server for {} accepts clients at {}",
                launch.workspace.display(),
                endpoint.display()
            );
            Ok(())
        }
        Opened::Setup(issue) => Err(io::Error::other(format!(
            "{} Run rexy in this workspace to set up a provider.",
            issue.message
        ))),
    }
}

fn status(state: &StateDir) -> io::Result<()> {
    let Some(reply) = request(state, &Request::List)? else {
        println!("No Rexy servers are running.");
        return Ok(());
    };
    let Reply::Servers { servers } = reply else {
        return Err(unexpected(&reply));
    };
    if servers.is_empty() {
        println!("No Rexy servers are running.");
    }
    for server in &servers {
        println!("{}", describe(server, now_ms()));
    }
    Ok(())
}

fn stop(state: &StateDir, workspace: Option<PathBuf>) -> io::Result<()> {
    let everything = workspace.is_none();
    let Some(reply) = request(state, &Request::Stop { workspace })? else {
        println!("No Rexy servers are running.");
        return Ok(());
    };
    let Reply::Stopped { count } = reply else {
        return Err(unexpected(&reply));
    };
    let servers = if count == 1 { "server" } else { "servers" };
    if everything {
        println!("Stopped {count} {servers} and the supervisor.");
    } else {
        println!("Stopped {count} {servers}.");
    }
    Ok(())
}

/// Sends a request to a running supervisor. Returns `None` when none runs,
/// since status and stop never start one.
fn request(state: &StateDir, request: &Request) -> io::Result<Option<Reply>> {
    let socket = supervisor::run_dir(state.state_dir.as_deref())?.join(SUPERVISOR_SOCKET);
    match supervisor::call(&socket, request, REQUEST_TIMEOUT) {
        Ok(Reply::Failed { message }) => Err(io::Error::other(message)),
        Ok(reply) => Ok(Some(reply)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn describe(server: &Status, now_ms: u64) -> String {
    let minutes = now_ms.saturating_sub(server.started_at_ms) / 60_000;
    let mut parts = vec![
        server.workspace.display().to_string(),
        if server.offline {
            "offline"
        } else {
            "workspace"
        }
        .into(),
        format!("pid {}", server.pid),
        if minutes < 60 {
            format!("running {minutes}m")
        } else {
            format!("running {}h {}m", minutes / 60, minutes % 60)
        },
    ];
    if let Some(model) = &server.settings.model {
        parts.push(format!("--model {model}"));
    }
    if let Some(config) = &server.settings.config {
        parts.push(format!("--config {}", config.display()));
    }
    if server.settings.workspace_config {
        parts.push("--workspace-config".into());
    }
    if !server.env.is_empty() {
        parts.push(format!("env {}", server.env.join(",")));
    }
    if server.stale {
        parts.push("(outdated: restart to update)".into());
    }
    parts.join("  ")
}

fn unexpected(reply: &Reply) -> io::Error {
    io::Error::other(format!(
        "The Rexy supervisor sent an unexpected reply: {reply:?}"
    ))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_protocol::supervisor::Settings;

    #[test]
    fn status_names_options_and_variables_but_no_values() {
        let server = Status {
            workspace: "/work/app".into(),
            offline: false,
            pid: 42,
            started_at_ms: 0,
            settings: Settings {
                model: Some("openai/gpt-5.4".into()),
                config: None,
                workspace_config: true,
            },
            env: vec!["OPENAI_API_KEY".into(), "OPENAI_BASE_URL".into()],
            stale: true,
        };

        assert_eq!(
            describe(&server, 90 * 60_000),
            "/work/app  workspace  pid 42  running 1h 30m  --model openai/gpt-5.4  \
             --workspace-config  env OPENAI_API_KEY,OPENAI_BASE_URL  (outdated: restart to update)"
        );
    }
}
