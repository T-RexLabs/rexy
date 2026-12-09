mod archive;
mod cache;
mod images;

use super::output::{RunOutput, Termination};
use super::process::{capture, capture_parent_bound, RawOutput};
use crate::workspace::{self, Snapshot};
use std::{
    cell::Cell,
    env,
    fmt::Write as _,
    fs, io,
    net::TcpListener,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::{Duration, Instant},
};

const OUTPUT_BYTES: usize = 32 * 1024;
const SERIAL_BYTES: usize = 96 * 1024;
static WORKSPACE: OnceLock<PathBuf> = OnceLock::new();

pub(super) fn set_workspace(path: &Path) {
    let _ = WORKSPACE.set(path.into());
}

pub(super) fn development_configured() -> bool {
    Development::directory().is_some()
}

struct Artifacts {
    launcher: PathBuf,
    kernel: PathBuf,
    initramfs: PathBuf,
    development: Option<DevelopmentLaunch>,
}

struct DevelopmentLaunch {
    cache: PathBuf,
    expected_identity: String,
}

impl Artifacts {
    fn locate() -> io::Result<Self> {
        let directory = if let Some(path) = env::var_os("REXY_MACOS_SANDBOX_DIR") {
            PathBuf::from(path)
        } else {
            env::current_exe()?.with_file_name("rexy-macos-sandbox")
        };
        let directory = directory.canonicalize().map_err(|_| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Build the macOS sandbox with make macos-sandbox.",
            )
        })?;
        if directory.join("development").try_exists()? {
            return Err(io::Error::other(
                "Use REXY_MACOS_DEV_SANDBOX_DIR for a development guest.",
            ));
        }
        Self::in_directory(&directory)
    }

    fn in_directory(directory: &Path) -> io::Result<Self> {
        let artifacts = Self {
            launcher: directory.join("launcher"),
            kernel: directory.join("kernel"),
            initramfs: directory.join("initramfs"),
            development: None,
        };
        for file in [&artifacts.launcher, &artifacts.kernel, &artifacts.initramfs] {
            if !fs::symlink_metadata(file).is_ok_and(|metadata| metadata.is_file()) {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "The macOS sandbox bundle is incomplete.",
                ));
            }
        }
        Ok(artifacts)
    }

    /// Checks the launcher before a run. A stop during these probes kills
    /// them, so it returns `Interrupted` rather than blaming the host.
    fn verify(&self, stopping: &impl Fn() -> bool) -> io::Result<()> {
        let mut verify = Command::new("/usr/bin/codesign");
        verify
            .env_clear()
            .args(["--verify", "--strict"])
            .arg(&self.launcher);
        let signed = capture(verify, Duration::from_secs(3), 8192, stopping)?.into_text();
        if stopping() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if !signed.is_success() {
            return Err(io::Error::other(
                "The native virtual machine launcher has an invalid signature.",
            ));
        }
        let mut command = Command::new(&self.launcher);
        command.env_clear().arg("--available");
        let available = capture(command, Duration::from_secs(3), 8192, stopping)?.into_text();
        if stopping() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if !available.is_success() {
            return Err(io::Error::other(
                "Apple Virtualization is unavailable on this host.",
            ));
        }
        Ok(())
    }
}

struct Development {
    artifacts: Artifacts,
    identity: String,
    cache_root: Option<PathBuf>,
}

impl Development {
    fn directory() -> Option<PathBuf> {
        if let Some(path) = env::var_os("REXY_MACOS_DEV_SANDBOX_DIR") {
            return Some(path.into());
        }
        let directory = env::current_exe()
            .ok()?
            .with_file_name("rexy-macos-dev-sandbox");
        let directory = directory.canonicalize().ok()?;
        if WORKSPACE
            .get()
            .is_some_and(|workspace| directory.starts_with(workspace))
        {
            return None;
        }
        Some(directory)
    }

