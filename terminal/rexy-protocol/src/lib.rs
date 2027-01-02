//! Versioned JSON-RPC messages for the local Rexy client and server.

mod command;
mod edit;
mod goal;
mod improvement;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod local;
pub mod paths;
pub mod state;
pub mod supervisor;
#[cfg(windows)]
pub mod windows_local;

pub use command::{
    CommandDecision, CommandOutput, CommandPermission, CommandState, CommandSummary,
    PermissionProfile, PermissionsInfo,
};
pub use edit::{EditState, EditSummary, TaskEdits};
pub use goal::{
    FileExpectation, FileGoal, GoalCall, GoalReply, TaskCondition, TaskRequirement, TaskState,
    TaskUpdate,
};
pub use improvement::{Guidance, ImprovementCall, ImprovementSuggestion};
pub use training::{TrainingCase, TrainingCases, TrainingProfile};
mod training;

mod workspace_history;
pub use workspace_history::{
    HistoryFinding, HistoryQuery, HistoryRecord, HistoryResults, HistorySource,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};

/// JSON-RPC envelope version.
pub const JSON_RPC: &str = "2.0";
/// Rexy application protocol version.
pub const VERSION: u32 = 7;

/// Reserved model-picker entry for explicitly enabled semantic routing.
pub const AUTO_MODEL: &str = "rexy:auto";
/// Maximum byte length of a user message.
pub const MAX_MESSAGE_BYTES: usize = 4 * 1024;
/// Maximum total encoded image data per prompt, leaving room for JSON and prompt text.
pub const MAX_IMAGE_BYTES: usize = 3 * 1024 * 1024 + 768 * 1024;
/// Maximum number of image attachments in one message.
pub const MAX_IMAGES: usize = 8;
/// Embedded startup can continue after the operator chooses a model provider.
pub const SETUP_REQUIRED: i32 = -32020;
/// Embedded startup requires a change to existing settings before it can continue.
pub const SETUP_REPAIR: i32 = -32021;
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// A model available to the signed-in `ChatGPT` account during setup.
#[derive(Debug, Deserialize, Serialize)]
pub struct ChatGptModel {
    /// Exact identifier to use in inference requests.
    pub id: String,
    /// Name shown in the model picker.
    pub label: String,
    /// Explicit effort levels advertised by the model catalog.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_efforts: Vec<String>,
    /// Whether the account advertises public reasoning summaries for this model.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_reasoning_summaries: bool,
}

/// A model or manual entry associated with a configured connection.
#[derive(Debug, Deserialize, Serialize)]
pub struct ConnectionModel {
    /// Exact model ID, or an empty string for manual entry.
    pub id: String,
    /// Display name.
    pub label: String,
    /// Opaque server-side connection identity.
    pub connection: String,
    /// Human-readable connection label.
    pub provider: String,
    /// Supported explicit effort levels on this connection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_efforts: Vec<String>,
}

/// Models available to a local session across configured connections.
#[derive(Debug, Deserialize, Serialize)]
pub struct ModelChoices {
    /// Currently selected model identifier.
    pub current: String,
    /// Available catalog entries.
    pub models: Vec<ConnectionModel>,
    /// The active connection identity.
    pub current_connection: String,
    /// Current explicit effort override, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_effort: Option<String>,
    /// Whether the session permits a model change.
    pub selectable: bool,
    /// Additional information about availability.
    pub notice: Option<String>,
}

/// Local choices and the connections eligible for asynchronous discovery.
#[derive(Debug, Deserialize, Serialize)]
pub struct ModelCatalogSnapshot {
    /// Choices available without remote I/O.
    pub choices: ModelChoices,
    /// At least one eligible connection has a background lookup running.
    pub pending: bool,
}

/// Policy for launching sub-agents on a session's behalf.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationMode {
    /// Require a direct owner or trusted project instruction.
    Manual,
    /// Review the proposed group before dispatch.
    Ask,
    /// Allow eligible independent assignments without a review prompt.
    #[default]
    Auto,
    /// Do not start new assignments for this session.
    Off,
}

impl DelegationMode {
    /// Stable setting used by the terminal and session preferences.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }
}

/// Workspace access for a Rexy session.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    /// Apply changes inside the workspace.
    #[default]
    Work,
    /// Inspect project files without executing commands or changing the workspace.
    ReadOnly,
    /// Inspect and plan with a read-only workspace.
    Plan,
    /// Workspace inspection and reviewed proposals.
    Review,
    /// Desktop project file edits without command or extension access.
    EditFiles,
}

impl WorkspaceMode {
    /// Returns the stable mode name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Work => "work",
            Self::ReadOnly => "read_only",
            Self::Plan => "plan",
            Self::Review => "review",
            Self::EditFiles => "edit_files",
        }
    }

    /// User-facing name of the mode.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Work => "Work",
            Self::ReadOnly => "Read-only",
            Self::Plan => "Plan",
            Self::Review => "Review",
            Self::EditFiles => "Edit files",
        }
    }

    /// Next mode in the operator's mode cycle.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Work => Self::ReadOnly,
            Self::ReadOnly => Self::Plan,
            Self::Plan => Self::Work,
            Self::Review | Self::EditFiles => self,
        }
    }
}

/// One client request. IDs correlate replies within a connection.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// JSON-RPC envelope version.
    pub jsonrpc: String,
    /// Client-assigned request ID.
    pub id: u64,
    /// Method name.
    pub method: String,
    /// Parameters for this method.
    #[serde(default)]
    pub params: Value,
}

/// Local exchanges for one pending desktop action.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckboxStep {
    /// Reserve the action after the user approves it.
    Claim,
    /// Withdraw this request.
    Cancel,
    /// The target could not be verified before dispatch.
    Stale,
    /// Read back the on state.
    On,
    /// Read back the off state.
    Off,
    /// The press may have taken effect.
    Uncertain,
}

/// Role of one user-selected target in App Window. Its index is local to the request.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ControlRole {
    /// Binary state.
    Checkbox,
    /// Writable plain text, excluding secure fields.
    Text,
    /// Vertical position as a percentage.
    Scroll,
}

/// Host response for an ordered window plan.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ControlReply {
    /// Claim one step before dispatch.
    Claim,
    /// Confirm its exact value after readback.
    Verified,
    /// Stop the plan.
    Cancel,
    /// The original target or its state changed.
    Stale,
    /// The effect could not be verified.
    Uncertain,
}

