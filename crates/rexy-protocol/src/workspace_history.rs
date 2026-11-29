use serde::{Deserialize, Serialize};

/// Filters for workspace history.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryQuery {
    /// Literal terms to search for.
    pub query: String,
    /// Repository identity or workspace-relative repository root.
    #[serde(default)]
    pub repository: Option<String>,
    /// Exact session identifier.
    #[serde(default)]
    pub session: Option<String>,
    /// Record type such as command or message.
    #[serde(default)]
    pub kind: Option<String>,
}

/// Stable reference to a committed source record.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HistorySource {
    /// Workspace identity in the local catalog.
    pub workspace: String,
    /// Owning session.
    pub session: String,
    /// Event sequence or command ID.
    pub record: i64,
    /// Selects the record store.
    pub kind: HistoryRecord,
}

/// Store that owns a stable history reference.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryRecord {
    /// Committed session event.
    Event,
    /// Terminal command record.
    Command,
    /// Terminal edit record.
    Edit,
}

/// A searchable observation.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoryFinding {
    /// Record the excerpt came from.
    pub source: HistorySource,
    /// User-facing path relative to the searching workspace.
    pub workspace_path: String,
    /// Type of observation.
    pub kind: String,
    /// Recorded completion time.
    pub at_ms: i64,
    /// Short text from the recorded observation.
    pub excerpt: String,
    /// Reason the record matched.
    pub reason: String,
    /// Git metadata if recorded at the source.
    pub git: Option<serde_json::Value>,
    /// Identity of the command's staged content, when available.
    pub snapshot: Option<String>,
    /// Internal command identity for comparing recorded failures.
    #[serde(skip)]
    pub command: Option<serde_json::Value>,
}

/// Bounded search results.
#[derive(Debug, Deserialize, Serialize)]
pub struct HistoryResults {
    /// Matching source records.
    pub findings: Vec<HistoryFinding>,
    /// Some sources or records could not be searched.
    pub partial: bool,
}
