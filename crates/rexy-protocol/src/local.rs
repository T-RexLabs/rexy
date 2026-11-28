//! Filesystem checks for a same-user Unix socket.

use std::{
    fs, io,
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::{Path, PathBuf},
};

/// Resolves a socket path under a private, same-user directory.
///
/// # Errors
/// Returns an error when the parent is missing or another user can replace it.
pub fn socket_path(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "A socket filename is required")
    })?;
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = parent.canonicalize()?;
    let user = nix::unistd::geteuid().as_raw();
    let private = fs::symlink_metadata(&parent)?;
    if !private.is_dir() || private.uid() != user || private.mode() & 0o077 != 0 {
        return Err(private_directory());
    }
    for ancestor in parent.ancestors().skip(1) {
        let metadata = fs::symlink_metadata(ancestor)?;
        if !metadata.is_dir()
            || (metadata.uid() != 0 && metadata.uid() != user)
            || metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0
        {
            return Err(private_directory());
        }
    }
    Ok(parent.join(name))
}

/// Checks the actual user of the process at the other end of a local socket.
/// # Errors
/// Returns an error when the kernel cannot identify the peer or the user differs.
pub fn require_same_user(stream: &UnixStream) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let user = nix::unistd::getpeereid(stream)?.0.as_raw();
    #[cfg(target_os = "linux")]
    let user =
        nix::sys::socket::getsockopt(stream, nix::sys::socket::sockopt::PeerCredentials)?.uid();
    if user == nix::unistd::geteuid().as_raw() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The Rexy socket peer belongs to another user",
        ))
    }
}

fn private_directory() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "The socket needs a private directory owned by the current user",
    )
}