/// Exact text reviewed by the desktop owner for a registered Markdown destination.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NoteChange {
    /// Opaque identity of the collection directory seen during review.
    pub directory: String,
    /// Registered alias.
    pub name: String,
    /// Collection-relative Markdown path.
    pub path: String,
    /// Expected file revision. Omit only to create a new file.
    pub revision: Option<String>,
    /// Replace this outline range instead of the whole note.
    pub selector: Option<String>,
    /// Complete replacement text for the selected range or note.
    pub content: String,
}

/// Owner actions for remembered facts. The host chooses the workspace.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FactAction {
    /// Search visible items in pages.
    List {
        /// Literal query, empty for all.
        query: String,
        /// Number of results already shown.
        offset: u32,
    },
    /// Preview local matches without saving or submitting the draft.
    Preview {
        /// Composed message.
        text: String,
    },
    /// Inspect the exact snapshot in the latest saved model request.
    Last,
    /// Create a new fact without overwriting an existing key.
    Add {
        /// Client-generated identifier.
        key: String,
        /// User-entered content.
        text: String,
    },
    /// Replace the reviewed version of an owned item.
    Edit {
        /// Original item shown to the user.
        previous: MemoryItem,
        /// Corrected content.
        text: String,
    },
    /// Forget the reviewed version of an owned item.
    Forget {
        /// Original item shown to the user.
        previous: MemoryItem,
    },
}

