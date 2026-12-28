//! Operator commands for inspecting, reviewing and cancelling delegated work.

use super::App;
use crate::{actions::Action, connection::Connection};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use rexy_protocol::{Call, EditState};
use serde::Deserialize;
use serde_json::Value;
use std::{fmt::Write as _, io};

#[derive(Deserialize)]
pub(crate) struct Child {
    assignment: Option<String>,
    suspension: Option<String>,
    parent_goal: i64,
    parent_attempt: i64,
    proposal_attempt: Option<i64>,
    patch_state: Option<EditState>,
    patch_issue: Option<String>,
    reply: Option<String>,
    goal_id: i64,
    status: String,
}

#[derive(Deserialize)]
struct SubAgentThread {
    patch_state: Option<EditState>,
    patch_issue: Option<String>,
    suspension: Option<String>,
    status: String,
    steering: Vec<Steering>,
    reply: Option<String>,
}

#[derive(Deserialize)]
struct Steering {
    text: String,
    imported: bool,
}

#[derive(Deserialize)]
struct SubAgentProposal {
    state: EditState,
    diff: String,
    digest: String,
}

pub(crate) struct ProposalReview {
    pub(crate) pending: bool,
    pub(crate) diff: crate::diff::Diff,
    session: String,
    goal_id: i64,
    attempt: i64,
    child_goal_id: i64,
    child_attempt: i64,
    digest: String,
}

impl ProposalReview {
    pub(super) fn decision(&self, session: Option<&str>, key: KeyEvent) -> Option<Call> {
        if !self.pending
            || session != Some(self.session.as_str())
            || key.kind != KeyEventKind::Press
            || !key.modifiers.is_empty()
        {
            return None;
        }
        let approve = match key.code {
            KeyCode::Char('a' | 'A') => true,
            KeyCode::Char('r' | 'R') => false,
            _ => return None,
        };
        Some(Call::SubAgentProposalDecide {
            session: self.session.clone(),
            goal_id: self.goal_id,
            attempt: self.attempt,
            child_goal_id: self.child_goal_id,
            child_attempt: self.child_attempt,
            digest: self.digest.clone(),
            approve,
        })
    }
}

impl App {
    pub(super) fn delegation_command(
        &mut self,
        action: Action,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        let ids = arguments
            .split_whitespace()
            .map(str::parse::<i64>)
            .collect::<Result<Vec<_>, _>>();
        let call = match (action, ids.as_deref()) {
            (Action::Children, Ok([])) => Call::Children {
                session,
                goal_id: None,
                attempt: None,
            },
            (Action::Children, Ok([goal_id, attempt])) => Call::Children {
                session,
                goal_id: Some(*goal_id),
                attempt: Some(*attempt),
            },
            (Action::InspectSubAgent, Ok([goal_id, attempt, child_goal_id])) => {
                Call::SubAgentThread {
                    session,
                    goal_id: *goal_id,
                    attempt: *attempt,
                    child_goal_id: *child_goal_id,
                }
            }
            (
                Action::InspectSubAgentProposal,
                Ok([goal_id, attempt, child_goal_id, child_attempt]),
            ) if [goal_id, attempt, child_goal_id, child_attempt]
                .into_iter()
                .all(|id| *id > 0) =>
            {
                Call::SubAgentProposal {
                    session,
                    goal_id: *goal_id,
                    attempt: *attempt,
                    child_goal_id: *child_goal_id,
                    child_attempt: *child_attempt,
                }
            }
            (Action::CancelChild, Ok([goal_id, attempt, child_goal_id])) => Call::ChildCancel {
                session,
                goal_id: *goal_id,
                attempt: *attempt,
                child_goal_id: *child_goal_id,
            },
            _ => {
                let usage = match action {
                    Action::Children => "/sub-agents GOAL ATTEMPT",
                    Action::InspectSubAgent => "/inspect-sub-agent GOAL ATTEMPT SUB_AGENT",
                    Action::InspectSubAgentProposal => {
                        "/inspect-sub-agent-proposal GOAL ATTEMPT SUB_AGENT SUB_AGENT_ATTEMPT"
                    }
                    _ => "/cancel-sub-agent GOAL ATTEMPT SUB_AGENT",
                };
                self.error = Some(format!("Use {usage}."));
                return Ok(false);
            }
        };
        connection.send(call)?;
        Ok(true)
    }

