use super::output::{RunOutput, Termination};
use super::process::capture;
use crate::workspace::{self, Snapshot};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

const BWRAP: &str = "/usr/bin/bwrap";
const PRLIMIT: &str = "/usr/bin/prlimit";
const MAX_OUTPUT: usize = 32 * 1024;
const MAX_RUNTIME: Duration = Duration::from_secs(120);
const PATH: &str = "/usr/bin:/bin";

pub(super) fn readiness() -> Result<(), String> {
    if rustix::process::getuid().is_root() {
        return Err("Run Rexy as a non-root Linux user.".into());
    }
    for (path, name) in [(BWRAP, "Bubblewrap"), (PRLIMIT, "prlimit")] {
        if !trusted_system_file(Path::new(path)) {
            return Err(format!(
                "Install {name} at {path} through the Linux package manager."
            ));
        }
    }
    let result = probe().map_err(|error| format!("Bubblewrap check failed: {error}"))?;
    if result.is_success() {
        return Ok(());
    }
    let diagnostic = result.stderr.lines().next().unwrap_or_default();
    if diagnostic.is_empty() {
        Err("Bubblewrap could not start with the required namespace and mount policy.".into())
    } else {
        Err(format!(
            "Bubblewrap could not isolate a process: {diagnostic}"
        ))
    }
}

fn trusted_system_file(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(file) = path.canonicalize() else {
        return false;
    };
    if !file.starts_with("/usr/bin") && !file.starts_with("/bin") {
        return false;
    }
    file.ancestors().all(|entry| {
        fs::symlink_metadata(entry).is_ok_and(|metadata| {
            metadata.uid() == 0
                && metadata.mode() & 0o022 == 0
                && if entry == file {
                    metadata.is_file()
                        && metadata.mode() & 0o111 != 0
                        && metadata.mode() & 0o6000 == 0
                } else {
                    metadata.is_dir()
                }
        })
    })
}

fn probe() -> io::Result<RunOutput> {
    let directory = tempfile::tempdir()?;
    let workspace = workspace::Workspace::open(directory.path())?;
    let snapshot = workspace.stage(&|| false)?;
    execute(
        &snapshot,
        ".",
        &["/usr/bin/true"],
        Duration::from_secs(3),
        false,
        &|| false,
    )
}

pub(super) fn relay_ready() -> bool {
    let verify = || -> io::Result<bool> {
        if !trusted_system_file(Path::new("/usr/bin/curl")) {
            return Ok(false);
        }
        let directory = tempfile::tempdir()?;
        let snapshot = workspace::Workspace::open(directory.path())?.stage(&|| false)?;
        let listener = std::os::unix::net::UnixListener::bind(snapshot.relay_socket())?;
        listener.set_nonblocking(true)?;
        let worker = thread::spawn(move || -> io::Result<()> {
            use std::io::{Read as _, Write as _};
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
                        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
                        let mut request = [0; 1024];
                        if stream.read(&mut request)? == 0 {
                            return Err(io::Error::other("Empty relay probe"));
                        }
                        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nfixture")?;
                        return Ok(());
                    }
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        thread::park_timeout(Duration::from_millis(20));
                    }
                    Err(error) => return Err(error),
                }
            }
        });
        let output = execute(
            &snapshot,
            ".",
            &[
                "/usr/bin/curl",
                "--max-time",
                "2",
                "-fsS",
                "--unix-socket",
                super::relay::GUEST_SOCKET,
                "http://localhost/",
            ],
            Duration::from_secs(3),
            false,
            &|| false,
        );
        let observed = worker.join().is_ok_and(|result| result.is_ok());
        Ok(
            observed
                && output.is_ok_and(|output| output.is_success() && output.stdout == "fixture"),
        )
    };
    verify().unwrap_or(false)
}