/// Supported local methods and their parameters.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "method", content = "params", deny_unknown_fields)]
pub enum Call {
    /// Run the workspace guidance improvement workflow.
    #[serde(rename = "workspace.improvements")]
    Improvement {
        /// Conversation that supplies the default model.
        session: String,
        /// Operation selected by the local operator.
        request: ImprovementCall,
    },
    /// Submit or inspect a verified file goal.
    #[serde(rename = "goal.file")]
    Goal {
        /// Conversation that owns the file check.
        session: String,
        /// Requested operation.
        request: GoalCall,
    },
    /// Select the application protocol version.
    #[serde(rename = "initialize")]
    Initialize {
        /// Client application protocol version.
        version: u32,
    },
    /// List the workspace's sessions, newest first.
    #[serde(rename = "session.list")]
    List,
    /// List the workspace's sessions together with their tags.
    #[serde(rename = "session.catalog")]
    SessionCatalog,
    /// Change a tag on a session in this workspace.
    #[serde(rename = "session.tag")]
    SessionTag {
        /// Session to label.
        session: String,
        /// Tag to add or remove.
        tag: String,
        /// Whether to add the tag.
        enabled: bool,
    },
    /// Complete a reference visible in this workspace.
    #[serde(rename = "workspace.references")]
    References {
        /// Partial workspace-relative path.
        prefix: String,
    },
    /// Search committed workspace history.
    #[serde(rename = "workspace.history.search")]
    HistorySearch {
        /// Session requesting the search.
        session: String,
        /// Search terms and filters.
        query: HistoryQuery,
    },
    /// Open the saved excerpt for a history reference.
    #[serde(rename = "workspace.history.read")]
    HistoryRead {
        /// Session requesting the source.
        session: String,
        /// Source reference from a search result.
        source: HistorySource,
    },
    /// Queue a selected history result for the session.
    #[serde(rename = "workspace.history.send")]
    HistorySend {
        /// Destination session.
        session: String,
        /// Source reference from a search result.
        source: HistorySource,
    },
    /// Lists extensions configured for the current workspace.
    #[serde(rename = "extensions.list")]
    ExtensionCatalog,
    /// Reads host command permissions and saved allow rules.
    #[serde(rename = "permissions.list")]
    Permissions,
    /// Inspect or change the current session's command policy.
    #[serde(rename = "permissions.session")]
    SessionPermissions {
        /// Owned session.
        session: String,
        /// New profile, if requested.
        profile: Option<PermissionProfile>,
        /// Revoke all session grants.
        #[serde(default)]
        clear: bool,
    },
    /// Revoke workspace trust for this program in all network scopes.
    #[serde(rename = "permissions.untrust")]
    PermissionsUntrust {
        /// Bare executable name.
        program: String,
    },
    /// Removes an allow rule saved with "always allow".
    #[serde(rename = "permissions.forget")]
    PermissionsForget {
        /// Saved rule text, as `permissions.list` returns it.
        rule: String,
    },
    /// Grant or revoke an isolated transcript snapshot.
    #[serde(rename = "session.share")]
    SessionShare {
        /// Session owned in the caller's workspace.
        session: String,
        /// Absolute destination workspace directory.
        workspace: String,
        /// Whether to create a current snapshot or revoke access.
        enabled: bool,
    },
    /// Lists the snapshots explicitly shared with this workspace.
    #[serde(rename = "session.shared")]
    SharedCatalog,
    /// Reads one previously shared snapshot.
    #[serde(rename = "session.shared_read")]
    SharedRead {
        /// Snapshot identifier from the catalog.
        id: String,
    },
    /// Open a session or create it when it does not exist.
    #[serde(rename = "session.open")]
    Open {
        /// Stable session ID.
        session: String,
        /// Owned source session whose selection a new session inherits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inherit_from: Option<String>,
        /// Include the recent transcript and live cursor in the reply.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        recent: bool,
    },
    /// Rename a session in the current workspace.
    #[serde(rename = "session.rename")]
    SessionRename {
        /// Owned session identifier.
        session: String,
        /// Display title.
        title: String,
    },
    /// Start a separate session from an earlier saved reply in this workspace.
    #[serde(rename = "session.fork")]
    SessionFork {
        /// Session that contains the reply.
        session: String,
        /// Saved reply sequence.
        through: i64,
        /// Stable ID for the new session, reused when retrying the request.
        target: String,
    },
    /// Inspect the most recent saved model request in a session.
    #[serde(rename = "session.context")]
    SessionContext {
        /// Owned session identifier.
        session: String,
    },
    /// List models and the selection for a session.
    #[serde(rename = "model.catalog")]
    ModelCatalog {
        /// Session owned in this workspace.
        session: String,
    },
    /// Read local choices without waiting for any model provider.
    #[serde(rename = "model.catalog.snapshot")]
    ModelCatalogSnapshot {
        /// Session owned in this workspace.
        session: String,
        /// Picker generation, used by the client to ignore superseded replies.
        generation: u64,
        /// Start a normal (`false`) or forced (`true`) refresh, or omit to poll.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refresh: Option<bool>,
    },
    /// Select the model for the next call in a session without an active worker.
    #[serde(rename = "model.select")]
    ModelSelect {
        /// Session owned in this workspace.
        session: String,
        /// Exact provider model identifier.
        model: String,
        /// Connection to use; omitted to retain the current connection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        connection: Option<String>,
        /// Explicit effort, or `default` to clear the session override.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<String>,
    },
    /// Select the access mode for a session between active turns.
    #[serde(rename = "session.mode")]
    SessionMode {
        /// Session owned in this workspace.
        session: String,
        /// Requested server access mode.
        mode: WorkspaceMode,
    },
    /// Inspect registered notes from a private desktop project session.
    #[serde(rename = "knowledge.browse")]
    KnowledgeBrowse {
        /// Owner session in the current project.
        session: String,
        /// One of discover, destinations, list, find, outline or read.
        operation: String,
        /// Operation-specific parameters validated by the knowledge reader.
        arguments: Value,
    },
    /// Save a manual edit from the private desktop editor, independent of model permissions.
    #[serde(rename = "desktop.save_note_v1")]
    DesktopSaveNote {
        /// Owner session in the current project.
        session: String,
        /// Unique identifier for this save.
        request: String,
        /// User-selected destination, revision and text.
        change: Box<NoteChange>,
    },
    /// Apply a reviewed note from a local desktop project session.
    #[serde(rename = "knowledge.apply")]
    KnowledgeApply {
        /// Owner session in the current project.
        session: String,
        /// Unique identifier for this save.
        request: String,
        /// Reviewed destination, revision and text.
        change: Box<NoteChange>,
    },
    /// Explicitly initialize the workspace knowledge directory in Work mode.
    #[serde(rename = "knowledge.init")]
    KnowledgeInit {
        /// Session owned in this workspace.
        session: String,
    },
    /// Read or set the delegation policy for this session.
    #[serde(rename = "session.delegation")]
    SessionDelegation {
        /// Session owned in this workspace.
        session: String,
        /// Omit to inspect the effective policy.
        mode: Option<DelegationMode>,
    },
    /// Turn independent task verification on or off for later runs of a session.
    #[serde(rename = "session.verification")]
    SessionVerification {
        /// Session owned in this workspace.
        session: String,
        /// Whether ordinary Work requests in this session qualify and verify their changes.
        enabled: bool,
    },
    /// Decide on a one-time access request from the active turn.
    #[serde(rename = "access.decide")]
    AccessDecide {
        /// Session that requested access.
        session: String,
        /// Exact request ID displayed by the server.
        id: String,
        /// Whether to grant access once.
        approve: bool,
    },
    /// Inspect an advisory roadmap without requesting model work.
    #[serde(rename = "session.roadmap")]
    SessionRoadmap {
        /// Owned session to inspect.
        session: String,
        /// Original owner message, or the latest roadmap if omitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<i64>,
    },
    /// Inspect measured usage from saved model responses in a session.
    #[serde(rename = "session.usage")]
    SessionUsage {
        /// Session to inspect.
        session: String,
    },
    /// Run an operator command without requesting a model response.
    #[serde(rename = "session.command")]
    OperatorCommand {
        /// Owned destination session.
        session: String,
        /// Retry identity within the session.
        message_id: String,
        /// Executable and quoted arguments, without the leading bang.
        command: String,
    },
    /// Answer one outstanding decision without starting a new task.
    #[serde(rename = "session.answer")]
    Answer {
        /// Owned session.
        session: String,
        /// Sequence of the question in this session.
        question: i64,
        /// User's decision.
        text: String,
    },
    /// Start or drain bounded timing samples on a private desktop connection.
    #[serde(rename = "desktop.timings_v1")]
    DesktopTimings {
        /// Owned conversation attached to the local worker.
        session: String,
        /// Return completed calls through this input sequence. Zero starts observation.
        through: i64,
        /// Release the observation after returning the last samples.
        finish: bool,
    },
    /// Enable portable Library operations for one owner turn.
    #[serde(rename = "desktop.send_library_v1")]
    SendLibrary {
        /// Owned conversation.
        session: String,
        /// Unique owner message.
        message_id: String,
        /// User instruction.
        text: String,
        /// Whether Library mutations are permitted.
        write: bool,
        /// Optional image attachments.
        #[serde(default)]
        images: Vec<String>,
    },
    /// Claim or resolve a pending private Library operation.
    #[serde(rename = "desktop.library_v1")]
    Library {
        /// Owned conversation.
        session: String,
        /// Original grant.
        message_id: String,
        /// Exact pending tool call.
        action: String,
        /// Absent to claim, otherwise the serialized result.
        result: Option<String>,
    },
    /// Offer a bounded set of selected controls to a single owner message.
    #[serde(rename = "desktop.send_controls_v1")]
    SendControls {
        /// Destination conversation.
        session: String,
        /// Unique owner message.
        message_id: String,
        /// User instruction and approved control descriptions.
        text: String,
        /// Selection order. No native handles or field contents.
        roles: Vec<ControlRole>,
    },
    /// Acknowledge one step of an approved plan on its original connection.
    #[serde(rename = "desktop.control_v1")]
    Control {
        /// Destination conversation.
        session: String,
        /// Original owner message.
        message_id: String,
        /// Required except for cancellation.
        action: Option<String>,
        /// Zero-based step in the proposed order.
        index: usize,
        /// Claim or outcome.
        step: ControlReply,
    },
    /// Admit one text-only message with a short-lived checkbox request.
    #[serde(rename = "desktop.send_checkbox_v1")]
    SendCheckbox {
        /// Destination session.
        session: String,
        /// Unique request identity.
        message_id: String,
        /// Visible instruction and observed state.
        text: String,
    },
    /// Exchange a proposal and its single result on the originating connection.
    #[serde(rename = "desktop.checkbox_v1")]
    Checkbox {
        /// Destination session.
        session: String,
        /// Original control message.
        message_id: String,
        /// Model action, required for claim and result.
        action: Option<String>,
        /// Host operation.
        step: CheckboxStep,
    },
    /// Admit a user message once by its stable ID.
    #[serde(rename = "session.send")]
    Send {
        /// Destination session.
        session: String,
        /// Stable ID to reuse on retry.
        message_id: String,
        /// User's message.
        text: String,
    },
    /// Admit a user message and its ordered image data. A distinct method prevents
    /// earlier servers from silently accepting only the text.
    #[serde(rename = "session.send_images")]
    SendImages {
        /// Destination session.
        session: String,
        /// Stable retry identity for the text and all images.
        message_id: String,
        /// Visible message with numbered image placeholders.
        text: String,
        /// Local image snapshots encoded as data URLs in placeholder order.
        images: Vec<String>,
        /// Hold until current work ends.
        after_current: bool,
    },
    /// Admit a prompt that waits until current work finishes successfully.
    #[serde(rename = "session.send_after")]
    SendAfter {
        /// Destination session.
        session: String,
        /// Stable ID to reuse on retry.
        message_id: String,
        /// User's follow-up.
        text: String,
    },
    /// List recent delegated children or filter by a parent attempt.
    #[serde(rename = "session.children")]
    Children {
        /// Owned parent session.
        session: String,
        /// Parent goal ID. Omit both filters to inspect recent children.
        goal_id: Option<i64>,
        /// Parent attempt shown to the operator.
        attempt: Option<i64>,
    },
    /// Request cancellation of a delegated child.
    #[serde(rename = "session.child_cancel")]
    ChildCancel {
        /// Owned parent session.
        session: String,
        /// Parent goal ID.
        goal_id: i64,
        /// Parent attempt shown to the operator.
        attempt: i64,
        /// Child goal ID selected for cancellation.
        child_goal_id: i64,
    },
    /// Inspect a sub-agent from its owning parent session without opening the sub-agent session.
    #[serde(rename = "session.sub_agent_thread")]
    SubAgentThread {
        /// Owned parent session.
        session: String,
        /// Parent goal ID.
        goal_id: i64,
        /// Parent attempt shown to the operator.
        attempt: i64,
        /// Sub-agent goal ID selected for inspection.
        child_goal_id: i64,
    },
    /// Read a settled implementation proposal without approving it.
    #[serde(rename = "session.sub_agent_proposal")]
    SubAgentProposal {
        /// Owned parent session.
        session: String,
        /// Parent goal ID.
        goal_id: i64,
        /// Parent attempt shown to the operator.
        attempt: i64,
        /// Sub-agent goal ID shown to the operator.
        child_goal_id: i64,
        /// Sub-agent attempt shown to the operator.
        child_attempt: i64,
    },
    /// Record an explicit decision on the exact inspected proposal.
    #[serde(rename = "session.sub_agent_proposal_decide")]
    SubAgentProposalDecide {
        /// Owned parent session.
        session: String,
        /// Parent goal ID.
        goal_id: i64,
        /// Parent attempt shown to the operator.
        attempt: i64,
        /// Sub-agent goal ID shown to the operator.
        child_goal_id: i64,
        /// Sub-agent attempt shown to the operator.
        child_attempt: i64,
        /// Digest returned by proposal inspection.
        digest: String,
        /// Whether to apply the proposal rather than reject it.
        approve: bool,
    },
    /// List prompts that the worker has not imported.
    #[serde(rename = "session.queue")]
    SessionQueue {
        /// Session that owns the queue.
        session: String,
    },
    /// Edit or withdraw a prompt before delivery.
    #[serde(rename = "session.queue_revise")]
    QueueRevise {
        /// Session that owns the queue.
        session: String,
        /// Ordinal selected for revision.
        ordinal: i64,
        /// Revision shown to the user.
        revision: i64,
        /// Requested change.
        change: QueueChange,
    },
    /// Follow one session: the server sends a [`Notification`] on this
    /// connection when the session has new events or a new draft. A later call
    /// replaces the followed session. Servers that predate this method reject
    /// it as unknown, and the client keeps polling.
    #[serde(rename = "session.subscribe")]
    Subscribe {
        /// Session to follow.
        session: String,
    },
    /// Read the next page of durable session events.
    #[serde(rename = "session.events")]
    Events {
        /// Session to read.
        session: String,
        /// Last scanned sequence, or zero for the start of history.
        after: i64,
    },
    /// Read the preceding window of saved history, ending at an inclusive cursor.
    #[serde(rename = "session.earlier")]
    Earlier {
        /// Owned session identifier.
        session: String,
        /// Oldest unread event sequence.
        through: i64,
    },
    /// Read the recorded result of a tool call in an owned session.
    #[serde(rename = "session.tool_output")]
    ToolOutput {
        /// Session that recorded the result.
        session: String,
        /// Sequence of the tool result event.
        sequence: i64,
    },
    /// Ask an active run to pause at the next safe boundary.
    #[serde(rename = "session.interrupt")]
    Interrupt {
        /// Session to interrupt.
        session: String,
    },
    /// Apply an explicit decision to a recorded command and snapshot.
    #[serde(rename = "command.decide")]
    CommandDecide {
        /// Session that owns the request.
        session: String,
        /// Recorded command ID.
        id: i64,
        /// Snapshot digest shown for review.
        snapshot: String,
        /// Operator decision.
        decision: CommandDecision,
    },
    /// Fetch the bounded output from a settled command.
    #[serde(rename = "command.output")]
    CommandOutput {
        /// Session that owns the request.
        session: String,
        /// Recorded command ID.
        id: i64,
    },
    /// List recorded edits for an owner request in this session.
    #[serde(rename = "edit.task_list")]
    TaskEdits {
        /// Session that owns the task and edits.
        session: String,
        /// Owner message sequence that identifies the task.
        source: i64,
        /// Exclusive edit ID from the previous page.
        before: Option<i64>,
    },
    /// Browse visible project edits without expanding every event poll.
    #[serde(rename = "edit.history")]
    EditHistory {
        /// Owned conversation.
        session: String,
        /// Exclusive edit ID from the previous page, newest first.
        before: Option<i64>,
    },
    /// Read the exact diff stored for an edit.
    #[serde(rename = "edit.diff")]
    EditDiff {
        /// Session that owns the edit.
        session: String,
        /// Saved edit ID.
        id: i64,
    },
    /// Compare a pending review with the checkout without recording a decision.
    #[serde(rename = "edit.check_base")]
    EditCheckBase {
        /// Session that owns the edit.
        session: String,
        /// Saved edit ID.
        id: i64,
        /// Digest shown with the saved diff.
        digest: String,
    },
    /// Compare applied edits in one conversation with their original file images.
    #[serde(rename = "edit.changes")]
    EditChanges {
        /// Owning desktop conversation.
        session: String,
    },
    /// Reverse a saved edit, a conversation file or one displayed change.
    #[serde(rename = "edit.undo")]
    EditUndo {
        /// Owning desktop conversation.
        session: String,
        /// Scope and identity of the displayed change.
        target: UndoTarget,
        /// Unique request identifier for safe retries.
        request: String,
    },
    /// Prepare a new reviewed edit that reverses an applied edit.
    #[serde(rename = "edit.revert")]
    EditRevert {
        /// Session that owns the original edit.
        session: String,
        /// Original applied edit ID.
        id: i64,
        /// Unique request identifier for safe retries.
        request: String,
    },
    /// Accept or reject an exact edit.
    #[serde(rename = "edit.decide")]
    EditDecide {
        /// Session that owns the edit.
        session: String,
        /// Saved edit ID.
        id: i64,
        /// Digest from the review screen.
        digest: String,
        /// Whether to apply the change.
        approve: bool,
    },
    /// Wake a suspended session without admitting a second message.
    #[serde(rename = "session.resume")]
    Resume {
        /// Session to wake.
        session: String,
    },
    /// Manage scoped memory in the private desktop client.
    #[serde(rename = "desktop.facts")]
    DesktopFacts {
        /// Active owner session.
        session: String,
        /// Requested inspection or reviewed edit.
        action: Box<FactAction>,
    },
    /// Searches memory visible to this workspace.
    #[serde(rename = "memory.search")]
    MemorySearch {
        /// Empty lists recent items.
        query: String,
    },
    /// Saves a memory item owned by this workspace.
    #[serde(rename = "memory.save")]
    MemorySave {
        /// Stable item key.
        key: String,
        /// Text to retain for later retrieval.
        text: String,
    },
    /// Removes an item owned by this workspace.
    #[serde(rename = "memory.forget")]
    MemoryForget {
        /// Stable item key.
        key: String,
    },
    /// Changes whether another local workspace can read an owned item.
    #[serde(rename = "memory.share")]
    MemoryShare {
        /// Stable item key.
        key: String,
        /// Existing workspace directory to receive or lose read access.
        workspace: String,
        /// Whether to create the grant.
        enabled: bool,
    },
}

