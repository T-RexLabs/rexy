//! Advisory session goals rebuilt from handled turns. A roadmap has no tool authority
//! and cannot change a verification contract, goal status or certificate.

mod memory;
mod selection;
mod summary;
use super::{
    review::{observation, Observation},
    Error, Run,
};
use crate::model::{
    task_profile::TaskProfile,
    work_review::{Disposition, GoalChange, ReviewCheck},
    WorkIntent, WorkProgress,
};
use harness_store::{PlanUpdate, ReviewProgress, Store};
use selection::{Scope, Selection};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
pub use summary::{RoadmapSummary, RoadmapTracker};

#[derive(Default)]
pub(super) struct Roadmaps {
    cursor: i64,
    latest: Option<i64>,
    goals: BTreeMap<i64, Roadmap>,
}

#[derive(Serialize)]
pub(super) struct Roadmap {
    source: i64,
    pub(super) last_request: i64,
    objective: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    proposed: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    priority: Vec<usize>,
    constraints: Vec<String>,
    attempts: Vec<i64>,
    tasks: Vec<Task>,
    next_step: String,
    #[serde(skip)]
    focus: Option<usize>,
    #[serde(skip)]
    unassigned: Vec<crate::model::Finding>,
    #[serde(skip)]
    first_plan: i64,
    #[serde(skip)]
    checkpoint: i64,
}

#[derive(Serialize)]
struct Task {
    id: usize,
    milestone: String,
    outcome: String,
    scope: Scope,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope_source: Option<i64>,
    status: Disposition,
    // Legacy reviews recorded an observation without a completion decision.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    needs_review: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    review_issues: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    note: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    evidence: Vec<i64>,
    updated_at: i64,
    #[serde(skip)]
    completed_once: bool,
    #[serde(skip)]
    memory: memory::Notes,
}

impl Roadmaps {
    fn refresh(&mut self, store: &Store, session: &str) -> Result<(), Error> {
        let (cursor, updates) = store.plan_updates(session, self.cursor)?;
        for update in updates {
            let owner = store.event_payload(session, update.source)?;
            let selection = self.select(&owner);
            if let Some(progress) = &update.progress {
                self.record(
                    store,
                    session,
                    &update,
                    serde_json::from_str(progress)?,
                    &owner,
                    &selection,
                )?;
            } else if let Selection::Resume(id) = selection {
                // A named switch survives a text-only reply. Selection alone
                // cannot report progress or change a proposal's status.
                self.latest = Some(id);
            }
        }
        self.cursor = cursor;
        Ok(())
    }

    fn record(
        &mut self,
        store: &Store,
        session: &str,
        update: &PlanUpdate,
        progress: WorkProgress,
        owner: &[u8],
        selection: &Selection,
    ) -> Result<(), Error> {
        let current = self
            .current()
            .filter(|goal| goal.last_request == update.source);
        let linked = match selection {
            Selection::Unresolved | Selection::Inspect => return Ok(()),
            Selection::Resume(id) => Some(*id),
            Selection::Unspecified => current
                .map(|g| g.source)
                .or(progress.goal_source)
                .or_else(|| {
                    let change = progress.goal_change.as_deref()?;
                    (self.goals.len() == 1 && change.directed_by(owner)).then_some(self.latest?)
                })
                .filter(|id| self.goals.contains_key(id)),
        };
        let intent = progress.intent.filter(|plan| {
            plan.has_plan() && !matches!(plan.profile, TaskProfile::Research | TaskProfile::Review)
        });
        if linked.is_none() && intent.is_none() {
            return Ok(());
        }
        let source = linked.unwrap_or(update.source);
        self.latest = Some(source);
        let goal = self.goals.entry(source).or_insert_with(|| Roadmap {
            source,
            last_request: update.source,
            objective: progress.objective,
            proposed: progress
                .goal_change
                .as_ref()
                .is_some_and(|change| change.proposed),
            priority: Vec::new(),
            constraints: intent
                .as_ref()
                .map(|plan| plan.constraints.clone())
                .unwrap_or_default(),
            attempts: Vec::new(),
            tasks: Vec::new(),
            next_step: String::new(),
            focus: None,
            unassigned: Vec::new(),
            first_plan: update.sequence,
            checkpoint: 0,
        });
        let change = progress.goal_change.as_deref();
        if update.source != goal.source
            && (matches!(selection, Selection::Resume(_))
                || !change.is_some_and(|change| change.proposed))
        {
            goal.proposed = false;
        }
        let revision = change.filter(|_| matches!(selection, Selection::Unspecified));
        goal.last_request = update.source;
        if goal.attempts.last() != Some(&update.run) {
            goal.attempts.push(update.run);
        }
        let previous = goal.pending().next().map(|task| task.id);
        if let Some(plan) = intent {
            goal.merge(
                store,
                session,
                update.sequence,
                plan,
                revision.map(|change| (change, owner)),
            )?;
        } else if let Some(change) = revision {
            goal.revise(change, owner);
        }
        goal.bind_step(
            previous,
            update.sequence,
            progress.focus.as_deref(),
            &progress.next_step,
            progress.findings,
        );
        Ok(())
    }

