//! Edit and command review: reply handling, applied-edit links, and reverting.

use super::{identifier, App, Line, LineKind, MessageMetadata};
use crate::{connection::Connection, diff::Preview, edits::Action as EditAction};
use rexy_protocol::Call;
use serde_json::Value;
use std::io;

impl App {
    pub(super) fn review_reply(
        &mut self,
        call: Call,
        result: Value,
        connection: &Connection,
    ) -> io::Result<()> {
        match call {
            Call::CommandDecide {
                session,
                id,
                decision,
                ..
            } => {
                if self.session.as_ref() != Some(&session) {
                    return Ok(());
                }
                if result["accepted"] == true {
                    use rexy_protocol::CommandDecision;
                    let message = match decision {
                        CommandDecision::Approve => "Approved once",
                        CommandDecision::Reject => "Rejected",
                        CommandDecision::Withdraw => "Withdrawn",
                        CommandDecision::Cancel => "Cancellation requested",
                        _ => "Approved with saved permission",
                    };
                    self.local_notice(format!("Command #{id} · {message}"));
                }
                self.commands.deciding = false;
                self.error = None;
                self.refresh(connection)?;
            }
            Call::CommandOutput { session, id } => {
                if self.session.as_deref() == Some(&session) {
                    self.commands
                        .save_output(id, serde_json::from_value(result)?);
                }
            }
            Call::EditDecide { session, .. } => {
                if self.session.as_ref() != Some(&session) {
                    return Ok(());
                }
                self.edits.deciding = false;
                self.error = None;
                self.refresh(connection)?;
            }
            Call::EditRevert { session, .. } => {
                if self.session.as_deref() == Some(&session) {
                    self.error = None;
                    self.status = Some(format!(
                        "Reverse edit #{} prepared. Review it before applying.",
                        result["id"]
                    ));
                    if let Some(id) = result["id"].as_i64() {
                        self.edits.open_prepared(id);
                    }
                    self.refresh(connection)?;
                }
            }
            Call::EditDiff { session, id } => {
                if self.session.as_deref() == Some(&session) {
                    self.edits.save_diff(id, serde_json::from_value(result)?);
                }
            }
            _ => return Err(io::Error::other("Invalid review reply")),
        }
        Ok(())
    }

    pub(super) fn add_edit_diff(
        &mut self,
        diff: Option<String>,
        id: Option<i64>,
        sequence: i64,
        anchor: i64,
    ) {
        if let Some(diff) = diff {
            let anchor = self.activity.tool_turn(sequence).unwrap_or(anchor);
            let preview = Preview::parse(&diff, id);
            let mut line = Line::message(
                sequence,
                anchor,
                LineKind::AppliedEdit,
                diff,
                MessageMetadata::default(),
            );
            line.edit = Some(preview);
            self.transcript.push(line);
        }
    }

    pub(super) fn open_applied_edit(&mut self, id: i64, connection: &Connection) -> io::Result<()> {
        let preview = self
            .transcript
            .iter()
            .filter_map(|line| line.edit.as_ref())
            .find(|preview| preview.id == Some(id));
        if preview.is_some()
            || self
                .transcript
                .iter()
                .any(|line| line.delegated_edit == Some(id))
        {
            let path = preview
                .and_then(|item| item.patch.path())
                .map(str::to_owned);
            let action = self.edits.open_applied(id, path);
            self.edit_action(action, connection)?;
        }
        Ok(())
    }

    pub(super) fn edit_action(
        &self,
        action: EditAction,
        connection: &Connection,
    ) -> io::Result<()> {
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        let call = match action {
            EditAction::None => return Ok(()),
            EditAction::Fetch(id) => Call::EditDiff {
                session: session.clone(),
                id,
            },
            EditAction::Decide {
                id,
                digest,
                approve,
            } => Call::EditDecide {
                session: session.clone(),
                id,
                digest,
                approve,
            },
        };
        connection.send(call)
    }

    pub(super) fn revert_edit(
        &mut self,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let (Some(session), Ok(id)) = (self.session.clone(), arguments.parse::<i64>()) else {
            self.error = Some("Use /revert-edit ID with an applied edit in this session.".into());
            return Ok(false);
        };
        connection.send(Call::EditRevert {
            session,
            id,
            request: identifier(16)?,
        })?;
        Ok(true)
    }
}
