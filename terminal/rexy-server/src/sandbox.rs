//! Native process isolation and the checks that gate its use.

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) mod host;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", target_os = "macos", windows, test))]
mod output;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod process;
mod readiness;
#[cfg(target_os = "linux")]
pub(crate) mod relay;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod windows_result;

use crate::workspace::Workspace;
pub(crate) use readiness::{Probe, Readiness};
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
    let (backend, unavailable) = (
        if development_enabled() {
            "Apple Virtualization (Rust development)"
        } else {
            "Apple Virtualization"
        },
        macos::readiness(&|| false)
            .and_then(|()| macos::development_readiness(&|| false))
            .err(),
    );
    #[cfg(windows)]
    let (backend, unavailable) = ("Windows AppContainer", windows::readiness().err());
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let (backend, unavailable) = (
        std::env::consts::OS,
        Some("A native backend is unavailable on this platform.".into()),
    );
    info(backend, unavailable)
}

fn info(backend: &str, unavailable: Option<String>) -> SandboxInfo {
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
        startup: rexy_protocol::SandboxStartup::Finished,
        development: None,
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
        macos::qualify(&snapshot, &outside, checks)?;
        if development_enabled() {
            checks.push("isolated development guest runs the provisioned mise and Cargo");
            macos::qualify_development(checks)?;
        }
        Ok(())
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
pub(crate) const DEVELOPMENT_POLICY_PREFIX: &str = "Apple Virtualization Rust development v1 · ";
pub(crate) const DEVELOPMENT_TIMEOUT_MS: u32 = 600_000;
pub(crate) const VERIFICATION_POLICY_PREFIX: &str = "Apple Virtualization Rust verification v1 · ";

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg_attr(
    target_os = "linux",
    expect(clippy::unnecessary_wraps, reason = "macOS policy lookup can fail")
)]
pub(crate) fn verification_policy() -> io::Result<String> {
    #[cfg(target_os = "macos")]
    if let Some(policy) = macos::verification_policy()? {
        return Ok(policy);
    }
    Ok(AUTOMATIC_POLICY.into())
}

pub(crate) fn development_enabled() -> bool {
    #[cfg(target_os = "macos")]
    return macos::development_configured();
    #[cfg(not(target_os = "macos"))]
    false
}

pub(crate) fn verification_development_enabled() -> bool {
    #[cfg(target_os = "macos")]
    return macos::verification_policy().is_ok_and(|policy| policy.is_some());
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg_attr(
    not(target_os = "macos"),
    expect(clippy::unnecessary_wraps, reason = "macOS policy lookup can fail")
)]
pub(crate) fn automatic_policy() -> io::Result<String> {
    #[cfg(target_os = "macos")]
    if let Some(policy) = macos::development_policy()? {
        return Ok(policy);
    }
    Ok(AUTOMATIC_POLICY.into())
}

pub(crate) fn automatic(policy: &str) -> bool {
    policy == AUTOMATIC_POLICY
        || policy.starts_with(DEVELOPMENT_POLICY_PREFIX)
        || policy.starts_with(VERIFICATION_POLICY_PREFIX)
        || policy.starts_with(HOST_AUTOMATIC_PREFIX)
}

/// Policies of commands that run on the host start with this.
pub(crate) const HOST_PREFIX: &str = "Host v1 · ";
/// Host commands that an allow rule or the read-only set let run without asking.
pub(crate) const HOST_AUTOMATIC_PREFIX: &str = "Host v1 · allowed by rule · ";

/// The policy recorded with a host command. Changing the network setting
/// changes the policy, so earlier approvals no longer apply.
pub(crate) fn host_policy(network: bool, automatic: bool) -> String {
    let prefix = if automatic {
        HOST_AUTOMATIC_PREFIX
    } else {
        HOST_PREFIX
    };
    let network = if network { "on" } else { "off" };
    format!("{prefix}workspace write · network {network}")
}

/// True when the command runs on the host rather than in an isolated copy.
pub(crate) fn on_host(policy: &str) -> bool {
    policy.starts_with(HOST_PREFIX)
}

/// Runs a command on the host in the live workspace.
pub(crate) fn run_on_host(
    workspace: &std::path::Path,
    command: &rexy_protocol::CommandSummary,
    network: bool,
    stopping: &impl Fn() -> bool,
) -> io::Result<(rexy_protocol::CommandState, rexy_protocol::CommandOutput)> {
    run_on_host_with_progress(workspace, command, network, stopping, &|_, _| ())
}

