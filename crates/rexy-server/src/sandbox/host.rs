//! Runs commands on the host with the operator's tools, confined so they can
//! write only the workspace and temporary files.
//!
//! macOS uses Seatbelt through `sandbox-exec`; Linux uses Bubblewrap. Both
//! protect Git metadata except during reviewed Git writes, hide credentials, remove
//! secret-named environment variables, and turn the network off when the
//! operator's permissions say so.

mod tool_state;
mod toolchains;

use tool_state::ToolState;

use super::{
    output::{RunOutput, Termination},
    process::capture_group_with_progress,
};
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::Duration,
};

/// Output kept from each stream; older output is dropped first.
const OUTPUT_BYTES: usize = 256 * 1024;
/// Longest a host command may run.
pub(crate) const MAX_RUNTIME: Duration = Duration::from_secs(600);
/// Environment variable names that hold secrets contain one of these.
const SECRET_NAMES: [&str; 4] = ["KEY", "SECRET", "TOKEN", "PASSWORD"];
/// Home directories that hold credentials, hidden from host commands.
const CREDENTIAL_DIRECTORIES: [&str; 5] = [".ssh", ".aws", ".gnupg", ".config/gh", ".kube"];

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
#[cfg(target_os = "linux")]
const BWRAP: &str = "/usr/bin/bwrap";

/// A command to run on the host.
#[derive(Clone, Copy)]
pub(crate) struct HostCommand<'a> {
    /// Canonical workspace root; the only tree the command may write.
    pub(crate) workspace: &'a Path,
    /// Workspace-relative directory to start in.
    pub(crate) directory: &'a str,
    pub(crate) argv: &'a [String],
    /// Whether the command may use the network.
    pub(crate) network: bool,
    /// Set only after matching an authorized command and repository binding.
    pub(crate) git_write: bool,
}

/// Why host commands are unavailable, or `None` when they work.
pub(crate) fn unavailable() -> Option<&'static str> {
    static PROBE: OnceLock<Option<&'static str>> = OnceLock::new();
    *PROBE.get_or_init(|| {
        let workspace = tempfile::tempdir().ok()?;
        let workspace = workspace.path().canonicalize().ok()?;
        let argv = [
            "/bin/sh".to_owned(),
            "-c".to_owned(),
            "echo ok > probe".to_owned(),
        ];
        let command = HostCommand {
            git_write: false,
            workspace: &workspace,
            directory: ".",
            argv: &argv,
            network: false,
        };
        let works = execute(&command, Duration::from_secs(10), &|| false)
            .is_ok_and(|output| output.is_success())
            && std::fs::read(workspace.join("probe")).is_ok_and(|text| text == b"ok\n");
        (!works).then_some(UNAVAILABLE)
    })
}

#[cfg(target_os = "macos")]
const UNAVAILABLE: &str = "Seatbelt (sandbox-exec) could not confine a host command.";
#[cfg(target_os = "linux")]
const UNAVAILABLE: &str = "Bubblewrap could not confine a host command.";

/// Runs the command and collects its output.
pub(super) fn execute(
    command: &HostCommand<'_>,
    timeout: Duration,
    stopping: &impl Fn() -> bool,
) -> io::Result<RunOutput> {
    execute_with_progress(command, timeout, stopping, &|_, _| ())
}

/// Runs the command and reports the output kept so far while it runs.
pub(super) fn execute_with_progress(
    command: &HostCommand<'_>,
    timeout: Duration,
    stopping: &impl Fn() -> bool,
    progress: &impl Fn(&str, &str),
) -> io::Result<RunOutput> {
    // Seatbelt and Bubblewrap match resolved paths, such as /private/var on macOS.
    let workspace = command.workspace.canonicalize()?;
    let directory = workspace.join(command.directory).canonicalize()?;
    if command.argv.is_empty() || !directory.starts_with(&workspace) || !directory.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid host command",
        ));
    }
    let command = HostCommand {
        workspace: &workspace,
        ..*command
    };
    // Keep tool state out of the operator's home. The installed toolchains
    // remain readable, but a command cannot change their installation.
    let tool_state = ToolState::new(&directory)?;
    let resolved = match toolchains::resolve(&command, &directory, &tool_state, stopping) {
        Ok(resolved) => resolved,
        Err(reason) => {
            return Ok(RunOutput {
                termination: Termination::Prerequisite,
                exit_code: None,
                stdout: String::new(),
                stderr: reason,
            })
        }
    };
    let mut process = configured_process(&command, &directory, &tool_state);
    if let Some(bin) = resolved {
        // Use an actual validated project installation, not a mise shim that
        // silently falls through to another system version.
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited)))
                .map_err(io::Error::other)?;
        process.env("PATH", path).env_remove("GOROOT");
    }
    Ok(capture_group_with_progress(
        process,
        timeout.min(MAX_RUNTIME),
        OUTPUT_BYTES,
        stopping,
        progress,
    )?
    .into_text())
}

