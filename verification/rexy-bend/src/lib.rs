//! Optional workspace task checker for hosts that use the approved Bend contract.
//! The host owns artifact registration, execution and verdict handling.

/// Native executable compiled from the pinned workspace task checker.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub const TASK_CHECKER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/task-bend"));