    fn selected() -> io::Result<Option<Self>> {
        let Some(directory) = Self::directory() else {
            return Ok(None);
        };
        let cache_root = if let Some(path) = env::var_os("REXY_MACOS_DEV_CACHE_DIR") {
            PathBuf::from(path)
        } else {
            let path = crate::config::default_state_dir()?
                .join("cache")
                .join("macos-dev");
            if WORKSPACE
                .get()
                .is_some_and(|workspace| path.starts_with(workspace))
            {
                return Err(io::Error::other(
                    "The development cache must be outside the workspace.",
                ));
            }
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&path)?;
            path
        }
        .canonicalize()?;
        if WORKSPACE
            .get()
            .is_some_and(|workspace| cache_root.starts_with(workspace))
        {
            return Err(io::Error::other(
                "The development cache must be outside the workspace.",
            ));
        }
        let metadata = fs::metadata(&cache_root)?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "The development cache directory must be private (mode 0700).",
            ));
        }
        Self::open(&directory, Some(cache_root)).map(Some)
    }

    fn verification() -> io::Result<Option<Self>> {
        let directory = if let Some(path) = env::var_os("REXY_MACOS_DEV_SANDBOX_DIR") {
            PathBuf::from(path)
        } else {
            let standard = Artifacts::locate()?;
            standard
                .launcher
                .parent()
                .ok_or_else(|| io::Error::other("Missing standard guest directory"))?
                .with_file_name("rexy-macos-dev-sandbox")
        };
        if !directory.try_exists()? {
            return Ok(None);
        }
        Self::open(&directory, None).map(Some)
    }

    fn open(directory: &Path, cache_root: Option<PathBuf>) -> io::Result<Self> {
        let directory = directory.canonicalize()?;
        let marker = directory.join("development");
        let identity = fs::symlink_metadata(&marker)
            .ok()
            .filter(|metadata| metadata.is_file() && metadata.len() == 65)
            .map(|_| fs::read_to_string(&marker))
            .transpose()?
            .unwrap_or_default();
        let identity = identity.trim_end();
        if identity.len() != 64 || !identity.as_bytes().iter().all(u8::is_ascii_hexdigit) {
            return Err(io::Error::other(
                "Build the development guest with make macos-dev-sandbox.",
            ));
        }
        Ok(Self {
            artifacts: Artifacts::in_directory(&directory)?,
            identity: identity.into(),
            cache_root,
        })
    }
}

pub(super) fn development_policy() -> io::Result<Option<String>> {
    Ok(Development::selected()?
        .map(|profile| format!("{}{}", super::DEVELOPMENT_POLICY_PREFIX, profile.identity)))
}

pub(super) fn verification_policy() -> io::Result<Option<String>> {
    Ok(Development::verification()?
        .map(|profile| format!("{}{}", super::VERIFICATION_POLICY_PREFIX, profile.identity)))
}

pub(super) fn development_readiness(stopping: &impl Fn() -> bool) -> Result<Vec<String>, String> {
    let check = || -> io::Result<Vec<String>> {
        let Some(mut profile) = Development::selected()? else {
            return Ok(Vec::new());
        };
        profile.artifacts.verify(stopping)?;
        let root = tempfile::tempdir()?;
        let source = root.path().join("project");
        fs::create_dir(&source)?;
        let snapshot = workspace::Workspace::open(&source)?.stage(stopping)?;
        let disk = cache::Disk::scratch(root.path())?;
        profile.artifacts.development = Some(DevelopmentLaunch {
            cache: disk.path().into(),
            expected_identity: profile.identity,
        });
        let (output, _) = invoke(
            &profile.artifacts,
            &snapshot,
            ".",
            &[
                "/bin/bash",
                "-ec",
                r#"test ! -w .
test -z "${OPENAI_API_KEY+x}${SSH_AUTH_SOCK+x}"
if awk 'NR > 2 && $1 != "lo:" { found=1 } END { exit !found }' /proc/net/dev; then exit 3; fi
mise exec -- cargo --version
printf 'rexy-tool:cargo\n'
if test -f /etc/rexy-go-version; then
    version=$(cat /etc/rexy-go-version)
    mise exec "go@$version" -- go version
    printf 'rexy-tool:go\n'
    python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); s.listen(); s.close()'
fi
for tool in bash python3 cc clang-14 mise rustc dotnet node; do
    if command -v "$tool" >/dev/null 2>&1; then printf 'rexy-tool:%s\n' "$tool"; fi
done"#,
            ],
            Duration::from_secs(60),
            false,
            stopping,
        )?;
        require_success(&output)?;
        Ok(output
            .stdout
            .lines()
            .filter_map(|line| line.strip_prefix("rexy-tool:"))
            .filter(|tool| !tool.is_empty())
            .map(str::to_owned)
            .collect())
    };
    check().map_err(|error| format!("Apple Virtualization development guest check failed: {error}"))
}

