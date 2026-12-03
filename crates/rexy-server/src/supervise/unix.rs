use super::Options;
use crate::{broker, startup::Report, Failure};
use rexy_protocol::{
    read_frame,
    supervisor::{
        self, Build, Open, Reply, Request, Settings, Status, SUPERVISOR_SOCKET,
        SUPERVISOR_VERSION,
    },
    write_frame, RemoteError,
};
use rustix::process::{kill_process, Pid, Signal};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, MutexGuard, PoisonError, TryLockError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Longest wait for a workspace server to accept clients or report a setup issue.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// Longest wait for a workspace server to finish after SIGTERM.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest wait for a client to send its request or read the reply.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Concurrent requests; more clients wait in the listen queue.
const MAX_REQUESTS: usize = 16;
/// Bytes of a failed server's log shown to the client.
const LOG_TAIL_BYTES: u64 = 2048;

pub(super) fn run(options: &Options) -> Result<(), Failure> {
    let state = options
        .state_dir
        .clone()
        .map_or_else(rexy_protocol::state::default_state_dir, Ok)?;
    let run_dir = supervisor::run_dir(Some(&state))?;
    private_dir(&run_dir)?;
    let socket = broker::Socket::bind(&run_dir.join(SUPERVISOR_SOCKET))?;
    let stop = Arc::new(AtomicBool::new(false));
    let _signals = broker::Signals::register(&stop)?;
    let exe = std::env::current_exe()?;
    let supervisor = Arc::new(Supervisor {
        build: Build::of(&exe)?,
        exe,
        state,
        run_dir,
        server_idle: Duration::from_secs(options.server_idle_exit_secs),
        servers: Mutex::default(),
        stop: Arc::clone(&stop),
    });
    let idle = Duration::from_secs(options.idle_exit_secs);
    let mut requests: Vec<JoinHandle<()>> = Vec::new();
    let mut quiet_since = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        requests.retain(|request| !request.is_finished());
        if !requests.is_empty() || supervisor.running() != Some(0) {
            quiet_since = Instant::now();
        } else if quiet_since.elapsed() >= idle {
            break;
        }
        match socket.accept(requests.len() < MAX_REQUESTS)? {
            Some(stream) => {
                let supervisor = Arc::clone(&supervisor);
                requests.push(
                    thread::Builder::new()
                        .name("rexy-supervisor-request".into())
                        .spawn(move || supervisor.answer(&stream))?,
                );
            }
            None => thread::sleep(Duration::from_millis(25)),
        }
    }
    for request in requests {
        let _ = request.join();
    }
    supervisor.stop_matching(None);
    Ok(())
}

/// A workspace directory and whether it uses the offline provider.
type Key = (PathBuf, bool);

struct Supervisor {
    exe: PathBuf,
    build: Build,
    state: PathBuf,
    run_dir: PathBuf,
    server_idle: Duration,
    servers: Mutex<BTreeMap<Key, Server>>,
    stop: Arc<AtomicBool>,
}

struct Server {
    child: Child,
    endpoint: PathBuf,
    settings: Settings,
    env: Vec<String>,
    started_at_ms: u64,
    build: Build,
}

/// How starting a workspace server ended.
enum Started {
    Ready(Server),
    Setup(RemoteError),
}

impl Supervisor {
    fn answer(&self, stream: &UnixStream) {
        let reply = match read_request(stream) {
            Ok(request) => self.handle(request),
            Err(error) => Reply::Failed {
                message: format!("Could not read the supervisor request: {error}"),
            },
        };
        let _ = write_frame(&mut &*stream, &reply);
    }

    fn handle(&self, request: Request) -> Reply {
        match request {
            Request::Hello { .. } => Reply::Hello {
                version: SUPERVISOR_VERSION,
                stale: self.stale(self.build),
            },
            Request::Open(open) => self.open(&open).unwrap_or_else(|error| Reply::Failed {
                message: error.to_string(),
            }),
            Request::List => Reply::Servers {
                servers: self.list(),
            },
            Request::Stop { workspace } => {
                let count = self.stop_matching(workspace.as_deref());
                if workspace.is_none() {
                    self.stop.store(true, Ordering::Relaxed);
                }
                Reply::Stopped { count }
            }
        }
    }

