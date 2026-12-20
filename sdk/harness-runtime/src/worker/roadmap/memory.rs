//! Rebuild task notes from handled plan updates. Interpretations stay separate
//! from the original observations and never advance acceptance coverage.
use super::{Continuation, Error, Roadmap, Store};
use crate::{
    gateway::{TurnTool, SAVED_TOOL_RESULT},
    model::{Finding, TaskFocus},
};
use harness_store::ReviewActivity;
use serde::{Deserialize, Serialize};

#[derive(Default)]
pub(super) struct Notes {
    selected_at: i64,
    question: String,
    decision: String,
    decision_sources: Vec<i64>,
    findings: Vec<Finding>,
}

fn short(text: &str) -> String {
    text.trim().chars().take(360).collect()
}

impl Roadmap {
    pub(super) fn bind_step(
        &mut self,
        previous: Option<usize>,
        sequence: i64,
        focus: Option<&TaskFocus>,
        active: Option<usize>,
        next: &str,
        findings: Vec<Finding>,
    ) {
        // Explicit owner priorities precede the model's choice. A legacy step
        // without a task ID is unambiguous only for a single pending task.
        let requested = focus.map(|f| f.task).or(active);
        self.focus = requested
            .or(previous)
            .filter(|&id| self.tasks.get(id).is_some_and(super::Task::actionable));
        let Some(id) = self.pending().next().map(|t| t.id) else {
            self.next_step.clear();
            return;
        };
        let bound = requested.map_or_else(|| self.pending().nth(1).is_none(), |task| task == id);
        let notes = &mut self.tasks[id].memory;
        if previous != Some(id) {
            notes.selected_at = sequence;
        }
        if !bound {
            // Recover source references from legacy plans without attributing
            // an ambiguous action or decision to the wrong task.
            if requested.is_none() {
                self.unassigned = findings
                    .into_iter()
                    .filter(|f| f.sequence > self.source && f.sequence < sequence)
                    .take(3)
                    .map(|f| Finding {
                        sequence: f.sequence,
                        note: short(&f.note),
                    })
                    .collect();
            }
            self.next_step.clear();
            return;
        }
        self.unassigned.clear();
        self.next_step = short(next);
        if let Some(focus) = focus {
            notes.question = short(&focus.question);
            if !focus.decision.trim().is_empty() {
                notes.decision = short(&focus.decision);
                notes.decision_sources = findings
                    .iter()
                    .take(8)
                    .map(|finding| finding.sequence)
                    .collect();
            }
        }
        for finding in findings.into_iter().take(8) {
            if finding.sequence <= self.source
                || finding.sequence >= sequence
                || finding.note.trim().is_empty()
            {
                continue;
            }
            notes.findings.retain(|f| f.sequence != finding.sequence);
            notes.findings.push(Finding {
                sequence: finding.sequence,
                note: short(&finding.note),
            });
        }
        notes
            .findings
            .drain(..notes.findings.len().saturating_sub(6));
    }
}

#[derive(Deserialize, Serialize)]
struct Location {
    path: String,
    revision: String,
    first: usize,
    last: usize,
}

#[derive(Serialize)]
struct Fact {
    #[serde(flatten)]
    finding: Finding,
    shared: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<Location>,
}

#[derive(Serialize)]
pub(super) struct WorkingSet {
    question: String,
    decision: String,
    findings: Vec<Fact>,
    stale: Vec<i64>,
    edit: Option<i64>,
    failed: Option<i64>,
    passed: Option<i64>,
}

impl Notes {
    pub(super) fn project(
        &self,
        store: &Store,
        session: &str,
        goal: &Roadmap,
        reader: Option<&dyn TurnTool>,
        activity: &ReviewActivity,
    ) -> Result<WorkingSet, Error> {
        let mut findings = Vec::new();
        let mut stale = Vec::new();
        let change = store.latest_development_result(session, goal.source)?;
        for finding in self.findings.iter().chain(&goal.unassigned) {
            let sequence = finding.sequence;
            let Some(saved) =
                store.tool_result_page(session, SAVED_TOOL_RESULT.name, sequence, 0, 32768)?
            else {
                continue;
            };
            if saved.state != "succeeded" {
                continue;
            }
            let mut location = None;
            if saved.tool == "workspace.read" {
                let current = serde_json::from_slice::<Location>(&saved.bytes)
                    .ok()
                    .filter(|file| {
                        file.path.len() <= 512
                            && file.revision.len() <= 128
                            && reader.is_some_and(|adapter| {
                                adapter.revision_matches(&file.path, &file.revision)
                            })
                    });
                if current.is_none() {
                    stale.push(sequence);
                    continue;
                }
                location = current;
            } else if change.is_some_and(|last| last > sequence) {
                stale.push(sequence);
                continue;
            }
            findings.push(Fact {
                finding: finding.clone(),
                shared: goal.unassigned.contains(finding),
                location,
            });
        }
        // Old notes stay visible as historical references. Only observations
        // on which this decision depends can invalidate it.
        let invalid = stale.iter().any(|id| self.decision_sources.contains(id));
        let supported = self.decision_sources.is_empty()
            || findings
                .iter()
                .any(|fact| self.decision_sources.contains(&fact.finding.sequence));
        let decision = if invalid || !supported {
            String::new()
        } else {
            self.decision.clone()
        };
        let current = |event: &i64| *event > self.selected_at;
        let failed = activity.failed.filter(current);
        let passed = activity.passed.filter(current);
        let edit = activity.edit.filter(current);
        Ok(WorkingSet {
            question: self.question.clone(),
            decision,
            findings,
            stale,
            edit,
            failed,
            passed,
        })
    }
}

impl Continuation {
    pub(in crate::worker) fn protected_results(&self) -> Vec<i64> {
        self.memory
            .findings
            .iter()
            .filter(|f| f.location.is_some())
            .map(|f| f.finding.sequence)
            .collect()
    }
}