pub(super) fn execute_development(
    snapshot: &Snapshot,
    directory: &str,
    argv: &[&str],
    policy: &str,
    stopping: &impl Fn() -> bool,
) -> io::Result<RunOutput> {
    let (selected, identity) =
        if let Some(identity) = policy.strip_prefix(super::VERIFICATION_POLICY_PREFIX) {
            (Development::verification()?, Some(identity))
        } else {
            (
                Development::selected()?,
                policy.strip_prefix(super::DEVELOPMENT_POLICY_PREFIX),
            )
        };
    let mut profile = selected
        .filter(|profile| identity == Some(profile.identity.as_str()))
        .ok_or_else(|| io::Error::other("The recorded development guest is unavailable."))?;
    let workspace = snapshot.workspace().canonicalize()?;
    if profile
        .artifacts
        .initramfs
        .strip_prefix(&workspace)
        .ok()
        .and_then(Path::to_str)
        .is_some_and(workspace::valid_path)
    {
        return Err(io::Error::other(
            "The development guest must be outside editable workspace paths.",
        ));
    }
    if stopped_while_verifying(&profile.artifacts, stopping)? {
        return Ok(RunOutput::empty(Termination::Cancelled));
    }
    let scratch = tempfile::tempdir()?;
    let mut disk = if let Some(cache_root) = &profile.cache_root {
        cache::Disk::for_workspace(cache_root, snapshot, &profile.identity, scratch.path())?
    } else {
        cache::Disk::scratch(scratch.path())?
    };
    profile.artifacts.development = Some(DevelopmentLaunch {
        cache: disk.path().into(),
        expected_identity: profile.identity,
    });
    let (output, _) = invoke(
        &profile.artifacts,
        snapshot,
        directory,
        argv,
        Duration::from_millis(u64::from(super::DEVELOPMENT_TIMEOUT_MS)),
        false,
        stopping,
    )?;
    if output.termination == Termination::Exited {
        disk.confirm()?;
    }
    Ok(output)
}

pub(super) fn configured() -> Result<(), String> {
    Artifacts::locate()
        .map(|_| ())
        .map_err(|error| format!("Apple Virtualization check failed: {error}"))
}

pub(super) fn readiness(stopping: &impl Fn() -> bool) -> Result<(), String> {
    let check = || {
        let artifacts = Artifacts::locate()?;
        artifacts.verify(stopping)?;
        let temp = tempfile::tempdir()?;
        let workspace = workspace::Workspace::open(temp.path())?;
        let snapshot = workspace.stage(stopping)?;
        let (output, _) = invoke(
            &artifacts,
            &snapshot,
            ".",
            &["/usr/bin/true"],
            Duration::from_secs(20),
            false,
            stopping,
        )?;
        require_success(&output)
    };
    check().map_err(|error| format!("Apple Virtualization check failed: {error}"))
}