    fn current(&self) -> Option<&Roadmap> {
        self.goals.get(&self.latest?)
    }
}

impl Roadmap {
    fn merge(
        &mut self,
        store: &Store,
        session: &str,
        sequence: i64,
        plan: WorkIntent,
        revision: Option<(&GoalChange, &[u8])>,
    ) -> Result<(), Error> {
        // Review indexes are local to this update. Keep stable task IDs across
        // reordering and omissions. Distinguish repeated identical outcomes.
        let mut positions: HashMap<String, Vec<usize>> = HashMap::new();
        for task in self.tasks.iter().rev() {
            positions
                .entry(task.outcome.clone())
                .or_default()
                .push(task.id);
        }
        let mut checks = HashMap::new();
        if let Some(review) = plan.review {
            if self.checkpoint == 0 {
                self.checkpoint = sequence;
            }
            for check in review.coverage {
                checks
                    .entry(check.requirement)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(check));
            }
        }
        let mut observations = Vec::new();
        for (index, outcome) in plan.acceptance.into_iter().enumerate() {
            let outcome = outcome.trim();
            if outcome.is_empty() {
                continue;
            }
            let milestone = plan.milestones.get(index).map_or("", String::as_str).trim();
            let id = positions
                .get_mut(outcome)
                .and_then(Vec::pop)
                .unwrap_or_else(|| {
                    let id = self.tasks.len();
                    self.tasks.push(Task {
                        id,
                        outcome: outcome.to_owned(),
                        milestone: String::new(),
                        scope: Scope::Active,
                        scope_source: None,
                        status: Disposition::Pending,
                        needs_review: false,
                        review_issues: Vec::new(),
                        note: String::new(),
                        evidence: vec![],
                        updated_at: sequence,
                        completed_once: false,
                        memory: memory::Notes::default(),
                    });
                    id
                });
            let task = &mut self.tasks[id];
            if !milestone.is_empty() {
                task.milestone = milestone.chars().take(120).collect();
            }
            if let Some(check) = checks.remove(&index) {
                observations.push((id, check));
            }
        }
        // Assign IDs before reprioritizing new tasks. Restore scope before
        // applying observations, including a review on the same update.
        if let Some((change, owner)) = revision {
            self.revise(change, owner);
        }
        for (id, check) in observations {
            let task = &mut self.tasks[id];
            if task.scope.active() {
                task.review(store, session, self.source, sequence, check.as_ref())?;
                if task.status == Disposition::Done && !task.completed_once {
                    task.completed_once = true;
                    self.checkpoint = sequence;
                }
            }
        }
        Ok(())
    }

    fn pending(&self) -> impl Iterator<Item = &Task> {
        self.priority
            .iter()
            .map(|&id| &self.tasks[id])
            .chain(
                self.focus
                    .and_then(|id| self.tasks.get(id))
                    .filter(|t| !self.priority.contains(&t.id)),
            )
            .chain(
                self.tasks
                    .iter()
                    .filter(|t| Some(t.id) != self.focus && !self.priority.contains(&t.id)),
            )
            .filter(|t| t.actionable())
    }

    /// Under context pressure prefer actionable work, explicitly mark omitted
    /// history and leave the full ordered task list available to the inspector.
    pub(super) fn preview(&self, mut bytes: usize) -> Result<serde_json::Value, Error> {
        let mut tasks = Vec::new();
        let pending = self.pending();
        let other = self.tasks.iter().filter(|task| !task.actionable());
        for task in pending.chain(other) {
            let item = serde_json::json!({
                "id": task.id, "outcome": task.outcome, "milestone": task.milestone,
                "status": task.status, "scope":task.scope, "needs_review": task.needs_review,
            });
            let size = serde_json::to_vec(&item)?.len();
            if !tasks.is_empty() && size > bytes {
                break;
            }
            bytes = bytes.saturating_sub(size);
            tasks.push(item);
        }
        Ok(serde_json::json!({
            "source": self.source, "last_request": self.last_request,
            "objective": self.objective, "constraints": self.constraints, "proposed": self.proposed, "priority": self.priority,
            "next_step": self.next_step, "attempt_count": self.attempts.len(),
            "total_tasks": self.tasks.len(), "omitted_tasks": self.tasks.len()-tasks.len(),
            "tasks": tasks
        }))
    }

    fn remaining(&self) -> Option<(String, ReviewProgress)> {
        // Preserve the lightweight path for simple one-outcome edits without a review.
        if self.tasks.len() < 2 && self.checkpoint == 0 {
            return None;
        }
        let task = self.pending().next()?;
        let progress = ReviewProgress {
            goal: self.source,
            pending: self.pending().map(|t| t.id).collect(),
            done: self
                .tasks
                .iter()
                .filter(|t| t.scope.active() && t.status == Disposition::Done)
                .map(|t| t.id)
                .collect(),
        };
        let mut detail = format!(
            "Goal #{} task {} remains open: {}. Follow work_state.continuation even with an empty next_step. Reuse original tool_result IDs in update_plan. Mark done only with checked=true and successful results. Explain specific blockers. Open task IDs: ",
            self.source, task.id, task.outcome.chars().take(240).collect::<String>()
        );
        let ids = progress
            .pending
            .iter()
            .take(24)
            .map(usize::to_string)
            .collect::<Vec<_>>();
        detail.push_str(&ids.join(", "));
        if progress.pending.len() > ids.len() {
            detail.push_str(" and more");
        }
        for item in self.pending().filter(|t| !t.review_issues.is_empty()) {
            if detail.len() >= 950 {
                break;
            }
            let _ = write!(
                detail,
                ". Task {}: {}",
                item.id,
                item.review_issues.join(", ")
            );
        }
        Some((detail, progress))
    }
}

