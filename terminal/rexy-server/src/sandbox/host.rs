//! Runs commands with the operator's tools. Only an explicit escalation
//! removes filesystem and network restrictions for one invocation.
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
pub(super) const SECRET_NAMES: [&str; 4] = ["KEY", "SECRET", "TOKEN", "PASSWORD"];
/// Home paths that hold credentials, hidden from host commands.
const CREDENTIAL_PATHS: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".config/gh",
    ".kube",
    ".docker",
    ".config/gcloud",
    ".config/rexy",
    ".codex",
    ".azure",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".cargo/credentials.toml",
    ".local/state/rexy",
    "Library/Application Support/rexy",
];

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
#[cfg(target_os = "linux")]
const BWRAP: &str = "/usr/bin/bwrap";

/// A command to run on the host.
#[derive(Clone, Copy)]
pub(crate) struct HostCommand<'a> {
    /// Canonical workspace root.
    pub(crate) workspace: &'a Path,
    /// Workspace-relative directory to start in.
    pub(crate) directory: &'a str,
    pub(crate) argv: &'a [String],
    /// Operator-configured paths to mask even for ordinary commands.
    pub(crate) tools: Option<&'a super::user_config::Tools>,
    /// One reviewed configuration directory and its installed executable.
    pub(crate) user_config: Option<&'a super::user_config::Grant>,
    /// Whether the command may use the network.
    pub(crate) network: bool,
    #[cfg(target_os = "macos")]
    pub(crate) loopback: bool,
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
            #[cfg(target_os = "macos")]
            loopback: false,
            tools: None,
            user_config: None,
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
    execute_with_progress(command, Boundary::Confined, timeout, stopping, &|_, _| ())
}

#[derive(Clone, Copy)]
pub(super) enum Boundary {
    Confined,
    Escalated,
}

/// Runs the command and reports the output kept so far while it runs.
pub(super) fn execute_with_progress(
    command: &HostCommand<'_>,
    boundary: Boundary,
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
    // Keep disposable tool state alive through process and stream cleanup.
    let tool_state = ToolState::new(&directory)?;
    let resolved = if command.user_config.is_some() {
        None
    } else {
        match toolchains::resolve(&command, &directory, &tool_state, stopping) {
            Ok(resolved) => resolved,
            Err(reason) => {
                return Ok(RunOutput {
                    termination: Termination::Prerequisite,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: reason,
                })
            }
        }
    };
    let mut adjusted;
    let command = if let Some(program) =
        toolchains::unconfigured_shim(&command, &directory, &tool_state, stopping)
    {
        adjusted = command.argv.to_vec();
        adjusted[0] = program;
        HostCommand {
            argv: &adjusted,
            ..command
        }
    } else {
        command
    };
    let mut process = match boundary {
        Boundary::Confined => configured_process(&command, &directory, &tool_state)?,
        Boundary::Escalated => {
            let mut process = Command::new(&command.argv[0]);
            process.args(&command.argv[1..]);
            configure_environment(&mut process, &command, &directory, &tool_state);
            process
        }
    };
    if let Some(bin) = resolved {
        // Use an actual validated project installation, not a mise shim that
        // silently falls through to another system version.
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited)))
                .map_err(io::Error::other)?;
        process.env("PATH", path).env_remove("GOROOT");
    }
    let token = if let Some(grant) = command.user_config {
        tool_state.configure(&mut process, grant)?
    } else {
        None
    };
    let report = |stdout: &str, stderr: &str| {
        if token.is_none() {
            progress(stdout, stderr);
        }
    };
    let mut output = capture_group_with_progress(
        process,
        timeout.min(MAX_RUNTIME),
        OUTPUT_BYTES,
        stopping,
        &report,
    )?
    .into_text();
    if let Some(token) = token {
        output.stdout = output.stdout.replace(&token, "[redacted]");
        output.stderr = output.stderr.replace(&token, "[redacted]");
    }
    Ok(output)
}

/// Configuration access does not inherit environment secrets or PATH shims.
fn configure_cli(
    process: &mut Command,
    grant: &super::user_config::Grant,
    argv: &[String],
    directory: &Path,
    state: &ToolState,
) {
    process
        .current_dir(directory)
        .env_clear()
        .env("HOME", &grant.home)
        .env("XDG_CONFIG_HOME", grant.home.join(".config"))
        .env("XDG_CACHE_HOME", state.private.path().join("cache"))
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", state.private.path())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("NO_COLOR", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PROMPT_DISABLED", "1")
        .arg(&grant.executable)
        .args(&argv[1..]);
    #[cfg(target_os = "linux")]
    if let Some(bus) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS") {
        process.env("DBUS_SESSION_BUS_ADDRESS", bus);
    }
}