/// Metadata for a read-only snapshot of a shared session.
#[derive(Debug, Deserialize, Serialize)]
pub struct SessionShare {
    /// Stable ID scoped to the receiving workspace.
    pub id: String,
    /// Session name in the source workspace.
    pub session: String,
    /// Canonical source workspace path.
    pub workspace: String,
    /// Timestamp when the snapshot was made.
    pub saved_at_ms: i64,
}

/// One ordinary message in a shared transcript.
#[derive(Debug, Deserialize, Serialize)]
pub struct SharedMessage {
    /// Whether the text came from the assistant.
    pub assistant: bool,
    /// The sender's saved text.
    pub text: String,
}

/// A read-only snapshot explicitly shared with the calling workspace.
#[derive(Debug, Deserialize, Serialize)]
pub struct SharedTranscript {
    /// Origin and snapshot time.
    pub share: SessionShare,
    /// Saved user and assistant messages in order.
    pub messages: Vec<SharedMessage>,
}

/// One session in the calling workspace's catalog.
#[derive(Debug, Deserialize, Serialize)]
pub struct SessionSummary {
    /// Session identifier.
    pub session: String,
    /// Explicit name, if assigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Short display label derived from delivered prompts when no title has been saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_title: Option<String>,
    /// First prompt excerpt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// Latest activity in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_ms: Option<i64>,
    /// User-assigned tags.
    pub tags: Vec<String>,
}

