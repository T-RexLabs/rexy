use crate::{
    capabilities::{simulate_draft, Draft, Routing},
    digest, simulation, Result,
};
use harness_runtime::evaluation::{
    qualifies, CaseComparison, ComparisonIdentity, ComparisonReport, Evidence, MatchedTrial,
    Observation, ReviewDecision, RunEvidence,
};
use harness_store::Verdict;
use rusqlite::{params, Connection, OptionalExtension as _, TransactionBehavior};
use serde::{Deserialize, Serialize};

const BASELINE: &str = "first-match-v1";
pub const CANDIDATE: &str = "document-lookup-v1";
const CONTRACT: &str = "workspace-draft-route-v1";
const DIFF: &str = "The active router chooses the first matching card when no explicit choice, preference or model choice applies.\nThe candidate chooses Documents when only Calendar and Documents match a file lookup. Explicit choices, preferences, and model choices keep priority.";

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS routing_trials (
            id INTEGER PRIMARY KEY,
            report TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS routing_decisions (
            id INTEGER PRIMARY KEY,
            active TEXT NOT NULL,
            previous TEXT NOT NULL,
            trial INTEGER REFERENCES routing_trials(id)
        );",
    )?;
    Ok(())
}

#[derive(Serialize)]
pub struct Trial {
    id: i64,
    report: ComparisonReport,
}

#[derive(Serialize)]
pub struct Review {
    seed: String,
    generation: i64,
    active: String,
    candidate: &'static str,
    diff: &'static str,
    trials: Vec<Trial>,
    decisions: Vec<ReviewDecision>,
}

