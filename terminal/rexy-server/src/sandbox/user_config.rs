//! Resolve a direct CLI and its own read-only configuration. The request names
//! neither a filesystem path nor an environment variable. Repeat resolution on
//! approval and launch so a changed installation invalidates the request.
use rexy_protocol::CommandSummary;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const PREFIX: &str = "Host v1 · user configuration · ";

pub(crate) struct Grant {
    pub(super) executable: PathBuf,
    pub(super) directory: PathBuf,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) home: PathBuf,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) network: bool,
    pub(crate) policy: String,
    pub(crate) binding: String,
}

pub(crate) fn requested(command: &CommandSummary) -> bool {
    command.policy.starts_with(PREFIX)
}

impl Grant {
    pub(crate) fn resolve(
        argv: &[String],
        working: &str,
        network: bool,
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
        let directory = [
            home.join(".config").join(program),
            home.join(format!(".{program}")),
        ]
        .into_iter()
        .find(|path| path.is_dir() && path.canonicalize().as_ref().ok() == Some(path))
        .ok_or("command_user_config_unavailable")?;
        let executable = installed(&home, program).ok_or("command_installed_tool_unavailable")?;
        let display = |path: &Path| {
            path.to_str()
                .filter(|s| !s.chars().any(crate::review_character_is_hidden))
                .map(str::to_owned)
        };
        let scope = if network { "on" } else { "off" };
        let policy = format!(
            "{PREFIX}network {scope} · read only {} · executable {} · once",
            display(&directory).ok_or("command_user_config_unavailable")?,
            display(&executable).ok_or("command_installed_tool_unavailable")?
        );
        let mut digest = Sha256::new();
        digest.update(serde_json::json!([policy, argv, working]).to_string());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let file = executable
                .metadata()
                .map_err(|_| "command_installed_tool_unavailable")?;
            let config = directory
                .metadata()
                .map_err(|_| "command_user_config_unavailable")?;
            for number in [
                file.dev(),
                file.ino(),
                file.size(),
                config.dev(),
                config.ino(),
            ] {
                digest.update(number.to_le_bytes());
            }
            digest.update(file.ctime().to_le_bytes());
            digest.update(file.ctime_nsec().to_le_bytes());
        }
        Ok(Self {
            executable,
            directory,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            home,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            network,
            policy,
            binding: format!("{:x}", digest.finalize()),
        })
    }

    pub(crate) fn outside(&self, workspace: &Path) -> bool {
        !self.directory.starts_with(workspace)
            && !workspace.starts_with(&self.directory)
            && !self.executable.starts_with(workspace)
    }

    pub(crate) fn reviewed(command: &CommandSummary, network_enabled: bool) -> Option<Self> {
        let network = command
            .policy
            .strip_prefix(PREFIX)?
            .starts_with("network on ·");
        if network && !network_enabled {
            return None;
        }
        let grant = Self::resolve(&command.argv, &command.directory, network).ok()?;
        (grant.policy == command.policy && grant.binding == command.snapshot).then_some(grant)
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