impl Task {
    fn actionable(&self) -> bool {
        self.scope.active() && self.status == Disposition::Pending
    }

    fn review(
        &mut self,
        store: &Store,
        session: &str,
        source: i64,
        sequence: i64,
        check: Option<&ReviewCheck>,
    ) -> Result<(), Error> {
        self.updated_at = sequence;
        self.status = Disposition::Pending;
        self.needs_review = false;
        self.review_issues.clear();
        self.evidence.clear();
        self.note.clear();
        let Some(check) = check.filter(|item| !item.note.trim().is_empty()) else {
            return Ok(());
        };
        self.note = check.note.chars().take(400).collect();
        let mut observed_success = false;
        for &reference in &check.evidence {
            let result = observation(store, session, source, sequence, reference)?;
            if let Some(reason) = result.problem(check.status) {
                self.review_issues.push(format!("#{reference} {reason}"));
            }
            if !matches!(result, Observation::Invalid(_)) {
                self.evidence.push(reference);
            }
            observed_success |= matches!(result, Observation::Success);
        }
        self.needs_review = check.status.is_none() && check.checked && !self.evidence.is_empty();
        // Keep eligible observations for inspection even when another citation
        // is invalid or a command has no confirmed successful exit.
        if !self.review_issues.is_empty() {
            self.needs_review = true;
            return Ok(());
        }
        self.status = match check.status {
            Some(Disposition::Blocked) => Disposition::Blocked,
            Some(Disposition::NeedsDecision) => Disposition::NeedsDecision,
            Some(Disposition::Done) if check.checked && observed_success => Disposition::Done,
            _ => Disposition::Pending,
        };
        Ok(())
    }
}

impl Run<'_, '_> {
    pub(super) fn roadmap_context(
        &mut self,
        message: &[u8],
        executing: Option<i64>,
        latest_repeat: Option<i64>,
        tools: &[crate::model::TurnToolDefinition],
    ) -> Result<Context<'_>, Error> {
        self.roadmaps.refresh(self.store, self.lease.session())?;
        let plans = &self.roadmaps;
        let selection = plans.select(message);
        let selected = match selection {
            Selection::Resume(source) => plans.goals.get(&source),
            Selection::Unresolved => None,
            _ => plans.current(),
        };
        let continuation = match (executing, selected) {
            (Some(source), Some(goal))
                if !goal.proposed
                    && (goal.last_request == source
                        || matches!(selection, Selection::Resume(_))) =>
            {
                let reader = tools
                    .iter()
                    .find(|tool| tool.name == "workspace.read" && !tool.deferred)
                    .and_then(|tool| {
                        self.gateway
                            .approved_turn_adapter(crate::gateway::Capability {
                                name: &tool.name,
                                version: &tool.version,
                            })
                    });
                goal.continuation(self.store, &self.lease, source, latest_repeat, reader)?
            }
            _ => None,
        };
        let mut others: Vec<_> = plans
            .goals
            .values()
            .filter(|goal| Some(goal.source) != selected.map(|g| g.source))
            .collect();
        others.sort_unstable_by_key(|goal| std::cmp::Reverse(goal.last_request));
        let other_goals = others.into_iter().take(16).map(|goal| serde_json::json!({
            "source": goal.source, "objective": goal.objective.chars().take(160).collect::<String>(),
            "proposed":goal.proposed, "unfinished":goal.unfinished()
        })).collect();
        Ok(Context {
            roadmap: selected,
            continuation,
            other_goals,
        })
    }

    pub(super) fn open_roadmap(
        &mut self,
        source: i64,
        message: &[u8],
    ) -> Result<Option<(String, ReviewProgress)>, Error> {
        let session = self.lease.session();
        self.roadmaps.refresh(self.store, session)?;
        let goal = match self.roadmaps.select(message) {
            Selection::Resume(id) => self.roadmaps.goals.get(&id),
            _ => self
                .roadmaps
                .current()
                .filter(|goal| goal.last_request == source),
        };
        let Some(goal) = goal else { return Ok(None) };
        if goal.proposed
            && goal.last_request == source
            && self
                .store
                .latest_development_result(session, source)?
                .is_none()
        {
            return Ok(None);
        }
        Ok(goal.remaining())
    }
}