/// One workspace extension and its current status.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Extension {
    /// Kind such as skill, plugin, or mcp.
    pub kind: String,
    /// Workspace-local extension identifier.
    pub name: String,
    /// Description or availability status.
    pub detail: String,
}

/// One reference visible in the calling workspace.
#[derive(Debug, Deserialize, Serialize)]
pub struct Reference {
    /// Workspace-relative path.
    pub path: String,
    /// Whether the reference can be completed further.
    pub directory: bool,
}

/// A memory item exposed by the server to the owning or authorized workspace.
#[derive(Debug, Deserialize, Serialize)]
pub struct MemoryItem {
    /// Stable workspace identity of the owner.
    pub workspace: String,
    /// Stable item key within its workspace.
    pub key: String,
    /// Current saved revision.
    pub revision: i64,
    /// Text the framework can retrieve.
    pub text: String,
    /// Saved provenance.
    pub origin: String,
    /// Time of the last change in Unix milliseconds.
    pub updated_at_ms: i64,
}

/// A correlated JSON-RPC response.
#[derive(Debug, Deserialize, Serialize)]
pub struct Reply {
    /// JSON-RPC envelope version.
    pub jsonrpc: String,
    /// Matching request ID, absent for an invalid envelope.
    pub id: Option<u64>,
    /// The method result or its error.
    #[serde(flatten)]
    pub body: ReplyBody,
}

/// The outcome of a request.
#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ReplyBody {
    /// Successfully handled request.
    Success {
        /// Method-specific result.
        result: Value,
    },
    /// Rejected request.
    Failure {
        /// Credential-free reason for the rejection.
        error: RemoteError,
    },
}

/// Method name of the notification that reports session progress.
pub const PROGRESS: &str = "session.progress";

/// A server-initiated JSON-RPC message without an ID. It is sent only to a
/// connection that called [`Call::Subscribe`], so clients that never subscribe
/// see only correlated replies. A client ignores methods it does not know.
#[derive(Debug, Deserialize, Serialize)]
pub struct Notification {
    /// JSON-RPC envelope version.
    pub jsonrpc: String,
    /// Notification method, [`PROGRESS`] for session progress.
    pub method: String,
    /// What changed.
    pub params: Progress,
}

/// A hint that a followed session has changed. It carries no data, so the
/// client reads the change with [`Call::Events`].
#[derive(Debug, Deserialize, Serialize)]
pub struct Progress {
    /// Session with new events or a new draft.
    pub session: String,
}

impl Notification {
    /// Builds the progress notification for `session`.
    #[must_use]
    pub fn progress(session: &str) -> Self {
        Self {
            jsonrpc: JSON_RPC.into(),
            method: PROGRESS.into(),
            params: Progress {
                session: session.into(),
            },
        }
    }
}

/// A structured JSON-RPC error.
#[derive(Debug, Deserialize, Serialize)]
pub struct RemoteError {
    /// Stable error code.
    pub code: i32,
    /// User-facing description.
    pub message: String,
}

