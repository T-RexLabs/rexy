//! Built-in instruction profiles for ordinary workspace tasks.

use serde::{Deserialize, Serialize};

/// The kind of work requested, independent of execution permissions.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskProfile {
    /// Research and explain a question.
    Research,
    /// Correct a reported defect.
    BugFix,
    /// Extend an existing application.
    Feature,
    /// Build a new application.
    NewApplication,
    /// Implement a supplied or referenced interoperability specification.
    StandardsImplementation,
    /// Improve structure while preserving behavior.
    Refactoring,
    /// Inspect existing work and report findings.
    Review,
}

impl TaskProfile {
    /// Broad implementation profiles require explicit requirement-to-rule coverage.
    #[must_use]
    pub const fn requires_coverage(self) -> bool {
        matches!(self, Self::NewApplication | Self::StandardsImplementation)
    }

    /// The versioned instructions that accompany the selected profile.
    #[must_use]
    pub const fn instructions(self) -> &'static str {
        match self {
            Self::Research => "Resolve the complete question with primary sources or direct workspace observations. Check search coverage and conflicting results. Distinguish confirmed findings, inference and unknowns.",
            Self::BugFix => "Reproduce the reported behavior before changing it. Identify the cause and the expected behavior. Make the smallest coherent correction, run a regression check that fails on the original implementation, and run affected existing checks.",
            Self::Feature => "Identify the requested behavior, integration points and constraints. Track each material requirement, including applicable errors and existing behavior that must remain. Implement and validate each requirement with focused and integration checks.",
            Self::NewApplication => "Establish the intended functional scope, architecture and interfaces before implementation. Track all material capabilities and their acceptance checks, including normal and error behavior. Build and exercise the application end to end. Do not substitute a scaffold or a build for requested functioning behavior.",
            Self::StandardsImplementation => "Read the referenced standard and identify its applicable normative requirements, optional capabilities and explicit exclusions before implementation. Keep a requirement-to-check coverage matrix with source references. Exercise each material behavior family, interoperability and applicable error handling with independent local checks. A few successful examples, a build or a passing partial suite do not establish conformance. If a required area cannot be checked, report that gap and limit the completion claim; never silently omit it.",
            Self::Refactoring => "Identify each changed function's responsibility and separate independent operations. Establish a baseline and preserve observable behavior, public interfaces, error handling and existing safety controls. Review ownership and resource lifetimes where relevant; rerun affected behavioral and quality checks.",
            Self::Review => "Inspect the relevant implementation and its supporting tests or documentation. Report actionable findings in severity order with specific source locations and observed consequences. Distinguish confirmed defects from unverified gaps. Do not change the workspace unless separately requested.",
        }
    }
}

/// The current request's profile and exact guidance in the saved model input.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskProfileSelection {
    /// User message that the profile describes.
    pub source_sequence: i64,
    /// The selected task type.
    pub profile: TaskProfile,
    /// Revision of the instruction catalog.
    pub revision: String,
    /// Instructions supplied by the host, not by the model.
    pub instructions: String,
}

impl TaskProfileSelection {
    /// Creates a selection with the host's current instruction revision.
    #[must_use]
    pub fn new(source_sequence: i64, profile: TaskProfile) -> Self {
        Self {
            source_sequence,
            profile,
            revision: "1".into(),
            instructions: profile.instructions().into(),
        }
    }
}

/// One material requirement and the proposed rules that observe it.
/// References describe scope; they do not supply authority or prove correctness.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageItem {
    /// Stable identity within the request; older drafts may omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement_id: Option<String>,
    /// Editable short description of the requirement family.
    pub requirement: String,
    /// Saved user message or successful source-reading result.
    pub reference_sequence: i64,
    /// Human-readable section or source description.
    pub reference: String,
    /// Exact short excerpt from a workspace or public web source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    /// Zero-based positions in the rule array.
    pub rule_indices: Vec<usize>,
}