pub(super) fn execute(
    snapshot: &Snapshot,
    directory: &str,
    argv: &[&str],
    timeout: Duration,
    writable: bool,
    stopping: &impl Fn() -> bool,
) -> io::Result<RunOutput> {
    let cwd = working_directory(snapshot, directory)?;
    if argv.is_empty()
        || argv.len() > 128
        || argv[0].is_empty()
        || argv
            .iter()
            .any(|arg| arg.len() > 8192 || arg.contains('\0'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid command arguments",
        ));
    }
    if stopping() {
        return Ok(RunOutput::empty(Termination::Cancelled));
    }
    let command = launcher(snapshot, &cwd, argv, writable);
    Ok(capture(command, timeout.min(MAX_RUNTIME), MAX_OUTPUT, stopping)?.into_text())
}

fn working_directory(snapshot: &Snapshot, path: &str) -> io::Result<PathBuf> {
    let root = Path::new("/workspace");
    if path == "." {
        return Ok(root.to_owned());
    }
    if !workspace::valid_path(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid command directory",
        ));
    }
    if !snapshot.path().join(path).is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Command directory is unavailable",
        ));
    }
    Ok(root.join(path))
}

fn launcher(snapshot: &Snapshot, cwd: &Path, argv: &[&str], writable: bool) -> Command {
    let mut command = Command::new(BWRAP);
    command.env_clear().args([
        "--unshare-user",
        "--disable-userns",
        "--unshare-pid",
        "--unshare-net",
        "--unshare-ipc",
        "--unshare-uts",
        "--die-with-parent",
        "--new-session",
        "--cap-drop",
        "ALL",
        "--clearenv",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--size",
        "134217728",
        "--tmpfs",
        "/tmp",
        "--dir",
        "/tmp/home",
        "--setenv",
        "HOME",
        "/tmp/home",
        "--setenv",
        "TMPDIR",
        "/tmp",
        "--setenv",
        "LANG",
        "C",
        "--setenv",
        "PATH",
        PATH,
        "--setenv",
        "CARGO_TARGET_DIR",
        "/tmp/cargo-target",
        "--ro-bind",
        "/usr/bin",
        "/usr/bin",
    ]);
    for path in [
        "/bin",
        "/lib",
        "/lib64",
        "/usr/lib",
        "/usr/lib64",
        "/usr/libexec",
        "/usr/include",
        "/usr/share",
        // Debian and Ubuntu route package-managed command aliases here.
        "/etc/alternatives",
    ] {
        command.args(["--ro-bind-try", path, path]);
    }
    command
        .arg(if writable { "--bind" } else { "--ro-bind" })
        .arg(snapshot.path())
        .arg("/workspace");
    let input = snapshot.external_input();
    if input.is_dir() {
        command
            .arg("--ro-bind")
            .arg(input)
            .arg("/workspace/.rexy-input");
    }
    let relay = snapshot.relay_socket();
    if relay.exists() {
        command
            .arg("--ro-bind")
            .arg(relay)
            .arg(super::relay::GUEST_SOCKET);
    }
    command
        .args(["--remount-ro", "/", "--chdir"])
        .arg(cwd)
        .args([
            "--",
            PRLIMIT,
            "--as=3221225472:3221225472",
            "--fsize=67108864:67108864",
            "--nofile=256:256",
            "--nproc=128:128",
            "--cpu=90:90",
            "--core=0:0",
            "--",
        ])
        .args(argv);
    command
}

pub(super) fn qualify(
    snapshot: &Snapshot,
    outside: &Path,
    checks: &mut Vec<&'static str>,
) -> io::Result<()> {
    check_mounts(snapshot, outside)?;
    checks.push("host paths, credentials, read-only mounts, and private scratch");
    check_network(snapshot)?;
    checks.push("independent network namespace and denied local connection");
    if check_compiler(snapshot)? {
        checks.push("system compiler and scratch executable");
    }
    check_cancellation(snapshot)?;
    checks.push("writes restricted to the staged workspace and scratch");
    checks.push("cancellation stops detached descendants");
    check_limits(snapshot)?;
    checks.push("wall-time and output bounds");
    Ok(())
}

