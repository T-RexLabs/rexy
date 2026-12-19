//! Checks that the supervisor starts, shares, restarts, and stops workspace servers.

#![cfg(any(target_os = "linux", target_os = "macos"))]

use rexy_protocol::{
    read_frame,
    supervisor::{self, Open, Reply, Request, Settings, Status, SUPERVISOR_SOCKET},
    write_frame, Call, ReplyBody, JSON_RPC, SETUP_REQUIRED, VERSION,
};
use std::{
    collections::BTreeMap,
    fs,
    io::BufReader,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Supervisor {
    child: Child,
    socket: PathBuf,
    _runtime: tempfile::TempDir,
}

impl Supervisor {
    fn start(root: &Path, extra: &[&str]) -> Result<Self> {
        // Keep socket paths short and remove logs and lock files after a kill.
        let runtime = tempfile::tempdir_in("/tmp")?;
        let directory = supervisor::run_dir(Some(&root.join("state")))?;
        let name = directory
            .file_name()
            .ok_or("Missing runtime directory name")?;
        let socket = runtime.path().join(name).join(SUPERVISOR_SOCKET);
        let mut command = Command::new(env!("CARGO_BIN_EXE_rexy-server"));
        command
            .arg("supervise")
            .arg("--state-dir")
            .arg(root.join("state"))
            .args(extra)
            .env("XDG_RUNTIME_DIR", runtime.path())
            .env("REXY_MACOS_SANDBOX_DIR", root.join("absent"))
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        for name in [
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            "HARNESS_OPENAI_API_KEY",
            "REXY_OPENAI_MODEL",
            "REXY_EMBEDDED_SETUP",
        ] {
            command.env_remove(name);
        }
        let supervisor = Self {
            child: command.spawn()?,
            socket,
            _runtime: runtime,
        };
        let until = Instant::now() + Duration::from_secs(12);
        while !supervisor.socket.exists() {
            if Instant::now() >= until {
                return Err("The supervisor did not create its socket".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(supervisor)
    }

    fn call(&self, request: &Request) -> Result<Reply> {
        Ok(supervisor::call(
            &self.socket,
            request,
            Duration::from_secs(90),
        )?)
    }

    fn open(&self, root: &Path, settings: Settings, restart: bool) -> Result<Reply> {
        self.call(&Request::Open(Open {
            workspace: root.join("project"),
            offline: true,
            settings,
            restart,
            env: fixture_env(root),
        }))
    }

    fn servers(&self) -> Result<Vec<Status>> {
        match self.call(&Request::List)? {
            Reply::Servers { servers } => Ok(servers),
            reply => Err(format!("Unexpected list reply: {reply:?}").into()),
        }
    }

    fn wait_for_exit(&mut self, limit: Duration) -> Result<()> {
        let until = Instant::now() + limit;
        while self.child.try_wait()?.is_none() {
            if Instant::now() >= until {
                return Err("The supervisor did not stop".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        let _ = supervisor::call(
            &self.socket,
            &Request::Stop { workspace: None },
            Duration::from_secs(20),
        );
        let _ = self.wait_for_exit(Duration::from_secs(20));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn workspace(root: &Path) -> Result<()> {
    fs::create_dir_all(root.join("project"))?;
    fs::create_dir_all(root.join("config"))?;
    Ok(())
}

/// Variables a client would forward, plus one the supervisor must drop.
fn fixture_env(root: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "XDG_CONFIG_HOME".into(),
            root.join("config").to_string_lossy().into_owned(),
        ),
        ("REXY_SUPERVISOR_FIXTURE".into(), "1".into()),
        (
            "HOME".into(),
            root.join("elsewhere").to_string_lossy().into_owned(),
        ),
    ])
}

fn ready(reply: Reply) -> Result<PathBuf> {
    match reply {
        Reply::Ready { endpoint } => Ok(endpoint),
        reply => Err(format!("Expected a ready server, got {reply:?}").into()),
    }
}

fn initialize(endpoint: &Path) -> Result<ReplyBody> {
    let mut client = connect(endpoint)?;
    client_call(&mut client, 1, Call::Initialize { version: VERSION })
}

fn connect(endpoint: &Path) -> Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(endpoint)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    Ok(BufReader::new(stream))
}

fn client_call(client: &mut BufReader<UnixStream>, id: i64, call: Call) -> Result<ReplyBody> {
    let mut request = serde_json::to_value(call)?;
    request["jsonrpc"] = JSON_RPC.into();
    request["id"] = id.into();
    write_frame(client.get_mut(), &request)?;
    let frame = read_frame(client)?.ok_or("Server closed the connection")?;
    Ok(serde_json::from_slice::<rexy_protocol::Reply>(&frame)?.body)
}

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + limit;
    while !done() {
        if Instant::now() >= until {
            return false;
        }
        thread::sleep(Duration::from_millis(25));
    }
    true
}

#[test]
fn clients_share_one_server_per_workspace_until_it_is_stopped() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    workspace(root)?;
    let supervisor = Supervisor::start(root, &[])?;

    assert!(matches!(
        supervisor.call(&Request::Hello { version: 1 })?,
        Reply::Hello {
            version: 1,
            stale: false,
            executable,
        } if executable.canonicalize()? == Path::new(env!("CARGO_BIN_EXE_rexy-server")).canonicalize()?
    ));
    let endpoint = ready(supervisor.open(root, Settings::default(), false)?)?;
    assert!(matches!(initialize(&endpoint)?, ReplyBody::Success { .. }));
    assert_eq!(
        ready(supervisor.open(root, Settings::default(), false)?)?,
        endpoint
    );

    let servers = supervisor.servers()?;
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].workspace, root.join("project").canonicalize()?);
    assert_eq!(
        servers[0].env,
        ["REXY_SUPERVISOR_FIXTURE", "XDG_CONFIG_HOME"],
        "only forwarded names are kept, and never values"
    );
    let first = servers[0].pid;

    let changed = Settings {
        workspace_config: true,
        ..Settings::default()
    };
    assert!(matches!(
        supervisor.open(root, changed.clone(), false)?,
        Reply::Mismatch { running } if running == Settings::default()
    ));
    assert_eq!(ready(supervisor.open(root, changed, true)?)?, endpoint);
    assert_ne!(supervisor.servers()?[0].pid, first);
    assert!(matches!(initialize(&endpoint)?, ReplyBody::Success { .. }));

    assert!(matches!(
        supervisor.call(&Request::Stop {
            workspace: Some(root.join("project")),
        })?,
        Reply::Stopped { count: 1 }
    ));
    assert!(supervisor.servers()?.is_empty());
    assert!(!endpoint.exists(), "a stopped server removes its socket");
    Ok(())
}

#[test]
fn reopening_a_workspace_retains_its_own_sessions_after_restart() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let first = root.join("first");
    let second = root.join("second");
    workspace(&first)?;
    workspace(&second)?;
    let supervisor = Supervisor::start(root, &[])?;

    let first_endpoint = ready(supervisor.open(&first, Settings::default(), false)?)?;
    let mut original = connect(&first_endpoint)?;
    assert!(matches!(
        client_call(&mut original, 1, Call::Initialize { version: VERSION })?,
        ReplyBody::Success { .. }
    ));
    let open = || Call::Open {
        session: "review".into(),
        inherit_from: None,
        recent: false,
    };
    assert!(matches!(
        client_call(&mut original, 2, open())?,
        ReplyBody::Success { result } if result["created"] == true
    ));
    drop(original);

    let second_endpoint = ready(supervisor.open(&second, Settings::default(), false)?)?;
    assert_ne!(second_endpoint, first_endpoint);
    let mut other = connect(&second_endpoint)?;
    assert!(matches!(
        client_call(&mut other, 1, Call::Initialize { version: VERSION })?,
        ReplyBody::Success { .. }
    ));
    assert!(matches!(
        client_call(&mut other, 2, Call::List)?,
        ReplyBody::Success { result } if result == serde_json::json!([])
    ));

    let restarted = ready(supervisor.open(&first, Settings::default(), true)?)?;
    let mut resumed = connect(&restarted)?;
    assert!(matches!(
        client_call(&mut resumed, 1, Call::Initialize { version: VERSION })?,
        ReplyBody::Success { .. }
    ));
    assert!(matches!(
        client_call(&mut resumed, 2, open())?,
        ReplyBody::Success { result } if result["created"] == false
    ));
    assert!(matches!(
        client_call(&mut other, 3, Call::List)?,
        ReplyBody::Success { result } if result == serde_json::json!([])
    ));
    Ok(())
}