/// One execution environment for host commands and their confined probes.
fn configured_process(command: &HostCommand<'_>, directory: &Path, state: &ToolState) -> Command {
    let mut read_only = state.read_only.clone();
    let git = command.workspace.join(".git");
    if command.git_write {
        for name in ["config", "config.worktree", "hooks", "modules", "worktrees"] {
            read_only.push(git.join(name));
        }
    } else {
        read_only.push(git);
    }
    let mut process = launcher(command, directory, &read_only);
    if command.git_write {
        // Never run a PATH shim, inherited Git overrides or repository hooks with
        // write access to metadata. Keep the operator's Git identity and signing policy.
        process
            .current_dir(directory)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_DIR", command.workspace.join(".git"))
            .env("GIT_WORK_TREE", command.workspace)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env(
                "GIT_ALLOW_PROTOCOL",
                if command.network {
                    "https:http:ssh:git"
                } else {
                    ""
                },
            )
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_EDITOR", "false")
            .env("GIT_SEQUENCE_EDITOR", "false")
            .env("GIT_MERGE_AUTOEDIT", "no");
        if let Some(home) = std::env::home_dir() {
            process.env("HOME", home);
        }
        process
            .args([
                "/usr/bin/git",
                "--no-pager",
                "--no-replace-objects",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "gc.auto=0",
                "-c",
                "maintenance.auto=false",
                "-c",
                "branch.autoSetupMerge=false",
                "-c",
                "submodule.recurse=false",
                "-c",
                "credential.helper=",
                "-c",
                "push.autoSetupRemote=false",
            ])
            .args(&command.argv[1..]);
        return process;
    }
    process.args(command.argv);
    let state = state.private.path();
    process
        .current_dir(directory)
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| !secret(&name.to_string_lossy())))
        .env("MISE_STATE_DIR", state.join("mise-state"))
        .env("MISE_CACHE_DIR", state.join("mise-cache"))
        .env("GOCACHE", state.join("go-cache"))
        .env("MISE_AUTO_INSTALL", "false")
        .env("MISE_NOT_FOUND_SYSTEM_FALLBACK", "false")
        .env("GOTOOLCHAIN", "local");
    process
}

pub(crate) fn toolchain_inventory(workspace: &Path) -> serde_json::Value {
    toolchains::inventory(workspace)
}

fn secret(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    SECRET_NAMES.iter().any(|part| name.contains(part))
}

/// Credential directories under the operator's home that exist.
fn credential_directories() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    CREDENTIAL_DIRECTORIES
        .iter()
        .map(|directory| home.join(directory))
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.is_dir())
        .collect()
}

/// Temporary directories host commands may write, canonicalized.
fn temporary_directories() -> Vec<PathBuf> {
    let mut directories = vec![PathBuf::from("/tmp"), std::env::temp_dir()];
    directories.retain_mut(|path| match path.canonicalize() {
        Ok(canonical) => {
            *path = canonical;
            true
        }
        Err(_) => false,
    });
    directories.dedup();
    directories
}

#[cfg(target_os = "macos")]
fn launcher(command: &HostCommand<'_>, _directory: &Path, read_only: &[PathBuf]) -> Command {
    let mut process = Command::new(SANDBOX_EXEC);
    process.arg("-p").arg(profile(command, read_only)).arg("--");
    process
}