/// One execution environment for host commands and their confined probes.
fn configured_process(
    command: &HostCommand<'_>,
    directory: &Path,
    state: &ToolState,
) -> io::Result<Command> {
    let mut read_only = state.read_only.clone();
    let git = command.workspace.join(".git");
    if command.git_write {
        for name in ["config", "config.worktree", "hooks", "modules", "worktrees"] {
            read_only.push(git.join(name));
        }
    } else {
        read_only.push(git);
    }
    if let Some(grant) = command.user_config {
        read_only.extend(grant.directory.iter().cloned());
        read_only.push(grant.executable.clone());
    }
    let hidden = credential_paths(command, directory)?;
    let mut process = launcher(command, directory, &read_only, &hidden);
    if let Some(grant) = command.user_config {
        configure_cli(&mut process, grant, command.argv, directory, state);
        return Ok(process);
    }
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
        return Ok(process);
    }
    process.args(command.argv);
    configure_environment(&mut process, command, directory, state);
    Ok(process)
}

fn configure_environment(
    process: &mut Command,
    command: &HostCommand<'_>,
    directory: &Path,
    state: &ToolState,
) {
    let state = state.private.path();
    process
        .current_dir(directory)
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| !secret(&name.to_string_lossy())))
        .env("MISE_STATE_DIR", state.join("mise-state"))
        .env("MISE_CACHE_DIR", state.join("mise-cache"))
        .env("GOCACHE", state.join("go-cache"))
        .env("GH_CONFIG_DIR", state.join("gh"))
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PROMPT_DISABLED", "1")
        .env("npm_config_cache", state.join("npm-cache"))
        .env("PIP_CACHE_DIR", state.join("pip-cache"))
        .env("UV_CACHE_DIR", state.join("uv-cache"))
        .env("DOTNET_CLI_HOME", state.join("dotnet"))
        .env("NUGET_HTTP_CACHE_PATH", state.join("nuget-http"))
        .env_remove("SSH_AUTH_SOCK")
        .env("MISE_AUTO_INSTALL", "false")
        .env("MISE_NOT_FOUND_SYSTEM_FALLBACK", "false")
        .env("GOTOOLCHAIN", "local");
    // An empty download cache would hide dependencies from offline builds.
    if command.network
        && !command
            .argv
            .iter()
            .any(|arg| matches!(arg.as_str(), "--offline" | "--frozen"))
    {
        dependency_caches(process, state);
    }
}

fn dependency_caches(process: &mut Command, state: &Path) {
    // Go normally makes extracted module directories read-only, which prevents
    // TempDir from removing their contents when the command ends.
    let mut flags = std::env::var_os("GOFLAGS").unwrap_or_default();
    if !flags.is_empty() {
        flags.push(" ");
    }
    flags.push("-modcacherw");
    let store = state.join("pnpm-store");
    process
        .env("CARGO_HOME", state.join("cargo"))
        .env("GOMODCACHE", state.join("go-mod"))
        .env("GOFLAGS", flags)
        .env("PNPM_CONFIG_STORE_DIR", &store)
        .env("npm_config_store_dir", store);
}

pub(crate) fn toolchain_inventory(workspace: &Path) -> serde_json::Value {
    use std::os::unix::fs::PermissionsExt;
    let mut inventory = toolchains::inventory(workspace);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let tools = [
        "git", "gh", "cargo", "rustc", "rustfmt", "go", "dotnet", "node", "npm", "pnpm", "python3",
        "make", "docker", "kubectl", "aws",
    ];
    let found = tools
        .into_iter()
        .filter(|name| {
            std::env::split_paths(&path)
                .filter(|dir| dir.is_absolute())
                .any(|dir| {
                    dir.join(name)
                        .metadata()
                        .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
                })
        })
        .collect::<Vec<_>>();
    inventory["path_candidates"] = serde_json::json!(found);
    inventory
}

fn secret(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    SECRET_NAMES.iter().any(|part| name.contains(part))
}