pub(super) fn execute(
    snapshot: &Snapshot,
    directory: &str,
    argv: &[&str],
    timeout: Duration,
    stopping: &impl Fn() -> bool,
) -> io::Result<RunOutput> {
    let artifacts = Artifacts::locate()?;
    if stopped_while_verifying(&artifacts, stopping)? {
        return Ok(RunOutput::empty(Termination::Cancelled));
    }
    invoke(
        &artifacts, snapshot, directory, argv, timeout, false, stopping,
    )
    .map(|(output, _)| output)
}

/// A command stopped before its guest starts is cancelled, not failed.
fn stopped_while_verifying(
    artifacts: &Artifacts,
    stopping: &impl Fn() -> bool,
) -> io::Result<bool> {
    match artifacts.verify(stopping) {
        Ok(()) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(true),
        Err(error) => Err(error),
    }
}

fn invoke(
    artifacts: &Artifacts,
    snapshot: &Snapshot,
    directory: &str,
    argv: &[&str],
    timeout: Duration,
    cancel_after_start: bool,
    stopping: &impl Fn() -> bool,
) -> io::Result<(RunOutput, bool)> {
    if directory != "."
        && !(workspace::valid_path(directory) && snapshot.path().join(directory).is_dir())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid command directory",
        ));
    }
    if argv.is_empty() || argv[0].is_empty() || argv.iter().any(|arg| arg.contains('\0')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid command arguments",
        ));
    }
    if stopping() {
        return Ok((RunOutput::empty(Termination::Cancelled), false));
    }
    let temporary = tempfile::Builder::new()
        .prefix("rexy-vm-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let disk = temporary.path().join("initramfs");
    let staged_kernel = temporary.path().join("kernel");
    let kernel = match &artifacts.development {
        Some(_) => &staged_kernel,
        None => &artifacts.kernel,
    };
    let nonce = nonce()?;
    match archive::write_request(
        |destination| match &artifacts.development {
            Some(development) => {
                let kernel_digest = images::stage_kernel(&artifacts.kernel, kernel)?;
                images::stage_base(
                    &artifacts.initramfs,
                    destination,
                    &kernel_digest,
                    &development.expected_identity,
                )
            }
            None => io::copy(&mut fs::File::open(&artifacts.initramfs)?, destination),
        },
        &disk,
        snapshot,
        directory,
        argv,
        &nonce,
        stopping,
    ) {
        Err(error) if error.kind() == io::ErrorKind::Interrupted && stopping() => {
            return Ok((RunOutput::empty(Termination::Cancelled), false));
        }
        result => result?,
    }
    let mut command = Command::new(&artifacts.launcher);
    command.env_clear().arg(kernel).arg(&disk);
    if let Some(development) = &artifacts.development {
        command.arg(&development.cache);
    }
    let marker = format!("\nREXY/1 START {nonce}\n");
    let observed = Cell::new(None::<Instant>);
    let observe = |bytes: &[u8]| {
        if !cancel_after_start {
            return false;
        }
        if let Some(launched) = observed.get() {
            return launched.elapsed() >= Duration::from_millis(350);
        }
        if find_bytes(bytes, marker.as_bytes()).is_some() {
            observed.set(Some(Instant::now()));
        }
        false
    };
    let result = capture_parent_bound(command, timeout, SERIAL_BYTES, stopping, &observe)?;
    let started = find_bytes(&result.stdout, marker.as_bytes()).is_some();
    let output = finish(&result, &nonce)?;
    Ok((output, started))
}

fn nonce() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    let mut result = String::with_capacity(32);
    for byte in bytes {
        write!(result, "{byte:02x}").map_err(io::Error::other)?;
    }
    Ok(result)
}

fn finish(result: &RawOutput, nonce: &str) -> io::Result<RunOutput> {
    if result.termination != Termination::Exited {
        return Ok(RunOutput::empty(result.termination));
    }
    let header = format!("\nREXY/1 {nonce} ");
    let Some(start) = find_bytes(&result.stdout, header.as_bytes()) else {
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(io::Error::other(format!(
            "The guest returned no command result. {}",
            stderr.trim()
        )));
    };
    decode(&result.stdout[start + header.len()..])
}