/// A Seatbelt profile that allows everything except writes outside the
/// workspace and temporary directories, Git metadata writes, credential reads,
/// and, when off, the network.
#[cfg(target_os = "macos")]
fn profile(command: &HostCommand<'_>, read_only: &[PathBuf]) -> String {
    use std::fmt::Write as _;
    let quote = |path: &Path| format!("{:?}", path.to_string_lossy());
    let mut profile = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
    let mut writable = vec![quote(command.workspace)];
    writable.extend(temporary_directories().iter().map(|path| quote(path)));
    let _ = writeln!(
        profile,
        "(allow file-write* {} (literal \"/dev/null\") (literal \"/dev/tty\") (regex #\"^/dev/fd/\"))",
        writable
            .iter()
            .map(|path| format!("(subpath {path})"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    for directory in read_only {
        let _ = writeln!(profile, "(deny file-write* (subpath {}))", quote(directory));
    }
    for directory in credential_directories() {
        let _ = writeln!(
            profile,
            "(deny file-read* file-write* (subpath {}))",
            quote(&directory)
        );
    }
    if !command.network {
        profile.push_str("(deny network*)\n(allow network* (remote unix-socket))\n");
    }
    profile
}

#[cfg(target_os = "linux")]
fn launcher(command: &HostCommand<'_>, directory: &Path, read_only: &[PathBuf]) -> Command {
    let mut process = Command::new(BWRAP);
    process.args([
        "--die-with-parent",
        "--new-session",
        // Every process the command starts ends when the command does.
        "--unshare-pid",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
    ]);
    let mut writable = temporary_directories();
    writable.push(command.workspace.to_path_buf());
    for path in &writable {
        process.arg("--bind").arg(path).arg(path);
    }
    // The rest of the root is already read-only. Add mounts only within the
    // trees we just exposed, before applying the Git and credential masks.
    for path in read_only {
        if path.exists() && writable.iter().any(|root| path.starts_with(root)) {
            process.arg("--ro-bind").arg(path).arg(path);
        }
    }
    for path in credential_directories() {
        process.arg("--tmpfs").arg(path);
    }
    if !command.network {
        process.args(["--unshare-user", "--unshare-net"]);
    }
    process.arg("--chdir").arg(directory).arg("--");
    process
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Run {
        workspace: tempfile::TempDir,
        outside: tempfile::TempDir,
    }

    impl Run {
        fn new() -> io::Result<Self> {
            let run = Self {
                workspace: tempfile::tempdir()?,
                outside: tempfile::tempdir_in(std::env::var_os("HOME").unwrap_or_default())?,
            };
            std::fs::create_dir(run.workspace.path().join(".git"))?;
            Ok(run)
        }

        fn shell(&self, script: &str, network: bool) -> io::Result<RunOutput> {
            let workspace = self.workspace.path().canonicalize()?;
            let argv = ["/bin/sh".to_owned(), "-c".to_owned(), script.to_owned()];
            let command = HostCommand {
                git_write: false,
                workspace: &workspace,
                directory: ".",
                argv: &argv,
                network,
            };
            execute(&command, Duration::from_secs(20), &|| false)
        }
    }

    /// Host confinement needs Seatbelt or Bubblewrap. CI sets the variable so
    /// a missing backend fails instead of skipping.
    pub(super) fn confinement() -> bool {
        let required = std::env::var_os("REXY_TEST_HOST_CONFINEMENT").is_some();
        assert!(!required || unavailable().is_none(), "{:?}", unavailable());
        unavailable().is_none()
    }

    #[test]
    fn writes_only_the_workspace_and_temporary_files() -> io::Result<()> {
        if !confinement() {
            return Ok(());
        }
        let run = Run::new()?;
        let output = run.shell(
            r#"echo a > inside &&
               probe=$(mktemp "${TMPDIR:-/tmp}/rexy-host-probe.XXXXXXXX") &&
               trap 'rm -f "$probe"' EXIT &&
               echo b > "$probe""#,
            false,
        )?;
        assert!(output.is_success(), "{output:?}");
        assert!(run.workspace.path().join("inside").exists());
        let outside = run.outside.path().join("escaped");
        let output = run.shell(&format!("echo x > '{}'", outside.display()), false)?;
        assert!(!output.is_success(), "{output:?}");
        assert!(!outside.exists());
        let output = run.shell("echo x > .git/config", false)?;
        assert!(!output.is_success(), "{output:?}");
        assert!(!run.workspace.path().join(".git/config").exists());
        Ok(())
    }

    #[test]
    fn hides_secrets_and_follows_the_network_setting() -> io::Result<()> {
        if !confinement() {
            return Ok(());
        }
        let run = Run::new()?;
        let output = run.shell("env", false)?;
        assert!(output.is_success(), "{output:?}");
        assert!(!output.stdout.contains("TOKEN="), "{}", output.stdout);
        let ssh = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".ssh");
        if ssh.is_dir() {
            let output = run.shell(&format!("ls '{}'", ssh.display()), false)?;
            assert!(output.stdout.trim().is_empty(), "{output:?}");
        }
        let connect = "exec 3<>/dev/tcp/1.1.1.1/53";
        let output = run.shell(&format!("bash -c '{connect}'"), false)?;
        assert!(!output.is_success(), "{output:?}");
        if std::env::var_os("REXY_TEST_HOST_NETWORK").is_some() {
            let output = run.shell(&format!("bash -c '{connect}'"), true)?;
            assert!(output.is_success(), "{output:?}");
        }
        Ok(())
    }

    #[test]
    fn removes_secret_environment_names() {
        for name in [
            "OPENAI_API_KEY",
            "GITHUB_TOKEN",
            "db_password",
            "AWS_SECRET_ACCESS_KEY",
        ] {
            assert!(secret(name), "{name}");
        }
        for name in ["PATH", "HOME", "CARGO_HOME", "LANG"] {
            assert!(!secret(name), "{name}");
        }
    }

    #[test]
    fn tool_state_is_writable_and_disposable() -> io::Result<()> {
        if !confinement() {
            return Ok(());
        }
        let run = Run::new()?;
        let output = run.shell(
            r#"set -eu
            for dir in "$MISE_STATE_DIR" "$MISE_CACHE_DIR" "$GOCACHE"; do
                mkdir -p "$dir"
                touch "$dir/control"
                printf '%s\n' "$dir"
            done"#,
            false,
        )?;
        assert!(output.is_success(), "{output:?}");
        let directories: Vec<_> = output.stdout.lines().map(PathBuf::from).collect();
        assert_eq!(directories.len(), 3);
        for directory in directories {
            assert!(directory.is_absolute());
            assert!(!directory.exists(), "tool state survived the command");
        }
        Ok(())
    }
}
