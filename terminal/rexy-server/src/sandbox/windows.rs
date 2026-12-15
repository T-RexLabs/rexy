mod launcher;

use super::output::{RunOutput, Termination};
use crate::workspace::{self, Snapshot};
use rexy_protocol::windows_local::companion;
use std::{
    fs, io,
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const FIXTURE_EXE: &str = "rexy-fixture.exe";

pub(super) fn readiness() -> Result<(), String> {
    let check = || {
        let launcher = companion()?;
        let root = tempfile::tempdir()?;
        let project = root.path().join("source");
        fs::create_dir(&project)?;
        fs::write(project.join("readable"), b"fixture")?;
        fs::write(project.join(".env"), b"excluded")?;
        let outside = root.path().join("outside");
        fs::write(&outside, b"outside")?;
        let snapshot = workspace::Workspace::open(&project)?.stage(&|| false)?;
        fs::copy(&launcher, snapshot.path().join(FIXTURE_EXE))?;
        check_access(&launcher, &snapshot, &outside)
    };
    check().map_err(|error| format!("Windows AppContainer check failed: {error}"))
}

pub(super) fn execute(
    snapshot: &Snapshot,
    directory: &str,
    argv: &[&str],
    timeout: Duration,
    stopping: &impl Fn() -> bool,
) -> io::Result<RunOutput> {
    run(&companion()?, snapshot, directory, argv, timeout, &|_| {
        stopping()
    })
}

fn run(
    launcher: &Path,
    snapshot: &Snapshot,
    directory: &str,
    argv: &[&str],
    timeout: Duration,
    stopping: &impl Fn(&Path) -> bool,
) -> io::Result<RunOutput> {
    let scratch = tempfile::Builder::new().prefix("rexy-win-").tempdir()?;
    let stopping = || stopping(scratch.path());
    if stopping() {
        return Ok(RunOutput::empty(Termination::Cancelled));
    }
    let root = snapshot.path();
    let cwd = if directory == "." {
        root.to_owned()
    } else if workspace::valid_path(directory) {
        root.join(directory)
    } else {
        return Err(invalid_command());
    };
    if !cwd.is_dir() {
        return Err(invalid_command());
    }
    let (name, arguments) = argv.split_first().ok_or_else(invalid_command)?;
    let (mode, executable) = executable(&cwd, name)?;
    let mut command = Command::new(launcher);
    command
        .env_clear()
        .arg("--run")
        .arg(root)
        .arg(scratch.path())
        .arg(cwd)
        .arg(timeout.as_millis().to_string())
        .arg(mode)
        .arg(executable)
        .args(arguments);
    launcher::run(command, timeout, &stopping)
}

fn executable(directory: &Path, name: &str) -> io::Result<(&'static str, PathBuf)> {
    let name = name.replace('\\', "/");
    let relative = name.strip_prefix("./").unwrap_or(&name);
    if !workspace::valid_path(relative)
        || !Path::new(relative)
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(invalid_command());
    }
    if !name.contains('/') {
        return Ok(("--system", PathBuf::from(name)));
    }
    let path = directory.join(relative);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(invalid_command());
    }
    Ok(("--staged", path))
}

pub(super) fn qualify(
    snapshot: &Snapshot,
    outside: &Path,
    checks: &mut Vec<&'static str>,
) -> io::Result<()> {
    let launcher = companion()?;
    fs::copy(&launcher, snapshot.path().join(FIXTURE_EXE))?;
    check_access(&launcher, snapshot, outside)?;
    checks.push("AppContainer output, argument boundaries, file permissions, and denied loopback");
    let output = run(
        &launcher,
        snapshot,
        ".",
        &["./rexy-fixture.exe", "--fixture-tree"],
        Duration::from_secs(2),
        &|_| false,
    )?;
    if output.termination != Termination::TimedOut || output.stdout != "detached child started\n" {
        return Err(io::Error::other(format!(
            "Windows job deadline check failed: {output:?}"
        )));
    }
    checks.push("job terminates a running command and its detached child at the deadline");
    let output = run(
        &launcher,
        snapshot,
        ".",
        &["./rexy-fixture.exe", "--fixture-tree"],
        Duration::from_secs(10),
        &|scratch| scratch.join("child-ready").is_file(),
    )?;
    if output.termination != Termination::Cancelled || output.stdout != "detached child started\n" {
        return Err(io::Error::other(format!(
            "Windows job cancellation check failed: {output:?}"
        )));
    }
    checks.push("job terminates an active command and its detached child after cancellation");
    let output = run(
        &launcher,
        snapshot,
        ".",
        &["./rexy-fixture.exe", "--fixture-output"],
        Duration::from_secs(10),
        &|_| false,
    )?;
    if output.termination != Termination::OutputLimit
        || output.stdout.len() != super::windows_result::OUTPUT_LIMIT
    {
        return Err(io::Error::other("Windows output limit check failed"));
    }
    checks.push("command output is bounded");
    Ok(())
}

fn check_access(launcher: &Path, snapshot: &Snapshot, outside: &Path) -> io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port().to_string();
    let outside = outside
        .to_str()
        .ok_or_else(|| io::Error::other("Invalid fixture path"))?;
    let output = run(
        launcher,
        snapshot,
        ".",
        &[
            "./rexy-fixture.exe",
            "--fixture",
            outside,
            &port,
            "two words",
            "trailing\\",
            "a\"quote",
            "",
        ],
        Duration::from_secs(10),
        &|_| false,
    )?;
    if !output.is_success()
        || output.stdout != "fixture stdout\n"
        || output.stderr != "fixture stderr\n"
    {
        return Err(io::Error::other(format!(
            "Windows isolation fixture failed: {output:?}"
        )));
    }
    if !matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock) {
        return Err(io::Error::other(
            "The AppContainer reached the host listener",
        ));
    }
    Ok(())
}

fn invalid_command() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Use a System32 executable name or an executable path in the staged workspace",
    )
}
