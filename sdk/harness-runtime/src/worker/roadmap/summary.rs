//! Compact progress on the existing session event stream.

use super::{Disposition, Error, Roadmap, Roadmaps, Scope, Store};

/// A read-only view of reported work. Never a verifier result.
pub struct RoadmapSummary {
    /// Short objective in the user's session.
    pub objective: String,
    /// Pending task that comes first in the current order.
    pub next: Option<String>,
    /// Tasks in active scope.
    pub total: usize,
    /// Tasks reported done with observations.
    pub done: usize,
    /// Open tasks with observations still awaiting review.
    pub needs_review: usize,
    /// Tasks awaiting a prerequisite.
    pub blocked: usize,
    /// Tasks awaiting the user.
    pub decisions: usize,
    /// Tasks explicitly postponed.
    pub deferred: usize,
    /// Whether this plan is still under discussion.
    pub proposed: bool,
}

/// Reuses one session's projection across event pages. Own one per store.
#[derive(Default)]
pub struct RoadmapTracker {
    session: String,
    plans: Roadmaps,
}

impl RoadmapTracker {
    /// Read new records only. The caller must authorize the session first.
    /// # Errors
    /// Returns an error when the saved work history cannot be read or decoded.
    pub fn summary(
        &mut self,
        store: &Store,
        session: &str,
    ) -> Result<Option<RoadmapSummary>, Error> {
        if self.session != session {
            session.clone_into(&mut self.session);
            self.plans = Roadmaps::default();
        }
        self.plans.refresh(store, session)?;
        Ok(self.plans.current().and_then(Roadmap::summary))
    }
}

impl Roadmap {
    fn summary(&self) -> Option<RoadmapSummary> {
        if self.tasks.len() < 2 {
            return None;
        }
        let mut summary = RoadmapSummary {
            objective: self.objective.chars().take(160).collect(),
            next: self
                .pending()
                .find(|task| !task.needs_review)
                .map(|task| task.outcome.chars().take(160).collect()),
            total: 0,
            done: 0,
            needs_review: 0,
            blocked: 0,
            decisions: 0,
            deferred: 0,
            proposed: self.proposed,
        };
        for task in &self.tasks {
            match task.scope {
                Scope::Removed => continue,
                Scope::Deferred => {
                    summary.deferred += 1;
                    continue;
                }
                Scope::Active => summary.total += 1,
            }
            match task.status {
                Disposition::Done => summary.done += 1,
                Disposition::Blocked => summary.blocked += 1,
                Disposition::NeedsDecision => summary.decisions += 1,
                Disposition::Pending | Disposition::InProgress => {
                    summary.needs_review += usize::from(task.needs_review);
                }
            }
        }
        (summary.total > 0 || summary.deferred > 0).then_some(summary)
    }
}
