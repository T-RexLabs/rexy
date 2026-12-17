//! Installed Go toolchains, observed without loading executable project config.
//! This is a prerequisite check, not a command-authorization decision.

use super::{configured_process, HostCommand, ToolState};
use rexy_server::permissions::scan::{file_name, scan, Scan};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_INSTALLATIONS: usize = 16;
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Deserialize)]
struct MiseVersion {
    version: String,
    install_path: PathBuf,
    installed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Ready,
    Missing,
    Invalid,
}

#[derive(Serialize)]
struct Installation {
    version: String,
    state: State,
}

/// Probe a local executable under the same confinement as a host command,
/// without network access, automatic installation or project hooks.
struct Probe<'a> {
    workspace: &'a Path,
    directory: &'a str,
    working: &'a Path,
    state: &'a ToolState,
}

impl Probe<'_> {
    fn run(&self, argv: &[String], stopping: &impl Fn() -> bool) -> Option<String> {
        let command = HostCommand {
            #[cfg(target_os = "macos")]
            loopback: false,
            tools: None,
            user_config: None,
            git_write: false,
            workspace: self.workspace,
            directory: self.directory,
            argv,
            network: false,
        };
        let mut process = configured_process(&command, self.working, self.state).ok()?;
        process.env("MISE_SAFE", "1").env_remove("GOROOT");
        let output = super::capture_group_with_progress(
            process,
            PROBE_TIMEOUT,
            64 * 1024,
            stopping,
            &|_, _| (),
        )
        .ok()?
        .into_text();
        output.is_success().then_some(output.stdout)
    }

    fn mise(&self, arguments: &[&str], stopping: &impl Fn() -> bool) -> Option<String> {
        let installed = std::env::var_os("PATH").and_then(|path| {
            std::env::split_paths(&path)
                .filter(|directory| directory.is_absolute())
                .filter_map(|directory| directory.join("mise").canonicalize().ok())
                .find(|program| program.is_file() && !program.starts_with(self.workspace))
        })?;
        let argv = std::iter::once(installed.to_str()?)
            .chain(arguments.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        self.run(&argv, stopping)
    }

    fn versions(&self, filter: &str, stopping: &impl Fn() -> bool) -> Option<Vec<MiseVersion>> {
        let text = self.mise(&["ls", filter, "go", "--json"], stopping)?;
        let versions = serde_json::from_str::<Vec<MiseVersion>>(&text).ok()?;
        Some(versions.into_iter().take(MAX_INSTALLATIONS).collect())
    }

    fn validate(&self, version: &MiseVersion, stopping: &impl Fn() -> bool) -> State {
        if !version.installed {
            return State::Missing;
        }
        let binary = version.install_path.join("bin/go");
        if !version.install_path.is_absolute()
            || binary
                .canonicalize()
                .is_ok_and(|program| program.starts_with(self.workspace))
            || !plain_version(&version.version)
            || !binary.is_file()
            || !version.install_path.join("bin/gofmt").is_file()
            || !version.install_path.join("src/runtime/proc.go").is_file()
        {
            return State::Invalid;
        }
        let Some(program) = binary.to_str() else {
            return State::Invalid;
        };
        let output = self.run(&[program.into(), "version".into()], stopping);
        if output
            .is_some_and(|text| text.starts_with(&format!("go version go{} ", version.version)))
        {
            State::Ready
        } else {
            State::Invalid
        }
    }
}

fn plain_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 32
        && version
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
}

