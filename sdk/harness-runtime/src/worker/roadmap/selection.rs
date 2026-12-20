//! Resolve short owner replies against saved work. General language interpretation
//! stays with the provider. Only an unambiguous selection binds the first turn.

use super::{Roadmap, Roadmaps};
use crate::model::work_review::{Disposition, GoalChange};
use serde::Serialize;
use std::collections::HashSet;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Scope {
    #[default]
    Active,
    Deferred,
    Removed,
}

impl Scope {
    pub(super) fn active(self) -> bool {
        self == Self::Active
    }
}

pub(super) enum Selection {
    Resume(i64),
    Unspecified,
    Unresolved,
    Inspect,
}

fn normalize(text: &str) -> String {
    text.trim()
        .trim_end_matches(['.', '!'])
        .trim()
        .replace('’', "'")
        .to_lowercase()
}

impl Roadmaps {
    pub(super) fn select(&self, message: &[u8]) -> Selection {
        let Ok(text) = std::str::from_utf8(message) else {
            return Selection::Unspecified;
        };
        let text = normalize(text);
        let text = text
            .strip_prefix("please ")
            .unwrap_or(&text)
            .trim_end_matches(" please");
        if matches!(
            text,
            "pause"
                | "stop"
                | "cancel"
                | "status"
                | "status?"
                | "where are we?"
                | "what's the status?"
        ) {
            return Selection::Inspect;
        }
        if matches!(
            text,
            "continue"
                | "keep going"
                | "resume"
                | "go ahead"
                | "proceed"
                | "let's do it"
                | "let's make it happen"
                | "lets make it happen"
                | "let's get started"
                | "start implementation"
        ) {
            return self
                .current()
                .filter(|goal| goal.unfinished())
                .map_or(Selection::Unspecified, |goal| {
                    Selection::Resume(goal.source)
                });
        }
        if let Some(id) = text.strip_prefix("continue roadmap #") {
            return id
                .parse()
                .ok()
                .filter(|source| self.goals.contains_key(source))
                .map_or(Selection::Unresolved, Selection::Resume);
        }
        for prefix in [
            "resume ",
            "continue ",
            "switch to ",
            "go back to ",
            "back to ",
        ] {
            if let Some(name) = text.strip_prefix(prefix) {
                let mut matches = self
                    .goals
                    .values()
                    .filter(|goal| normalize(&goal.objective) == name);
                if let Some(goal) = matches.next() {
                    return if matches.next().is_none() {
                        Selection::Resume(goal.source)
                    } else {
                        Selection::Unresolved
                    };
                }
            }
        }
        Selection::Unspecified
    }
}

impl GoalChange {
    pub(super) fn directed_by(&self, message: &[u8]) -> bool {
        let quote = self.instruction.trim();
        let has_tasks = [&self.defer, &self.remove, &self.restore, &self.first]
            .iter()
            .any(|ids| !ids.is_empty());
        has_tasks
            && !quote.is_empty()
            && std::str::from_utf8(message).is_ok_and(|owner| owner.contains(quote))
    }
}

impl Roadmap {
    pub(super) fn unfinished(&self) -> bool {
        self.tasks
            .iter()
            .any(|task| task.scope.active() && task.status != Disposition::Done)
    }

    pub(super) fn revise(&mut self, change: &GoalChange, message: &[u8]) {
        // A model cannot change scope in its initial plan, on a generic
        // continuation, or by citing an earlier message or tool result.
        if self.source == self.last_request || !change.directed_by(message) {
            return;
        }
        let mut ids = HashSet::new();
        if change
            .defer
            .iter()
            .chain(&change.remove)
            .chain(&change.restore)
            .any(|&id| id >= self.tasks.len() || !ids.insert(id))
        {
            return;
        }
        let mut first = HashSet::new();
        if change.first.iter().any(|&id| {
            id >= self.tasks.len()
                || !first.insert(id)
                || change.defer.contains(&id)
                || change.remove.contains(&id)
        }) {
            return;
        }
        for (tasks, scope) in [
            (&change.defer, Scope::Deferred),
            (&change.remove, Scope::Removed),
            (&change.restore, Scope::Active),
        ] {
            for &id in tasks {
                self.tasks[id].scope = scope;
                self.tasks[id].scope_source = Some(self.last_request);
                if scope.active() && self.tasks[id].status != Disposition::Done {
                    self.tasks[id].status = Disposition::Pending;
                }
            }
        }
        self.priority
            .retain(|&id| self.tasks[id].scope.active() && !first.contains(&id));
        self.priority.splice(
            0..0,
            change
                .first
                .iter()
                .copied()
                .filter(|&id| self.tasks[id].scope.active()),
        );
    }
}
