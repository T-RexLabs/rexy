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

/// Operator actions for staging and evaluating workspace guidance.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ImprovementCall {
    /// Read the active revision and recent trial results.
    List,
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
