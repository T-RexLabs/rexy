//! Operating system confinement for the runner process.
//!
//! The runner lowers its own resource limits in every launch. Where the
//! platform offers a sandbox launcher, the host also starts the runner inside
//! it, so the process cannot see user files, write anywhere, or open network
//! connections even if the Lua VM were bypassed.

use std::{path::Path, process::Command};

/// How the host starts the runner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Launch {
    /// Started directly. Only the runner's own resource limits apply.
    Direct,
    /// Linux Bubblewrap with new namespaces and only system libraries mounted.
    #[cfg(target_os = "linux")]
    Bubblewrap,
    /// macOS Seatbelt profile that allows little beyond reading system libraries.
    #[cfg(target_os = "macos")]
    Seatbelt(String),
}

#[cfg(target_os = "linux")]
const BWRAP: &str = "/usr/bin/bwrap";
#[cfg(target_os = "linux")]
const GUEST_PROGRAM: &str = "/rexy-lua-runner";
#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

impl Launch {
    /// Returns the confinement this platform offers when its launcher is installed.
    pub(super) fn platform(program: &Path) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            let _ = program;
            Path::new(BWRAP).is_file().then_some(Self::Bubblewrap)
        }
        #[cfg(target_os = "macos")]
        {
            Path::new(SANDBOX_EXEC)
                .is_file()
                .then(|| Self::Seatbelt(profile(program)))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = program;
            None
        }
    }

    /// Reports whether the launch adds an operating system sandbox.
    pub(super) fn sandboxed(&self) -> bool {
        !matches!(self, Self::Direct)
    }

    /// Builds the command that starts `program` with this confinement.
    pub(super) fn command(&self, program: &Path) -> Command {
        match self {
            Self::Direct => Command::new(program),
            #[cfg(target_os = "linux")]
            Self::Bubblewrap => {
                let mut command = Command::new(BWRAP);
                command.args([
                    "--unshare-user",
                    "--disable-userns",
                    "--unshare-pid",
                    "--unshare-net",
                    "--unshare-ipc",
                    "--unshare-uts",
                    "--unshare-cgroup-try",
                    "--die-with-parent",
                    "--new-session",
                    "--cap-drop",
                    "ALL",
                    "--clearenv",
                ]);
                // A dynamically linked runner needs the system libraries and nothing else.
                for path in ["/lib", "/lib64", "/usr/lib", "/usr/lib64"] {
                    command.args(["--ro-bind-try", path, path]);
                }
                command
                    .arg("--ro-bind")
                    .arg(program)
                    .arg(GUEST_PROGRAM)
                    .args(["--dev", "/dev", "--tmpfs", "/tmp", "--remount-ro", "/"])
                    .args(["--chdir", "/tmp", "--", GUEST_PROGRAM]);
                command
            }
            #[cfg(target_os = "macos")]
            Self::Seatbelt(profile) => {
                let mut command = Command::new(SANDBOX_EXEC);
                command.arg("-p").arg(profile).arg(program);
                command
            }
        }
    }
}

/// Denies everything except starting the runner, reading system libraries and
/// the dyld cache, and listing `/`, which the loader needs. Metadata stays
/// readable, so the runner can learn whether a path exists but not its contents.
#[cfg(target_os = "macos")]
fn profile(program: &Path) -> String {
    let program = program
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        r#"(version 1)
(deny default)
(allow process-exec (literal "{program}"))
(allow sysctl-read)
(allow file-read-metadata)
(allow file-read-data (literal "/"))
(allow file-read* (literal "{program}") (subpath "/usr/lib") (subpath "/System")
  (subpath "/private/var/db/dyld") (literal "/dev/null") (literal "/dev/urandom")
  (literal "/dev/random"))
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    /// Confinement must be present on macOS, and on Linux when the test asks for it.
    fn required() -> bool {
        cfg!(target_os = "macos") || std::env::var_os("REXY_TEST_LUA_CONFINEMENT").is_some()
    }

    #[test]
    fn hides_user_files_from_a_confined_program() -> Result<(), Box<dyn std::error::Error>> {
        let program = Path::new("/bin/cat");
        let Some(launch) = Launch::platform(program) else {
            assert!(!required(), "no sandbox launcher is installed");
            return Ok(());
        };
        let directory = tempfile::tempdir()?;
        let secret = directory.path().join("secret.txt");
        std::fs::File::create(&secret)?.write_all(b"private")?;
        let secret = secret.canonicalize()?;

        let direct = Launch::Direct.command(program).arg(&secret).output()?;
        assert_eq!(direct.stdout, b"private");
        if !required() && !launch.command(program).arg("/dev/null").status()?.success() {
            // Bubblewrap can be installed without user namespaces; the runner then starts directly.
            return Ok(());
        }
        let confined = launch.command(program).arg(&secret).output()?;
        assert!(!confined.status.success(), "{confined:?}");
        assert!(confined.stdout.is_empty());
        Ok(())
    }
}
