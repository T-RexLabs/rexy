use crate::app::Server;
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use signal_hook::{consts::signal, flag, low_level, SigId};
use std::{
    fs::{self, File, Metadata},
    io::{self, BufReader, BufWriter},
    net::Shutdown,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Instant,
};

const MAX_PEERS: usize = 16;
/// Maximum time between shutdown, idle, and peer checks with no connections.
const ACCEPT_TIMEOUT: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 25_000_000,
};

pub(crate) struct Socket {
    listener: UnixListener,
    path: PathBuf,
    metadata: Metadata,
    _lock: File,
}

impl Socket {
    pub(crate) fn bind(path: &Path) -> io::Result<Self> {
        let path = rexy_protocol::local::socket_path(path)?;
        let mut lock_path = path.clone().into_os_string();
        lock_path.push(".lock");
        let lock = super::lock_file(Path::new(&lock_path), "The Rexy socket is in use")?;
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_socket() => match UnixStream::connect(&path) {
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                    fs::remove_file(&path)?;
                }
                Ok(_) => return Err(occupied()),
                Err(error) => return Err(error),
            },
            Ok(_) => return Err(occupied()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&path)?;
        let socket = Self {
            listener,
            metadata: fs::symlink_metadata(&path)?,
            path,
            _lock: lock,
        };
        fs::set_permissions(&socket.path, fs::Permissions::from_mode(0o600))?;
        socket.listener.set_nonblocking(true)?;
        Ok(socket)
    }

    pub(super) fn serve(
        &self,
        server: &Arc<Mutex<Server>>,
        stop: &Arc<AtomicBool>,
        watch: &super::Watch,
    ) -> io::Result<()> {
        let _signals = Signals::register(stop)?;
        let mut peers = Peers::default();
        let mut quiet_since = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            peers.reap();
            if !peers.0.is_empty() {
                quiet_since = Instant::now();
            } else if watch.expired(quiet_since.elapsed()) {
                break;
            }
            if watch.orphaned() {
                break;
            }
            if let Some(stream) = self.accept(peers.0.len() < MAX_PEERS)? {
                peers.add(stream, Arc::clone(server))?;
            }
        }
        Ok(())
    }

    /// Waits for a connection or the next lifecycle check. Accepts one
    /// same-user client when `room` allows it.
    pub(crate) fn accept(&self, room: bool) -> io::Result<Option<UnixStream>> {
        let mut fds = [PollFd::new(&self.listener, PollFlags::IN)];
        match poll(&mut fds, Some(&ACCEPT_TIMEOUT)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => return Ok(None),
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        match self.listener.accept() {
            Ok((stream, _)) if room && rexy_protocol::local::require_same_user(&stream).is_ok() => {
                stream.set_nonblocking(false)?;
                Ok(Some(stream))
            }
            Ok(_) => Ok(None),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|metadata| {
            metadata.file_type().is_socket()
                && metadata.dev() == self.metadata.dev()
                && metadata.ino() == self.metadata.ino()
        }) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn occupied() -> io::Error {
    io::Error::new(io::ErrorKind::AddrInUse, "The Rexy socket path is in use")
}

/// Sets a stop flag on SIGINT and SIGTERM until dropped.
pub(crate) struct Signals(Vec<SigId>);

impl Signals {
    pub(crate) fn register(stop: &Arc<AtomicBool>) -> io::Result<Self> {
        let mut signals = Self(Vec::new());
        for signal in [signal::SIGINT, signal::SIGTERM] {
            signals.0.push(flag::register(signal, Arc::clone(stop))?);
        }
        Ok(signals)
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        for signal in self.0.drain(..) {
            low_level::unregister(signal);
        }
    }
}

#[derive(Default)]
struct Peers(Vec<(UnixStream, JoinHandle<()>)>);

impl Peers {
    fn add(&mut self, stream: UnixStream, server: Arc<Mutex<Server>>) -> io::Result<()> {
        let output = stream.try_clone()?;
        let control = stream.try_clone()?;
        let peer = thread::Builder::new()
            .name("rexy-client".into())
            .spawn(move || {
                let _ = Server::serve(
                    &server,
                    &mut BufReader::new(stream),
                    &mut BufWriter::new(output),
                );
            })?;
        self.0.push((control, peer));
        Ok(())
    }

    fn reap(&mut self) {
        let mut index = 0;
        while index < self.0.len() {
            if self.0[index].1.is_finished() {
                let (_, peer) = self.0.swap_remove(index);
                let _ = peer.join();
            } else {
                index += 1;
            }
        }
    }
}

impl Drop for Peers {
    fn drop(&mut self) {
        for (stream, _) in &self.0 {
            let _ = stream.shutdown(Shutdown::Both);
        }
        for (_, peer) in self.0.drain(..) {
            let _ = peer.join();
        }
    }
}
