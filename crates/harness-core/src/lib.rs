//! Typed goal and attempt lifecycles. The store's verifier coordinator records
//! the approved verdict and associated evidence.

/// A stable identifier for a user's goal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GoalId(String);

impl GoalId {
    /// Creates a goal ID from a nonempty external identifier.
    ///
    /// # Errors
    ///
    /// Returns an error when the identifier is empty.
    pub fn new(value: impl Into<String>) -> Result<Self, GoalError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(GoalError::EmptyId);
        }
        Ok(Self(value))
    }

    /// Returns the external identifier.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Identifies the approved completion contract used for a goal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractVersion(String);

impl ContractVersion {
    /// Creates an identifier for an approved contract revision.
    ///
    /// # Errors
    ///
    /// Returns an error when the revision identifier is empty.
    pub fn new(value: impl Into<String>) -> Result<Self, GoalError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(GoalError::EmptyContractVersion);
        }
        Ok(Self(value))
    }

    /// Returns the revision identifier.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The lifecycle state recorded for a goal.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    /// A request awaits its first run.
    Queued,
    /// A worker is acting on the request.
    Running,
    /// The worker has submitted evidence for checking.
    AwaitingVerification,
    /// The verifier accepted the observed result.
    Completed,
    /// The verifier found that the required result was absent.
    Failed,
    /// The verifier needs a human decision or more evidence.
    NeedsReview,
    /// An authorized cancellation is waiting for outstanding actions.
    Cancelling,
    /// Cancellation is final and no outstanding actions remain.
    Cancelled,
}

impl GoalStatus {
    /// Indicates that an owner can authorize another attempt on this goal.
    #[must_use]
    pub fn can_retry(self) -> bool {
        matches!(self, Self::Failed | Self::NeedsReview)
    }
}

/// The lifecycle of one attempt, independent of later attempts on its goal.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptStatus {
    /// The attempt is waiting for a worker.
    Queued,
    /// Tool work is in progress.
    Running,
    /// Evidence is being checked.
    AwaitingVerification,
    /// The approved verifier accepted this attempt.
    Accepted,
    /// The approved verifier rejected this attempt.
    Rejected,
    /// This attempt ended with evidence or effects that need review.
    NeedsReview,
    /// Cancellation is waiting for outstanding actions.
    Cancelling,
    /// This attempt was cancelled.
    Cancelled,
}

impl From<GoalStatus> for AttemptStatus {
    fn from(status: GoalStatus) -> Self {
        match status {
            GoalStatus::Queued => Self::Queued,
            GoalStatus::Running => Self::Running,
            GoalStatus::AwaitingVerification => Self::AwaitingVerification,
            GoalStatus::Completed => Self::Accepted,
            GoalStatus::Failed => Self::Rejected,
            GoalStatus::NeedsReview => Self::NeedsReview,
            GoalStatus::Cancelling => Self::Cancelling,
            GoalStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// A verdict supplied by the approved verifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The observed result satisfies the approved contract.
    Pass,
    /// The observed result violates the approved contract.
    Fail,
    /// The evidence is missing or the contract needs human judgment.
    NeedsReview,
}

impl Verdict {
    /// Returns the goal state for a recorded verdict.
    #[must_use]
    pub fn goal_status(self) -> GoalStatus {
        match self {
            Self::Pass => GoalStatus::Completed,
            Self::Fail => GoalStatus::Failed,
            Self::NeedsReview => GoalStatus::NeedsReview,
        }
    }
}

/// A goal and the contract revision selected when it was created.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Goal {
    id: GoalId,
    contract_version: ContractVersion,
    status: GoalStatus,
}

impl Goal {
    /// Creates a queued goal with an approved contract revision.
    #[must_use]
    pub fn new(id: GoalId, contract_version: ContractVersion) -> Self {
        Self {
            id,
            contract_version,
            status: GoalStatus::Queued,
        }
    }

    /// Returns the goal ID.
    #[must_use]
    pub fn id(&self) -> &GoalId {
        &self.id
    }

    /// Returns the contract revision pinned to this goal.
    #[must_use]
    pub fn contract_version(&self) -> &ContractVersion {
        &self.contract_version
    }

    /// Returns the current state.
    #[must_use]
    pub fn status(&self) -> GoalStatus {
        self.status
    }

    /// Marks a queued goal as running.
    ///
    /// # Errors
    ///
    /// Returns an error if the goal is in a different state.
    pub fn start(&mut self) -> Result<(), GoalError> {
        self.transition(GoalStatus::Queued, GoalStatus::Running)
    }

    /// Sends a running goal to the verifier.
    ///
    /// # Errors
    ///
    /// Returns an error if the goal is in a different state.
    pub fn submit_evidence(&mut self) -> Result<(), GoalError> {
        self.transition(GoalStatus::Running, GoalStatus::AwaitingVerification)
    }

    /// Exercises state transitions in tests. The production verifier coordinator
    /// owns the only path that records a terminal verdict.
    ///
    /// # Errors
    ///
    /// Returns an error if the goal is not waiting for verification.
    #[cfg(test)]
    fn record_verdict(&mut self, verdict: Verdict) -> Result<(), GoalError> {
        self.transition(GoalStatus::AwaitingVerification, verdict.goal_status())
    }

    fn transition(&mut self, expected: GoalStatus, next: GoalStatus) -> Result<(), GoalError> {
        if self.status != expected {
            return Err(GoalError::InvalidTransition {
                current: self.status,
                required: expected,
            });
        }
        self.status = next;
        Ok(())
    }
}

/// A rejected goal operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GoalError {
    /// A goal identifier must contain visible characters.
    EmptyId,
    /// A contract revision must contain visible characters.
    EmptyContractVersion,
    /// A transition was attempted in the wrong lifecycle state.
    InvalidTransition {
        /// The recorded state.
        current: GoalStatus,
        /// The state needed for the operation.
        required: GoalStatus,
    },
}

#[cfg(test)]
mod tests {
    use super::{ContractVersion, Goal, GoalError, GoalId, GoalStatus, Verdict};

    fn goal() -> Result<Goal, GoalError> {
        Ok(Goal::new(
            GoalId::new("request-104")?,
            ContractVersion::new("approved-v1")?,
        ))
    }

    #[test]
    fn completion_requires_submission_and_verifier_result() -> Result<(), GoalError> {
        let mut goal = goal()?;
        assert_eq!(
            goal.record_verdict(Verdict::Pass),
            Err(GoalError::InvalidTransition {
                current: GoalStatus::Queued,
                required: GoalStatus::AwaitingVerification,
            })
        );
        goal.start()?;
        goal.submit_evidence()?;
        goal.record_verdict(Verdict::Pass)?;
        assert_eq!(goal.status(), GoalStatus::Completed);
        Ok(())
    }

    #[test]
    fn uncertain_evidence_requires_review() -> Result<(), GoalError> {
        let mut goal = goal()?;
        goal.start()?;
        goal.submit_evidence()?;
        goal.record_verdict(Verdict::NeedsReview)?;
        assert_eq!(goal.status(), GoalStatus::NeedsReview);
        assert!(goal.record_verdict(Verdict::Pass).is_err());
        Ok(())
    }

    #[test]
    fn repeated_start_does_not_change_state() -> Result<(), GoalError> {
        let mut goal = goal()?;
        goal.start()?;
        assert!(goal.start().is_err());
        assert_eq!(goal.status(), GoalStatus::Running);
        Ok(())
    }
}
