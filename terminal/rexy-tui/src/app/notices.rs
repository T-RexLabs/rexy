//! Server notices: dispatch of each reply to the request that asked for it.

use super::{identifier, usage_text, App, Phase, Submission, Unanswered};
use crate::{actions::Action, connection::Connection, connection::Notice};
use rexy_protocol::{Call, ModelChoices};
use serde_json::Value;
use std::{fmt::Write as _, io};

impl App {
    pub(crate) fn notice(&mut self, notice: Notice, connection: &Connection) -> io::Result<()> {
        let result = self.handle_notice(notice, connection);
        self.persist_draft();
        result
    }

    pub(super) fn handle_notice(
        &mut self,
        notice: Notice,
        connection: &Connection,
    ) -> io::Result<()> {
        match notice {
            Notice::Reply(Call::Improvement { session, request }, result) => {
                self.receive_improvement(&session, &request, &result, connection)
            }
            Notice::Rejected(Call::Improvement { session, request }, error) => {
                self.improvement_rejected(&session, &request, error);
                Ok(())
            }
            Notice::Reply(Call::Goal { session, request }, result) => {
                if self.session.as_ref() == Some(&session) {
                    self.goal_reply(
                        serde_json::from_value(result)?,
                        matches!(request, rexy_protocol::GoalCall::Status { .. }),
                    );
                }
                Ok(())
            }
            Notice::Progress(session) => self.progress(&session, connection),
            Notice::Reply(call, result) => self.reply(call, result, connection),
            Notice::Rejected(Call::Subscribe { .. }, _) => self.subscription_rejected(),
            Notice::Rejected(Call::Goal { .. }, error) if error.code == -32601 => {
                self.error = Some("This Rexy server does not support file checks.".into());
                Ok(())
            }
            Notice::Rejected(
                Call::Open {
                    session,
                    inherit_from,
                    recent: true,
                },
                error,
            ) if error.code == -32602 => {
                // Older protocol-7 servers reject unknown parameters before opening.
                connection.send(Call::Open {
                    session,
                    inherit_from,
                    recent: false,
                })
            }
            Notice::Rejected(
                Call::ModelCatalogSnapshot {
                    session,
                    generation,
                    ..
                },
                error,
            ) => self.model_snapshot_rejected(session, generation, error, connection),
            Notice::Rejected(Call::SessionCatalog, error) if error.code == -32601 => {
                connection.send(Call::List)
            }
            Notice::Rejected(Call::Earlier { session, through }, error) => {
                self.reject_earlier(&session, through, error.message);
                Ok(())
            }
            Notice::Rejected(Call::Events { session, after }, _)
                if self.session.as_ref() != Some(&session) || self.cursor != after =>
            {
                Ok(())
            }
            Notice::Rejected(call, error) => {
                self.rejected(call, error);
                Ok(())
            }
            Notice::Closed(reason) => {
                self.disconnected();
                self.error = Some(reason);
                Ok(())
            }
        }
    }

