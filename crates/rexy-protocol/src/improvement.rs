use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Immutable workspace guidance selected for a session or a trial.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Guidance {
    /// Instructions supplied to the model.
    pub instructions: String,
    /// Skill Markdown indexed by workspace skill name.
    pub skills: BTreeMap<String, String>,
}

/// A workspace guidance change suggested by observed command outcomes.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ImprovementSuggestion {
    /// Durable number of the suggestion and newest command in its evidence.
    pub id: i64,
    /// Executable and arguments as approved for execution.
    pub argv: Vec<String>,
    /// Working directory shared by the observed executions.
    pub directory: String,
    /// Approved command IDs in order of completion.
    pub commands: [i64; 3],
}

/// Operator actions for staging and evaluating workspace guidance.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ImprovementCall {
    /// Read the active revision and recent trial results.
    List,
    /// Read a detected issue and any linked draft and trial.
    ReviewSuggestion {
        /// Suggestion number.
        id: i64,
    },
    /// Dismiss this issue for the workspace.
    DismissSuggestion {
        /// Suggestion number.
        id: i64,
    },
    /// Request a guidance draft for a detected issue.
    DraftSuggestion {
        /// Suggestion number.
        id: i64,
    },
    /// Ask the current provider for an isolated guidance draft.
    Draft {
        /// Problem the draft should address.
        description: String,
    },
    /// Inspect the generated diff for a draft.
    DraftStatus {
        /// Draft number.
        id: i64,
    },
    /// Seal the exact draft the operator reviewed.
    SealDraft {
        /// Draft number.
        id: i64,
        /// Confirmed digest of the generated guidance.
        revision: String,
    },
    /// Seal a reviewed revision in the workspace.
    Stage {
        /// Basis of the proposed revision.
        base: String,
        /// Description of the improvement being tested.
        description: String,
        /// Proposed instruction and skill texts.
        guidance: Guidance,
    },
    /// Read the selected revision's guidance and changes.
    Inspect {
        /// Revision to inspect.
        revision: String,
    },
    /// View the selected provider, fixtures and budget.
    Preview {
        /// Candidate revision.
        revision: String,
    },
    /// Start a matched comparison after preview.
    Run {
        /// Candidate revision.
        revision: String,
        /// Exact configuration digest returned by preview.
        plan: String,
    },
    /// Read a specific saved comparison.
    ReviewTrial {
        /// Trial identifier.
        id: i64,
    },
    /// Stop a comparison and disqualify its partial results.
    Cancel {
        /// Trial identifier.
        id: i64,
    },
    /// Promote the passing candidate from a completed comparison.
    Promote {
        /// Trial identifier.
        id: i64,
        /// Exact candidate revision confirmed by the operator.
        revision: String,
    },
    /// Restore the previous active revision.
    Rollback {
        /// Exact active revision confirmed by the operator.
        active: String,
        /// Revision generation confirmed by the operator.
        epoch: i64,
    },
}