pub(super) fn inventory(workspace: &Path) -> Value {
    let Some(workspace) = workspace.canonicalize().ok() else {
        return json!({"status": "unavailable"});
    };
    let Ok(state) = ToolState::new(&workspace) else {
        return json!({"status": "unavailable"});
    };
    let probe = Probe {
        workspace: &workspace,
        directory: ".",
        working: &workspace,
        state: &state,
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let stopping = || Instant::now() >= deadline;
    let Some(versions) = probe.versions("--installed", &stopping) else {
        return json!({"status": "unavailable", "note": "No confined mise inventory."});
    };
    let installations = versions
        .iter()
        .filter(|version| !stopping() && plain_version(&version.version))
        .map(|version| Installation {
            version: version.version.clone(),
            state: probe.validate(version, &stopping),
        })
        .collect::<Vec<_>>();
    json!({
        "status": if stopping() { "partial" } else { "observed" },
        "mise_go": installations,
        "note": "Use a ready version when the user has not pinned one; prefer the latest ready version for a new project. A listed directory alone is not an installed toolchain. Host tools cannot be installed by confined commands."
    })
}

#[derive(Default)]
struct Use {
    direct: bool,
    mise: bool,
    explicit: Option<String>,
}

fn go_use(argv: &[String]) -> Use {
    let Scan::Pipelines(pipelines) = scan(argv) else {
        return Use::default();
    };
    let mut usage = Use::default();
    for simple in pipelines.iter().flatten() {
        let Some(program) = simple.argv.first() else {
            continue;
        };
        match file_name(program) {
            "go" | "gofmt" if !program.contains('/') => usage.direct = true,
            "mise"
                if simple
                    .argv
                    .get(1)
                    .is_some_and(|arg| matches!(arg.as_str(), "run" | "r" | "exec" | "x")) =>
            {
                usage.mise = true;
                usage.explicit = simple
                    .argv
                    .iter()
                    .skip(2)
                    .take_while(|arg| *arg != "--")
                    .find_map(|arg| arg.strip_prefix("go@").map(str::to_owned));
            }
            _ => {}
        }
    }
    usage
}

/// A mise shim with no selected version must not hide an installed tool.
/// Keep the shim for pins, ambiguous probes and explicit paths. Only inspect
/// the first PATH hit, and never retry a command after it has started.
pub(super) fn unconfigured_shim(
    command: &HostCommand<'_>,
    directory: &Path,
    state: &ToolState,
    stopping: &impl Fn() -> bool,
) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let program = command.argv.first()?;
    if command.git_write
        || command.user_config.is_some()
        || !program
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || program.starts_with('-')
        || matches!(program.as_str(), "mise" | "go" | "gofmt")
    {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    let mut candidates = std::env::split_paths(&path)
        .map(|part| directory.join(part).join(program))
        .filter(|file| {
            file.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        });
    let shim = candidates.next()?;
    let binary = shim.canonicalize().ok()?;
    if !shim.parent()?.ends_with("shims")
        || !binary.ends_with("mise")
        || binary.starts_with(command.workspace)
    {
        return None;
    }
    let probe = Probe {
        workspace: command.workspace,
        directory: command.directory,
        working: directory,
        state,
    };
    let tool = match program.as_str() {
        "python3" | "pip" | "pip3" => "python",
        "npm" | "npx" => "node",
        other => other,
    };
    let list = probe.run(
        &[
            binary.to_str()?.to_owned(),
            "ls".into(),
            "--current".into(),
            tool.into(),
            "--json".into(),
        ],
        stopping,
    )?;
    if !serde_json::from_str::<Vec<Value>>(&list).ok()?.is_empty() {
        return None;
    }
    let next = candidates.find(|p| p.canonicalize().is_ok_and(|path| path != binary))?;
    let target = next.canonicalize().ok()?;
    if next.starts_with(command.workspace)
        || target.starts_with(command.workspace)
        || !["/usr", "/bin", "/opt/homebrew"]
            .iter()
            .any(|root| target.starts_with(root) && next.starts_with(root))
    {
        return None;
    }
    next.to_str().map(str::to_owned)
}

/// Detect invalid configured installations before a command can silently run
/// a different Go. No config execution or trust approval is performed.
pub(super) fn resolve(
    command: &HostCommand<'_>,
    directory: &Path,
    state: &ToolState,
    stopping: &impl Fn() -> bool,
) -> Result<Option<PathBuf>, String> {
    let usage = go_use(command.argv);
    if !usage.direct && !usage.mise {
        return Ok(None);
    }
    let probe = Probe {
        workspace: command.workspace,
        directory: command.directory,
        working: directory,
        state,
    };
    let versions = if usage.explicit.is_some() {
        probe.versions("--installed", stopping)
    } else {
        probe.versions("--current", stopping)
    };
    let Some(versions) = versions else {
        // A missing mise executable is not evidence that an ordinary system
        // Go command is invalid. The actual command still uses confinement.
        return Ok(None);
    };
    let selected = if let Some(requested) = usage.explicit.as_deref() {
        // An exact explicit version must exist; do not silently substitute a
        // different installation. Aliases are left to mise's own resolver.
        if !plain_version(requested) {
            return Ok(None);
        }
        versions.iter().find(|version| version.version == requested)
    } else {
        versions.first()
    };
    let Some(selected) = selected else {
        return if let Some(requested) = usage.explicit {
            Err(format!("host_go_missing: Go {requested} is not installed. Use a ready toolchain or ask the operator to provision it."))
        } else {
            Ok(None)
        };
    };
    let readiness = probe.validate(selected, stopping);
    if readiness != State::Ready {
        let code = if readiness == State::Missing {
            "host_go_missing"
        } else {
            "host_go_invalid"
        };
        return Err(format!(
            "{code}: configured Go {} is missing or incomplete. Use a ready host toolchain only if the request allows a version change, or run the independent guest check. Do not retry unchanged or install tools.",
            selected.version
        ));
    }
    if usage.explicit.is_none() {
        let expected = selected.install_path.join("bin/go").canonicalize().ok();
        let resolved = probe
            .mise(&["which", "go"], stopping)
            .and_then(|text| PathBuf::from(text.trim()).canonicalize().ok());
        if expected.is_none() || resolved != expected {
            return Err("host_go_resolution_mismatch: mise could not resolve the configured Go executable. Do not substitute a system Go or retry unchanged.".into());
        }
    }
    Ok(Some(selected.install_path.join("bin")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_go_and_mise_task_commands_without_treating_inventory_as_a_build() {
        let use_of = |args: &[&str]| go_use(&args.iter().map(|s| (*s).into()).collect::<Vec<_>>());
        assert!(use_of(&["bash", "-c", "gofmt -w *.go && go build ."]).direct);
        assert!(use_of(&["mise", "run", "build"]).mise);
        assert!(!use_of(&["mise", "ls", "--installed", "go"]).mise);
        assert_eq!(
            use_of(&["mise", "exec", "go@1.27.3", "--", "go", "version"])
                .explicit
                .as_deref(),
            Some("1.27.3")
        );
    }

    #[test]
    fn an_empty_installation_directory_is_not_ready() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let state = ToolState::new(temp.path())?;
        let probe = Probe {
            workspace: temp.path(),
            directory: ".",
            working: temp.path(),
            state: &state,
        };
        let version = MiseVersion {
            version: "1.25.14".into(),
            install_path: temp.path().into(),
            installed: true,
        };
        assert_eq!(probe.validate(&version, &|| false), State::Invalid);
        let version = MiseVersion {
            installed: false,
            ..version
        };
        assert_eq!(probe.validate(&version, &|| false), State::Missing);
        Ok(())
    }
}