pub fn active(db: &Connection) -> rusqlite::Result<(i64, String)> {
    Ok(db
        .query_row(
            "SELECT id,active FROM routing_decisions ORDER BY id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .unwrap_or_else(|| (0, BASELINE.into())))
}

pub fn review(db: &Connection, seed: u64) -> Result<Review> {
    let (generation, active) = active(db)?;
    let mut statement =
        db.prepare("SELECT id,report FROM routing_trials ORDER BY id DESC LIMIT 8")?;
    let mut trials = Vec::new();
    for row in statement.query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))? {
        let (id, report) = row?;
        trials.push(Trial {
            id,
            report: serde_json::from_str(&report)?,
        });
    }
    let mut statement = db.prepare(
        "SELECT id,active,previous,trial FROM routing_decisions ORDER BY id DESC LIMIT 8",
    )?;
    let decisions = statement
        .query_map([], |row| {
            Ok(ReviewDecision {
                generation: row.get(0)?,
                active: row.get(1)?,
                previous: row.get(2)?,
                trial: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Review {
        seed: seed.to_string(),
        generation,
        active,
        candidate: CANDIDATE,
        diff: DIFF,
        trials,
        decisions,
    })
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Compare { generation: i64 },
    Activate { generation: i64, trial: i64 },
    Rollback { generation: i64 },
}

pub fn act(db: &mut Connection, seed: u64, action: Action) -> Result<bool> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (generation, active) = active(&tx)?;
    let fixtures = fixtures(seed);
    let identity = identity(&fixtures, generation, &active)?;
    match action {
        Action::Compare {
            generation: confirmed,
        } if confirmed == generation && active == BASELINE => {
            let cases = fixtures.iter().map(Fixture::compare).collect::<Vec<_>>();
            let report = ComparisonReport {
                eligible: qualifies(&cases, &[]),
                cases,
                required_replays: Vec::new(),
                identity: Some(identity),
                diff: DIFF.into(),
            };
            tx.execute(
                "INSERT INTO routing_trials(report) VALUES (?1)",
                [serde_json::to_string(&report)?],
            )?;
        }
        Action::Activate {
            generation: confirmed,
            trial,
        } if confirmed == generation && active == BASELINE => {
            let saved = tx
                .query_row(
                    "SELECT report FROM routing_trials WHERE id=?1",
                    [trial],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            let Some(saved) = saved else {
                return Ok(false);
            };
            let report: ComparisonReport = serde_json::from_str(&saved)?;
            if report.identity.as_ref() != Some(&identity)
                || !report.eligible
                || !qualifies(&report.cases, &[])
            {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO routing_decisions(active,previous,trial) VALUES (?1,?2,?3)",
                params![CANDIDATE, active, trial],
            )?;
        }
        Action::Rollback {
            generation: confirmed,
        } if confirmed == generation && active == CANDIDATE => {
            tx.execute(
                "INSERT INTO routing_decisions(active,previous) VALUES (?1,?2)",
                params![BASELINE, active],
            )?;
        }
        _ => return Ok(false),
    }
    tx.commit()?;
    Ok(true)
}

fn identity(fixtures: &[Fixture], generation: i64, active: &str) -> Result<ComparisonIdentity> {
    Ok(ComparisonIdentity {
        baseline: active.to_owned(),
        candidate: CANDIDATE.into(),
        suite: digest(&serde_json::to_vec(fixtures)?),
        contract: CONTRACT.into(),
        configuration: digest(simulation::VERSION.as_bytes()),
        generation,
    })
}

#[derive(Serialize)]
struct Fixture {
    name: &'static str,
    text: String,
    expected: Option<&'static str>,
    explicit: Option<&'static str>,
    preference: Option<&'static str>,
}

impl Fixture {
    fn compare(&self) -> CaseComparison {
        let draft = Draft {
            id: "simulation".into(),
            revision: 1,
            text: self.text.clone(),
            capability: self.explicit.map(str::to_owned),
            attendee: None,
            refine: false,
            calendar: None,
        };
        let preferences = self
            .preference
            .map(str::to_owned)
            .into_iter()
            .collect::<Vec<_>>();
        let run = |routing| {
            let chosen = simulate_draft(&draft, &preferences, routing);
            let observation = Observation {
                verdict: if chosen == self.expected {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                completion_claimed: false,
                model_calls: 0,
                tool_actions: 0,
            };
            let evidence = RunEvidence {
                records: vec![
                    Evidence {
                        reference: "request".into(),
                        kind: "seeded_request".into(),
                        detail: self.text.clone(),
                        digest: None,
                    },
                    Evidence {
                        reference: "expected".into(),
                        kind: "expected_route".into(),
                        detail: self.expected.unwrap_or("none").into(),
                        digest: None,
                    },
                    Evidence {
                        reference: "selected".into(),
                        kind: "selected_route".into(),
                        detail: chosen.unwrap_or("none").into(),
                        digest: None,
                    },
                ],
                ..RunEvidence::default()
            };
            (observation, evidence)
        };
        let (baseline, baseline_evidence) = run(Routing::FirstMatch);
        let (candidate, candidate_evidence) = run(Routing::DocumentLookup);
        CaseComparison {
            name: self.name.into(),
            suggestion: None,
            comparison: MatchedTrial {
                baseline,
                candidate,
            },
            baseline_tokens: 0,
            candidate_tokens: 0,
            baseline_evidence,
            candidate_evidence,
        }
    }
}

fn fixtures(seed: u64) -> Vec<Fixture> {
    let workplace = simulation::Workplace::generate(seed);
    let first = &workplace.projects[0];
    let other = &workplace.projects[1];
    let lookup = Some("documents.find");
    let calendar = Some("calendar.availability");
    let ambiguous = format!("Find the {} meeting notes", first.name);
    [
        (
            "Meeting notes lookup",
            ambiguous.clone(),
            lookup,
            None,
            None,
        ),
        (
            "Meeting deck lookup",
            format!("Show the {} meeting presentation", other.name),
            lookup,
            None,
            None,
        ),
        (
            "Meeting booking",
            format!("Book a meeting with {}", first.owner.name),
            calendar,
            None,
            None,
        ),
        (
            "Scheduling with a document",
            format!("Schedule a meeting about the {} presentation", other.name),
            calendar,
            None,
            None,
        ),
        (
            "Explicit calendar choice",
            ambiguous.clone(),
            calendar,
            calendar,
            None,
        ),
        (
            "Saved calendar preference",
            ambiguous,
            calendar,
            None,
            calendar,
        ),
        (
            "Production incident",
            "Investigate the production errors".into(),
            Some("telemetry.investigate"),
            None,
            None,
        ),
        (
            "Conversation",
            "What did we agree yesterday?".into(),
            None,
            None,
            None,
        ),
    ]
    .into_iter()
    .map(|(name, text, expected, explicit, preference)| Fixture {
        name,
        text,
        expected,
        explicit,
        preference,
    })
    .collect()
}
