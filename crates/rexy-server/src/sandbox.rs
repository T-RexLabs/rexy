//! Native process isolation and the checks that gate its use.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", target_os = "macos", windows, test))]
mod output;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod process;
#[cfg(target_os = "linux")]
pub(crate) mod relay;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod windows_result;

use crate::workspace::Workspace;
use rexy_protocol::SandboxInfo;
use serde::Serialize;
use std::{fs, io};

#[cfg(target_os = "linux")]
pub(crate) const POLICY: &str = "Bubblewrap v1 · read-only workspace · network off";
#[cfg(target_os = "macos")]
pub(crate) const POLICY: &str = "Apple Virtualization v1 · read-only workspace · network off";
#[cfg(windows)]
pub(crate) const POLICY: &str = "Windows AppContainer v1 · read-only workspace · network off";
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) const POLICY: &str = "Native sandbox unavailable";

pub(crate) fn status() -> SandboxInfo {
    #[cfg(target_os = "linux")]
    let (backend, unavailable) = ("Bubblewrap", linux::readiness().err());
    #[cfg(target_os = "macos")]
    let (backend, unavailable) = ("Apple Virtualization", macos::readiness().err());
    #[cfg(windows)]
    let (backend, unavailable) = ("Windows AppContainer", windows::readiness().err());
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let (backend, unavailable) = (
        std::env::consts::OS,
        Some("A native backend is unavailable on this platform.".into()),
    );
    #[cfg(target_os = "linux")]
    let https_grants = unavailable.is_none() && linux::relay_ready();
    #[cfg(not(target_os = "linux"))]
    let https_grants = false;
    SandboxInfo {
        backend: backend.into(),
        output_publication: unavailable.is_none() && OUTPUT_PUBLICATION_SUPPORTED,
        external_inputs: unavailable.is_none() && EXTERNAL_INPUT_SUPPORTED,
        https_grants,
        unavailable,
    }
}

#[derive(Serialize)]
pub(crate) struct CheckReport {
    pub(crate) sandbox: SandboxInfo,
    pub(crate) passed: bool,
    pub(crate) checks: Vec<&'static str>,
    pub(crate) error: Option<String>,
}

pub(crate) fn check() -> CheckReport {
    let sandbox = status();
    let mut checks = Vec::new();
    let result = qualify(&sandbox, &mut checks);
    CheckReport {
        sandbox,
        passed: result.is_ok(),
        checks,
        error: result.err().map(|error| error.to_string()),
    }
}

fn qualify(sandbox: &SandboxInfo, checks: &mut Vec<&'static str>) -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let source = root.path().join("source");
    fs::create_dir(&source)?;
    fs::write(source.join("readable"), b"fixture\n")?;
    fs::write(source.join(".env"), b"private fixture\n")?;
    let outside = root.path().join("outside");
    fs::write(&outside, b"outside fixture\n")?;
    let workspace = Workspace::open(&source)?;
    let snapshot = workspace.stage(&|| false)?;
    if fs::read(snapshot.path().join("readable"))? != b"fixture\n"
        || snapshot.path().join(".env").exists()
        || snapshot.stamp().len() != 64
    {
        return Err(io::Error::other("Workspace staging failed"));
    }
    checks.push("filtered workspace snapshot");

    if let Some(reason) = &sandbox.unavailable {
        return Err(io::Error::other(reason.clone()));
    }
    #[cfg(target_os = "linux")]
    {
        linux::qualify(&snapshot, &outside, checks)
    }
    #[cfg(target_os = "macos")]
    {
        macos::qualify(&snapshot, &outside, checks)
    }
    #[cfg(windows)]
    {
        windows::qualify(&snapshot, &outside, checks)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Err(io::Error::other("Native sandbox unavailable"))
    }
}

pub(crate) const COMMAND_EXIT_ERROR: &str = "Command exited with an error.";

pub(crate) const EXTERNAL_INPUT_SUPPORTED: bool =
    cfg!(any(target_os = "linux", target_os = "macos"));
pub(crate) const OUTPUT_PUBLICATION_SUPPORTED: bool = cfg!(target_os = "linux");
pub(crate) const AUTOMATIC_POLICY: &str = "Native sandbox v2 · isolated workspace · network off";

pub(crate) fn run_approved(
    snapshot: &crate::workspace::Snapshot,
    command: &rexy_protocol::CommandSummary,
    writable: bool,
    stopping: &impl Fn() -> bool,
) -> io::Result<(rexy_protocol::CommandState, rexy_protocol::CommandOutput)> {
    if writable && !OUTPUT_PUBLICATION_SUPPORTED {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Command output publication unavailable",
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        use output::Termination;
        use rexy_protocol::{CommandOutput, CommandState};
        use std::time::Duration;
        let argv: Vec<_> = command.argv.iter().map(String::as_str).collect();
        #[cfg(target_os = "linux")]
        let output = linux::execute(
            snapshot,
            &command.directory,
            &argv,
            Duration::from_secs(120),
            writable,
            stopping,
        )?;
        #[cfg(any(target_os = "macos", windows))]
        let execute = {
            #[cfg(target_os = "macos")]
            let execute = macos::execute;
            #[cfg(windows)]
            let execute = windows::execute;
            execute
        };
        #[cfg(any(target_os = "macos", windows))]
        let output = execute(
            snapshot,
            &command.directory,
            &argv,
            Duration::from_secs(120),
            stopping,
        )?;
        let (state, detail) = match output.termination {
            Termination::Exited if output.is_success() => {
                (CommandState::Succeeded, "Command completed.")
            }
            Termination::Exited => (CommandState::Failed, COMMAND_EXIT_ERROR),
            Termination::Cancelled => (CommandState::Cancelled, "Command cancelled."),
            Termination::TimedOut => (CommandState::Failed, "Command exceeded its time limit."),
            Termination::OutputLimit => {
                (CommandState::Failed, "Command exceeded its output limit.")
            }
        };
        Ok((
            state,
            CommandOutput {
                exit_code: output.exit_code,
                detail: detail.into(),
                stdout: output.stdout,
                stderr: output.stderr,
            },
        ))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (snapshot, command, stopping);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Native command sandbox unavailable",
        ))
    }
}