fn check_mounts(snapshot: &Snapshot, outside: &Path) -> io::Result<()> {
    let outside = outside
        .to_str()
        .ok_or_else(|| io::Error::other("Non-UTF-8 test path"))?;
    check_command(
        snapshot,
        &[
            "/bin/sh",
            "-ec",
            r#"test "$(cat /workspace/readable)" = fixture
test ! -e /workspace/.env
test ! -e "$1"
test ! -e /etc/passwd
test ! -e /sys
test "${HOME}" = "/tmp/home"
test -z "${OPENAI_API_KEY+x}${HARNESS_OPENAI_API_KEY+x}${SSH_AUTH_SOCK+x}"
test "$(ulimit -n)" = 256
printf scratch > /tmp/write-check
test "$(cat /tmp/write-check)" = scratch
if touch /workspace/no-write 2>/dev/null; then exit 1; fi
if touch /usr/bin/rexy-fixture-write 2>/dev/null; then exit 1; fi"#,
            "check",
            outside,
        ],
        false,
    )
}

fn check_network(snapshot: &Snapshot) -> io::Result<()> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port().to_string();
    let host_namespace = fs::read_link("/proc/self/ns/net")?;
    let namespace = host_namespace
        .to_str()
        .ok_or_else(|| io::Error::other("Invalid host network namespace"))?;
    check_command(
        snapshot,
        &[
            "/usr/bin/bash",
            "-ec",
            r#"test "$(readlink /proc/self/ns/net)" != "$1"
if ( : >/dev/tcp/127.0.0.1/"$2" ) 2>/dev/null; then exit 1; fi"#,
            "check",
            namespace,
            &port,
        ],
        false,
    )?;
    if !matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock) {
        return Err(io::Error::other("The sandbox reached the host listener"));
    }
    Ok(())
}

fn check_compiler(snapshot: &Snapshot) -> io::Result<bool> {
    if !trusted_system_file(Path::new("/usr/bin/cc")) {
        return Ok(false);
    }
    fs::write(
        snapshot.path().join("probe.c"),
        b"int main(void) { return 0; }\n",
    )?;
    check_command(
        snapshot,
        &[
            "/bin/sh",
            "-ec",
            "cc /workspace/probe.c -o /tmp/probe && /tmp/probe",
        ],
        false,
    )?;
    Ok(true)
}

fn check_cancellation(snapshot: &Snapshot) -> io::Result<()> {
    check_command(
        snapshot,
        &["/usr/bin/touch", "/workspace/staged-write"],
        true,
    )?;
    if !snapshot.path().join("staged-write").is_file() {
        return Err(io::Error::other("Staged write was not recorded"));
    }
    let child_ready = snapshot.path().join("child-ready");
    let output = execute(
        snapshot,
        ".",
        &[
            "/bin/sh",
            "-ec",
            r"/usr/bin/setsid /bin/sh -c 'printf ready > /workspace/child-ready; sleep 1; printf failed > /workspace/child-after' &
wait",
        ],
        Duration::from_secs(3),
        true,
        &|| child_ready.is_file(),
    )?;
    thread::sleep(Duration::from_millis(1100));
    if output.termination != Termination::Cancelled || snapshot.path().join("child-after").exists()
    {
        return Err(io::Error::other(format!(
            "Detached child cancellation failed: {output:?}"
        )));
    }
    Ok(())
}

fn check_limits(snapshot: &Snapshot) -> io::Result<()> {
    let timeout = execute(
        snapshot,
        ".",
        &["/usr/bin/sleep", "5"],
        Duration::from_millis(200),
        false,
        &|| false,
    )?;
    if timeout.termination != Termination::TimedOut {
        return Err(io::Error::other(format!(
            "Sandbox wall-time limit failed: {timeout:?}"
        )));
    }
    let output_limit = execute(
        snapshot,
        ".",
        &["/usr/bin/yes", "fixture"],
        Duration::from_secs(3),
        false,
        &|| false,
    )?;
    if output_limit.termination != Termination::OutputLimit
        || output_limit.stdout.len() != MAX_OUTPUT
    {
        return Err(io::Error::other("Sandbox output limit failed"));
    }
    Ok(())
}

fn check_command(snapshot: &Snapshot, command: &[&str], writable: bool) -> io::Result<()> {
    let output = execute(
        snapshot,
        ".",
        command,
        Duration::from_secs(5),
        writable,
        &|| false,
    )?;
    if output.is_success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Sandbox fixture exited with {:?} ({:?}): {}",
            output.exit_code, output.termination, output.stderr
        )))
    }
}
