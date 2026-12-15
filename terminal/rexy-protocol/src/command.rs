use serde::{Deserialize, Serialize};

/// Current state of a command request.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandState {
    /// Waiting for an explicit decision.
    Pending,
    /// Approved and waiting for the runner.
    Approved,
    /// Claimed by the runner.
    Running,
    /// Rejected before it started.
    Rejected,
    /// The project contents no longer match the approved snapshot.
    Stale,
    /// The command exited successfully.
    Succeeded,
    /// The command failed or exceeded a limit.
    Failed,
    /// An explicit cancellation stopped or prevented execution.
    Cancelled,
    /// The runner exited before it recorded an outcome.
    Interrupted,
}

impl CommandState {
    /// Label for the state as shown in the client.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Needs approval",
            Self::Approved => "Approved",
            Self::Running => "Running",
            Self::Rejected => "Rejected",
            Self::Stale => "Workspace changed",
            Self::Succeeded => "Succeeded",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Interrupted => "Interrupted",
        }
    }

    /// True when the request cannot execute again.
    #[must_use]
    pub fn settled(self) -> bool {
        !matches!(self, Self::Pending | Self::Approved | Self::Running)
    }
}

/// Recorded command parameters and current state.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CommandSummary {
    /// Durable command ID.
    pub id: i64,
    /// Arguments passed to the executable, including its name.
    pub argv: Vec<String>,
    /// Working directory relative to the workspace.
    pub directory: String,
    /// Digest of the workspace snapshot requested for approval.
    pub snapshot: String,
    /// Isolation policy selected for this command.
    pub policy: String,
    /// Optional edit applied to the staged copy before the command runs.
    #[serde(default)]
    pub edit_id: Option<i64>,
    /// Current command state.
    pub state: CommandState,
    /// Why a host command asks for approval, when the permission check asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<CommandPermission>,
}

/// The permission check's reason for asking about a host command.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CommandPermission {
    /// Why the command needs approval.
    pub reason: String,
    /// Allow rules that would let commands like this one run without asking.
    #[serde(default)]
    pub suggested_rules: Vec<String>,
}

/// Host command permissions for the current workspace.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct PermissionsInfo {
    /// True when commands run on the host.
    pub host: bool,
    /// True when host commands may use the network.
    pub network: bool,
    /// Allow rules from configuration.
    pub allow: Vec<String>,
    /// Ask rules from configuration.
    pub ask: Vec<String>,
    /// Deny rules from configuration.
    pub deny: Vec<String>,
    /// Allow rules saved with "always allow" for this workspace.
    pub saved: Vec<String>,
}

/// One operator decision about a command.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandDecision {
    /// Permit one execution with the recorded parameters.
    Approve,
    /// Approve, and save the suggested allow rules for this workspace.
    AlwaysApprove,
    /// Reject the pending request.
    Reject,
    /// Cancel a queued or running command.
    Cancel,
}

/// Bounded process output from one command.
#[derive(Debug, Deserialize, Serialize)]
pub struct CommandOutput {
    /// Unix or Windows process exit code when reported.
    pub exit_code: Option<i32>,
    /// Description of how execution ended.
    pub detail: String,
    /// Bounded standard output.
    pub stdout: String,
    /// Bounded standard error.
    pub stderr: String,
}
