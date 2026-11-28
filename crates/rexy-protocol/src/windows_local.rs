//! Same-user local transport on Windows.

use interprocess::os::windows::{
    named_pipe::{
        pipe_mode::Bytes,
        tokio::{DuplexPipeStream, PipeListener},
        PipeListenerOptions,
    },
    security_descriptor::SecurityDescriptor,
};
use std::{
    env, fs,
    io::{self, Read, Write},
    num::NonZeroU8,
    os::windows::{fs::OpenOptionsExt, io::OwnedHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    runtime::{Builder, Runtime},
    time::timeout,
};
use widestring::U16CString;

const OVERLAPPED_IO: u32 = 0x4000_0000;
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_INTERVAL: Duration = Duration::from_millis(100);
const PIPE_BUSY: i32 = 231;

fn reactor() -> io::Result<Arc<Runtime>> {
    Builder::new_multi_thread()
        .worker_threads(1)
        .enable_io()
        .enable_time()
        .build()
        .map(Arc::new)
}

/// Locates the trusted platform launcher beside Rexy or in its configured bundle.
/// # Errors
/// Returns an error when no regular launcher file is available.
pub fn companion() -> io::Result<PathBuf> {
    let bundle = env::var_os("REXY_WINDOWS_SANDBOX_DIR").map_or_else(
        || env::current_exe().map(|path| path.with_file_name("rexy-windows-sandbox")),
        |path| Ok(PathBuf::from(path)),
    )?;
    let launcher = bundle.join("launcher.exe");
    let metadata = fs::symlink_metadata(&launcher).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                error.kind(),
                "Build the Windows launcher with scripts/build-windows-sandbox.ps1.",
            )
        } else {
            error
        }
    })?;
    if !metadata.is_file() {
        return Err(io::Error::other(
            "The Windows launcher must be a regular file",
        ));
    }
    Ok(bundle.canonicalize()?.join("launcher.exe"))
}

fn pipe_name(path: &Path) -> io::Result<&str> {
    const PREFIX: &str = r"\\.\pipe\";
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use a local named pipe such as \\\\.\\pipe\\rexy-workspace",
        )
    };
    let path = path.to_str().ok_or_else(invalid)?;
    let prefix = path.get(..PREFIX.len()).ok_or_else(invalid)?;
    let name = &path[PREFIX.len()..];
    if !prefix.eq_ignore_ascii_case(PREFIX)
        || name.is_empty()
        || name.contains(['\\', '/', '\0'])
        || path.encode_utf16().count() > 256
    {
        return Err(invalid());
    }
    Ok(path)
}

fn account(launcher: &Path, pid: Option<u32>) -> io::Result<String> {
    let mut command = Command::new(launcher);
    command
        .env_clear()
        .creation_flags(CREATE_NO_WINDOW)
        .arg("--pipe-account")
        .stdin(Stdio::null());
    if let Some(pid) = pid {
        command.arg(pid.to_string());
    }
    let output = command.output()?;
    let sid = std::str::from_utf8(&output.stdout)
        .unwrap_or_default()
        .trim();
    if !output.status.success()
        || !sid.starts_with("S-1-")
        || sid.len() > 184
        || !sid[2..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'-')
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The Rexy named pipe requires the same Windows account",
        ));
    }
    Ok(sid.to_owned())
}

/// Listens on a local Windows pipe restricted to the broker's Windows account.
pub struct Listener {
    pipe: PipeListener<Bytes, Bytes>,
    launcher: PathBuf,
    runtime: Arc<Runtime>,
}

impl Listener {
    /// Binds the first instance with an account-only access control list.
    /// # Errors
    /// Returns an error for an invalid endpoint, an active listener, or an unavailable account check.
    pub fn bind(path: &Path) -> io::Result<Self> {
        let name = pipe_name(path)?;
        let launcher = companion()?;
        let user = account(&launcher, None)?;
        let sddl = U16CString::from_str(format!("D:P(A;;GA;;;{user})S:(ML;;NW;;;ME)"))
            .map_err(io::Error::other)?;
        let policy = SecurityDescriptor::deserialize(&sddl)?;
        let runtime = reactor()?;
        let pipe = {
            let _context = runtime.enter();
            PipeListenerOptions::new()
                .path(name)
                .accept_remote(false)
                .instance_limit(NonZeroU8::new(18))
                .input_buffer_size_hint(8192)
                .output_buffer_size_hint(8192)
                .security_descriptor(Some(policy))
                .create_tokio_duplex()?
        };
        Ok(Self {
            pipe,
            launcher,
            runtime,
        })
    }

    /// Accepts one connection and checks the account of its kernel-supplied peer.
    /// # Errors
    /// Returns `WouldBlock` when no client is ready and rejects unmatched accounts.
    pub fn accept(&self, stop: Arc<AtomicBool>) -> io::Result<Pipe> {
        let stream = self
            .runtime
            .block_on(async { timeout(STOP_INTERVAL, self.pipe.accept()).await })
            .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))??;
        let pipe = Pipe {
            stream: Arc::new(Stream(stream)),
            runtime: Arc::clone(&self.runtime),
            stop,
            is_client: false,
        };
        let pid = pipe
            .stream
            .0
            .client_process_id()
            .map_err(|error| io::Error::new(io::ErrorKind::PermissionDenied, error))?;
        account(&self.launcher, Some(pid))?;
        Ok(pipe)
    }
}

/// A duplex pipe that supports deadlines and local interruption.
#[derive(Clone)]
pub struct Pipe {
    stream: Arc<Stream>,
    runtime: Arc<Runtime>,
    stop: Arc<AtomicBool>,
    is_client: bool,
}

struct Stream(DuplexPipeStream<Bytes>);

impl Pipe {
    /// Opens a local endpoint without granting the server impersonation rights.
    /// # Errors
    /// Returns an error when the endpoint is missing, occupied, or belongs to another account.
    pub fn connect(path: &Path, stop: Arc<AtomicBool>) -> io::Result<Self> {
        let name = pipe_name(path)?;
        let launcher = companion()?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(OVERLAPPED_IO)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(name)
            .map_err(|error| {
                if error.raw_os_error() == Some(PIPE_BUSY) {
                    io::Error::new(io::ErrorKind::WouldBlock, error)
                } else {
                    error
                }
            })?;
        let runtime = reactor()?;
        let stream = {
            let _context = runtime.enter();
            DuplexPipeStream::try_from(OwnedHandle::from(file))
                .map_err(|error| io::Error::other(error.to_string()))?
        };
        let pipe = Self {
            stream: Arc::new(Stream(stream)),
            runtime,
            stop,
            is_client: true,
        };
        account(&launcher, Some(pipe.stream.0.server_process_id()?))?;
        Ok(pipe)
    }

    fn require_active(&self) -> io::Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Closing a peer must never wait for the other side to consume data.
        self.0.assume_flushed();
    }
}

impl Read for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.runtime.block_on(async {
            let mut stream = &self.stream.0;
            let limit = if self.is_client {
                IO_TIMEOUT
            } else {
                STOP_INTERVAL
            };
            loop {
                self.require_active()?;
                match timeout(limit, stream.read(buffer)).await {
                    Ok(result) => return result,
                    Err(_) if self.is_client => return Err(io::ErrorKind::TimedOut.into()),
                    Err(_) => {}
                }
            }
        })
    }
}

impl Write for Pipe {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.require_active()?;
        self.runtime.block_on(async {
            let mut stream = &self.stream.0;
            timeout(IO_TIMEOUT, stream.write(buffer))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        // Writes have reached the kernel. Waiting for the remote read would break cancellation.
        Ok(())
    }
}
