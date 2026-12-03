//! Opens workspaces through the shared Rexy supervisor.
//!
//! The supervisor keeps one server per workspace and mode, so every terminal
//! that opens a workspace shares its sessions and running work.

use rexy_protocol::{
    supervisor::{self, Open, Reply, Request, Settings, SUPERVISOR_SOCKET, SUPERVISOR_VERSION},
    RemoteError,
};
use std::{
    fs, io,
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Longest wait for a supervisor to answer a quick request.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest wait for a supervisor to start, or to stop before a replacement starts.
const SUPERVISOR_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest wait for a workspace server to stop and start again.
const OPEN_TIMEOUT: Duration = Duration::from_secs(90);

/// What a client asks the supervisor to open.
#[derive(Clone)]
pub(crate) struct Launch {
    pub(crate) server: PathBuf,
    pub(crate) state_dir: Option<PathBuf>,
    pub(crate) workspace: PathBuf,
    pub(crate) offline: bool,
    pub(crate) settings: Settings,
}

/// How opening a workspace ended.
pub(crate) enum Opened {
    /// The workspace server accepts clients at this socket.
    Ready(PathBuf),
    /// Setup must change before the workspace server can start.
    Setup(RemoteError),
}

impl Launch {
    /// Describes a workspace to open. Relative paths resolve against the
    /// current directory, since the supervisor runs elsewhere.
    pub(crate) fn new(
        server: PathBuf,
        state_dir: Option<&Path>,
        workspace: &Path,
        offline: bool,
        model: Option<String>,
        config: Option<&Path>,
        workspace_config: bool,
    ) -> io::Result<Self> {
        Ok(Self {
            server,
            state_dir: state_dir.map(std::path::absolute).transpose()?,
            workspace: workspace.canonicalize()?,
            offline,
            settings: Settings {
                model,
                config: config.map(std::path::absolute).transpose()?,
                workspace_config,
            },
        })
    }

    /// Returns the socket of this workspace's server, starting the supervisor
    /// and the server when needed. `restart` replaces a running server.
    pub(crate) fn open(&self, restart: bool) -> io::Result<Opened> {
        let socket = self.supervisor()?;
        let reply = supervisor::call(
            &socket,
            &Request::Open(Open {
                workspace: self.workspace.clone(),
                offline: self.offline,
                settings: self.settings.clone(),
                restart,
                env: supervisor::forwarded_env(),
            }),
            OPEN_TIMEOUT,
        )?;
        match reply {
            Reply::Ready { endpoint } => Ok(Opened::Ready(endpoint)),
            Reply::Setup { error } => Ok(Opened::Setup(error)),
            Reply::Mismatch { running } => Err(io::Error::other(mismatch(&running))),
            Reply::Failed { message } => Err(io::Error::other(message)),
            reply => Err(io::Error::other(format!(
                "The Rexy supervisor sent an unexpected reply: {reply:?}"
            ))),
        }
    }

    /// Returns the socket of a supervisor that runs this client's server
    /// executable, replacing one that runs another version.
    fn supervisor(&self) -> io::Result<PathBuf> {
        let run_dir = supervisor::run_dir(self.state_dir.as_deref())?;
        let socket = run_dir.join(SUPERVISOR_SOCKET);
        match self.hello(&socket) {
            Ok(true) => return Ok(socket),
            Ok(false) => {
                let _ = supervisor::call(&socket, &Request::Stop { workspace: None }, OPEN_TIMEOUT);
                wait(|| self.hello(&socket).is_err())?;
            }
            Err(_) => {}
        }
        self.start(&run_dir)?;
        wait(|| matches!(self.hello(&socket), Ok(true)))?;
        Ok(socket)
    }

    /// Returns whether the supervisor at `socket` is current for this client.
    fn hello(&self, socket: &Path) -> io::Result<bool> {
        match supervisor::call(
            socket,
            &Request::Hello {
                version: SUPERVISOR_VERSION,
            },
            HELLO_TIMEOUT,
        )? {
            Reply::Hello {
                version,
                stale,
                executable,
            } => {
                Ok(version == SUPERVISOR_VERSION && !stale && same_file(&executable, &self.server))
            }
            reply => Err(io::Error::other(format!(
                "The Rexy supervisor sent an unexpected reply: {reply:?}"
            ))),
        }
    }

    /// Starts a detached supervisor without this terminal's credentials. Each
    /// open request carries the variables its workspace server needs.
    fn start(&self, run_dir: &Path) -> io::Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(run_dir)?;
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(run_dir.join("supervisor.log"))?;
        let mut command = Command::new(&self.server);
        command.arg("supervise");
        if let Some(state_dir) = &self.state_dir {
            command.arg("--state-dir").arg(state_dir);
        }
        for (name, _) in std::env::vars_os() {
            if name
                .to_str()
                .is_some_and(|name| supervisor::forwarded(name) || name == "REXY_EMBEDDED_SETUP")
            {
                command.env_remove(name);
            }
        }
        let mut child = command
            .current_dir("/")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Could not start the Rexy supervisor: {error}"),
                )
            })?;
        thread::Builder::new()
            .name("rexy-supervisor-exit".into())
            .spawn(move || {
                let _ = child.wait();
            })?;
        Ok(())
    }
}

fn wait(mut done: impl FnMut() -> bool) -> io::Result<()> {
    let until = Instant::now() + SUPERVISOR_TIMEOUT;
    while !done() {
        if Instant::now() >= until {
            return Err(io::Error::other(
                "The Rexy supervisor did not start. Run rexy with --standalone to skip it.",
            ));
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn mismatch(running: &Settings) -> String {
    let mut options = Vec::new();
    if let Some(model) = &running.model {
        options.push(format!("--model {model}"));
    }
    if let Some(config) = &running.config {
        options.push(format!("--config {}", config.display()));
    }
    if running.workspace_config {
        options.push("--workspace-config".into());
    }
    let running = if options.is_empty() {
        "default options".into()
    } else {
        options.join(" ")
    };
    format!(
        "This workspace's Rexy server runs with {running}. Open it with the same options, \
         run `rexy server restart` to apply new ones, or add --standalone."
    )
}