    fn rejected(&mut self, call: Call, error: rexy_protocol::RemoteError) {
        match call {
            Call::Events { .. } => {
                self.unanswered.remove(&Unanswered::History);
                self.disconnected();
            }
            Call::ToolOutput { session, sequence } => {
                if !self.accept_tool_output(&session, sequence) {
                    return;
                }
            }
            Call::Open { .. } | Call::SessionFork { .. } => {
                self.unanswered.remove(&Unanswered::Open);
                self.opening_training_profile = None;
            }
            Call::List | Call::SessionCatalog => {
                self.unanswered.remove(&Unanswered::List);
            }
            Call::SessionRename { .. } | Call::SessionTag { .. } => {
                self.unanswered.remove(&Unanswered::SessionEdit);
            }
            Call::SessionQueue { ref session } | Call::QueueRevise { ref session, .. }
                if self.session.as_ref() == Some(session) =>
            {
                if let Some(queue) = &mut self.queue {
                    queue.waiting = false;
                    if queue.editor.is_some() {
                        queue.stale |=
                            error.code == -32004 || matches!(call, Call::SessionQueue { .. });
                    }
                    queue.failure = Some(error.message);
                    return;
                }
            }
            Call::Children { .. }
            | Call::SharedRead { .. }
            | Call::SubAgentThread { .. }
            | Call::SubAgentProposal { .. }
                if self.result.is_none() =>
            {
                self.result = self.result_stack.pop();
            }
            Call::SessionPermissions { session, .. } => {
                if self.session.as_ref() != Some(&session) {
                    return;
                }
                self.unanswered.remove(&Unanswered::PermissionChange);
            }
            Call::AccessDecide { session, id, .. }
                if self.session.as_ref() == Some(&session)
                    && self.access_sending.as_ref() == Some(&id) =>
            {
                self.access_sending = None;
                self.access = None;
            }
            Call::CommandDecide { .. } => self.commands.deciding = false,
            Call::EditDecide { .. } => self.edits.deciding = false,
            Call::TaskEdits {
                session,
                source,
                before,
            } => {
                let message = if error.code == -32601 || error.code == -32600 {
                    "Task edits are unavailable on this server. Use F3 for session edit review."
                        .into()
                } else {
                    error.message
                };
                let _ = self.task_edits_reply(&session, source, before, Err(message));
                return;
            }
            Call::EditDiff { session, id } if self.session.as_deref() == Some(&session) => {
                self.edits.save_diff(id, None);
            }
            Call::Send { .. }
            | Call::SendImages { .. }
            | Call::SendAfter { .. }
            | Call::OperatorCommand { .. } => {
                self.submission = Submission::Idle;
            }
            Call::ModelCatalog { .. } => {
                self.unanswered.remove(&Unanswered::ModelCatalog);
                self.models = None;
            }
            Call::ModelSelect { .. } => {
                self.unanswered.remove(&Unanswered::ModelSelect);
                if let Some(picker) = &mut self.models {
                    picker.saving = false;
                    picker.failure = Some(error.message);
                    return;
                }
            }
            Call::References { .. } => self.reference_target = None,
            Call::Initialize { .. } => {
                self.disconnected();
            }
            _ => {}
        }
        self.error = Some(error.message);
    }

