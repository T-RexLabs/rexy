//! Starts workspace servers on demand and keeps one per workspace and mode.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;

use crate::Failure;
use clap::Args;
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct Options {
    /// Directory for Rexy's databases. Each state directory has its own supervisor.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Stop after this many seconds without workspace servers or requests.
    #[arg(long, default_value_t = 60)]
    idle_exit_secs: u64,
    /// Stop a workspace server after this many seconds without clients or work.
    #[arg(long, default_value_t = 600)]
    server_idle_exit_secs: u64,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn run(options: &Options) -> Result<(), Failure> {
    unix::run(options)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn run(_: &Options) -> Result<(), Failure> {
    Err("The Rexy supervisor needs a Unix socket".into())
}
