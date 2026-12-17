//! Resolve a direct CLI and its operator-approved resources. The request names
//! neither a filesystem path nor an environment variable. Repeat resolution on
//! approval and launch so a changed installation invalidates the request.
use rexy_protocol::CommandSummary;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(crate) type Tools = BTreeMap<String, Tool>;

/// Only the operator's init.lua may name paths and variables. Values of
/// secrets are resolved on launch and are never part of a request.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tool {
    executable: Option<PathBuf>,
    directory: Option<PathBuf>,
    config_env: Option<String>,
    token_env: Option<String>,
    #[serde(default)]
    writable_copy: bool,
}

pub(crate) fn validate(tools: &Tools) -> Result<(), crate::Failure> {
    let key = |name: &str| {
        name.len() <= 80
            && name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
            && name
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
    };
    for (name, tool) in tools {
        if !rexy_server::permissions::direct_program(name)
            || tool
                .executable
                .iter()
                .chain(&tool.directory)
                .any(|p| !p.is_absolute())
            || tool.config_env.as_ref().is_some_and(|k| {
                !key(k)
                    || !["_DIR", "_HOME", "_CONFIG"]
                        .iter()
                        .any(|suffix| k.ends_with(suffix))
            })
            || tool
                .token_env
                .as_ref()
                .is_some_and(|k| !key(k) || !(k.ends_with("_TOKEN") || k.ends_with("_API_KEY")))
            || tool.directory.is_some() != tool.config_env.is_some()
            || (tool.writable_copy && tool.directory.is_none())
        {
            return Err("Use an installed tool name, absolute paths, a directory with its *_DIR, *_HOME or *_CONFIG variable, and an optional *_TOKEN or *_API_KEY variable".into());
        }
    }
    Ok(())
}

impl Tool {
    fn policy(
        &self,
        directory: Option<&Path>,
        executable: &Path,
        network: bool,
    ) -> Result<String, &'static str> {
        use std::fmt::Write as _;
        let display = |path: &Path| {
            path.to_str()
                .filter(|s| !s.chars().any(crate::review_character_is_hidden))
                .map(str::to_owned)
        };
        let scope = if network { "on" } else { "off" };
        let mut policy = format!("{PREFIX}network {scope}");
        if let Some(path) = directory {
            let mode = if self.writable_copy {
                "temporary writable copy of"
            } else {
                "read only"
            };
            let shown = display(path).ok_or("command_user_config_unavailable")?;
            let _ = write!(policy, " · {mode} {shown}");
        }
        if let Some(name) = &self.config_env {
            let _ = write!(policy, " via {name}");
        }
        if let Some(name) = &self.token_env {
            if std::env::var(name).map_or(true, |v| v.is_empty()) {
                return Err("command_token_unavailable");
            }
            let _ = write!(policy, " · token from {name}");
        }
        let binary = display(executable).ok_or("command_installed_tool_unavailable")?;
        let _ = write!(policy, " · executable {binary} · once");
        Ok(policy)
    }
}

const PREFIX: &str = "Host v1 · user configuration · ";

/// Only offer a literal program and two plain command words. Do not infer
/// a wildcard for an entire program, a path, an option or a numeric ID.
pub(crate) struct Prefix {
    pub(crate) pattern: String,
    pub(crate) binding: String,
}

fn prefix_words(argv: &[String]) -> Option<&[String]> {
    let words = argv.get(..3)?;
    let plain = |word: &String| {
        word.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && word.len() <= 32
            && word.bytes().all(|c| c.is_ascii_lowercase() || c == b'-')
    };
    words.iter().all(plain).then_some(words)
}

pub(crate) struct Grant {
    pub(super) executable: PathBuf,
    pub(super) directory: Option<PathBuf>,
    pub(crate) token_env: Option<String>,
    pub(crate) writable_copy: bool,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) config_env: Option<String>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) home: PathBuf,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) network: bool,
    pub(crate) policy: String,
    pub(crate) binding: String,
    pub(crate) prefix: Option<Prefix>,
}

pub(crate) fn requested(command: &CommandSummary) -> bool {
    scope(command).is_some()
}

pub(crate) fn session_policy(policy: &str) -> String {
    let details = policy
        .trim_start_matches(super::HOST_PREFIX)
        .trim_end_matches(" · once");
    format!("{}{details} · session", super::HOST_AUTOMATIC_PREFIX)
}

fn scope(command: &CommandSummary) -> Option<&str> {
    command.policy.strip_prefix(PREFIX).or_else(|| {
        command
            .policy
            .strip_prefix(super::HOST_AUTOMATIC_PREFIX)?
            .strip_prefix("user configuration · ")
    })
}

