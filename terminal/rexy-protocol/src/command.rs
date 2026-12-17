use serde::{Deserialize, Serialize};

/// How a session admits commands within the operator's policy.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionProfile {
    /// Keep the original independent review policy.
    #[default]
    Restricted,
    /// Run ordinary confined commands offline.
    Standard,
    /// Run confined commands with the configured network and trusted CLI grants.
    Trusted,
}

impl PermissionProfile {
    /// Stable preference value and slash command spelling.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Restricted => "restricted",
            Self::Standard => "standard",
            Self::Trusted => "trusted",
        }
    }

    /// Name displayed beside the workspace mode.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Restricted => "Restricted",
            Self::Standard => "Standard",
            Self::Trusted => "Trusted",
        }
    }
}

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
    /// This exact invocation may be remembered for offline use.
    #[serde(default)]
    pub session_allowed: bool,
    /// Offer a separate decision that binds the displayed configuration and network scope.
    #[serde(default)]
    pub config_session_allowed: bool,
    /// Optional CLI prefix with a separate session decision for variable arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_prefix: Option<String>,
    /// Installed CLI eligible for explicit workspace trust in Trusted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_tool: Option<String>,
    /// The review belongs to an earlier request or does not wake the worker.
    #[serde(default)]
    pub optional: bool,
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
    /// Only named services may request external access on the host.
    #[serde(default)]
    pub services_only: bool,
    /// Operator override for unclassified command review.
    #[serde(default)]
    pub reviewer: String,
    /// Allow rules from configuration.
    pub allow: Vec<String>,
    /// Ask rules from configuration.
    pub ask: Vec<String>,
    /// Deny rules from configuration.
    pub deny: Vec<String>,
    /// Allow rules saved with "always allow" for this workspace.
    pub saved: Vec<String>,
    /// Current session profile when requested.
    #[serde(default)]
    pub profile: Option<PermissionProfile>,
    /// Exact approvals and their scopes in this session.
    #[serde(default)]
    pub session_grants: Vec<String>,
    /// Workspace approvals, usable only in Trusted.
    #[serde(default)]
    pub trusted_tools: Vec<String>,
    /// User configuration grants, usable only in Trusted.
    #[serde(default)]
    pub user_tools: Vec<String>,
    /// Operator-configured service names and destinations.
    #[serde(default)]
    pub services: Vec<String>,
}

/// One operator decision about a command.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandDecision {
    /// Permit one execution with the recorded parameters.
    Approve,
    /// Approve, and save the suggested allow rules for this workspace.
    AlwaysApprove,
    /// Approve once and remember the exact command offline in this session.
    SessionApprove,
    /// Remember the reviewed CLI invocation and its resources for this session.
    ConfigSessionApprove,
    /// Remember the offered CLI prefix and its resource scope for this session.
    PrefixSessionApprove,
    /// Trust the offered CLI with the displayed resources in this workspace.
    ToolWorkspaceApprove,
    /// Withdraw a pending request without starting a new turn.
    Withdraw,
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
