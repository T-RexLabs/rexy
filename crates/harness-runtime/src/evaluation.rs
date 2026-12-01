//! Matched trials selected and interpreted by a trusted host.

use harness_store::Verdict;
use serde::{Deserialize, Serialize};

/// Observations made by the host's evaluator after one isolated trial.
#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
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
#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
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

/// Whether this fixture has an explicit completion claim protocol.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionClaim {
    /// The workload did not use a claim protocol.
    #[default]
    Unobserved,
    /// The workload supported claims, and this run made none.
    None,
    /// The candidate or baseline explicitly claimed completion.
    Claimed,
}

/// A durable record of an observation. The host chooses what can be retained.
#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Evidence {
    /// Host-defined reference within the report.
    pub reference: String,
    /// Type of observation.
    pub kind: String,
    /// Detail safe to retain and show in review.
    pub detail: String,
    /// Digest of the source payload, if the host recorded one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

/// Evidence and costs for one execution of a fixture.
#[derive(Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub struct RunEvidence {
    /// Host-observed completion claim.
    pub completion: CompletionClaim,
    /// Assistant and tool observations retained by the host.
    pub records: Vec<Evidence>,
    /// Elapsed milliseconds, when measured.
    pub elapsed_ms: Option<u64>,
    /// Time spent checking the outcome, when measured separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_ms: Option<u64>,
    /// Independent grade of the response or decision, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precision: Option<Precision>,
}

/// One versioned precision rubric and its observed score.
#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Precision {
    /// Rubric identity.
    pub rubric: String,
    /// Number of satisfied criteria.
    pub passed: u32,
    /// Number of evaluated criteria.
    pub total: u32,
}
/// A paired result with the evidence retained independently for each version.
#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct CaseComparison {
    /// The name of this fixture.
    pub name: String,
    /// The two independently evaluated results.
    pub comparison: MatchedTrial,
    /// The originating suggestion, for a replay of an actual failure.
    pub suggestion: Option<i64>,
    /// Provider-reported tokens in the baseline run.
    pub baseline_tokens: u64,
    /// Provider-reported tokens in the candidate run.
    pub candidate_tokens: u64,
    /// The baseline evidence.
    #[serde(default)]
    pub baseline_evidence: RunEvidence,
    /// The candidate evidence.
    #[serde(default)]
    pub candidate_evidence: RunEvidence,
}

/// The immutable identifiers that bind a report to the compared revisions.
#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ComparisonIdentity {
    /// Revision active when the comparison started.
    pub baseline: String,
    /// Exact revision evaluated as a candidate.
    pub candidate: String,
    /// Digest of the trusted fixture set.
    pub suite: String,
    /// Identity of the approved evaluation rule.
    pub contract: String,
    /// Digest of host configuration.
    pub configuration: String,
    /// Active revision generation at the time of comparison.
    pub generation: i64,
}

/// A host's saved result. Eligibility is distinct from an operator decision.
#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ComparisonReport {
    /// Whether the host's promotion rule passed.
    pub eligible: bool,
    /// Each isolated pair, in fixture order.
    pub cases: Vec<CaseComparison>,
    /// Observed failures which must be improved.
    pub required_replays: Vec<i64>,
    /// The identities approved for this comparison, when available.
    #[serde(default)]
    pub identity: Option<ComparisonIdentity>,
    /// The reviewed change in a host-defined text format.
    #[serde(default)]
    pub diff: String,
}

/// Checks that every candidate passes and that each required failure improves.
#[must_use]
pub fn qualifies(cases: &[CaseComparison], required_replays: &[i64]) -> bool {
    let improved = |case: &CaseComparison| {
        case.comparison.baseline.verdict == Verdict::Fail
            && case.comparison.candidate.verdict == Verdict::Pass
    };
    cases.iter().all(|case| {
        case.comparison.baseline.verdict != Verdict::NeedsReview
            && case.comparison.candidate.verdict == Verdict::Pass
    }) && cases.iter().any(improved)
        && required_replays.iter().all(|id| {
            cases
                .iter()
                .any(|case| case.suggestion == Some(*id) && improved(case))
        })
}

/// An operator's durable decision.
#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ReviewDecision {
    /// The new active generation.
    pub generation: i64,
    /// The revision selected by the operator.
    pub active: String,
    /// The revision active before the decision.
    pub previous: String,
    /// Saved report number if the operator promoted a candidate.
    pub trial: Option<i64>,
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