#[test]
fn setup_issue_is_returned_instead_of_a_server() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    workspace(root)?;
    let supervisor = Supervisor::start(root, &[])?;

    let reply = supervisor.call(&Request::Open(Open {
        workspace: root.join("project"),
        offline: false,
        settings: Settings::default(),
        restart: false,
        env: fixture_env(root),
    }))?;

    assert!(
        matches!(&reply, Reply::Setup { error } if error.code == SETUP_REQUIRED),
        "{reply:?}"
    );
    assert!(supervisor.servers()?.is_empty());
    Ok(())
}

#[test]
fn idle_servers_and_then_the_supervisor_stop_on_their_own() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    workspace(root)?;
    let mut supervisor = Supervisor::start(
        root,
        &["--idle-exit-secs", "1", "--server-idle-exit-secs", "1"],
    )?;

    let endpoint = ready(supervisor.open(root, Settings::default(), false)?)?;

    supervisor.wait_for_exit(Duration::from_secs(20))?;
    assert!(!endpoint.exists(), "the idle server removed its socket");
    Ok(())
}

#[test]
fn servers_stop_when_the_supervisor_is_killed() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    workspace(root)?;
    let mut supervisor = Supervisor::start(root, &[])?;
    let endpoint = ready(supervisor.open(root, Settings::default(), false)?)?;

    supervisor.child.kill()?;
    supervisor.child.wait()?;

    assert!(
        wait_until(Duration::from_secs(20), || !endpoint.exists()),
        "the orphaned server kept running"
    );
    Ok(())
}