    #[allow(clippy::too_many_lines, reason = "Route every reply in one match")]
    pub(super) fn reply(
        &mut self,
        call: Call,
        mut result: Value,
        connection: &Connection,
    ) -> io::Result<()> {
        match call {
            Call::DesktopFacts { .. }
            | Call::KnowledgeBrowse { .. }
            | Call::KnowledgeApply { .. }
            | Call::DesktopSaveNote { .. }
            | Call::DesktopTimings { .. }
            | Call::SendLibrary { .. }
            | Call::Library { .. }
            | Call::SendControls { .. }
            | Call::Control { .. }
            | Call::SendCheckbox { .. }
            | Call::Checkbox { .. }
            | Call::Goal { .. }
            | Call::Improvement { .. }
            | Call::EditHistory { .. }
            | Call::EditChanges { .. }
            | Call::EditUndo { .. }
            | Call::EditCheckBase { .. } => {}
            call @ (Call::HistorySearch { .. }
            | Call::HistoryRead { .. }
            | Call::HistorySend { .. }) => self.history_search_reply(&call, result)?,
            call @ (Call::Children { .. }
            | Call::SubAgentThread { .. }
            | Call::SubAgentProposal { .. }
            | Call::SubAgentProposalDecide { .. }
            | Call::ChildCancel { .. }) => {
                self.delegation_reply(&call, result)?;
            }
            Call::Initialize { .. } => {
                self.accept_server(serde_json::from_value(result)?, connection)?;
            }
            Call::List => self.legacy_session_catalog(result, connection)?,
            Call::SessionCatalog => {
                self.session_catalog(serde_json::from_value(result)?, connection)?;
            }
            Call::SessionTag {
                session,
                tag,
                enabled,
            } => {
                self.tag_reply(&session, &tag, enabled, result["changed"] == true);
            }
            Call::ExtensionCatalog => {
                let entries: Vec<rexy_protocol::Extension> = serde_json::from_value(result)?;
                self.extension_catalog(&entries);
            }
            call @ (Call::Permissions
            | Call::SessionPermissions { .. }
            | Call::PermissionsUntrust { .. }
            | Call::PermissionsForget { .. }) => {
                self.permissions_reply(call, result)?;
            }
            Call::References { prefix } => {
                self.reference_reply(&prefix, serde_json::from_value(result)?);
            }
            Call::Open { session, .. } => {
                let recent = result
                    .get_mut("recent")
                    .map(|value| serde_json::from_value(value.take()))
                    .transpose()?;
                self.open_reply(session, recent, connection)?;
                self.current_model = result["model"].as_str().map(str::to_owned);
                self.current_provider = result["model_provider"].as_str().map(str::to_owned);
            }
            Call::Answer {
                session, question, ..
            } => {
                if self.session.as_ref() == Some(&session) {
                    if self
                        .question
                        .as_ref()
                        .is_some_and(|open| open.sequence == question)
                    {
                        self.update_question(None);
                    }
                    self.refresh(connection)?;
                }
            }
            Call::SessionFork { target, .. } => self.open_reply(target, None, connection)?,
            Call::SessionRoadmap { session, .. } => {
                if self.session.as_deref() == Some(&session) && !self.has_surface() {
                    self.show_roadmap(&result["roadmap"]);
                }
            }
            Call::SessionUsage { session } => {
                if self.session.as_deref() == Some(&session) && !self.has_surface() {
                    let usage: rexy_protocol::UsageReport = serde_json::from_value(result)?;
                    self.show_result("Session usage", usage_text(&usage));
                }
            }
            Call::SessionContext { session } => {
                self.context_reply(&session, result)?;
            }
            Call::SessionRename { session, .. } => self.rename_reply(&session, &result),
            Call::ModelCatalogSnapshot {
                session,
                generation,
                ..
            } => {
                self.model_snapshot_reply(&session, generation, serde_json::from_value(result)?);
            }
            Call::ModelCatalog { session } => {
                self.unanswered.remove(&Unanswered::ModelCatalog);
                let choices: ModelChoices = serde_json::from_value(result)?;
                if self.session.as_ref() == Some(&session) {
                    if let Some(picker) = self.models.as_mut() {
                        picker.load(choices);
                    }
                }
            }
            call @ (Call::AccessDecide { .. }
            | Call::SessionMode { .. }
            | Call::KnowledgeInit { .. }
            | Call::SessionDelegation { .. }
            | Call::SessionVerification { .. }
            | Call::ModelSelect { .. }) => {
                self.session_policy_reply(call, result, connection)?;
            }
            Call::Send { .. }
            | Call::SendImages { .. }
            | Call::SendAfter { .. }
            | Call::OperatorCommand { .. } => {
                self.send_reply(&result, connection)?;
            }
            call @ (Call::SessionQueue { .. } | Call::QueueRevise { .. }) => {
                self.queue_reply(call, result, connection)?;
            }
            Call::Events { session, after } => {
                if self.session.as_ref() == Some(&session) && self.cursor == after {
                    self.history_reply(result, connection)?;
                }
            }
            Call::Earlier { session, through } => {
                if self.session.as_ref() == Some(&session) && self.older.accepts(through) {
                    self.earlier_reply(serde_json::from_value(result)?, connection)?;
                }
            }
            Call::Subscribe { session } => self.subscribed(&session),
            Call::ToolOutput { session, sequence } => {
                self.tool_output_reply(&session, sequence, result)?;
            }
            call @ (Call::CommandDecide { .. }
            | Call::CommandOutput { .. }
            | Call::EditDecide { .. }
            | Call::EditRevert { .. }
            | Call::EditDiff { .. }) => self.review_reply(call, result, connection)?,
            Call::TaskEdits {
                session,
                source,
                before,
            } => {
                self.task_edits_reply(&session, source, before, Ok(result))?;
            }
            call @ (Call::SessionShare { .. } | Call::SharedCatalog | Call::SharedRead { .. }) => {
                self.share_reply(&call, result)?;
            }
            Call::Interrupt { .. } => {
                if result["accepted"] == true {
                    self.paused = true;
                    self.phase = if self.phase == Phase::Running {
                        Phase::Pausing
                    } else {
                        Phase::Paused
                    };
                    self.refresh(connection)?;
                }
            }
            Call::Resume { .. } => {
                if result["accepted"] == true {
                    self.paused = false;
                    self.phase = Phase::Queued;
                    self.refresh(connection)?;
                }
            }
            call @ (Call::MemorySearch { .. }
            | Call::MemorySave { .. }
            | Call::MemoryForget { .. }
            | Call::MemoryShare { .. }) => self.memory_reply(call, result)?,
        }
        Ok(())
    }

