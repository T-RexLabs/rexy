//! Formats shared by the Rexy host and its helper processes.

/// Restricted process that runs operator-installed Lua.
pub mod lua_runner;
/// Whether a command runs on the host, asks the operator, or is refused.
pub mod permissions;
/// Task rules and the observations they evaluate.
pub mod task_rules;