    pub(super) fn delegation_reply(&mut self, call: &Call, result: Value) -> io::Result<()> {
        match call {
            Call::Children { session, .. } if self.session.as_ref() == Some(session) => {
                let children: Vec<Child> = serde_json::from_value(result)?;
                if children.is_empty() {
                    self.show_result("Sub-agents", "No sub-agents.".into());
                } else {
                    self.show_choices(
                        "Sub-agents",
                        String::new(),
                        super::choices::Panel::Children(children),
                        0,
                    );
                }
            }
            Call::SubAgentThread {
                session,
                child_goal_id,
                ..
            } if self.session.as_ref() == Some(session) => {
                let thread: SubAgentThread = serde_json::from_value(result)?;
                self.show_result("Sub-agent thread", thread_detail(*child_goal_id, thread));
            }
            Call::SubAgentProposal {
                session,
                goal_id,
                attempt,
                child_goal_id,
                child_attempt,
            } if self.session.as_ref() == Some(session) => {
                let proposal: SubAgentProposal = serde_json::from_value(result)?;
                self.show_result(
                    "Sub-agent proposal",
                    format!(
                        "Sub-agent {child_goal_id} · Attempt {child_attempt} · {}",
                        proposal.state.label()
                    ),
                );
                if let Some(view) = &mut self.result {
                    view.proposal = Some(ProposalReview {
                        pending: proposal.state == EditState::Pending,
                        diff: crate::diff::Diff::parse(&super::clean(&proposal.diff)),
                        session: session.clone(),
                        goal_id: *goal_id,
                        attempt: *attempt,
                        child_goal_id: *child_goal_id,
                        child_attempt: *child_attempt,
                        digest: proposal.digest,
                    });
                }
            }
            Call::SubAgentProposalDecide {
                session,
                goal_id,
                attempt,
                child_goal_id,
                child_attempt,
                ..
            } if self.session.as_ref() == Some(session) => {
                let state: EditState = serde_json::from_value(result["state"].clone())?;
                if state != EditState::Pending {
                    self.child_reviews.retain(|child| {
                        child.parent_goal != *goal_id
                            || child.parent_attempt != *attempt
                            || child.child_goal != *child_goal_id
                            || child.proposal_attempt != Some(*child_attempt)
                    });
                    self.present_decision();
                }
                self.local_notice(format!(
                    "Sub-agent {child_goal_id} · Attempt {child_attempt} · {}",
                    state.label()
                ));
            }
            Call::ChildCancel {
                session,
                child_goal_id,
                ..
            } if self.session.as_ref() == Some(session) => {
                let message = if result["accepted"] == true {
                    format!("Cancellation requested for sub-agent {child_goal_id}.")
                } else {
                    format!("Cancellation already requested for sub-agent {child_goal_id}.")
                };
                self.local_notice(message);
            }
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn state(status: &str, suspension: Option<&str>) -> String {
    suspension.map_or_else(
        || status.replace('_', " "),
        |reason| {
            if reason == "model_call_limit" {
                "Suspended · Model call limit".into()
            } else {
                format!("Suspended · {}", reason.replace('_', " "))
            }
        },
    )
}

impl Child {
    pub(crate) fn row(&self) -> (String, String) {
        let detail = patch_label(
            self.patch_state,
            self.patch_issue.as_deref(),
            &self.status,
            self.suspension.as_deref(),
        );
        let label = self.assignment.as_ref().map_or_else(
            || format!("Sub-agent {}", self.goal_id),
            |assignment| format!("#{} · {assignment}", self.goal_id),
        );
        let label = if self.can_review() {
            format!("{label} · Patch ready")
        } else if let Some(reply) = self.reply.as_ref().filter(|_| self.patch_state.is_none()) {
            format!("{label} · {reply}")
        } else {
            label
        };
        (label, detail)
    }

    pub(super) fn proposal(&self, session: String) -> Option<Call> {
        Some(Call::SubAgentProposal {
            session,
            goal_id: self.parent_goal,
            attempt: self.parent_attempt,
            child_goal_id: self.goal_id,
            child_attempt: self.proposal_attempt?,
        })
    }

    pub(super) fn has_patch(&self) -> bool {
        self.proposal_attempt.is_some()
    }

    pub(super) fn can_review(&self) -> bool {
        self.has_patch()
            && self
                .patch_state
                .is_none_or(|state| state == EditState::Pending)
    }

    pub(super) fn can_cancel(&self) -> bool {
        matches!(self.status.as_str(), "queued" | "running")
            && self.reply.is_none()
            && self.suspension.is_none()
    }

    pub(super) fn cancel(&self, session: String) -> Call {
        Call::ChildCancel {
            session,
            goal_id: self.parent_goal,
            attempt: self.parent_attempt,
            child_goal_id: self.goal_id,
        }
    }

    pub(super) fn inspect(&self, session: String) -> Call {
        Call::SubAgentThread {
            session,
            goal_id: self.parent_goal,
            attempt: self.parent_attempt,
            child_goal_id: self.goal_id,
        }
    }
}

fn patch_label(
    patch: Option<EditState>,
    issue: Option<&str>,
    status: &str,
    suspension: Option<&str>,
) -> String {
    match patch {
        Some(EditState::Applied) => "Patch applied".into(),
        Some(EditState::Stale) => "Patch outdated".into(),
        Some(EditState::Rejected) => "Patch rejected".into(),
        Some(other) => other.label().into(),
        None if issue == Some("check_failed") => "Check failed".into(),
        None if issue == Some("patch_failed") => "Patch failed".into(),
        None => state(status, suspension),
    }
}

fn thread_detail(goal_id: i64, thread: SubAgentThread) -> String {
    let mut detail = format!(
        "Sub-agent {goal_id} · {}\n",
        patch_label(
            thread.patch_state,
            thread.patch_issue.as_deref(),
            &thread.status,
            thread.suspension.as_deref()
        )
    );
    for instruction in thread.steering {
        let state = if instruction.imported {
            "imported"
        } else {
            "queued"
        };
        let _ = writeln!(detail, "\nSteering ({state})\n{}", instruction.text);
    }
    if let Some(reply) = thread.reply {
        let _ = writeln!(detail, "\nResult\n{reply}");
    }
    detail
}
