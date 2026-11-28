#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;

use crate::app::Server;
use std::{
    fs::{File, OpenOptions, TryLockError},
    io::{self, BufReader, BufWriter},
    path::Path,
    sync::{atomic::AtomicBool, Arc, Mutex},
};

pub(crate) enum Transport {
    Stdio,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Socket(unix::Socket),
}

impl Transport {
    pub(crate) fn prepare(path: Option<&Path>) -> io::Result<Self> {
        if let Some(path) = path {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            return Ok(Self::Socket(unix::Socket::bind(path)?));
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                let _ = path;
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Listening requires Unix socket support on this host",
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
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = stop;
        match self {
            Self::Stdio => Server::serve(
                server,
                &mut BufReader::new(io::stdin().lock()),
                &mut BufWriter::new(io::stdout().lock()),
            ),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Self::Socket(socket) => socket.serve(server, stop),
        }
    }
}

pub(crate) fn lock_workspace(database: &Path) -> io::Result<File> {
    lock_file(
        &database.with_extension("sqlite3-broker-lock"),
        "A Rexy server already owns this workspace and mode",
    )
}

fn lock_file(path: &Path, occupied: &str) -> io::Result<File> {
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
