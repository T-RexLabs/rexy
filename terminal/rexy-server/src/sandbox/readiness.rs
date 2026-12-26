use rexy_protocol::{GuestStatus, SandboxInfo, SandboxStartup};
use std::{
    io,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const STARTING: &str = "Starting sandbox.";

/// Probe results are published once. Pending checks permit requests but cannot authorize execution.
pub(crate) struct Readiness {
    standard: OnceLock<SandboxInfo>,
    development: Option<OnceLock<Result<Vec<String>, String>>>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    workspace: std::path::PathBuf,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    host_toolchains: OnceLock<serde_json::Value>,
}

impl Readiness {
    pub(crate) fn new(workspace: &Path) -> Self {
        #[cfg(target_os = "macos")]
        {
            super::macos::set_workspace(workspace);
            match super::macos::configured() {
                Ok(()) => Self {
                    standard: OnceLock::new(),
                    development: super::development_enabled().then(OnceLock::new),
                    workspace: workspace.to_owned(),
                    host_toolchains: OnceLock::new(),
                },
                Err(reason) => Self {
                    standard: OnceLock::from(super::info("Apple Virtualization", Some(reason))),
                    development: None,
                    workspace: workspace.to_owned(),
                    host_toolchains: OnceLock::new(),
                },
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = workspace;
            Self {
                standard: OnceLock::from(super::status()),
                development: None,
                #[cfg(target_os = "linux")]
                workspace: workspace.to_owned(),
                #[cfg(target_os = "linux")]
                host_toolchains: OnceLock::new(),
            }
        }
    }

    pub(crate) fn info(&self) -> SandboxInfo {
        let mut info = self.standard.get().cloned().unwrap_or_else(|| {
            let mut info = super::info("Apple Virtualization", Some(STARTING.into()));
            info.startup = SandboxStartup::Starting;
            info
        });
        info.development = self.development.as_ref().map(|probe| {
            let result = probe.get();
            GuestStatus {
                starting: result.is_none(),
                unavailable: result.and_then(|outcome| outcome.as_ref().err()).cloned(),
            }
        });
        info
    }

    pub(crate) fn ready(&self) -> bool {
        self.standard
            .get()
            .is_some_and(|info| info.unavailable.is_none())
    }

    pub(crate) fn can_offer_commands(&self) -> bool {
        self.standard
            .get()
            .is_none_or(|info| info.unavailable.is_none())
    }

    pub(crate) fn can_offer_development(&self) -> bool {
        self.development
            .as_ref()
            .is_some_and(|probe| probe.get().is_none_or(Result::is_ok))
    }

    /// Selects the same policy used to admit a new CLI task probe.
    pub(crate) fn task_probe_policy(&self, bundled: bool) -> Result<String, &'static str> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if bundled && (!super::development_enabled() || self.can_offer_development()) {
            return super::verification_policy().map_err(|_| "task_probe_environment_unavailable");
        }
        let _ = bundled;
        Ok(super::AUTOMATIC_POLICY.into())
    }

    pub(crate) fn host_status(&self, host_commands: bool) -> serde_json::Value {
        let info = self.info();
        let mut verification = serde_json::json!({
            "available": info.unavailable.is_none(),
            "starting": info.startup == SandboxStartup::Starting,
            "reason": info.unavailable,
            "sandbox": info.backend,
            "development_guest": info.development.as_ref().is_some_and(|guest| {
                !guest.starting && guest.unavailable.is_none()
            }),
            "development": info.development,
            "network": "off",
            "workspace": "filtered snapshot",
        });
        // The bundled guest profile and the readiness probe are different facts.
        // Report the former immediately and actual development inventory once ready.
        if cfg!(target_os = "macos") {
            verification["toolchains"] = serde_json::json!({
                "bundled_standard": ["bash", "cc", "python3"],
                "bundled_development": ["cargo", "rustc", "mise", "go", "clang-14"],
                "not_provisioned_by_bundled_images": ["dotnet", "node"],
                "development_detected": self.development.as_ref()
                    .and_then(OnceLock::get).and_then(|result| result.as_ref().ok()),
                "note": "Host and guest SDKs have separate inventories. Older development images may lack Go or Clang. A null detection means the readiness probe has not established an inventory.",
            });
        }
        let command = if host_commands {
            let unavailable = super::host_unavailable();
            let status = serde_json::json!({
                "available": unavailable.is_none(),
                "starting": false,
                "reason": unavailable,
                "sandbox": "host",
                "workspace": "live",
                "automatic_review_network": "off",
            });
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let status = if unavailable.is_none() {
                let mut status = status;
                let backend = if cfg!(target_os = "macos") {
                    "Seatbelt"
                } else {
                    "Bubblewrap"
                };
                status["confinement"] = format!(
                    "Host commands normally run inside {backend}. For a nested sandbox that cannot start, request a separate escalation if available and authorized. Report any blocked check before diagnosing the host."
                ).into();
                status["credentials"] = format!(
                    "Ordinary host commands filter environment names containing {}. An absent value here cannot establish the operator's settings. Only use user_config for an eligible direct CLI with an approved grant. Never request a secret in chat.",
                    super::host::SECRET_NAMES.join(", ")
                ).into();
                status["toolchains"] = self
                    .host_toolchains
                    .get_or_init(|| super::host::toolchain_inventory(&self.workspace))
                    .clone();
                status
            } else {
                status
            };
            status
        } else {
            verification.clone()
        };
        serde_json::json!({
            "command": command,
            "verification": verification,
        })
    }

    pub(crate) fn wait_standard(&self, stopping: &impl Fn() -> bool) -> Result<(), &'static str> {
        if wait(&self.standard, stopping)?.unavailable.is_some() {
            return Err("workspace_command_unavailable");
        }
        Ok(())
    }

    pub(crate) fn wait_development(
        &self,
        stopping: &impl Fn() -> bool,
    ) -> Result<bool, &'static str> {
        self.development
            .as_ref()
            .map_or(Ok(false), |probe| Ok(wait(probe, stopping)?.is_ok()))
    }

    pub(crate) fn wait_bound_probe(
        &self,
        policy: Option<&str>,
        stopping: &impl Fn() -> bool,
    ) -> Result<(), &'static str> {
        self.wait_standard(stopping)
            .map_err(|reason| match reason {
                "workspace_command_unavailable" => "task_sandbox_unavailable",
                _ => reason,
            })?;
        #[cfg(target_os = "macos")]
        if self.development.is_some()
            && policy.is_some_and(|policy| {
                policy.starts_with(super::VERIFICATION_POLICY_PREFIX)
                    || policy.starts_with(super::DEVELOPMENT_POLICY_PREFIX)
            })
            && !self.wait_development(stopping)?
        {
            return Err("task_probe_environment_unavailable");
        }
        #[cfg(not(target_os = "macos"))]
        let _ = policy;
        Ok(())
    }
}