/// The server's workspace and capability information.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ServerInfo {
    /// Display name of the configured provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Label of the configured account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Negotiated application protocol version.
    pub version: u32,
    /// Canonical workspace display path.
    pub workspace: String,
    /// Whether project configuration was enabled for this server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_config: Option<bool>,
    /// Settings files loaded by the server, when reported by this protocol peer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_sources: Option<ConfigSources>,
    /// Selected model.
    pub model: String,
    /// Reason command execution is unavailable, if any.
    pub commands_unavailable: Option<String>,
    /// Native sandbox status.
    pub sandbox: SandboxInfo,
}

/// Startup configuration provenance without file paths or contents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ConfigSources {
    /// Which user Lua file was loaded, if any.
    pub user: UserConfigSource,
    /// Whether `.rexy/config.lua` was loaded.
    pub project: bool,
    /// Whether a saved provider choice was loaded as a fallback.
    pub saved_provider: bool,
    /// Origin of the startup model, distinct from later session model selections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_model: Option<StartupModelSource>,
}

/// Input that selected the server's startup model. Contains no settings values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupModelSource {
    /// The built-in offline provider.
    Offline,
    /// The `--model` startup override.
    CommandLine,
    /// Trusted project Lua settings.
    ProjectFile,
    /// The explicit `--config` Lua file.
    ExplicitFile,
    /// The default user Lua file.
    DefaultFile,
    /// A saved provider setup choice.
    SavedProvider,
    /// The `REXY_OPENAI_MODEL` fallback.
    Environment,
}

/// Where the server loaded its user Lua settings from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UserConfigSource {
    /// No user Lua settings were loaded.
    #[default]
    None,
    /// The default user `init.lua` was loaded.
    DefaultFile,
    /// The file selected by `--config` was loaded.
    ExplicitFile,
}

/// Reported status of the platform sandbox.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SandboxInfo {
    /// Platform backend name.
    pub backend: String,
    /// Whether commands can publish declared files.
    #[serde(default)]
    pub output_publication: bool,
    /// Whether commands can receive one-time external input.
    #[serde(default)]
    pub external_inputs: bool,
    /// Whether commands can request one-time HTTPS access.
    #[serde(default)]
    pub https_grants: bool,
    /// Reason the backend could not be enabled, if any.
    pub unavailable: Option<String>,
    /// The standard sandbox is still starting.
    #[serde(default)]
    pub startup: SandboxStartup,
    /// Readiness of the configured development guest, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development: Option<GuestStatus>,
}

/// Whether startup checks for the standard sandbox have concluded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxStartup {
    /// The sandbox check is still running.
    Starting,
    /// The readiness result is available.
    #[default]
    Finished,
}

/// Status of an optional guest.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GuestStatus {
    /// The guest check is still running.
    pub starting: bool,
    /// Why the guest could not start.
    pub unavailable: Option<String>,
}

/// A one-use request for access outside the workspace.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AccessRequest {
    /// Opaque ID for this action.
    pub id: String,
    /// Operation shown to the operator.
    pub operation: String,
    /// Sub-agent assignments awaiting a single decision, if applicable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assignments: Vec<String>,
    /// Canonical target or delegated model.
    pub path: String,
    /// Required revision for an edit.
    pub revision: Option<String>,
    /// Text expected by a replacement.
    pub expected_text: Option<String>,
    /// Proposed replacement.
    pub replacement: Option<String>,
}

/// The opening transcript and current session state, in forward display order.
#[derive(Debug, Deserialize, Serialize)]
pub struct RecentHistory {
    /// Inclusive upper bound of the remaining older history, or zero.
    pub earlier_through: i64,
    /// Saved events and the state at the live end for an opening window.
    pub page: EventPage,
}

/// Immutable records preceding the visible transcript. They can arrive after live updates.
#[derive(Debug, Default, Deserialize, Serialize)]
pub struct EarlierHistory {
    /// Inclusive upper bound of the remaining older history, or zero.
    pub earlier_through: i64,
    /// Last event included, even if it has no visible representation.
    pub through: i64,
    /// Transcript, task and lifecycle events in chronological order.
    pub events: Vec<Event>,
    /// Settled sub-agent results, kept separate for clients with older event enums.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_agent_results: Vec<Event>,
    /// Public model updates. These do not close a turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub updates: Vec<ModelUpdate>,
    /// Reply sequence and the delivery boundary of its model request.
    pub replies: Vec<(i64, i64)>,
    /// Tool and memory observations in the window.
    pub records: Vec<ActivityRecord>,
    /// Durable tool dispatches in the window.
    pub tool_calls: Vec<ToolCallActivity>,
}

/// A display-only update associated with a saved model output.
#[derive(Debug, Deserialize, Serialize)]
pub struct ModelUpdate {
    /// Original output sequence, also used to deduplicate replay.
    pub sequence: i64,
    /// Public assistant text accompanying work.
    pub commentary: String,
    /// Provider-designated public summary, if supplied.
    pub summary: String,
}

/// Progress reported by the work model for the current session goal.
#[derive(Debug, Deserialize, Serialize)]
pub struct WorkGoal {
    /// Short description of the overall goal.
    pub objective: String,
    /// First pending outcome, if present.
    pub next: Option<String>,
    /// Number of tasks in the current scope.
    pub total: usize,
    /// Number reported done.
    pub done: usize,
    /// Tasks with prior observations or invalid references to review.
    #[serde(default)]
    pub needs_review: usize,
    /// Number blocked on prerequisites.
    pub blocked: usize,
    /// Number waiting for decisions.
    pub decisions: usize,
    /// Number explicitly deferred.
    pub deferred: usize,
    /// True for a proposed plan before the user asks to start.
    pub proposed: bool,
}

/// An outstanding question belonging to the current request.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Question {
    /// Immutable event sequence used to reject stale replies.
    pub sequence: i64,
    /// Question for the operator.
    pub text: String,
    /// Suggested answers. Free text is always available.
    pub choices: Vec<String>,
    /// All remaining work depends on this decision.
    pub blocking: bool,
}

/// Current delegated work that warrants inspection. Never authorizes an edit.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ChildReview {
    /// Parent goal that started this child.
    pub parent_goal: i64,
    /// Parent attempt that admitted the assignment.
    pub parent_attempt: i64,
    /// Child goal for inspection.
    pub child_goal: i64,
    /// True while the child holds a worker lease.
    #[serde(default)]
    pub running: bool,
    /// Short assignment text without the private context.
    pub assignment: Option<String>,
    /// Reason a worker stopped without a pending continuation.
    pub suspension: Option<String>,
    /// Attempt with an undecided private patch, if present.
    pub proposal_attempt: Option<i64>,
}

