#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(windows)]
mod windows;

use crate::app::Server;
use std::{
    fs::{File, OpenOptions},
    io::{self, BufReader, BufWriter},
    path::Path,
    sync::{atomic::AtomicBool, Arc, Mutex},
};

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
    ) -> io::Result<()> {
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let _ = stop;
        match self {
            Self::Stdio => Server::serve(
                server,
                &mut BufReader::new(io::stdin().lock()),
                &mut BufWriter::new(io::stdout().lock()),
            ),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Self::Socket(socket) => socket.serve(server, stop),
            #[cfg(windows)]
            Self::Pipe(pipe) => windows::serve(&pipe, server, stop),
        }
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
