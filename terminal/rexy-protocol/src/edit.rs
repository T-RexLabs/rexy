use serde::{Deserialize, Serialize};

/// State of a reviewed workspace edit.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EditState {
    /// Waiting for the operator to review.
    Pending,
    /// An approved edit is being applied.
    Applying,
    /// The edit is present in the workspace.
    Applied,
    /// The operator rejected the edit.
    Rejected,
    /// The file's starting content changed.
    Stale,
    /// The workspace or recovery journal needs inspection.
    Interrupted,
}

impl EditState {
    /// User-facing state label.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Needs approval",
            Self::Applying => "Applying",
            Self::Applied => "Applied",
            Self::Rejected => "Rejected",
            Self::Stale => "File changed",
            Self::Interrupted => "Check workspace",
        }
    }
}

/// Durable identity and status of a proposed edit.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct EditSummary {
    /// Edit ID within the workspace ledger.
    pub id: i64,
    /// Workspace-relative file path.
    pub path: String,
    /// Digest that binds the review to the exact change.
    pub digest: String,
    /// Current disposition.
    pub state: EditState,
    /// Additional status or recovery information.
    pub detail: Option<String>,
    /// Original edit reversed by this operator action, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_of: Option<i64>,
    /// All original edits reversed together by a request-level undo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undo_edits: Vec<i64>,
}

/// A bounded page of edits with recorded attribution to a task.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TaskEdits {
    /// Matching edits, newest first. Unassociated edits are not included.
    pub edits: Vec<EditSummary>,
    /// Exclusive edit ID to request the next page, if any.
    pub before: Option<i64>,
}