/// The result of scanning a page, including events hidden from the client.
#[derive(Debug, Deserialize, Serialize)]
pub struct EventPage {
    /// Number of suspended child runs for the latest request.
    #[serde(default)]
    pub suspended_children: usize,
    /// Current request only. Older servers provide just the suspension count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_reviews: Vec<ChildReview>,
    /// Decision awaiting an answer, including after reconnect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<Question>,
    /// Current sub-agent policy when supported by the server.
    #[serde(default)]
    pub delegation: Option<DelegationMode>,
    /// Session preference for independent task verification.
    #[serde(default)]
    pub verification: Option<bool>,
    /// Current roadmap on the last page, when tracking multi-task work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_goal: Option<WorkGoal>,
    /// Updated sandbox status, including a check that completed during this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxInfo>,
    /// Access awaiting an operator decision in this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<AccessRequest>,
    /// Effective access mode reported by the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<WorkspaceMode>,
    /// Command permissions are independent of the workspace mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_profile: Option<PermissionProfile>,
    /// Advisory findings waiting for a turn.
    #[serde(default)]
    pub pending_findings: u32,
    /// Most recent pending improvement suggestion in the current workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub improvement_suggestion: Option<i64>,
    /// Optional activity projection for clients that show detailed progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<ActivityPage>,
    /// Explicit session title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Short display label derived from delivered prompts when no title has been saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_title: Option<String>,
    /// Turn and queue information for conversation rendering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Conversation>,
    /// Current model identifier for the session, when supplied by the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Selected connection label, when supplied by the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,
    /// Total context tokens for the selected work model, including its reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<u32>,
    /// Cursor to use on the next request.
    pub through: i64,
    /// Whether the client should request the next page immediately.
    pub more: bool,
    /// Whether the owner requested a pause for this session.
    pub paused: bool,
    /// Displayable events in durable order.
    pub events: Vec<Event>,
    /// Settled sub-agent results in the same sequence range.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_agent_results: Vec<Event>,
    /// Public model updates. These do not close a turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub updates: Vec<ModelUpdate>,
    /// Task updates in the same sequence range.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub task_events: Vec<Event>,
    /// Current draft reply when the latest model call is still in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    /// Recent command requests for this session, including pending approvals.
    pub commands: Vec<CommandSummary>,
    /// Recent edit requests for this session, including all pending edits.
    pub edits: Vec<EditSummary>,
}

/// One editable prompt in the session queue.
#[derive(Debug, Deserialize, Serialize)]
pub struct QueuedPrompt {
    /// Stable position in the durable inbox.
    pub ordinal: i64,
    /// Version of the prompt currently in the queue.
    pub revision: i64,
    /// Full current prompt text.
    pub text: String,
    /// Whether this prompt waits for current work to finish.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
}

/// A change that the session owner can make before delivery.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueChange {
    /// Replace the prompt at its current position.
    Edit {
        /// Updated prompt text.
        text: String,
    },
    /// Remove the prompt from delivery.
    Withdraw,
}

/// Usage reported for saved conversation, compaction and routing responses.
#[derive(Debug, Deserialize, Serialize)]
pub struct UsageReport {
    /// Number of saved responses.
    pub responses: u64,
    /// Sum of measured input tokens.
    pub input_tokens: u64,
    /// Number of responses with input token measurements.
    pub input_measurements: u64,
    /// Sum of measured output tokens.
    pub output_tokens: u64,
    /// Number of responses with output token measurements.
    pub output_measurements: u64,
    /// Sum of saved cache-read tokens.
    #[serde(default)]
    pub cached_input_tokens: u64,
    /// Number of valid saved cache-read counts.
    #[serde(default)]
    pub cached_input_measurements: u64,
    /// Sum of provider-reported cache-write tokens.
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// Number of valid saved cache-write counts.
    #[serde(default)]
    pub cache_write_measurements: u64,
}

/// Context recorded for the latest model request.
#[derive(Debug, Deserialize, Serialize)]
pub struct ContextReport {
    /// Sequence of the saved model request.
    pub request: i64,
    /// Requested model ID.
    pub model: String,
    /// Number of retrieved memory items.
    pub memory: usize,
    /// Maximum output tokens requested from the provider.
    pub output_limit: u32,
    /// Measured input tokens, if returned by the provider.
    pub input_tokens: Option<u32>,
    /// Saved cache reads of this response, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u32>,
    /// Saved cache writes of this response, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u32>,
    /// Elapsed duration of the completed provider attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_duration_ms: Option<u32>,
    /// Committed event records supplied in the request.
    pub records: Vec<ContextRecord>,
}

/// An event included in the saved model context.
#[derive(Debug, Deserialize, Serialize)]
pub struct ContextRecord {
    /// Event sequence within the conversation.
    pub sequence: i64,
    /// Type of event.
    pub kind: String,
    /// Whether the context included only a prefix of the event payload.
    pub truncated: bool,
}

/// Activity reported with a page of conversation events.
#[derive(Debug, Deserialize, Serialize)]
pub struct ActivityPage {
    /// Current observable work, if any.
    pub work: Option<WorkStep>,
    /// Task work performed by the host between model calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_stage: Option<TaskStage>,
    /// A provider is compressing older conversation records.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub summarizing: bool,
    /// When the active turn began model work, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_started_at_ms: Option<i64>,
    /// Completed activity in the page's sequence range.
    pub records: Vec<ActivityRecord>,
    /// Tool dispatches recorded in the page's sequence range.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCallActivity>,
}

/// A task step that the host can report while external work is in progress.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStage {
    /// The host is qualifying the proposed checks.
    Reviewing,
    /// The host is collecting observations or checking them against the contract.
    Verifying,
}

/// One durable tool dispatch shown in the transcript.
#[derive(Debug, Deserialize, Serialize)]
pub struct ToolCallActivity {
    /// Sequence of the recorded dispatch.
    pub sequence: i64,
    /// Delivery boundary of the dispatch, or its sequence for a standalone action.
    pub turn: i64,
    /// Action ID used to match the recorded result.
    pub id: String,
    /// Registered tool name.
    pub name: String,
    /// Short description of the call and its target, when available.
    pub label: Option<String>,
}

/// Observable work by an active session.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum WorkStep {
    /// The worker is preparing or handling a turn.
    Preparing,
    /// A model call has yet to produce any reply text.
    WaitingForModel,
    /// Reply text has started streaming.
    WritingReply,
    /// A tool has been dispatched.
    Tool {
        /// Tool's registered name.
        name: String,
        /// Recorded dispatch ID, used to find its display label.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
}

