//! Native process isolation and the checks that gate its use.

#[cfg(target_os = "linux")]
mod linux;

use crate::workspace::Workspace;
use rexy_protocol::SandboxInfo;
use serde::Serialize;
use std::{fs, io};

pub(crate) fn status() -> SandboxInfo {
    #[cfg(target_os = "linux")]
    {
        SandboxInfo {
            backend: "Bubblewrap".into(),
            unavailable: linux::readiness().err(),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let backend = match std::env::consts::OS {
            "macos" => "macOS",
            "windows" => "Windows",
            platform => platform,
        };
        SandboxInfo {
            backend: backend.into(),
            unavailable: Some("A native backend is unavailable on this platform.".into()),
        }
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
    #[cfg(not(target_os = "linux"))]
    {
        Err(io::Error::other("Native sandbox unavailable"))
    }
}