/// Hide credentials even when code opens the file indirectly. Inspect the
/// workspace root and the resolved working directory without walking the tree.
fn credential_paths(command: &HostCommand<'_>, directory: &Path) -> io::Result<Vec<PathBuf>> {
    let home = std::env::home_dir().ok_or_else(|| io::Error::other("Missing home directory"))?;
    let mut paths: Vec<_> = CREDENTIAL_PATHS
        .iter()
        .map(|directory| home.join(directory))
        .chain(
            command
                .tools
                .into_iter()
                .flat_map(|tools| super::user_config::private_paths(tools, &home)),
        )
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| {
            (path.is_dir() || path.is_file())
                && command.user_config.is_none_or(|grant| {
                    grant.writable_copy || grant.directory.as_ref() != Some(path)
                })
        })
        .collect();
    for root in [command.workspace, directory] {
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            if !rexy_server::permissions::risk::protected_name(&entry.file_name()) {
                continue;
            }
            if entry.file_type()?.is_file() {
                paths.push(entry.path());
            }
        }
        if directory == command.workspace {
            break;
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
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
fn launcher(
    command: &HostCommand<'_>,
    _directory: &Path,
    read_only: &[PathBuf],
    hidden: &[PathBuf],
) -> Command {
    let mut process = Command::new(SANDBOX_EXEC);
    process
        .arg("-p")
        .arg(profile(command, read_only, hidden))
        .arg("--");
    process
}

/// A Seatbelt profile that allows everything except writes outside the
/// workspace and temporary directories, Git metadata writes, credential reads,
/// and, when off, the network.
#[cfg(target_os = "macos")]
fn profile(command: &HostCommand<'_>, read_only: &[PathBuf], hidden: &[PathBuf]) -> String {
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
    for directory in hidden {
        let _ = writeln!(
            profile,
            "(deny file-read* file-write* (subpath {}))",
            quote(directory)
        );
    }
    if !command.network {
        profile.push_str("(deny network*)\n(allow network* (remote unix-socket))\n");
        if command.loopback {
            profile.push_str(
                r#"
(allow network-outbound (remote tcp "localhost:*"))
(allow network-bind (local tcp "localhost:*"))
(allow network-inbound (local tcp "localhost:*"))
"#,
            );
        }
    }
    profile
}

#[cfg(target_os = "linux")]
fn launcher(
    command: &HostCommand<'_>,
    directory: &Path,
    read_only: &[PathBuf],
    hidden: &[PathBuf],
) -> Command {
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
    for path in hidden {
        if path.is_dir() {
            process.arg("--tmpfs").arg(path);
        } else {
            process.args(["--ro-bind", "/dev/null"]).arg(path);
        }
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
                #[cfg(target_os = "macos")]
                loopback: false,
                tools: None,
                user_config: None,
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

    #[cfg(target_os = "macos")]
    #[test]
    fn loopback_is_an_explicit_grant() -> io::Result<()> {
        if !confinement() {
            return Ok(());
        }
        let workspace = tempfile::tempdir()?;
        let argv = ["/usr/bin/python3".into(), "-c".into(),
            "import socket; s=socket.socket(); s.bind(('127.0.0.1', 0)); s.listen(); c=socket.create_connection(s.getsockname()); print('connected')".into()];
        let mut command = HostCommand {
            workspace: workspace.path(),
            directory: ".",
            argv: &argv,
            network: false,
            tools: None,
            user_config: None,
            git_write: false,
            loopback: false,
        };
        let run = |cmd: &HostCommand<'_>| execute(cmd, Duration::from_secs(8), &|| false);
        assert!(!run(&command)?.is_success());
        command.loopback = true;
        let output = run(&command)?;
        assert!(output.is_success(), "{output:?}");
        assert_eq!(output.stdout.trim(), "connected");
        Ok(())
    }

    #[test]
    fn cli_state_is_private_and_removed_after_exit() -> io::Result<()> {
        if !confinement() {
            return Ok(());
        }
        let run = Run::new()?;
        let output = run.shell(r#"
            set -eu
            test "$GH_CONFIG_DIR" != "$HOME/.config/gh"
            for path in "$GH_CONFIG_DIR" "$npm_config_cache" "$PIP_CACHE_DIR" "$UV_CACHE_DIR" "$DOTNET_CLI_HOME" "$NUGET_HTTP_CACHE_PATH"; do
                mkdir -p "$path"
                echo fixture > "$path/state"
                echo "$path"
            done
        "#, false)?;
        assert!(output.is_success(), "{output:?}");
        assert_eq!(output.stdout.lines().count(), 6);
        for path in output.stdout.lines() {
            assert!(!Path::new(path).exists());
        }
        Ok(())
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
    fn indirect_workspace_secret_reads_are_confined() -> io::Result<()> {
        if !confinement() {
            return Ok(());
        }
        let run = Run::new()?;
        let secret = run.workspace.path().join(".env");
        std::fs::write(&secret, "private fixture")?;
        for network in [false, true] {
            let output = run.shell(
                "name=.env; cat \"$name\"; echo changed > \"$name\"",
                network,
            )?;
            assert!(!output.is_success());
            assert!(output.stdout.is_empty());
            assert_eq!(std::fs::read_to_string(&secret)?, "private fixture");
        }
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
    fn dependency_caches_are_private_to_each_download() -> io::Result<()> {
        if !confinement() {
            return Ok(());
        }
        let run = Run::new()?;
        let output = run.shell(
            r#"set -eu
            test "$PNPM_CONFIG_STORE_DIR" = "$npm_config_store_dir"
            for dir in "$CARGO_HOME" "$GOMODCACHE" "$PNPM_CONFIG_STORE_DIR"; do
                test "$(dirname "$dir")" = "$(dirname "$MISE_STATE_DIR")"
                mkdir -p "$dir"
                touch "$dir/cache-entry"
                printf '%s\n' "$dir"
            done"#,
            true,
        )?;
        assert!(output.is_success(), "{output:?}");
        let directories: std::collections::BTreeSet<_> = output.stdout.lines().collect();
        assert_eq!(directories.len(), 3);
        for directory in directories {
            assert!(!Path::new(directory).exists(), "dependency cache survived");
        }
        Ok(())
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