#[derive(Default, Serialize)]
pub(super) struct Context<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) roadmap: Option<&'a Roadmap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) continuation: Option<Continuation>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    other_goals: Vec<serde_json::Value>,
}

// Limit requests for another action when a provider repeats reads or plans.
// Give a revised approach the same opportunity as the initial approach.
const REPLAN_AFTER: u32 = 12;
const STOP_AFTER: u32 = 2 * REPLAN_AFTER;

/// One actionable outcome from the original roadmap. Never a permission grant.
#[derive(Serialize)]
pub(super) struct Continuation {
    task: usize,
    outcome: String,
    action: &'static str,
    memory: memory::WorkingSet,
    #[serde(skip)]
    pub(super) rebuild_from: Option<i64>,
    rejections: u32,
    instruction: &'static str,
    #[serde(skip)]
    pub(super) stalled: bool,
}

impl Roadmap {
    fn continuation(
        &self,
        store: &Store,
        lease: &harness_store::Lease,
        source: i64,
        latest_repeat: Option<i64>,
        reader: Option<&dyn crate::gateway::TurnTool>,
    ) -> Result<Option<Continuation>, Error> {
        let Some(task) = self.pending().next() else {
            return Ok(None);
        };
        let since = self.first_plan.max(self.checkpoint);
        let activity = store.work_review_activity(lease, source, since)?;
        if self.checkpoint == 0 && activity.rejections == 0 && self.tasks.len() < 2 {
            return Ok(None);
        }
        let retry = activity.rejections >= 2 && activity.retrying;
        let memory = task
            .memory
            .project(store, lease.session(), self, reader, &activity)?;
        // New source material can sustain a long investigation. Varying command
        // arguments alone must still hit the outer bound between observations.
        let (page, check) = if activity.calls >= REPLAN_AFTER {
            store.review_observations(lease, activity.boundary)?
        } else {
            (None, None)
        };
        let calls = memory.idle_calls(store, lease, &activity, page.max(check))?;
        let without_source = match page {
            Some(sequence) => store.responses_after(lease, sequence)?,
            None => activity.calls,
        };
        // A long investigation can still be collecting new evidence. Only
        // discard context on the timer if a result repeated since progress.
        let repeated = latest_repeat.is_some_and(|prior| prior > activity.boundary);
        let recover = activity.resumed || retry || (calls == REPLAN_AFTER && repeated);
        let (action, instruction) = if recover && memory.has_decision() {
            ("replan", memory.instruction())
        } else if recover {
            (
                "replan",
                "History was reduced after a stall. Keep the original outcomes. Use update_plan with focus.task and one testable step. Use saved findings and source results. Start that step now with a failing test, an implementation or a check. If blocked by a missing fact, state one specific question and investigate only that gap.",
            )
        } else if task.needs_review {
            (
                "repair",
                "Correct this task's coverage using original results. Check the review issues \
                 before repeating any work.",
            )
        } else {
            ("execute", memory.instruction())
        };
        Ok(Some(Continuation {
            task: task.id,
            outcome: task.outcome.chars().take(480).collect(),
            action,
            rejections: activity.rejections,
            instruction,
            rebuild_from: recover.then_some(activity.latest.unwrap_or(i64::MAX)),
            memory,
            stalled: calls >= STOP_AFTER || without_source >= STOP_AFTER + REPLAN_AFTER,
        }))
    }
}

/// Return the latest roadmap, or a specific owner's request in the supplied session.
/// Callers must authorize access to that session before inspecting its history.
/// # Errors
/// Returns an error when the saved work history cannot be read or decoded.
pub fn session_roadmap(
    store: &Store,
    session: &str,
    source: Option<i64>,
) -> Result<Option<serde_json::Value>, Error> {
    let mut plans = Roadmaps::default();
    plans.refresh(store, session)?;
    let goal = source.or(plans.latest).and_then(|id| plans.goals.get(&id));
    Ok(goal.map(serde_json::to_value).transpose()?)
}
