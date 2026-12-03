use rexy_protocol::{read_frame, write_frame, Call, RemoteError, Reply, ReplyBody, JSON_RPC};
use serde_json::Value;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use std::path::PathBuf;
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    io::{self, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::{
    net::Shutdown,
    os::unix::{fs::FileTypeExt, net::UnixStream},
};

pub(crate) enum Notice {
    Reply(Call, Value),
    Rejected(Call, RemoteError),
    Closed(String),
}

pub(crate) struct Connection {
    owner: Option<Owner>,
    requests: Option<Sender<Call>>,
    notices: Receiver<Notice>,
}

enum Owner {
    Child {
        process: Child,
        command: Command,
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Socket {
        stream: UnixStream,
        path: PathBuf,
        /// Reopens the workspace through the supervisor on reconnect.
        launch: Option<Box<crate::supervised::Launch>>,
    },
    #[cfg(windows)]
    Pipe {
        stop: Arc<AtomicBool>,
        path: PathBuf,
    },
}

impl Connection {
    #[cfg(test)]
    pub(crate) fn test_requests() -> (Self, Receiver<Call>) {
        let (requests, received) = mpsc::channel();
        let (_, notices) = mpsc::channel();
        (
            Self {
                owner: None,
                requests: Some(requests),
                notices,
            },
            received,
        )
    }

    pub(crate) fn start(mut command: Command) -> io::Result<Self> {
        let (process, requests, notices) = Self::spawn(&mut command)?;
        Ok(Self {
            owner: Some(Owner::Child { process, command }),
            requests: Some(requests),
            notices,
        })
    }

    fn spawn(command: &mut Command) -> io::Result<(Child, Sender<Call>, Receiver<Notice>)> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Could not start rexy-server: {error}"),
                )
            })?;
        let result = Self::pipes(&mut child);
        match result {
            Ok((requests, notices)) => Ok((child, requests, notices)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    pub(crate) fn attach(path: &Path) -> io::Result<Self> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let path = rexy_protocol::local::socket_path(path)?;
            if !std::fs::symlink_metadata(&path)?.file_type().is_socket() {
                return Err(io::Error::other(
                    "Choose the Unix socket created by the Rexy server",
                ));
            }
            let stream = UnixStream::connect(&path)?;
            rexy_protocol::local::require_same_user(&stream)?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            stream.set_write_timeout(Some(Duration::from_secs(5)))?;
            Self::attached(
                stream.try_clone()?,
                stream.try_clone()?,
                Owner::Socket {
                    stream,
                    path,
                    launch: None,
                },
            )
        }
        #[cfg(windows)]
        {
            let stop = Arc::new(AtomicBool::new(false));
            let pipe = rexy_protocol::windows_local::Pipe::connect(path, Arc::clone(&stop))?;
            Self::attached(
                pipe.clone(),
                pipe,
                Owner::Pipe {
                    stop,
                    path: path.to_owned(),
                },
            )
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            let _ = path;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Attaching requires a supported local transport",
            ))
        }
    }

    /// Opens a workspace through the supervisor. Returns the setup issue
    /// instead when the workspace server cannot start until setup changes.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn supervised(
        launch: crate::supervised::Launch,
    ) -> io::Result<Result<Self, RemoteError>> {
        let endpoint = match launch.open(false)? {
            crate::supervised::Opened::Ready(endpoint) => endpoint,
            crate::supervised::Opened::Setup(issue) => return Ok(Err(issue)),
        };
        let mut connection = Self::attach(&endpoint)?;
        if let Some(Owner::Socket { launch: slot, .. }) = &mut connection.owner {
            *slot = Some(Box::new(launch));
        }
        Ok(Ok(connection))
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn attached(
        input: impl Write + Send + 'static,
        output: impl Read + Send + 'static,
        owner: Owner,
    ) -> io::Result<Self> {
        let (requests, notices) = transport(input, output, |error| match error.kind() {
            io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::UnexpectedEof => "The server connection closed".into(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
                "The server did not respond".into()
            }
            _ => error.to_string(),
        })?;
        Ok(Self {
            owner: Some(owner),
            requests: Some(requests),
            notices,
        })
    }

    pub(crate) fn reconnect(&mut self) -> io::Result<()> {
        if let Some(Owner::Child { process, command }) = &mut self.owner {
            self.requests.take();
            if process.try_wait()?.is_none() {
                return Err(io::Error::other(
                    "The previous server is still stopping. Press Ctrl+R to try again.",
                ));
            }
            let (child, requests, notices) = Self::spawn(command)?;
            *process = child;
            self.requests = Some(requests);
            self.notices = notices;
            return Ok(());
        }
        self.reconnect_attached()
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn reconnect_attached(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        let Some(Owner::Socket { path, launch, .. }) = &self.owner
        else {
            return Err(io::Error::other("Reconnect requires an attached session"));
        };
        #[cfg(unix)]
        if let Some(launch) = launch {
            let replacement = Self::supervised(launch.as_ref().clone())?
                .map_err(|issue| io::Error::other(issue.message))?;
            self.close();
            *self = replacement;
            return Ok(());
        }
        #[cfg(windows)]
        let Some(Owner::Pipe { path, .. }) = &self.owner
        else {
            return Err(io::Error::other("Reconnect requires an attached session"));
        };
        let replacement = Self::attach(path)?;
        self.close();
        *self = replacement;
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    fn reconnect_attached(&mut self) -> io::Result<()> {
        Self::attach(Path::new("")).map(|connection| *self = connection)
    }

    fn pipes(child: &mut Child) -> io::Result<(Sender<Call>, Receiver<Notice>)> {
        let input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("server input is unavailable"))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("server output is unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("server diagnostics are unavailable"))?;
        let diagnostics = Arc::new(Mutex::new(String::new()));
        let stderr_text = diagnostics.clone();
        let stderr_reader = thread::Builder::new()
            .name("rexy-server-diagnostics".into())
            .spawn(move || {
                let mut stderr = stderr;
                let mut chunk = [0; 1024];
                while let Ok(size @ 1..) = stderr.read(&mut chunk) {
                    if let Ok(mut text) = stderr_text.lock() {
                        text.push_str(&String::from_utf8_lossy(&chunk[..size]));
                        let mut trim = text.len().saturating_sub(2048);
                        while !text.is_char_boundary(trim) {
                            trim += 1;
                        }
                        text.drain(..trim);
                    }
                }
            })?;
        transport(input, output, move |error| {
            if matches!(
                error.kind(),
                io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
            ) {
                let _ = stderr_reader.join();
            }
            let detail = diagnostics
                .lock()
                .ok()
                .map(|text| text.trim().to_owned())
                .unwrap_or_default();
            if detail.is_empty() {
                error.to_string()
            } else {
                detail
            }
        })
    }

    pub(crate) fn send(&self, call: Call) -> io::Result<()> {
        let requests = self
            .requests
            .as_ref()
            .ok_or_else(|| io::Error::other("Server connection is closed"))?;
        // A closed transport reports its reason through `Notice::Closed`.
        let _ = requests.send(call);
        Ok(())
    }

    /// Stops using the current link after the client lost sync with it.
    ///
    /// Later calls fail, and replies still in flight are discarded. The owner
    /// is kept so `reconnect` can start or attach a replacement.
    pub(crate) fn abandon(&mut self) {
        self.requests.take();
        self.notices = mpsc::channel().1;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(Owner::Socket { stream, .. }) = &self.owner {
            let _ = stream.shutdown(Shutdown::Both);
        }
        #[cfg(windows)]
        if let Some(Owner::Pipe { stop, .. }) = &self.owner {
            stop.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn receive(&self) -> Option<Notice> {
        self.notices.try_recv().ok()
    }

    pub(crate) fn close(&mut self) {
        self.requests.take();
        match self.owner.take() {
            Some(Owner::Child {
                process: mut child, ..
            }) => {
                // Give the stdio server time to record a safe pause on EOF.
                let deadline = Instant::now() + Duration::from_millis(250);
                while Instant::now() < deadline {
                    if child.try_wait().ok().flatten().is_some() {
                        return;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Some(Owner::Socket { stream, .. }) => {
                let _ = stream.shutdown(Shutdown::Both);
            }
            #[cfg(windows)]
            Some(Owner::Pipe { stop, .. }) => stop.store(true, Ordering::Relaxed),
            None => {}
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

fn transport(
    mut input: impl Write + Send + 'static,
    output: impl Read + Send + 'static,
    closed: impl FnOnce(&io::Error) -> String + Send + 'static,
) -> io::Result<(Sender<Call>, Receiver<Notice>)> {
    // The transport answers one call at a time. Callers bound their own polls,
    // so a slow reply queues later calls instead of failing them.
    let (request_tx, request_rx) = mpsc::channel();
    let (notice_tx, notice_rx) = mpsc::channel();
    thread::Builder::new()
        .name("rexy-transport".into())
        .spawn(move || {
            let mut output = BufReader::new(output);
            let mut id = 0_u64;
            while let Ok(call) = request_rx.recv() {
                id += 1;
                let exchange = exchange(id, &call, &mut input, &mut output);
                let notice = match exchange {
                    Ok(ReplyBody::Success { result }) => Notice::Reply(call, result),
                    Ok(ReplyBody::Failure { error }) => Notice::Rejected(call, error),
                    Err(error) => {
                        drop(input);
                        let _ = notice_tx.send(Notice::Closed(closed(&error)));
                        return;
                    }
                };
                if notice_tx.send(notice).is_err() {
                    return;
                }
            }
        })?;
    Ok((request_tx, notice_rx))
}

fn exchange(
    id: u64,
    call: &Call,
    input: &mut impl io::Write,
    output: &mut impl io::BufRead,
) -> io::Result<ReplyBody> {
    let mut request = serde_json::to_value(call)?;
    request["jsonrpc"] = JSON_RPC.into();
    request["id"] = id.into();
    write_frame(input, &request)?;
    let frame = read_frame(output)?.ok_or_else(|| {
        io::Error::new(io::ErrorKind::UnexpectedEof, "Server closed the connection")
    })?;
    let reply: Reply = serde_json::from_slice(&frame)?;
    if reply.id != Some(id) || reply.jsonrpc != JSON_RPC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid server response",
        ));
    }
    Ok(reply.body)
}