fn wait<'a, T>(
    probe: &'a OnceLock<T>,
    stopping: &impl Fn() -> bool,
) -> Result<&'a T, &'static str> {
    loop {
        if stopping() {
            return Err("sandbox_start_interrupted");
        }
        if let Some(result) = probe.get() {
            return Ok(result);
        }
        thread::park_timeout(Duration::from_millis(25));
    }
}

/// Keeps the startup probe owned by the broker and cancels it on shutdown.
pub(crate) struct Probe {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Probe {
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            clippy::unnecessary_wraps,
            reason = "macOS starts a fallible probe thread"
        )
    )]
    pub(crate) fn start(readiness: &Arc<Readiness>, stop: &Arc<AtomicBool>) -> io::Result<Self> {
        #[cfg(target_os = "macos")]
        let worker = if readiness.standard.get().is_none() {
            let readiness = readiness.clone();
            let stop = stop.clone();
            Some(
                thread::Builder::new()
                    .name("rexy-sandbox-startup".into())
                    .spawn(move || {
                        let stopping = || stop.load(Ordering::Relaxed);
                        let standard = super::macos::readiness(&stopping);
                        if stopping() {
                            return;
                        }
                        let unavailable = standard.as_ref().err().cloned();
                        let _ = readiness
                            .standard
                            .set(super::info("Apple Virtualization", unavailable));
                        if let Some(development) = &readiness.development {
                            let result = standard
                                .and_then(|()| super::macos::development_readiness(&stopping));
                            let _ = development.set(result);
                        }
                    })?,
            )
        } else {
            None
        };
        #[cfg(not(target_os = "macos"))]
        let worker = {
            let _ = readiness;
            None
        };
        Ok(Self {
            stop: stop.clone(),
            worker,
        })
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn pending_checks_wait_and_development_failure_leaves_standard_ready() {
        let readiness = Readiness {
            standard: OnceLock::new(),
            development: Some(OnceLock::new()),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            workspace: std::path::PathBuf::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            host_toolchains: OnceLock::new(),
        };
        assert_eq!(readiness.info().startup, SandboxStartup::Starting);
        assert!(readiness.can_offer_commands());
        assert!(!readiness.ready());
        let polled = Cell::new(false);
        assert_eq!(
            readiness.wait_standard(&|| polled.replace(true)),
            Err("sandbox_start_interrupted")
        );
        assert!(readiness
            .standard
            .set(super::super::info("fixture", None))
            .is_ok());
        assert!(readiness.ready());
        assert!(readiness.wait_standard(&|| false).is_ok());
        assert!(readiness
            .info()
            .development
            .is_some_and(|guest| guest.starting));
        if let Some(development) = &readiness.development {
            assert!(development.set(Err("Rust fixture failed".into())).is_ok());
        }
        assert_eq!(readiness.wait_development(&|| false), Ok(false));
        assert!(!readiness.can_offer_development());
        assert!(readiness.ready());
        #[cfg(target_os = "macos")]
        assert_eq!(
            readiness.wait_bound_probe(Some(super::super::VERIFICATION_POLICY_PREFIX), &|| false),
            Err("task_probe_environment_unavailable")
        );
    }

    #[test]
    fn a_failed_standard_check_closes_command_admission() {
        let readiness = Readiness {
            standard: OnceLock::from(super::super::info("fixture", Some("missing guest".into()))),
            development: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            workspace: std::path::PathBuf::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            host_toolchains: OnceLock::new(),
        };
        assert!(!readiness.can_offer_commands());
        assert!(!readiness.ready());
        assert_eq!(
            readiness.wait_standard(&|| false),
            Err("workspace_command_unavailable")
        );
    }
}
