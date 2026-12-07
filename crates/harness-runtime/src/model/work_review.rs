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
    /// Explicit readability observations; older advisory reviews may omit them.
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

    fn complete(&self) -> bool {
        [
            &self.layout,
            &self.responsibilities,
            &self.naming,
            &self.complexity,
            &self.error_handling,
            &self.resource_lifetime,
            &self.project_conventions,
        ]
        .iter()
        .all(|note| !note.trim().is_empty())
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
            && self.structure.iter().any(|note| !note.trim().is_empty())
            && !self.source_reads.is_empty()
            && self.quality.as_deref().is_some_and(SourceQuality::complete)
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
    use super::{SourceQuality, WorkReview};

    #[test]
    fn source_review_requires_all_readability_observations() -> Result<(), serde_json::Error> {
        let mut review: WorkReview = serde_json::from_value(serde_json::json!({
            "structure": ["A responsibility decision"],
            "source_reads": [4],
            "coverage": [{"requirement": 0, "checked": true, "evidence": [3], "note": "Observed behavior"}]
        }))?;
        assert!(!review.covers(1));
        review.quality = Some(Box::new(SourceQuality {
            layout: String::new(),
            responsibilities: "Named test cases".into(),
            naming: "Names identify purpose".into(),
            complexity: "No unnecessary abstraction".into(),
            error_handling: "Adjacent to decisions".into(),
            resource_lifetime: "No owned resources".into(),
            project_conventions: "Project checks run".into(),
        }));
        assert!(!review.covers(1));
        if let Some(quality) = &mut review.quality {
            quality.layout = "Conventional multiline dispatch".into();
        }
        assert!(review.covers(1));
        Ok(())
    }
}