fn decode(record: &[u8]) -> io::Result<RunOutput> {
    let error = || io::Error::new(io::ErrorKind::InvalidData, "Invalid guest command result");
    let end = record
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or_else(error)?;
    let fields = std::str::from_utf8(&record[..end]).map_err(|_| error())?;
    let mut fields = fields.split_ascii_whitespace();
    let status: u8 = fields
        .next()
        .and_then(|field| field.parse().ok())
        .ok_or_else(error)?;
    let stdout: usize = fields
        .next()
        .and_then(|field| field.parse().ok())
        .ok_or_else(error)?;
    let stderr: usize = fields
        .next()
        .and_then(|field| field.parse().ok())
        .ok_or_else(error)?;
    if fields.next().is_some() || stdout > OUTPUT_BYTES + 1 || stderr > OUTPUT_BYTES + 1 {
        return Err(error());
    }
    let bytes = record
        .get(end + 1..end + 1 + stdout + stderr)
        .ok_or_else(error)?;
    Ok(RunOutput {
        termination: if stdout > OUTPUT_BYTES || stderr > OUTPUT_BYTES {
            Termination::OutputLimit
        } else {
            Termination::Exited
        },
        exit_code: Some(i32::from(status)),
        stdout: String::from_utf8_lossy(&bytes[..stdout.min(OUTPUT_BYTES)]).into_owned(),
        stderr: String::from_utf8_lossy(&bytes[stdout..stdout + stderr.min(OUTPUT_BYTES)])
            .into_owned(),
    })
}

fn find_bytes(bytes: &[u8], pattern: &[u8]) -> Option<usize> {
    bytes
        .windows(pattern.len())
        .position(|window| window == pattern)
}

fn require_success(output: &RunOutput) -> io::Result<()> {
    if output.is_success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Guest exited with {:?} ({:?}): {}",
            output.exit_code, output.termination, output.stderr
        )))
    }
}

pub(super) fn qualify(
    snapshot: &Snapshot,
    outside: &Path,
    checks: &mut Vec<&'static str>,
) -> io::Result<()> {
    let artifacts = Artifacts::locate()?;
    let outside = outside
        .to_str()
        .ok_or_else(|| io::Error::other("Invalid synthetic path"))?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port().to_string();
    let (output, _) = invoke(
        &artifacts,
        snapshot,
        ".",
        &[
            "/bin/bash",
            "-ec",
            r#"test "$(cat readable)" = fixture
test ! -e .env
test ! -e "$1"
test -z "${OPENAI_API_KEY+x}${SSH_AUTH_SOCK+x}"
test "$(id -u)" = 65534
if touch blocked 2>/dev/null; then exit 2; fi
if awk 'NR > 2 && $1 != "lo:" { found=1 } END { exit !found }' /proc/net/dev; then exit 3; fi
if ( : >/dev/tcp/127.0.0.1/"$2" ) 2>/dev/null; then exit 4; fi
printf 'int main(void) { return 0; }\n' > /tmp/check.c
cc /tmp/check.c -o /tmp/check
/tmp/check
printf 'guest stdout\n'
printf 'guest stderr\n' >&2"#,
            "check",
            outside,
            &port,
        ],
        Duration::from_secs(20),
        false,
        &|| false,
    )?;
    require_success(&output)?;
    if output.stdout != "guest stdout\n" || output.stderr != "guest stderr\n" {
        return Err(io::Error::other(format!(
            "Unexpected guest fixture output: stdout={:?}, stderr={:?}",
            output.stdout, output.stderr
        )));
    }
    if !matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock) {
        return Err(io::Error::other("The guest reached the host listener"));
    }
    checks.push(
        "guest-only filesystem, credentials denied, read-only project, and no network interface",
    );
    checks.push("compiled and executed a C program in guest scratch");
    let (output, started) = invoke(
        &artifacts,
        snapshot,
        ".",
        &["/bin/bash", "-c", "setsid /usr/bin/sleep 30 & wait"],
        Duration::from_secs(20),
        true,
        &|| false,
    )?;
    if output.termination != Termination::Cancelled || !started {
        return Err(io::Error::other(format!(
            "Guest cancellation check failed (command started: {started}): {output:?}"
        )));
    }
    checks.push("cancellation stops the running VM with detached work");
    let (output, started) = invoke(
        &artifacts,
        snapshot,
        ".",
        &["/usr/bin/sleep", "30"],
        Duration::from_secs(8),
        false,
        &|| false,
    )?;
    if output.termination != Termination::TimedOut || !started {
        return Err(io::Error::other(format!(
            "Guest deadline check failed (command started: {started}): {output:?}"
        )));
    }
    checks.push("wall-clock deadline stops the running VM");
    let (output, _) = invoke(
        &artifacts,
        snapshot,
        ".",
        &["/usr/bin/yes", "fixture"],
        Duration::from_secs(20),
        false,
        &|| false,
    )?;
    if output.termination != Termination::OutputLimit || output.stdout.len() != OUTPUT_BYTES {
        return Err(io::Error::other("The guest output limit check failed"));
    }
    checks.push("bounded guest output");
    Ok(())
}