/// One activity bound to a conversation turn.
#[derive(Debug, Deserialize, Serialize)]
pub struct ActivityRecord {
    /// Event sequence.
    pub sequence: i64,
    /// Delivery boundary of the turn, or a standalone event sequence.
    pub turn: i64,
    /// Activity type and display metadata.
    #[serde(flatten)]
    pub item: ActivityItem,
}

/// Activity categories the client can show separately.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActivityItem {
    /// A tool call reported an outcome.
    Tool {
        /// Tool's registered name.
        name: String,
        /// Durable execution outcome.
        outcome: ToolOutcome,
        /// Action ID of the corresponding dispatch, when available.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        /// Workspace edit whose review state can change after the tool returns.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edit_id: Option<i64>,
        /// Short description of the recorded result, when available.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    /// An automatic memory save committed.
    MemorySaved,
    /// A model request includes retrieved memory.
    MemoryContext {
        /// Number of memory items in the saved request.
        count: usize,
    },
}

/// Turn metadata for an event page.
#[derive(Debug, Deserialize, Serialize)]
pub struct Conversation {
    /// Last delivery included in a saved model request.
    pub source_through: i64,
    /// Reply sequence and its request's delivery boundary.
    pub replies: Vec<(i64, i64)>,
    /// Number of messages awaiting a model request.
    pub waiting: usize,
    /// Bounded previews of queued prompts.
    pub previews: Vec<String>,
}

impl Conversation {
    /// Locates a reply beside the prompt delivered to its model request.
    #[must_use]
    pub fn anchor(replies: &[(i64, i64)], sequence: i64) -> i64 {
        replies
            .iter()
            .find_map(|&(output, source)| (output == sequence && source > 0).then_some(source))
            .unwrap_or(sequence)
    }
}

/// An event projected from the harness session history.
#[derive(Debug, Deserialize, Serialize)]
pub struct Event {
    /// Original sequence in the session.
    pub sequence: i64,
    /// When the message arrived or the event was recorded, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    /// Measurements for a completed model reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<Generation>,
    /// Wall time from the first model input to the reply or pause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_elapsed_ms: Option<u64>,
    /// Bounded diff for an applied workspace edit, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_diff: Option<String>,
    /// ID of the applied edit that owns the preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_diff_id: Option<i64>,
    /// Transcript detail for a command submitted by the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator_command: Option<OperatorCommandDisplay>,
    /// The UI-relevant part of this event.
    #[serde(flatten)]
    pub item: EventItem,
}

/// Provider measurements for one completed reply.
#[derive(Debug, Deserialize, Serialize)]
pub struct OperatorCommandDisplay {
    /// Quoted executable and arguments, without the composer prefix.
    pub command: String,
    /// Captured terminal output or the executor's status when there is no output.
    pub output: String,
}

/// Provider measurements for one completed reply.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct Generation {
    /// Number of output tokens the provider reported.
    pub output_tokens: u32,
    /// Elapsed time of the successful provider call, when measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
}

/// Types of events shown in Rexy.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventItem {
    /// Progress or a saved verdict for an autonomous task.
    Task {
        /// Task state and the scope of any recorded result.
        update: Box<TaskUpdate>,
    },
    /// An imported user message.
    User {
        /// Stable admission ID.
        message_id: String,
        /// Message text.
        text: String,
    },
    /// Advisory context delivered to a session.
    RelatedFinding {
        /// Saved excerpt and provenance.
        finding: Box<HistoryFinding>,
    },
    /// A result imported into the owning parent session.
    SubAgentResult {
        /// Originating sub-agent goal.
        sub_agent_goal_id: i64,
        /// Originating sub-agent attempt.
        sub_agent_attempt: i64,
        /// Parent goal that admitted the sub-agent.
        parent_goal_id: i64,
        /// Parent attempt that admitted the sub-agent.
        parent_attempt: i64,
        /// Recorded settlement status.
        status: String,
        /// Bounded advisory reply preview, when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview: Option<String>,
    },
    /// A committed assistant reply.
    Assistant {
        /// Reply text.
        text: String,
    },
    /// A workspace tool recorded an outcome.
    Tool {
        /// Registered tool name.
        name: String,
        /// Recorded result state.
        outcome: ToolOutcome,
    },
    /// The worker claimed the session.
    Started,
    /// The worker finished the run.
    Ended,
    /// The worker recorded a suspension.
    Suspended {
        /// Credential-free reason code.
        reason: String,
        /// Bounded provider explanation, such as the HTTP status and error message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

/// Outcome of a durable tool dispatch.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    /// The tool returned a result.
    Succeeded,
    /// The tool could not complete the action.
    Failed,
    /// The server could not determine the action's effect.
    Unknown,
}

/// Reads one newline-terminated frame without allocating past the frame limit.
///
/// # Errors
///
/// Returns an error on I/O failure or a partial or oversized frame. The caller
/// closes the stream on an error so a partial frame cannot become a request.
pub fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_FRAME_BYTES + 1) as u64)
        .read_until(b'\n', &mut bytes)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() > MAX_FRAME_BYTES || bytes.pop() != Some(b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid frame length",
        ));
    }
    Ok(Some(bytes))
}

/// Writes and flushes one complete frame.
///
/// # Errors
///
/// Returns an error if serialization fails, the frame is too large, or
/// the transport rejects the write.
pub fn write_frame(writer: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut frame = serde_json::to_vec(message)?;
    if frame.len() >= MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    frame.push(b'\n');
    writer.write_all(&frame)?;
    writer.flush()
}

/// An operator can select only recorded content. No replacement bytes cross this boundary.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum UndoTarget {
    /// Reverse one complete applied edit.
    Edit {
        /// Recorded edit ID.
        id: i64,
        /// Immutable edit digest.
        digest: String,
    },
    /// Reverse all applied edits attributed to one desktop message.
    Request {
        /// Sequence of the owner message in this session.
        source: i64,
        /// Immutable ledger IDs shown in chat, newest first.
        ids: Vec<i64>,
    },
    /// Revert a file or a single block in the conversation comparison.
    File {
        /// Project-relative file from edit.changes.
        path: String,
        /// Digest of the recorded images and displayed blocks.
        digest: String,
        /// Zero-based block index. Omit for the entire file.
        section: Option<usize>,
    },
}
