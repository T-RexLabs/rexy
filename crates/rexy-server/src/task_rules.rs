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
    /// Reviewed requirement-to-rule mapping, present for broad tasks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coverage: Vec<harness_runtime::model::task_profile::CoverageItem>,
}

/// One required condition with a durable reference to its source.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Short statement of the intended result.
    pub condition: String,
    /// Saved user message or workspace read.
    pub source_sequence: i64,
    /// Executable condition over a collected result.
    pub predicate: Predicate,
    /// How the rule must evaluate on the workspace before the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<Baseline>,
}

/// The result a rule must give on the unchanged workspace.
///
/// A rule for new behavior that already passes cannot show the change, and an
/// existing check that already fails cannot guard it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Baseline {
    /// The requested change is still missing, so the rule fails now.
    Fails,
    /// Existing behavior that must keep passing, such as the current test suite.
    Passes,
}

/// Collection target and expected result for one condition.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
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
        /// Expected standard error, compared only when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stderr: Option<String>,
        /// Text sent to the program's standard input.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin: Option<String>,
    },
    /// Require each exact fragment to occur in a workspace text file of any supported size.
    FileContains {
        /// Workspace-relative path.
        path: String,
        /// Exact text fragments, each of which must occur in the file.
        fragments: Vec<String>,
    },
    /// Observe only the exit status of a public CLI in a private workspace copy.
    ///
    /// Use this for test suites and other checks whose output is not stable.
    CliStatus {
        /// Program and arguments.
        argv: Vec<String>,
        /// Project-relative working directory.
        directory: String,
        /// Optional build command. Put build products in private scratch.
        #[serde(default, alias = "build_argv")]
        build: Vec<String>,
        /// Expected exit code.
        exit_code: i32,
        /// Text sent to the program's standard input.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin: Option<String>,
    },
    /// Require a CLI's standard output to match each pattern.
    ///
    /// Use this when the request states a property of the output, such as a
    /// line break between blocks, rather than its exact text.
    CliMatches {
        /// Program and arguments.
        argv: Vec<String>,
        /// Project-relative working directory.
        directory: String,
        /// Optional build command. Put build products in private scratch.
        #[serde(default, alias = "build_argv")]
        build: Vec<String>,
        /// Expected exit code.
        exit_code: i32,
        /// Regular expressions, each of which must match somewhere in stdout.
        stdout_patterns: Vec<String>,
        /// Text sent to the program's standard input.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin: Option<String>,
    },
}

/// Largest compiled form of one output pattern. The engine runs in linear
/// time, so this bounds memory, not matching time.
const PATTERN_SIZE_LIMIT: usize = 256 * 1024;

/// Compiles an output pattern, or returns `None` when it is invalid or too large.
#[must_use]
pub fn output_pattern(pattern: &str) -> Option<regex::Regex> {
    compile_output_pattern(pattern).ok()
}

/// Compiles the pattern under the same bounds as verification, retaining the parser diagnostic.
///
/// # Errors
/// Returns the regex error for an unsupported or oversized pattern.
pub fn compile_output_pattern(pattern: &str) -> Result<regex::Regex, regex::Error> {
    regex::RegexBuilder::new(pattern)
        .size_limit(PATTERN_SIZE_LIMIT)
        .dfa_size_limit(PATTERN_SIZE_LIMIT)
        .build()
}

/// Reports the exit code and which patterns match `stdout`, in order.
/// A pattern that does not compile counts as unmatched.
#[must_use]
pub fn patterns_matched(exit_code: i32, stdout: &str, patterns: &[String]) -> Value {
    Value::Matches {
        exit_code,
        matched: patterns
            .iter()
            .map(|pattern| output_pattern(pattern).is_some_and(|regex| regex.is_match(stdout)))
            .collect(),
    }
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
        /// Standard error, present only for a rule that compares it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stderr: Option<String>,
    },
    /// Whether each required fragment occurs in a file, in rule order.
    Fragments {
        /// One entry per fragment.
        found: Vec<bool>,
    },
    /// Exit status of a process that exited normally. Output is not compared.
    Status {
        /// Exit code.
        exit_code: i32,
    },
    /// Exit status and which output patterns matched, in rule order.
    Matches {
        /// Exit code.
        exit_code: i32,
        /// One entry per pattern.
        matched: Vec<bool>,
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
                exit_code,
                stdout,
                stderr,
                ..
            } => Value::Process {
                exit_code: *exit_code,
                stdout: stdout.clone(),
                stderr: stderr.clone(),
            },
            Self::FileContains { fragments, .. } => Value::Fragments {
                found: vec![true; fragments.len()],
            },
            Self::CliStatus { exit_code, .. } => Value::Status {
                exit_code: *exit_code,
            },
            Self::CliMatches {
                exit_code,
                stdout_patterns,
                ..
            } => Value::Matches {
                exit_code: *exit_code,
                matched: vec![true; stdout_patterns.len()],
            },
        }
    }

    /// Returns true when the collector must run a sandboxed probe for this rule.
    #[must_use]
    pub fn needs_probe(&self) -> bool {
        matches!(
            self,
            Self::Cli { .. } | Self::CliStatus { .. } | Self::CliMatches { .. }
        )
    }

    /// Returns the workspace file this rule reads, if it reads one directly.
    #[must_use]
    pub fn file_path(&self) -> Option<&str> {
        match self {
            Self::FileText { path, .. } | Self::FileContains { path, .. } => Some(path),
            Self::Cli { .. } | Self::CliStatus { .. } | Self::CliMatches { .. } => None,
        }
    }
}

/// Reports which fragments occur in `text`, in order.
#[must_use]
pub fn fragments_found(text: &str, fragments: &[String]) -> Value {
    Value::Fragments {
        found: fragments
            .iter()
            .map(|fragment| text.contains(fragment.as_str()))
            .collect(),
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
                    | (Value::Fragments { .. }, Value::Fragments { .. })
                    | (
                        Value::Process { .. },
                        Value::Process { .. } | Value::BuildFailed { .. }
                    )
                    | (
                        Value::Status { .. },
                        Value::Status { .. } | Value::BuildFailed { .. }
                    )
                    | (
                        Value::Matches { .. },
                        Value::Matches { .. } | Value::BuildFailed { .. }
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
