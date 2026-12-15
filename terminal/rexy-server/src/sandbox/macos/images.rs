use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

pub(super) fn stage_kernel(source: &Path, destination: &Path) -> io::Result<String> {
    let mut staged = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(destination)?;
    copy_and_hash(source, &mut staged).map(|(_, digest)| digest)
}

pub(super) fn stage_base(
    source: &Path,
    destination: &mut impl Write,
    kernel_digest: &str,
    expected: &str,
) -> io::Result<u64> {
    let (size, base_digest) = copy_and_hash(source, destination)?;
    // Match the exact output of `shasum -a 256 kernel initramfs` in the builder.
    let records = format!("{kernel_digest}  kernel\n{base_digest}  initramfs\n");
    let actual = format!("{:x}", Sha256::digest(records));
    if actual != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The staged development guest images do not match the recorded identity.",
        ));
    }
    Ok(size)
}

fn copy_and_hash(source: &Path, destination: &mut impl Write) -> io::Result<(u64, String)> {
    let mut source = BufReader::new(File::open(source)?);
    let mut digest = Sha256::new();
    let mut size = 0;
    loop {
        let bytes = source.fill_buf()?;
        if bytes.is_empty() {
            break;
        }
        destination.write_all(bytes)?;
        digest.update(bytes);
        let count = bytes.len();
        size += count as u64;
        source.consume(count);
    }
    Ok((size, format!("{:x}", digest.finalize())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // SHA-256 of the two checksum records for the original fixture bytes.
    const IDENTITY: &str = "22354cfebe2e6a2a9d78856b37b42b344e760663a3a269067e303be3bf6b9ca1";

    #[test]
    fn matching_identity_verifies_the_staged_bytes() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let kernel = root.path().join("kernel");
        let base = root.path().join("initramfs");
        let staged_kernel = root.path().join("staged-kernel");
        fs::write(&kernel, b"kernel-fixture")?;
        fs::write(&base, b"base-fixture")?;
        let digest = stage_kernel(&kernel, &staged_kernel)?;
        fs::write(&kernel, b"replacement")?;
        let mut staged_base = Vec::new();
        assert_eq!(stage_base(&base, &mut staged_base, &digest, IDENTITY)?, 12);
        assert_eq!(fs::read(staged_kernel)?, b"kernel-fixture");
        assert_eq!(staged_base, b"base-fixture");
        Ok(())
    }

    #[test]
    fn changed_kernel_or_base_fails_verification() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let kernel = root.path().join("kernel");
        let base = root.path().join("initramfs");
        for (i, (kernel_bytes, base_bytes)) in [
            ("changed-kernel", "base-fixture"),
            ("kernel-fixture", "changed-base"),
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(&kernel, kernel_bytes)?;
            fs::write(&base, base_bytes)?;
            let digest = stage_kernel(&kernel, &root.path().join(format!("staged-{i}")))?;
            let Err(error) = stage_base(&base, &mut Vec::new(), &digest, IDENTITY) else {
                return Err(io::Error::other(format!(
                    "Image verification accepted mismatched fixture: kernel={kernel_bytes}, base={base_bytes}"
                )));
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
        Ok(())
    }
}
