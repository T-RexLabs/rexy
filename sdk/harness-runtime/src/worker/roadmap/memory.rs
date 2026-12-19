//! Rebuild task notes from handled plan updates. Interpretations stay separate
//! from the original observations and never advance acceptance coverage.
use super::{Continuation, Error, Roadmap, Store};
use crate::{
    gateway::{TurnTool, SAVED_TOOL_RESULT},
    model::{Finding, TaskFocus},
};
use harness_store::{Lease, ReviewActivity};
use serde::{Deserialize, Serialize};

#[derive(Default)]
pub(super) struct Notes {
    selected_at: i64,
    next: String,
    question: String,
    decision: String,
    decided_at: Option<i64>,
    decision_sources: Vec<i64>,
    findings: Vec<Finding>,
    // At most one newly answered question can extend a task's investigation.
    resolution: Option<(i64, i64)>,
    asked: Option<i64>,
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
        next: &str,
        findings: Vec<Finding>,
    ) {
        // Explicit owner priorities precede the model's choice. A legacy step
        // without a task ID is unambiguous only for a single pending task.
        let requested = focus.map(|f| f.task);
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
            self.next_step.clone_from(&notes.next);
            return;
        }
        self.unassigned.clear();
        notes.next = short(next);
        self.next_step.clone_from(&notes.next);
        if let Some(focus) = focus {
            let question = short(&focus.question);
            if !question.is_empty() && question != notes.question {
                notes.asked = Some(sequence);
            }
            notes.question = question;
            if !focus.decision.trim().is_empty() {
                notes.decision = short(&focus.decision);
                notes.decided_at = Some(sequence);
                notes.decision_sources = findings
                    .iter()
                    .take(8)
                    .map(|finding| finding.sequence)
                    .collect();
                if notes.question.is_empty() && notes.resolution.is_none() {
                    if let Some(asked) = notes.asked {
                        if let Some(answer) = findings
                            .iter()
                            .find(|f| f.sequence > asked && f.sequence < sequence)
                        {
                            notes.resolution = Some((asked, answer.sequence));
                        }
                    }
                }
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
    phase: &'static str,
    question: String,
    decision: String,
    findings: Vec<Fact>,
    stale: Vec<i64>,
    edit: Option<i64>,
    failed: Option<i64>,
    passed: Option<i64>,
    #[serde(skip)]
    resolved: Option<i64>,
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
        let mut resolved = None;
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
                if self
                    .resolution
                    .is_some_and(|(asked, answer)| asked > activity.boundary && answer == sequence)
                    && store.is_new_observation(session, goal.source, sequence)?
                {
                    resolved = Some(sequence);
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
        let last_action = failed.max(passed).max(edit);
        let phase = if !self.question.is_empty() && self.asked > last_action {
            "investigate"
        } else if failed > passed || (!decision.is_empty() && self.decided_at > last_action) {
            "implement"
        } else if passed.is_some() {
            "review"
        } else if edit.is_some() {
            "verify"
        } else {
            "decide"
        };
        Ok(WorkingSet {
            phase,
            question: self.question.clone(),
            decision,
            findings,
            stale,
            resolved,
            edit,
            failed,
            passed,
        })
    }
}

impl WorkingSet {
    pub(super) fn idle_calls(
        &self,
        store: &Store,
        lease: &Lease,
        activity: &ReviewActivity,
    ) -> Result<u32, Error> {
        let latest = self
            .resolved
            .max(activity.first_failure)
            .max(activity.first_success);
        match latest {
            Some(sequence) => Ok(store.responses_after(lease, sequence)?),
            None => Ok(activity.calls),
        }
    }

    pub(super) fn has_decision(&self) -> bool {
        self.phase == "implement" && !self.decision.is_empty()
    }

    pub(super) fn instruction(&self) -> &'static str {
        if !self.stale.is_empty() && self.decision.is_empty() && self.phase == "decide" {
            return "The stale result IDs are historical. Recheck only changed prerequisites before using the proposed step. Cite current results in findings and record focus.task and focus.decision.";
        }
        if self.has_decision() {
            return "Use the saved decision and next step now. Apply a focused change or run a regression. If a necessary fact is missing, call update_plan alone with focus.task and a specific focus.question to reopen source inspection. Never guess an edit.";
        }
        match self.phase {
            "investigate" => "Answer only the open question. Cite the result in findings, clear focus.question and record focus.decision. Use saved results before requesting new reads.",
            "implement" => "Apply the smallest change or regression test for this task now. Reopen investigation only for a specific new question or contradictory evidence. Use update_plan with focus.task.",
            "verify" => "Run the focused check for the applied change. If it is incomplete, finish that step first. Keep focus.task and record the result.",
            "review" => "Inspect the actual check result. Update coverage with original evidence only for proven outcomes. Continue the next unfinished step with focus.task.",
            _ => "Choose one testable step for this task. Record focus.task and focus.decision with the first useful action. Investigate only a specific missing fact named in focus.question. Reuse saved findings. Continue independent work past blockers.",
        }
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
