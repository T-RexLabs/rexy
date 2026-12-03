#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(windows)]
mod windows;

use crate::app::Server;
use std::{
    fs::{File, OpenOptions},
    io::{self, BufReader, BufWriter},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    },
    time::{Duration, Instant},
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use unix::{Signals, Socket};

pub(crate) enum Transport {
    Stdio,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Socket(Box<unix::Socket>),
    #[cfg(windows)]
    Pipe(Box<rexy_protocol::windows_local::Listener>),
}

impl Transport {
    pub(crate) fn prepare(path: Option<&Path>) -> io::Result<Self> {
        if let Some(path) = path {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            return Ok(Self::Socket(Box::new(unix::Socket::bind(path)?)));
            #[cfg(windows)]
            return Ok(Self::Pipe(Box::new(
                rexy_protocol::windows_local::Listener::bind(path)?,
            )));
            #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
            {
                let _ = path;
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Listening requires a supported local transport",
                ));
            }
        }
        Ok(Self::Stdio)
    }

    pub(crate) fn serve(
        self,
        server: &Arc<Mutex<Server>>,
        stop: &Arc<AtomicBool>,
        watch: &Watch,
    ) -> io::Result<()> {
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let _ = stop;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = watch;
        match self {
            Self::Stdio => Server::serve(
                server,
                &mut BufReader::new(io::stdin().lock()),
                &mut BufWriter::new(io::stdout().lock()),
            ),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Self::Socket(socket) => socket.serve(server, stop, watch),
            #[cfg(windows)]
            Self::Pipe(pipe) => windows::serve(&pipe, server, stop),
        }
    }
}

/// Decides when a listening server stops without being asked.
pub(crate) struct Watch {
    idle: Option<Duration>,
    parent: Option<u32>,
    activity: Arc<Activity>,
}

impl Watch {
    /// Stops after the configured idle time with no clients and no work, and
    /// for a supervised server, once the process that started it exits.
    pub(crate) fn new(supervision: &crate::config::Supervision) -> Self {
        let idle = supervision.idle_exit_secs.map(Duration::from_secs);
        let supervised = supervision.supervised;
        #[cfg(unix)]
        let parent = supervised.then(std::os::unix::process::parent_id);
        #[cfg(not(unix))]
        let parent = {
            let _ = supervised;
            None
        };
        Self {
            idle,
            parent,
            activity: Arc::new(Activity::new()),
        }
    }

    pub(crate) fn activity(&self) -> Arc<Activity> {
        Arc::clone(&self.activity)
    }

    /// Returns true when the server has had no clients for `quiet` and the
    /// worker has been idle at least as long as the configured limit.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos")),
        allow(dead_code, reason = "Only the Unix socket stops on its own")
    )]
    pub(crate) fn expired(&self, quiet: Duration) -> bool {
        self.idle
            .is_some_and(|limit| quiet >= limit && self.activity.idle_for(limit))
    }

    /// Returns true when the process that started this server has exited.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos")),
        allow(dead_code, reason = "Only the Unix socket stops on its own")
    )]
    pub(crate) fn orphaned(&self) -> bool {
        #[cfg(unix)]
        return self
            .parent
            .is_some_and(|parent| parent != std::os::unix::process::parent_id());
        #[cfg(not(unix))]
        return self.parent.is_some();
    }
}

/// Whether the worker is running and when it last did work.
pub(crate) struct Activity {
    running: AtomicBool,
    last_work: Mutex<Instant>,
}

impl Activity {
    fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            last_work: Mutex::new(Instant::now()),
        }
    }

    /// Marks the worker as running until the returned guard drops.
    pub(crate) fn start(&self) -> Running<'_> {
        self.running.store(true, Ordering::Relaxed);
        Running(self)
    }

    /// Records that the worker just finished some work.
    pub(crate) fn worked(&self) {
        *self
            .last_work
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    fn idle_for(&self, limit: Duration) -> bool {
        !self.running.load(Ordering::Relaxed)
            && self
                .last_work
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .elapsed()
                >= limit
    }
}

/// Clears the running mark when the worker returns.
pub(crate) struct Running<'a>(&'a Activity);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::Relaxed);
    }
}

pub(crate) fn lock_workspace(database: &Path) -> io::Result<File> {
    lock_file(
        &database.with_extension("sqlite3-broker-lock"),
        "A Rexy server already owns this workspace and mode",
    )
}

#[cfg(windows)]
fn lock_file(path: &Path, occupied: &str) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    const SHARING_VIOLATION: i32 = 32;
    // Hold an exclusive handle until the broker closes. This also prevents rename and deletion.
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .share_mode(0)
        .open(path)
        .map_err(|error| {
            if error.raw_os_error() == Some(SHARING_VIOLATION) {
                io::Error::new(io::ErrorKind::AddrInUse, occupied)
            } else {
                error
            }
        })
}

#[cfg(not(windows))]
fn lock_file(path: &Path, occupied: &str) -> io::Result<File> {
    use std::fs::TryLockError;

    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(io::Error::new(io::ErrorKind::AddrInUse, occupied)),
        Err(TryLockError::Error(error)) => Err(error),
    }
}
