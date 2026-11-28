mod launcher;

use super::output::{RunOutput, Termination};
use crate::workspace::{self, Snapshot};
use std::{
    env, fs, io,
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const FIXTURE_EXE: &str = "rexy-fixture.exe";

fn locate() -> io::Result<PathBuf> {
    let bundle = env::var_os("REXY_WINDOWS_SANDBOX_DIR").map_or_else(
        || env::current_exe().map(|path| path.with_file_name("rexy-windows-sandbox")),
        |path| Ok(PathBuf::from(path)),
    )?;
    let launcher = bundle.join("launcher.exe");
    if !launcher.exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Build the Windows sandbox with scripts/build-windows-sandbox.ps1.",
        ));
    }
    let launcher = bundle.canonicalize()?.join("launcher.exe");
    if !fs::symlink_metadata(&launcher)?.is_file() {
        return Err(io::Error::other(
            "The Windows sandbox launcher must be a regular file",
        ));
    }
    Ok(launcher)
}

pub(super) fn readiness() -> Result<(), String> {
    let check = || {
        let launcher = locate()?;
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
    run(&locate()?, snapshot, directory, argv, timeout, stopping)
}

fn run(
    launcher: &Path,
    snapshot: &Snapshot,
    directory: &str,
    argv: &[&str],
    timeout: Duration,
    stopping: &impl Fn() -> bool,
) -> io::Result<RunOutput> {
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
    let scratch = tempfile::Builder::new().prefix("rexy-win-").tempdir()?;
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
    launcher::run(command, timeout, stopping)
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
    let launcher = locate()?;
    fs::copy(&launcher, snapshot.path().join(FIXTURE_EXE))?;
    check_access(&launcher, snapshot, outside)?;
    checks.push("AppContainer output, argument boundaries, file permissions, and denied loopback");
    let output = run(
        &launcher,
        snapshot,
        ".",
        &["./rexy-fixture.exe", "--fixture-tree"],
        Duration::from_secs(2),
        &|| false,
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
        &["./rexy-fixture.exe", "--fixture-output"],
        Duration::from_secs(10),
        &|| false,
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
        &|| false,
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