    pub(super) fn goal_reply(&mut self, reply: rexy_protocol::GoalReply, details: bool) {
        let goals = match reply {
            rexy_protocol::GoalReply::Capabilities { unavailable } => {
                self.show_result(
                    "File checks",
                    unavailable.unwrap_or_else(|| "Workspace file checks are available.".into()),
                );
                return;
            }
            rexy_protocol::GoalReply::List { goals } => goals,
            rexy_protocol::GoalReply::Status { goal } => vec![goal],
        };
        if goals.is_empty() {
            self.show_result("File checks", "No checks in this session.".into());
            return;
        }
        let mut text = String::new();
        for goal in goals {
            let status = match goal.status.as_str() {
                "completed" => "Pass",
                "failed" => "Fail",
                "needs_review" => "Needs review",
                status => status,
            };
            let revision = goal.revision.as_deref().unwrap_or(&goal.contract_digest);
            let _ = writeln!(
                text,
                "#{}  {}  {status}  ·  workspace.file {revision}",
                goal.id, goal.path
            );
            if details {
                let _ = writeln!(text, "Contract digest  {}", goal.contract_digest);
                if let Some(digest) = goal.verifier_digest {
                    let _ = writeln!(text, "Checker digest  {digest}");
                }
                if let Some(digest) = goal.observation_digest {
                    let _ = writeln!(text, "Observation digest  {digest}");
                }
            }
            if let Some(reason) = goal.diagnostic {
                let _ = writeln!(text, "  {}", reason.replace('_', " "));
            }
        }
        text.push_str("\nUse /goals to refresh, or /goals ID to inspect one check.");
        self.show_result("File checks", text);
    }

    pub(super) fn file_goal(
        &mut self,
        action: Action,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        let request = match action {
            Action::VerifyFile if arguments == "status" => rexy_protocol::GoalCall::Capabilities,
            Action::VerifyFile => {
                let Ok(file) = serde_json::from_str(arguments) else {
                    self.error =
                        Some(r#"Use /verify-file {"path":"FILE","expected":"TEXT"}"#.into());
                    return Ok(false);
                };
                rexy_protocol::GoalCall::Check {
                    key: identifier(16)?,
                    file,
                }
            }
            _ if arguments.is_empty() => rexy_protocol::GoalCall::List,
            _ => {
                let Ok(id) = arguments.parse() else {
                    self.error = Some("Use /goals ID with the number of a file check.".into());
                    return Ok(false);
                };
                rexy_protocol::GoalCall::Status { id }
            }
        };
        connection.send(Call::Goal { session, request })?;
        Ok(true)
    }

    pub(super) fn local_notice(&mut self, text: String) {
        self.status = Some(text);
    }
}
