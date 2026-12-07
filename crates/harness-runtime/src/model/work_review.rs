//! Advisory completion review. It cannot establish a formal verifier verdict.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// An advisory record of the planned acceptance outcomes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkReview {
    /// Legacy structural observations retained for saved-review compatibility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub structure: Vec<String>,
    /// Legacy source-read references, never prerequisites for coverage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_reads: Vec<i64>,
    /// Legacy readability observations, never prerequisites for coverage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<Box<SourceQuality>>,
    /// One entry per planned acceptance outcome, by zero-based position.
    pub coverage: Vec<ReviewCheck>,
}

/// Language-neutral dimensions of the advisory source review.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceQuality {
    /// Layout, control flow and intent groups.
    pub layout: String,
    /// Coherent responsibilities and named test scenarios.
    pub responsibilities: String,
    /// Names and intermediate values.
    pub naming: String,
    /// Avoidable complexity.
    pub complexity: String,
    /// Error handling.
    pub error_handling: String,
    /// Resource ownership and lifetimes.
    pub resource_lifetime: String,
    /// Project conventions and checks.
    pub project_conventions: String,
}

impl SourceQuality {
    fn bound(&mut self) {
        for note in [
            &mut self.layout,
            &mut self.responsibilities,
            &mut self.naming,
            &mut self.complexity,
            &mut self.error_handling,
            &mut self.resource_lifetime,
            &mut self.project_conventions,
        ] {
            *note = note.chars().take(400).collect();
        }
    }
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
        if let Some(quality) = &mut self.quality {
            quality.bound();
        }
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
            && self.coverage.len() == count
            && self.coverage.iter().all(|item| {
                item.requirement < count
                    && positions.insert(item.requirement)
                    && !item.note.trim().is_empty()
                    && (!item.checked || !item.evidence.is_empty())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::WorkReview;

    #[test]
    fn coverage_reuses_saved_observations_without_source_review() -> Result<(), serde_json::Error> {
        let review: WorkReview = serde_json::from_value(serde_json::json!({
            "coverage": [{"requirement": 0, "checked": true, "evidence": [3], "note": "Observed behavior"}]
        }))?;
        assert!(review.covers(1));
        assert!(!review.covers(2));
        Ok(())
    }

    #[test]
    fn prior_source_review_records_remain_readable() -> Result<(), serde_json::Error> {
        let review: WorkReview = serde_json::from_value(serde_json::json!({
            "structure": ["A responsibility decision"],
            "source_reads": [4],
            "quality": {"layout":"Observed layout","responsibilities":"Named cases","naming":"Names identify purpose",
                "complexity":"No unnecessary abstraction","error_handling":"Adjacent to decisions",
                "resource_lifetime":"No owned resources","project_conventions":"Project checks run"},
            "coverage": [{"requirement": 0, "checked": true, "evidence": [3], "note": "Observed behavior"}]
        }))?;
        assert!(review.covers(1));
        assert_eq!(review.source_reads, [4]);
        assert!(review.quality.is_some());
        Ok(())
    }
}
