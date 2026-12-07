//! Advisory completion review. It cannot establish a formal verifier verdict.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// A review of the code responsibilities and every planned acceptance outcome.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkReview {
    /// Named responsibility decisions and structural observations.
    pub structure: Vec<String>,
    /// Saved post-validation source reads, including their file revisions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_reads: Vec<i64>,
    /// One entry per planned acceptance outcome, by zero-based position.
    pub coverage: Vec<ReviewCheck>,
}

/// An advisory observation or an explicit unchecked requirement.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewCheck {
    /// Position in the current plan's acceptance outcomes.
    pub requirement: usize,
    /// Whether the outcome was checked (not necessarily passed).
    pub checked: bool,
    /// Saved observations, never authority or a formal verdict.
    pub evidence: Vec<i64>,
    /// Observed result or the reason the requirement remains unchecked.
    pub note: String,
}

impl WorkReview {
    /// Bound model-authored review notes before projecting them again.
    pub(super) fn bound(&mut self) {
        self.structure.truncate(12);
        self.source_reads.truncate(64);
        for text in &mut self.structure {
            *text = text.chars().take(400).collect();
        }
        self.coverage.truncate(8);
        for entry in &mut self.coverage {
            entry.evidence.truncate(8);
            entry.note = entry.note.chars().take(400).collect();
        }
    }

    /// Checks the shape of a complete coverage review, not its truth.
    #[must_use]
    pub fn covers(&self, count: usize) -> bool {
        let mut positions = HashSet::new();
        count > 0
            && self.structure.iter().any(|note| !note.trim().is_empty())
            && !self.source_reads.is_empty()
            && self.coverage.len() == count
            && self.coverage.iter().all(|item| {
                item.requirement < count
                    && positions.insert(item.requirement)
                    && !item.note.trim().is_empty()
                    && (!item.checked || !item.evidence.is_empty())
            })
    }
}
