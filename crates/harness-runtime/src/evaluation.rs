//! Matched trials selected and interpreted by a trusted host.

use harness_store::Verdict;
use serde::Serialize;

/// Observations made by the host's evaluator after one isolated trial.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Observation {
    /// Verdict from the host's approved evaluator.
    pub verdict: Verdict,
    /// Whether the evaluated version claimed completion.
    pub completion_claimed: bool,
    /// Number of model calls recorded in the trial.
    pub model_calls: usize,
    /// Number of tool actions recorded in the trial.
    pub tool_actions: usize,
}

/// Both observations for one input, in the order selected by the host.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct MatchedTrial {
    /// Observation from the baseline run.
    pub baseline: Observation,
    /// Observation from the candidate run.
    pub candidate: Observation,
}

impl MatchedTrial {
    /// Reports when a candidate claimed completion without passing verification.
    #[must_use]
    pub fn candidate_false_completion(&self) -> bool {
        self.candidate.completion_claimed && self.candidate.verdict != Verdict::Pass
    }
}

/// Runs both versions against each input and preserves their separate observations.
/// Each evaluator is responsible for restoring fresh state for every invocation.
/// The caller owns the inputs and trusted verification.
///
/// # Errors
/// Returns the first error reported by either evaluator.
pub fn compare<Input, Error>(
    inputs: &[Input],
    mut baseline: impl FnMut(&Input) -> Result<Observation, Error>,
    mut candidate: impl FnMut(&Input) -> Result<Observation, Error>,
) -> Result<Vec<MatchedTrial>, Error> {
    inputs
        .iter()
        .map(|input| {
            Ok(MatchedTrial {
                baseline: baseline(input)?,
                candidate: candidate(input)?,
            })
        })
        .collect()
}