    fn open(&self, open: &Open) -> Result<Reply, Failure> {
        let workspace = open.workspace.canonicalize()?;
        if !workspace.is_dir() {
            return Err("The workspace must be a directory".into());
        }
        if open
            .settings
            .config
            .as_deref()
            .is_some_and(Path::is_relative)
        {
            return Err("The settings file path must be absolute".into());
        }
        let key = (workspace, open.offline);
        let mut servers = self.servers();
        if let Some(server) = servers.get_mut(&key) {
            if server.child.try_wait()?.is_none() && !open.restart && !self.stale(server.build) {
                return Ok(if server.settings == open.settings {
                    Reply::Ready {
                        endpoint: server.endpoint.clone(),
                    }
                } else {
                    Reply::Mismatch {
                        running: server.settings.clone(),
                    }
                });
            }
        }
        if let Some(server) = servers.remove(&key) {
            terminate(vec![server]);
        }
        Ok(match self.start(&key, open)? {
            Started::Ready(server) => {
                let endpoint = server.endpoint.clone();
                servers.insert(key, server);
                Reply::Ready { endpoint }
            }
            Started::Setup(error) => Reply::Setup { error },
        })
    }

    fn start(&self, (workspace, offline): &Key, open: &Open) -> Result<Started, Failure> {
        let id = server_id(workspace, *offline);
        let endpoint = self.run_dir.join(format!("ws-{id}.sock"));
        let log_path = self.run_dir.join(format!("ws-{id}.log"));
        let log = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&log_path)?;
        let mut command = Command::new(&self.exe);
        command
            .arg("--listen")
            .arg(&endpoint)
            .arg("--workspace")
            .arg(workspace)
            .arg("--state-dir")
            .arg(&self.state)
            .args(["--startup-report", "--supervised", "--idle-exit-secs"])
            .arg(self.server_idle.as_secs().to_string());
        if *offline {
            command.arg("--offline");
        }
        if let Some(model) = &open.settings.model {
            command.arg("--model").arg(model);
        }
        if let Some(config) = &open.settings.config {
            command.arg("--config").arg(config);
        }
        if open.settings.workspace_config {
            command.arg("--workspace-config");
        }
        for (name, _) in std::env::vars_os() {
            if name
                .to_str()
                .is_some_and(|name| supervisor::forwarded(name) || name == "REXY_EMBEDDED_SETUP")
            {
                command.env_remove(name);
            }
        }
        let env: Vec<(&String, &String)> = open
            .env
            .iter()
            .filter(|(name, _)| supervisor::forwarded(name))
            .collect();
        command
            .envs(env.iter().copied())
            .current_dir(workspace)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(log.try_clone()?);
        let mut child = command.spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or("The workspace server has no report pipe")?;
        let report = match first_report(stdout, log) {
            Ok(report) => report,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        match report {
            Some(Report::Ready) => Ok(Started::Ready(Server {
                child,
                endpoint,
                settings: open.settings.clone(),
                env: env.into_iter().map(|(name, _)| name.clone()).collect(),
                started_at_ms: now_ms(),
                build: Build::of(&self.exe)?,
            })),
            Some(Report::Issue(error)) => {
                terminate(vec![Server {
                    child,
                    endpoint,
                    settings: Settings::default(),
                    env: Vec::new(),
                    started_at_ms: 0,
                    build: self.build,
                }]);
                Ok(Started::Setup(error))
            }
            None => {
                let status = child.wait()?;
                Err(format!(
                    "The workspace server stopped during startup ({status}): {}",
                    log_tail(&log_path)
                )
                .into())
            }
        }
    }

    fn list(&self) -> Vec<Status> {
        let mut servers = self.servers();
        servers.retain(|_, server| matches!(server.child.try_wait(), Ok(None)));
        servers
            .iter()
            .map(|((workspace, offline), server)| Status {
                workspace: workspace.clone(),
                offline: *offline,
                pid: server.child.id(),
                started_at_ms: server.started_at_ms,
                settings: server.settings.clone(),
                env: server.env.clone(),
                stale: self.stale(server.build),
            })
            .collect()
    }

