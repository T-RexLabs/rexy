//! Checks workspace ownership, shared connections, and detached recovery.

#![cfg(any(target_os = "linux", target_os = "macos"))]

use harness_store::Store;
use rexy_protocol::{
    read_frame, write_frame, Call, EventItem, EventPage, Reply, ReplyBody, JSON_RPC, VERSION,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::BufReader,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Broker {
    child: Child,
    socket: PathBuf,
}

impl Broker {
    fn start(root: &Path, socket: &Path) -> Result<Self> {
        let mut command = server(root)?;
        let child = command
            .arg("--listen")
            .arg(socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()?;
        Ok(Self {
            child,
            socket: socket.into(),
        })
    }

    fn connect(&mut self) -> Result<Client> {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            match UnixStream::connect(&self.socket) {
                Ok(stream) => return Client::new(stream),
                Err(error) if Instant::now() >= until || self.child.try_wait()?.is_some() => {
                    return Err(error.into());
                }
                Err(_) => thread::sleep(Duration::from_millis(25)),
            }
        }
    }

    fn wait_for_exit(&mut self) -> Result<ExitStatus> {
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= until {
                return Err("Broker did not stop".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    id: u64,
}

impl Client {
    fn new(stream: UnixStream) -> Result<Self> {
        rexy_protocol::local::require_same_user(&stream)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        Ok(Self {
            reader: BufReader::new(stream.try_clone()?),
            stream,
            id: 0,
        })
    }

    fn call(&mut self, call: Call) -> Result<ReplyBody> {
        self.id += 1;
        let mut request = serde_json::to_value(call)?;
        request["jsonrpc"] = JSON_RPC.into();
        request["id"] = self.id.into();
        write_frame(&mut self.stream, &request)?;
        let frame = read_frame(&mut self.reader)?.ok_or("Broker closed the connection")?;
        let reply: Reply = serde_json::from_slice(&frame)?;
        assert_eq!(reply.id, Some(self.id));
        Ok(reply.body)
    }

    fn result(&mut self, call: Call) -> Result<Value> {
        match self.call(call)? {
            ReplyBody::Success { result } => Ok(result),
            ReplyBody::Failure { error } => Err(error.message.into()),
        }
    }

    fn initialize(&mut self) -> Result<()> {
        self.result(Call::Initialize { version: VERSION })?;
        Ok(())
    }

    fn history(&mut self) -> Result<Vec<String>> {
        let value = self.result(Call::Events {
            session: "shared".into(),
            after: 0,
        })?;
        let page: EventPage = serde_json::from_value(value)?;
        Ok(page
            .events
            .into_iter()
            .filter_map(|event| match event.item {
                EventItem::User { text, .. } | EventItem::Assistant { text } => Some(text),
                _ => None,
            })
            .collect())
    }
}

fn server(root: &Path) -> Result<Command> {
    let project = root.join("project");
    fs::create_dir_all(&project)?;
    let binary = std::env::var_os("REXY_TEST_SERVER")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_rexy-server").into());
    let mut command = Command::new(binary);
    command
        .args(["--offline", "--offline-delay-ms", "1100", "--workspace"])
        .arg(project)
        .arg("--state-dir")
        .arg(root.join("state"))
        .env_remove("OPENAI_API_KEY")
        .env_remove("HARNESS_OPENAI_API_KEY");
    Ok(command)
}

fn message() -> Call {
    Call::Send {
        session: "shared".into(),
        message_id: "stable".into(),
        text: "Finish while detached".into(),
    }
}

fn wait_for_reply(root: &Path) -> Result<()> {
    let state = root.join("state");
    let database = fs::read_dir(state)?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "sqlite3")
        })
        .ok_or("Session database not found")?;
    let store = Store::open(&database)?;
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        if store
            .latest_model_turn("shared")?
            .is_some_and(|turn| turn.output_sequence.is_some())
        {
            return Ok(());
        }
        if Instant::now() >= until {
            return Err("The broker did not finish after both clients disconnected".into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn clients_share_a_broker_and_recover_after_it_restarts() -> Result<()> {
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let socket = root.path().join("rexy.sock");
    let mut broker = Broker::start(root.path(), &socket)?;
    let mut first = broker.connect()?;
    first.initialize()?;
    assert_eq!(
        first.result(Call::Open {
            session: "shared".into()
        })?["created"],
        true
    );
    let mut second = broker.connect()?;
    assert!(
        matches!(second.call(Call::List)?, ReplyBody::Failure { error } if error.code == -32001)
    );
    second.initialize()?;
    assert_eq!(second.result(Call::List)?, json!(["shared"]));
    assert_eq!(first.result(message())?["added"], true);
    drop(first);
    drop(second);
    wait_for_reply(root.path())?;

    let duplicate = server(root.path())?.stdin(Stdio::null()).output()?;
    assert!(!duplicate.status.success());
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("already owns this workspace"));
    let mut first = broker.connect()?;
    let mut second = broker.connect()?;
    first.initialize()?;
    second.initialize()?;
    let expected = ["Finish while detached", "Received: Finish while detached"];
    assert_eq!(first.history()?, expected);
    assert_eq!(second.history()?, expected);
    assert_eq!(second.result(message())?["added"], false);

    broker.child.kill()?;
    broker.wait_for_exit()?;
    assert!(socket.exists());
    assert!(first.call(Call::List).is_err());
    drop(broker);

    let mut broker = Broker::start(root.path(), &socket)?;
    let mut reconnected = broker.connect()?;
    reconnected.initialize()?;
    assert_eq!(reconnected.history()?, expected);
    let signaled = Command::new("/bin/kill")
        .args(["-TERM", &broker.child.id().to_string()])
        .status()?;
    assert!(signaled.success());
    assert!(broker.wait_for_exit()?.success());
    assert!(!socket.exists());
    assert!(reconnected.call(Call::List).is_err());
    Ok(())
}

#[test]
fn refuses_a_public_socket_directory_and_preserves_an_existing_file() -> Result<()> {
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let public = root.path().join("public");
    fs::create_dir(&public)?;
    fs::set_permissions(&public, fs::Permissions::from_mode(0o755))?;
    let output = server(root.path())?
        .arg("--listen")
        .arg(public.join("rexy.sock"))
        .output()?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("private directory"));
    let occupied = root.path().join("rexy.sock");
    fs::write(&occupied, "keep me")?;
    let output = server(root.path())?
        .arg("--listen")
        .arg(&occupied)
        .output()?;
    assert!(!output.status.success());
    assert_eq!(fs::read_to_string(&occupied)?, "keep me");
    Ok(())
}
