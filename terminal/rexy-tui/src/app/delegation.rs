//! Operator commands for inspecting, reviewing and cancelling delegated work.

use super::App;
use crate::{actions::Action, connection::Connection};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use rexy_protocol::{Call, EditState};
use serde::Deserialize;
use serde_json::Value;
use std::{fmt::Write as _, io};

#[derive(Deserialize)]
struct Child {
    parent_goal: i64,
    parent_attempt: i64,
    proposal_attempt: Option<i64>,
    reply: Option<String>,
    goal_id: i64,
    status: String,
}

#[derive(Deserialize)]
struct SubAgentThread {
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
                self.show_result("Sub-agents", list_detail(children));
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
                child_goal_id,
                child_attempt,
                ..
            } if self.session.as_ref() == Some(session) => {
                let state: EditState = serde_json::from_value(result["state"].clone())?;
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

fn list_detail(children: Vec<Child>) -> String {
    let mut detail = String::new();
    if children.is_empty() {
        detail.push_str("No sub-agents.");
    }
    for child in children {
        let _ = writeln!(
            detail,
            "Sub-agent {} · {} · Parent {} · Attempt {}",
            child.goal_id, child.status, child.parent_goal, child.parent_attempt
        );
        let _ = writeln!(
            detail,
            "/inspect-sub-agent {} {} {}",
            child.parent_goal, child.parent_attempt, child.goal_id
        );
        if let Some(attempt) = child.proposal_attempt {
            let _ = writeln!(
                detail,
                "/inspect-sub-agent-proposal {} {} {} {attempt}",
                child.parent_goal, child.parent_attempt, child.goal_id
            );
        }
        if let Some(reply) = child.reply {
            let _ = writeln!(detail, "Advice · {reply}");
        } else if matches!(child.status.as_str(), "queued" | "running") {
            let _ = writeln!(
                detail,
                "/cancel-sub-agent {} {} {}",
                child.parent_goal, child.parent_attempt, child.goal_id
            );
        }
        detail.push('\n');
    }
    detail
}

fn thread_detail(goal_id: i64, thread: SubAgentThread) -> String {
    let mut detail = format!("Sub-agent {goal_id} · {}\n", thread.status);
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
