use crate::workspace::Snapshot;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(super) fn write_request(
    copy_base: impl FnOnce(&mut BufWriter<File>) -> io::Result<u64>,
    destination: &Path,
    snapshot: &Snapshot,
    directory: &str,
    argv: &[&str],
    nonce: &str,
    stopping: &impl Fn() -> bool,
) -> io::Result<()> {
    let destination = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)?;
    let mut file = BufWriter::new(destination);
    let base_size = copy_base(&mut file)?;
    pad(
        &mut file,
        usize::try_from(base_size % 4).unwrap_or_default(),
    )?;
    let mut archive = Archive {
        writer: file,
        inode: 0,
    };
    archive.directory("rexy", 0o700)?;
    let mut arguments = Vec::new();
    for argument in argv {
        arguments.extend_from_slice(argument.as_bytes());
        arguments.push(0);
    }
    archive.bytes("rexy/argv", &arguments, 0o600)?;
    archive.bytes("rexy/nonce", nonce.as_bytes(), 0o600)?;
    let cwd = if directory == "." {
        "/workspace".to_owned()
    } else {
        format!("/workspace/{directory}")
    };
    archive.bytes("rexy/directory", cwd.as_bytes(), 0o600)?;
    archive.directory("workspace", 0o555)?;
    archive.tree(snapshot.path(), "workspace", stopping)?;
    archive.bytes("TRAILER!!!", &[], 0)?;
    archive.writer.flush()
}

struct Archive<W> {
    writer: W,
    inode: u32,
}

impl<W: Write> Archive<W> {
    fn tree(
        &mut self,
        source: &Path,
        prefix: &str,
        stopping: &impl Fn() -> bool,
    ) -> io::Result<()> {
        for entry in fs::read_dir(source)? {
            if stopping() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Sandbox staging stopped",
                ));
            }
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(invalid_snapshot)?;
            let path = format!("{prefix}/{name}");
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                self.directory(&path, 0o555)?;
                self.tree(&entry.path(), &path, stopping)?;
            } else if metadata.is_file() && metadata.nlink() == 1 {
                let mode = if metadata.mode() & 0o111 == 0 {
                    0o444
                } else {
                    0o555
                };
                self.file(&path, &entry.path(), metadata.len(), mode, stopping)?;
            } else {
                return Err(invalid_snapshot());
            }
        }
        Ok(())
    }

    fn directory(&mut self, name: &str, mode: u32) -> io::Result<()> {
        self.entry(name, 0, 0o040_000 | mode)
    }

    fn bytes(&mut self, name: &str, data: &[u8], mode: u32) -> io::Result<()> {
        self.entry(
            name,
            data.len().try_into().map_err(|_| invalid_snapshot())?,
            0o100_000 | mode,
        )?;
        self.writer.write_all(data)?;
        pad(&mut self.writer, data.len())
    }

    fn file(
        &mut self,
        name: &str,
        path: &Path,
        size: u64,
        mode: u32,
        stopping: &impl Fn() -> bool,
    ) -> io::Result<()> {
        let size = u32::try_from(size).map_err(|_| invalid_snapshot())?;
        self.entry(name, size, 0o100_000 | mode)?;
        let mut file = File::open(path)?.take(u64::from(size));
        let mut remaining = size;
        let mut buffer = [0; 8192];
        while remaining != 0 {
            if stopping() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Sandbox staging stopped",
                ));
            }
            let length = file.read(&mut buffer)?;
            if length == 0 {
                return Err(invalid_snapshot());
            }
            self.writer.write_all(&buffer[..length])?;
            remaining -= u32::try_from(length).map_err(|_| invalid_snapshot())?;
        }
        pad(&mut self.writer, size as usize)
    }

    fn entry(&mut self, name: &str, size: u32, mode: u32) -> io::Result<()> {
        self.inode = self.inode.checked_add(1).ok_or_else(invalid_snapshot)?;
        let name_size = name.len() + 1;
        write!(
            self.writer,
            "070701{:08x}{mode:08x}00000000000000000000000100000000{size:08x}00000000000000000000000000000000{name_size:08x}00000000",
            self.inode,
        )?;
        self.writer.write_all(name.as_bytes())?;
        self.writer.write_all(b"\0")?;
        pad(&mut self.writer, 110 + name_size)
    }
}

fn pad(writer: &mut impl Write, size: usize) -> io::Result<()> {
    writer.write_all(&[0; 3][..(4 - size % 4) % 4])
}

fn invalid_snapshot() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The staged snapshot cannot be transferred",
    )
}