pub(super) fn qualify_development(checks: &mut Vec<&'static str>) -> io::Result<()> {
    let Some(mut profile) = Development::selected()? else {
        return Err(io::Error::other("The development guest is not configured"));
    };
    profile.artifacts.verify(&|| false)?;
    let root = tempfile::tempdir()?;
    let source = root.path().join("project");
    fs::create_dir(&source)?;
    let snapshot = workspace::Workspace::open(&source)?.stage(&|| false)?;

    qualify_go(&mut profile, &source, checks)?;

    for (expected, timeout, cancel_after_start) in [
        (Termination::Cancelled, Duration::from_secs(60), true),
        (Termination::TimedOut, Duration::from_secs(25), false),
    ] {
        let scratch = tempfile::tempdir_in(root.path())?;
        let disk = cache::Disk::scratch(scratch.path())?;
        profile.artifacts.development = Some(DevelopmentLaunch {
            cache: disk.path().into(),
            expected_identity: profile.identity.clone(),
        });
        let (output, started) = invoke(
            &profile.artifacts,
            &snapshot,
            ".",
            &["/usr/bin/sleep", "90"],
            timeout,
            cancel_after_start,
            &|| false,
        )?;
        if output.termination != expected || !started {
            return Err(io::Error::other(format!(
                "Development guest expected {expected:?} (command started: {started}): {output:?}"
            )));
        }
    }
    checks.push("cancellation and deadline stop the running development guest");

    let external = root.path().join("external");
    fs::create_dir(&external)?;
    fs::write(external.join("marker"), b"external fixture\n")?;
    workspace::Workspace::open(&external)?.copy_external_input(
        Some("marker"),
        &snapshot,
        &|| false,
    )?;
    let persistent = root.path().canonicalize()?.join("persistent");
    fs::create_dir(&persistent)?;
    let scratch = tempfile::tempdir_in(root.path())?;
    let mut disk =
        cache::Disk::for_workspace(&persistent, &snapshot, &profile.identity, scratch.path())?;
    if disk.path().parent() != Some(scratch.path()) {
        return Err(io::Error::other(
            "External input did not get a scratch disk",
        ));
    }
    profile.artifacts.development = Some(DevelopmentLaunch {
        cache: disk.path().into(),
        expected_identity: profile.identity,
    });
    let (output, _) = invoke(
        &profile.artifacts,
        &snapshot,
        ".",
        &["/usr/bin/cat", "/workspace/.rexy-input/marker"],
        Duration::from_secs(60),
        false,
        &|| false,
    )?;
    require_success(&output)?;
    disk.confirm()?;
    if output.stdout != "external fixture\n" || fs::read_dir(&persistent)?.next().is_some() {
        return Err(io::Error::other(
            "Development guest external input or disposable cache check failed",
        ));
    }
    checks.push("development guest reads staged external input without touching persistent cache");
    Ok(())
}

