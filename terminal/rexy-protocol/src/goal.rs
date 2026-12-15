use serde::{Deserialize, Serialize};

/// File check input. The text is compared byte for byte.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FileExpectation {
    /// Workspace-relative path.
    pub path: String,
    /// Expected UTF-8 contents, including any trailing newline.
    pub expected: String,
}

/// File verification requests scoped to one conversation.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum GoalCall {
    /// Report whether this server can accept file checks.
    Capabilities,
    /// Submit a durable file check.
    Check {
        /// Stable client-generated key for a retry.
        key: String,
        /// File and expected text.
        file: FileExpectation,
    },
    /// List recent file checks in the conversation.
    List,
    /// Get a file check's status and certificate summary.
    Status {
        /// Goal identifier.
        id: i64,
    },
}

/// Status and certificate summary for one file check.
#[derive(Debug, Deserialize, Serialize)]
pub struct FileGoal {
    /// Goal identifier.
    pub id: i64,
    /// Workspace-relative target.
    pub path: String,
    /// Durable goal status.
    pub status: String,
    /// Approved contract revision name.
    pub revision: Option<String>,
    /// Exact contract digest.
    pub contract_digest: String,
    /// Exact verifier digest when known.
    pub verifier_digest: Option<String>,
    /// Digest of the observed result used for the certificate.
    pub observation_digest: Option<String>,
    /// Final checker verdict, when saved.
    pub verdict: Option<String>,
    /// Reason that requires operator review.
    pub diagnostic: Option<String>,
}

/// Reply to a file verification request.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GoalReply {
    /// Capability information.
    Capabilities {
        /// Reason file checks cannot be submitted.
        unavailable: Option<String>,
    },
    /// Recent checks, newest first.
    List {
        /// File checks for the conversation.
        goals: Vec<FileGoal>,
    },
    /// One check.
    Status {
        /// Current status.
        goal: FileGoal,
    },
}

/// An autonomous task update read from the saved session history.
#[derive(Debug, Deserialize, Serialize)]
pub struct TaskUpdate {
    /// Task identifier once the rules have been accepted.
    pub goal_id: Option<i64>,
    /// User message sequence that authorized the task.
    pub source_sequence: i64,
    /// Attempt associated with a verifier result.
    pub attempt: Option<i64>,
    /// Current task stage or recorded verdict.
    pub state: TaskState,
    /// Conditions in the pinned rule set.
    pub conditions: Vec<TaskCondition>,
    /// Checked source revision, when the observation was available.
    pub source_revision: Option<String>,
    /// Exact identity of the saved observation.
    pub observation_digest: Option<String>,
    /// Exact contract revision identity.
    pub contract_digest: Option<String>,
    /// Reason the result needs attention.
    pub diagnostic: Option<String>,
    /// Bounded explanation for a rejected task plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_detail: Option<String>,
    /// Reviewed requirement families and the positions of their accepted checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coverage: Vec<TaskRequirement>,
}

/// Public description of a requirement family in the accepted rule set.
#[derive(Debug, Deserialize, Serialize)]
pub struct TaskRequirement {
    /// Stable requirement identity when supplied by the work model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement_id: Option<String>,
    /// Requirement description.
    pub requirement: String,
    /// Saved source reference sequence.
    pub reference_sequence: i64,
    /// Section or source description.
    pub reference: String,
    /// Zero-based rule positions.
    pub rule_indices: Vec<usize>,
}

/// User-visible task stages.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// Rules accepted and work can proceed.
    Working,
    /// The verifier received an observation.
    Checking,
    /// The harness will revise a rejected proposal or repair a failed attempt.
    Repairing,
    /// The verifier recorded a pass.
    Verified,
    /// The proposal retry ended without admission, or the verifier recorded a failure.
    Failed,
    /// The current conditions or observations need review.
    NeedsReview,
    /// Rexy could not qualify checks, so the request proceeded without verification.
    Unverified,
}

/// One declared task condition and its saved result.
#[derive(Debug, Deserialize, Serialize)]
pub struct TaskCondition {
    /// Description of the condition.
    pub condition: String,
    /// Sequence of the source in the session.
    pub source_sequence: i64,
    /// Exact expected value or its digest.
    pub expected: String,
    /// Observed value or its digest.
    pub observed: Option<String>,
    /// Whether the observed value matched.
    pub matched: Option<bool>,
}
