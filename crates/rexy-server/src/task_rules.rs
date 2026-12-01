use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Approved task contract identifier.
pub const CONTRACT: &str = "workspace.task";
/// Collector identifier and observation schema.
pub const SCHEMA: &str = "workspace-task-v1";
/// Rule set check required by the contract.
pub const CHECK: &str = "all_conditions";

/// A task pinned to the user request that authorized it.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// User message sequence in the owning session.
    pub source_sequence: i64,
    /// Conditions accepted by the evaluator.
    pub rules: Vec<Rule>,
    /// Digest of the evaluator artifact selected by the approved contract.
    pub evaluator_digest: String,
    /// Recorded probe environment for new task contract revisions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_policy: Option<String>,
    /// Positions of evaluator-only rules kept out of model requests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub private_rules: Vec<usize>,
}

/// One required condition with a durable reference to its source.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Short statement of the intended result.
    pub condition: String,
    /// Saved user message or workspace read.
    pub source_sequence: i64,
    /// Executable condition over a collected result.
    pub predicate: Predicate,
}

/// Collection target and expected result for one condition.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Predicate {
    /// Compare exact UTF-8 bytes in a workspace file.
    FileText {
        /// Workspace-relative path.
        path: String,
        /// Expected text, including line endings.
        expected: String,
    },
    /// Observe a public CLI in a private workspace copy.
    Cli {
        /// Program and arguments.
        argv: Vec<String>,
        /// Project-relative working directory.
        directory: String,
        /// Optional build command. Put build products in private scratch.
        #[serde(default, alias = "build_argv")]
        build: Vec<String>,
        /// Expected exit code.
        exit_code: i32,
        /// Expected standard output.
        stdout: String,
    },
}

/// A measured result or an independent control sample.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Value {
    /// SHA-256 of exact file bytes.
    File {
        /// Lowercase hexadecimal digest.
        digest: String,
    },
    /// Exit status and standard output of a process that exited normally.
    Process {
        /// Exit code.
        exit_code: i32,
        /// Standard output.
        stdout: String,
    },
    /// The approved build command failed before the probe could run.
    BuildFailed {
        /// Bounded build diagnostic.
        diagnostic: String,
    },
}

impl Predicate {
    /// Returns the expected value as expressed in the observation protocol.
    #[must_use]
    pub fn expected(&self) -> Value {
        match self {
            Self::FileText { expected, .. } => Value::File {
                digest: format!("{:x}", Sha256::digest(expected.as_bytes())),
            },
            Self::Cli {
                exit_code, stdout, ..
            } => Value::Process {
                exit_code: *exit_code,
                stdout: stdout.clone(),
            },
        }
    }
}

/// Saved input to the approved checker.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Measurements {
    /// Expected values in accepted rule order.
    pub expected: Vec<Value>,
    /// Measured values in the same order.
    pub observed: Vec<Value>,
}

impl Measurements {
    /// Returns a result only for a complete, type-compatible observation.
    #[must_use]
    pub fn matches(&self) -> Option<bool> {
        if self.expected.is_empty() || self.expected.len() != self.observed.len() {
            return None;
        }
        let pairs = self.expected.iter().zip(&self.observed);
        if pairs.clone().any(|(expected, observed)| {
            !matches!(
                (expected, observed),
                (Value::File { .. }, Value::File { .. })
                    | (
                        Value::Process { .. },
                        Value::Process { .. } | Value::BuildFailed { .. }
                    )
            )
        }) {
            return None;
        }
        Some(
            pairs
                .into_iter()
                .all(|(expected, observed)| expected == observed),
        )
    }
}
