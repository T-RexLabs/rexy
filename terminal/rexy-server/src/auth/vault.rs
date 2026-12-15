use super::{Failure, StoredAccount};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_SIZE: u64 = 1024 * 1024;

pub(super) struct Vault {
    root: PathBuf,
}

pub(super) struct Transaction<'a> {
    _lock: File,
    root: &'a Path,
    pub(super) accounts: Accounts,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Accounts {
    pub(super) host: String,
    pub(super) entries: BTreeMap<String, StoredAccount>,
}

impl Vault {
    pub(super) fn local() -> Result<Self, Failure> {
        Self::at(crate::config::default_state_dir()?.join("credentials"))
    }

    pub(super) fn at(root: PathBuf) -> Result<Self, Failure> {
        let mut create = fs::DirBuilder::new();
        create.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            create.mode(0o700);
        }
        create.create(&root)?;
        let metadata = root.symlink_metadata()?;
        check_permissions(&metadata, true)?;
        Ok(Self { root })
    }

    pub(super) fn lock(&self, deadline: Instant) -> Result<Transaction<'_>, Failure> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let path = self.root.join("chatgpt.lock");
        if path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_symlink())
        {
            return Err("Invalid credential lock file.".into());
        }
        let lock = options.open(path)?;
        check_permissions(&lock.metadata()?, false)?;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err("The ChatGPT credential store is busy.".into())
                }
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        Ok(Transaction {
            _lock: lock,
            root: &self.root,
            accounts: self.read()?,
        })
    }

    fn read(&self) -> Result<Accounts, Failure> {
        let path = self.root.join("chatgpt.json");
        match path.symlink_metadata() {
            Ok(metadata) => check_permissions(&metadata, false)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Accounts::default()),
            Err(error) => return Err(error.into()),
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_SIZE + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_SIZE {
            return Err("Invalid ChatGPT credential store size.".into());
        }
        #[cfg(windows)]
        let bytes = protection::unprotect(&bytes)?;
        serde_json::from_slice(&bytes).map_err(|_| "Invalid ChatGPT credential store.".into())
    }
}

impl Transaction<'_> {
    pub(super) fn save(&self) -> Result<(), Failure> {
        let path = self.root.join("chatgpt.json");
        let payload = serde_json::to_vec(&self.accounts)?;
        #[cfg(windows)]
        let payload = protection::protect(&payload)?;
        if payload.len() as u64 > MAX_SIZE {
            return Err("ChatGPT credential store size limit reached.".into());
        }
        let mut temporary = tempfile::NamedTempFile::new_in(self.root)?;
        check_permissions(&temporary.as_file().metadata()?, false)?;
        temporary.write_all(&payload)?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        #[cfg(unix)]
        File::open(self.root)?.sync_all()?;
        Ok(())
    }
}

fn check_permissions(metadata: &fs::Metadata, directory: bool) -> Result<(), Failure> {
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err("Invalid ChatGPT credential store path.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 || metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err("ChatGPT credentials require owner-only permissions.".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
mod protection {
    use super::Failure;
    use std::{
        io::Write,
        path::PathBuf,
        process::{Command, Stdio},
    };

    const SCRIPT: &str = r"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
$bytes = [System.IO.MemoryStream]::new()
[Console]::OpenStandardInput().CopyTo($bytes)
$scope = [System.Security.Cryptography.DataProtectionScope]::CurrentUser
if ($env:REXY_CREDENTIAL_OPERATION -eq 'seal') {
    $result = [System.Security.Cryptography.ProtectedData]::Protect($bytes.ToArray(), $null, $scope)
} else {
    $result = [System.Security.Cryptography.ProtectedData]::Unprotect($bytes.ToArray(), $null, $scope)
}
[Console]::OpenStandardOutput().Write($result, 0, $result.Length)
";

    pub(super) fn protect(bytes: &[u8]) -> Result<Vec<u8>, Failure> {
        transform(bytes, "seal")
    }
    pub(super) fn unprotect(bytes: &[u8]) -> Result<Vec<u8>, Failure> {
        transform(bytes, "unseal")
    }

    fn transform(bytes: &[u8], operation: &str) -> Result<Vec<u8>, Failure> {
        let system =
            std::env::var_os("SystemRoot").ok_or("Windows system directory unavailable.")?;
        let powershell =
            PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        if !powershell.is_absolute() {
            return Err("Windows system directory unavailable.".into());
        }
        let mut process = Command::new(powershell)
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("REXY_CREDENTIAL_OPERATION", operation)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let written = process
            .stdin
            .take()
            .ok_or("Credential protection input is unavailable.")
            .and_then(|mut input| {
                input
                    .write_all(bytes)
                    .map_err(|_| "Credential protection input is unavailable.")
            });
        if written.is_err() {
            let _ = process.kill();
        }
        let output = process.wait_with_output()?;
        if written.is_err() || !output.status.success() || output.stdout.is_empty() {
            return Err("Windows could not protect or read the ChatGPT credentials.".into());
        }
        Ok(output.stdout)
    }
}