fn bindings(
    policy: &str,
    argv: &[String],
    working: &str,
    executable: &Path,
    directory: Option<&Path>,
) -> Result<(String, Option<Prefix>), &'static str> {
    #[cfg(not(unix))]
    let _ = (executable, directory);
    #[cfg(not(unix))]
    let identity: [u8; 0] = [];
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        let mut identity = Vec::new();
        let file = executable
            .metadata()
            .map_err(|_| "command_installed_tool_unavailable")?;
        for number in [file.dev(), file.ino(), file.size()] {
            identity.extend(number.to_le_bytes());
        }
        if let Some(path) = &directory {
            let config = path
                .metadata()
                .map_err(|_| "command_user_config_unavailable")?;
            identity.extend(config.dev().to_le_bytes());
            identity.extend(config.ino().to_le_bytes());
        }
        identity.extend(file.ctime().to_le_bytes());
        identity.extend(file.ctime_nsec().to_le_bytes());
        identity
    };
    // Preserve the exact digest format for requests from earlier clients.
    // Derive both grants from the same observation of the installation.
    let bind = |words: &[String]| {
        let mut digest = Sha256::new();
        digest.update(serde_json::json!([policy, words, working]).to_string());
        digest.update(identity.as_slice());
        format!("{:x}", digest.finalize())
    };
    let binding = bind(argv);
    let prefix = prefix_words(argv).map(|words| Prefix {
        pattern: format!("{} *", words.join(" ")),
        binding: bind(words),
    });
    Ok((binding, prefix))
}

impl Grant {
    pub(crate) fn resolve(
        argv: &[String],
        working: &str,
        network: bool,
        tools: &Tools,
    ) -> Result<Self, &'static str> {
        let program = argv.first().ok_or("command_executable_unavailable")?;
        if !rexy_server::permissions::direct_program(program)
            || (argv.get(1).is_some_and(|group| group == "auth")
                && argv.iter().skip(2).any(|word| word == "-t"))
            || matches!(
                program.as_str(),
                "git" | "ssh" | "gpg" | "gnupg" | "mise" | "config" | "local" | "cache"
            )
            || argv.iter().skip(1).any(|arg| {
                matches!(
                    arg.split('=').next().unwrap_or_default(),
                    "token"
                        | "--show-token"
                        | "--with-token"
                        | "--show-secrets"
                        | "export-credentials"
                        | "--show-password"
                        | "--show-secret"
                )
            })
        {
            return Err("command_user_config_refused");
        }
        let home = std::env::home_dir()
            .and_then(|path| path.canonicalize().ok())
            .filter(|path| path.is_absolute() && path.parent().is_some())
            .ok_or("command_home_unavailable")?;
        let default = Tool::default();
        let tool = tools.get(program).unwrap_or(&default);
        let directory = if let Some(path) = &tool.directory {
            let path = path
                .canonicalize()
                .map_err(|_| "command_user_config_unavailable")?;
            if !path.is_dir()
                || home.starts_with(&path)
                || path == home.join(".config")
                || [".ssh", ".gnupg", ".config/rexy"]
                    .iter()
                    .any(|key| path.starts_with(home.join(key)))
            {
                return Err("command_user_config_refused");
            }
            Some(path)
        } else if tool.token_env.is_some() {
            None
        } else {
            let candidates = [
                home.join(".config").join(program),
                home.join(format!(".{program}")),
            ];
            Some(
                candidates
                    .into_iter()
                    .find(|path| path.is_dir() && path.canonicalize().as_ref().ok() == Some(path))
                    .ok_or("command_user_config_unavailable")?,
            )
        };
        let executable = match &tool.executable {
            Some(path) => path.canonicalize().ok().filter(|p| p.is_file()),
            None => installed(&home, program),
        }
        .ok_or("command_installed_tool_unavailable")?;
        let policy = tool.policy(directory.as_deref(), &executable, network)?;
        let (binding, prefix) =
            bindings(&policy, argv, working, &executable, directory.as_deref())?;
        Ok(Self {
            executable,
            directory,
            token_env: tool.token_env.clone(),
            writable_copy: tool.writable_copy,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            config_env: tool.config_env.clone(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            home,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            network,
            policy,
            binding,
            prefix,
        })
    }

    pub(crate) fn outside(&self, workspace: &Path) -> bool {
        self.directory
            .as_ref()
            .is_none_or(|d| !d.starts_with(workspace) && !workspace.starts_with(d))
            && !self.executable.starts_with(workspace)
    }

    pub(crate) fn reviewed(
        command: &CommandSummary,
        network_enabled: bool,
        tools: &Tools,
    ) -> Option<Self> {
        let network = scope(command)?.starts_with("network on ·");
        if network && !network_enabled {
            return None;
        }
        let grant = Self::resolve(&command.argv, &command.directory, network, tools).ok()?;
        let matches =
            grant.policy == command.policy || session_policy(&grant.policy) == command.policy;
        (matches && grant.binding == command.snapshot).then_some(grant)
    }
}

/// Do not search the workspace, shell aliases, or arbitrary PATH entries.
fn installed(home: &Path, program: &str) -> Option<PathBuf> {
    let roots = [
        PathBuf::from("/opt/homebrew"),
        PathBuf::from("/usr/local"),
        PathBuf::from("/usr"),
        home.join(".local"),
    ];
    roots
        .iter()
        .map(|root| root.join("bin").join(program))
        .filter_map(|path| path.canonicalize().ok())
        .find(|path| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if !path
                    .metadata()
                    .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
                {
                    return false;
                }
            }
            path.is_file() && roots.iter().any(|root| path.starts_with(root))
        })
}