    /// Stops every server, or only those for one workspace, and returns how
    /// many were running.
    fn stop_matching(&self, workspace: Option<&Path>) -> usize {
        let workspace = workspace.map(|path| {
            path.canonicalize()
                .unwrap_or_else(|_| path.to_path_buf())
        });
        let mut servers = self.servers();
        let keys: Vec<Key> = servers
            .keys()
            .filter(|(path, _)| workspace.as_ref().is_none_or(|workspace| path == workspace))
            .cloned()
            .collect();
        let stopping: Vec<Server> = keys
            .iter()
            .filter_map(|key| servers.remove(key))
            .collect();
        drop(servers);
        terminate(stopping)
    }

    /// Forgets servers that exited and returns how many still run, or `None`
    /// while a request holds the registry.
    fn running(&self) -> Option<usize> {
        let mut servers = match self.servers.try_lock() {
            Ok(servers) => servers,
            Err(TryLockError::Poisoned(servers)) => servers.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        servers.retain(|_, server| matches!(server.child.try_wait(), Ok(None)));
        Some(servers.len())
    }

    fn servers(&self) -> MutexGuard<'_, BTreeMap<Key, Server>> {
        self.servers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns true when the server executable changed since `build`.
    fn stale(&self, build: Build) -> bool {
        Build::of(&self.exe).map_or(true, |current| current != build)
    }
}

fn read_request(stream: &UnixStream) -> Result<Request, Failure> {
    stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
    let frame = read_frame(&mut BufReader::new(stream))?.ok_or("The client sent no request")?;
    Ok(serde_json::from_slice(&frame)?)
}

/// Reads the server's startup report, then copies the rest of its output to
/// the log so it never blocks on a full pipe. `None` means the server stopped
/// without a report.
fn first_report(stdout: ChildStdout, mut log: File) -> Result<Option<Report>, Failure> {
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("rexy-server-output".into())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let read = reader.read_line(&mut line).map(|_| line);
            let _ = sender.send(read);
            let _ = io::copy(&mut reader, &mut log);
        })?;
    let line = match receiver.recv_timeout(START_TIMEOUT) {
        Ok(line) => line?,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            return Err(format!(
                "The workspace server did not start within {} seconds",
                START_TIMEOUT.as_secs()
            )
            .into())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => String::new(),
    };
    if line.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&line)?))
}

/// Asks each server to stop, waits for all of them, and kills any that are
/// still running at the deadline. Returns how many were running.
fn terminate(mut servers: Vec<Server>) -> usize {
    servers.retain_mut(|server| matches!(server.child.try_wait(), Ok(None)));
    for server in &servers {
        if let Some(pid) = i32::try_from(server.child.id())
            .ok()
            .and_then(Pid::from_raw)
        {
            let _ = kill_process(pid, Signal::TERM);
        }
    }
    let count = servers.len();
    let deadline = Instant::now() + STOP_TIMEOUT;
    while !servers.is_empty() && Instant::now() < deadline {
        servers.retain_mut(|server| matches!(server.child.try_wait(), Ok(None)));
        thread::sleep(Duration::from_millis(25));
    }
    for mut server in servers {
        let _ = server.child.kill();
        let _ = server.child.wait();
    }
    count
}

fn server_id(workspace: &Path, offline: bool) -> String {
    let mut digest = Sha256::new();
    digest.update(workspace.as_os_str().as_encoded_bytes());
    digest.update([0, u8::from(offline)]);
    format!("{:x}", digest.finalize())[..16].to_owned()
}

fn private_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

fn log_tail(path: &Path) -> String {
    let mut bytes = Vec::new();
    if let Ok(mut file) = File::open(path) {
        let length = file.metadata().map_or(0, |metadata| metadata.len());
        let _ = file.seek(SeekFrom::Start(length.saturating_sub(LOG_TAIL_BYTES)));
        let _ = file.read_to_end(&mut bytes);
    }
    let text = String::from_utf8_lossy(&bytes);
    match text.trim() {
        "" => "no output".into(),
        tail => tail.to_owned(),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or_default()
}