/// Checks the provisioned Go toolchain and the VM's private TCP loopback.
/// Older pinned Rust-only images remain usable and report no Go capability.
fn qualify_go(
    profile: &mut Development,
    source: &Path,
    checks: &mut Vec<&'static str>,
) -> io::Result<()> {
    fs::write(
        source.join("go.mod"),
        "module example.invalid/localfixture\n\ngo 1.22\n",
    )?;
    fs::write(
        source.join("local_test.go"),
        r#"package localfixture

import (
    "io"
    "net"
    "testing"
    "time"
)

func TestLocalTCP(t *testing.T) {
    listener, err := net.Listen("tcp4", "127.0.0.1:0")
    if err != nil { t.Fatal(err) }
    defer listener.Close()
    client, err := net.DialTimeout("tcp4", listener.Addr().String(), time.Second)
    if err != nil { t.Fatal(err) }
    defer client.Close()
    peer, err := listener.Accept()
    if err != nil { t.Fatal(err) }
    defer peer.Close()
    if err := peer.SetReadDeadline(time.Now().Add(time.Second)); err != nil { t.Fatal(err) }
    if _, err := client.Write([]byte("fixture")); err != nil { t.Fatal(err) }
    data := make([]byte, len("fixture"))
    if _, err := io.ReadFull(peer, data); err != nil { t.Fatal(err) }
    if string(data) != "fixture" { t.Fatalf("unexpected data: %q", data) }
}
"#,
    )?;
    let snapshot = workspace::Workspace::open(source)?.stage(&|| false)?;
    let scratch = tempfile::tempdir()?;
    let disk = cache::Disk::scratch(scratch.path())?;
    profile.artifacts.development = Some(DevelopmentLaunch {
        cache: disk.path().into(),
        expected_identity: profile.identity.clone(),
    });
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port().to_string();
    let (output, _) = invoke(
        &profile.artifacts,
        &snapshot,
        ".",
        &[
            "/bin/bash",
            "-ec",
            r#"if ! test -f /etc/rexy-go-version; then printf 'legacy\n'; exit 0; fi
if awk 'NR > 2 && $1 != "lo:" { found=1 } END { exit !found }' /proc/net/dev; then exit 3; fi
if ( : >/dev/tcp/127.0.0.1/"$1" ) 2>/dev/null; then exit 4; fi
version=$(cat /etc/rexy-go-version)
mise exec "go@$version" -- go test -race -count=1 ./...
printf 'go-loopback-ok\n'"#,
            "check",
            &port,
        ],
        Duration::from_millis(u64::from(super::DEVELOPMENT_TIMEOUT_MS)),
        false,
        &|| false,
    )?;
    require_success(&output)?;
    if !matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock) {
        return Err(io::Error::other(
            "The development guest reached the host listener",
        ));
    }
    if output.stdout == "legacy\n" {
        return Ok(());
    }
    if !output.stdout.ends_with("go-loopback-ok\n") {
        return Err(io::Error::other(format!(
            "Unexpected Go fixture output: {output:?}"
        )));
    }
    checks.push("provisioned Go race test exchanges TCP data only inside the VM");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_result_preserves_binary_pipe_boundaries() -> io::Result<()> {
        let output = decode(b"3 2 3\n\xffOerr")?;
        assert_eq!(output.exit_code, Some(3));
        assert_eq!(output.stdout, "�O");
        assert_eq!(output.stderr, "err");
        assert!(decode(b"0 4 0\nabc").is_err());
        Ok(())
    }
}
