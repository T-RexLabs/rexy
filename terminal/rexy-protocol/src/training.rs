use crate::Guidance;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// File-based evaluation case. The runner keeps expected results private.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrainingCase {
    /// Short case name.
    pub name: String,
    /// Task to send to the working model.
    pub prompt: String,
    /// Starting text files in the isolated workspace.
    pub files: BTreeMap<String, String>,
    /// Exact expected files, including files that must stay unchanged.
    pub expected: BTreeMap<String, String>,
}

/// Portable instructions and skills for a task.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrainingProfile {
    /// Profile format version.
    pub schema: u32,
    /// Task for which the profile was evaluated.
    pub task: String,
    /// Contract digest that verified the exported profile.
    pub verified_contract: String,
    /// Digest of the exact case set used to qualify the profile.
    pub cases_digest: String,
    /// Candidate instructions and skills.
    pub guidance: Guidance,
}

/// Companion cases exported separately from the training profile.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrainingCases {
    /// Case format version.
    pub schema: u32,
    /// Digest of the matching serialized profile.
    pub profile_digest: String,
    /// First case for development. Remaining cases are held out.
    pub cases: Vec<TrainingCase>,
}