/// Runs a command on the host and reports the stdout and stderr kept so far
/// while it runs.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    expect(
        clippy::unnecessary_wraps,
        reason = "other platforms have no host backend"
    )
)]
pub(crate) fn run_on_host_with_progress(
    workspace: &std::path::Path,
    command: &rexy_protocol::CommandSummary,
    network: bool,
    stopping: &impl Fn() -> bool,
    progress: &impl Fn(&str, &str),
) -> io::Result<(rexy_protocol::CommandState, rexy_protocol::CommandOutput)> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rexy_server::permissions::git::{self, Write};
        let access = git::write(&command.argv);
        if let Some(write) = access {
            let automatic = automatic(&command.policy);
            let current =
                crate::workspace_git::write_binding(workspace, &command.directory, &command.argv);
            if (automatic && write != Write::Local)
                || current.as_ref().ok() != Some(&command.snapshot)
            {
                return Ok((rexy_protocol::CommandState::Stale, rexy_protocol::CommandOutput {
                    exit_code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    detail: "Git state or permission changed. Inspect the repository and request the command again.".into(),
                }));
            }
        }
        let host = host::HostCommand {
            #[cfg(target_os = "macos")]
            loopback: command.policy == crate::commands::LOOPBACK_POLICY,
            git_write: access.is_some(),
            workspace,
            directory: &command.directory,
            argv: &command.argv,
            network,
        };
        Ok(settle(host::execute_with_progress(
            &host,
            host::MAX_RUNTIME,
            stopping,
            progress,
        )?))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (workspace, command, network, stopping, progress);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Host commands are unavailable on this platform",
        ))
    }
}

/// Why host commands cannot run here, or `None` when they can.
pub(crate) fn host_unavailable() -> Option<&'static str> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return host::unavailable();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    Some("Host commands need Seatbelt on macOS or Bubblewrap on Linux.")
}

/// Execute only the server-built API operation. The workspace cannot supply
/// a binary, shell, working directory, pager, proxy, plugin or credential.
pub(crate) fn github_request(
    workspace: &std::path::Path,
    args: &[String],
    stopping: &impl Fn() -> bool,
) -> io::Result<Option<String>> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::{
            path::{Path, PathBuf},
            process::Command,
            time::Duration,
        };
        let binary = ["/opt/homebrew/bin/gh", "/usr/local/bin/gh", "/usr/bin/gh"]
            .iter()
            .find_map(|path| Path::new(path).canonicalize().ok())
            .filter(|path| {
                path.is_file()
                    && !path.starts_with(workspace)
                    && ["/opt/homebrew", "/usr/local", "/usr/bin"]
                        .iter()
                        .any(|root| path.starts_with(root))
            })
            .ok_or_else(|| io::Error::other("No system GitHub CLI"))?;
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| io::Error::other("No user home"))?;
        let config = home.join(".config/gh").canonicalize()?;
        if config.starts_with(workspace) {
            return Err(io::Error::other("GitHub configuration inside workspace"));
        }
        let mut command = Command::new(binary);
        command
            .current_dir("/")
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .env("GH_CONFIG_DIR", config)
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .args(args);
        #[cfg(target_os = "linux")]
        if let Some(bus) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS") {
            command.env("DBUS_SESSION_BUS_ADDRESS", bus);
        }
        // Never forward CLI diagnostics or account metadata to the model.
        let result = process::capture_group_with_progress(
            command,
            Duration::from_secs(30),
            4096,
            stopping,
            &|_, _| {},
        );
        Ok(result
            .ok()
            .filter(|out| {
                out.termination == output::Termination::Exited && out.exit_code == Some(0)
            })
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .map(|text| text.trim().to_owned()))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (workspace, args, stopping);
        Err(io::Error::other("GitHub account operations unavailable"))
    }
}

/// The ledger state and saved output for a finished run.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn settle(
    output: output::RunOutput,
) -> (rexy_protocol::CommandState, rexy_protocol::CommandOutput) {
    use output::Termination;
    use rexy_protocol::{CommandOutput, CommandState};
    let (state, detail) = match output.termination {
        Termination::Exited if output.is_success() => {
            (CommandState::Succeeded, "Command completed.")
        }
        Termination::Exited => (CommandState::Failed, COMMAND_EXIT_ERROR),
        Termination::Prerequisite => (
            CommandState::Failed,
            "Host toolchain prerequisite unavailable.",
        ),
        Termination::Cancelled => (CommandState::Cancelled, "Command cancelled."),
        Termination::TimedOut => (CommandState::Failed, "Command exceeded its time limit."),
        Termination::OutputLimit => (CommandState::Failed, "Command exceeded its output limit."),
    };
    (
        state,
        CommandOutput {
            exit_code: output.exit_code,
            detail: detail.into(),
            stdout: output.stdout,
            stderr: output.stderr,
        },
    )
}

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
        #[cfg(target_os = "macos")]
        let output = if command.policy.starts_with(DEVELOPMENT_POLICY_PREFIX)
            || command.policy.starts_with(VERIFICATION_POLICY_PREFIX)
        {
            macos::execute_development(
                snapshot,
                &command.directory,
                &argv,
                &command.policy,
                stopping,
            )?
        } else {
            macos::execute(
                snapshot,
                &command.directory,
                &argv,
                Duration::from_secs(120),
                stopping,
            )?
        };
        #[cfg(windows)]
        let output = windows::execute(
            snapshot,
            &command.directory,
            &argv,
            Duration::from_secs(120),
            stopping,
        )?;
        Ok(settle(output))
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
