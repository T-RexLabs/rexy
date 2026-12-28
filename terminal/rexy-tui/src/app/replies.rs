//! Replies to session, share, permission, and workspace-policy requests.

use super::{App, ConnectionMode, Phase, ResultView, Submission, Unanswered};
use crate::{composer::Composer, connection::Connection, history::Context, sessions};
use rexy_protocol::{Call, EventPage, ServerInfo, SessionSummary, VERSION};
use serde_json::Value;
use std::{fmt::Write as _, io};

impl App {
    pub(super) fn send_reply(&mut self, reply: &Value, connection: &Connection) -> io::Result<()> {
        let added = reply["added"] == true;
        self.submission = if added {
            Submission::Acknowledged
        } else {
            Submission::Idle
        };
        self.composer = Composer::default();
        self.pending_send = None;
        self.restore_command_draft();
        self.follow_latest();
        if added && !self.paused && matches!(self.phase, Phase::Ready | Phase::Stopped(_)) {
            self.suspension_detail = None;
            self.phase = Phase::Starting;
        }
        self.refresh(connection)
    }

    pub(super) fn legacy_session_catalog(
        &mut self,
        result: Value,
        connection: &Connection,
    ) -> io::Result<()> {
        let ids: Vec<String> = serde_json::from_value(result)?;
        let sessions = ids
            .into_iter()
            .map(|session| SessionSummary {
                session,
                tags: Vec::new(),
                title: None,
                fallback_title: None,
                preview: None,
                activity_ms: None,
            })
            .collect();
        // Legacy lists have no activity metadata to distinguish empty sessions.
        if self.session.is_some() {
            self.unanswered.remove(&Unanswered::List);
            self.show_sessions(sessions);
            return Ok(());
        }
        self.session_catalog(sessions, connection)
    }

    pub(super) fn context_reply(&mut self, session: &str, result: Value) -> io::Result<()> {
        if self.session.as_deref() == Some(session) && !self.has_surface() {
            self.context = Some(Context {
                report: serde_json::from_value(result)?,
                position: 0,
            });
        }
        Ok(())
    }

    pub(super) fn rename_reply(&mut self, session: &str, result: &Value) {
        self.unanswered.remove(&Unanswered::SessionEdit);
        let title = result["title"].as_str();
        if self.session.as_deref() == Some(session) {
            self.title = title.map(str::to_owned);
        }
        if let Some(picker) = &mut self.picker {
            picker.update(session, |item| item.title = title.map(str::to_owned));
        }
        if self
            .session_editor
            .as_ref()
            .is_some_and(|editor| editor.session == session && editor.tags.is_none())
        {
            self.session_editor = None;
            if self.picker.is_none() {
                self.return_palette = None;
            }
        }
        self.error = None;
        self.local_notice("Session renamed.".into());
    }

    pub(super) fn tag_reply(&mut self, session: &str, tag: &str, enabled: bool, changed: bool) {
        self.unanswered.remove(&Unanswered::SessionEdit);
        if let Some(picker) = &mut self.picker {
            picker.update(session, |item| {
                sessions::update_tags(&mut item.tags, tag, enabled);
            });
        }
        if let Some(editor) = self
            .session_editor
            .as_mut()
            .filter(|editor| editor.session == session)
        {
            editor.tag_saved(tag, enabled);
        }
        if self.session.as_deref() == Some(session) && changed {
            let action = if enabled { "Added" } else { "Removed" };
            self.local_notice(format!("{action} session tag {tag}."));
        }
        self.error = None;
    }

    pub(super) fn history_reply(
        &mut self,
        result: Value,
        connection: &Connection,
    ) -> io::Result<()> {
        self.unanswered.remove(&Unanswered::History);
        self.events(serde_json::from_value(result)?, connection)?;
        if self.following.take_missed() {
            self.request_events(connection)?;
        }
        Ok(())
    }

    pub(super) fn session_policy_reply(
        &mut self,
        call: Call,
        result: Value,
        connection: &Connection,
    ) -> io::Result<()> {
        match call {
            Call::AccessDecide {
                session,
                id,
                approve,
            } => {
                if self.session.as_ref() == Some(&session) {
                    if result["accepted"] == true
                        && self.access.as_ref().is_some_and(|request| request.id == id)
                    {
                        let message = match (self.delegated_access(), approve) {
                            (true, true) => "Delegation approved",
                            (true, false) => "Continuing alone",
                            (false, true) => "Access allowed once",
                            (false, false) => "Access denied",
                        };
                        self.local_notice(message.into());
                    }
                    self.refresh(connection)?;
                }
            }
            Call::SessionMode { session, .. } => {
                if self.session.as_ref() == Some(&session) {
                    self.workspace_mode = Some(serde_json::from_value(result)?);
                }
            }
            Call::KnowledgeInit { .. } => {
                let created: bool = serde_json::from_value(result["created"].clone())?;
                let notice = if created {
                    "Knowledge enabled. Save notes in knowledge/."
                } else {
                    "Knowledge is already enabled in knowledge/."
                };
                self.local_notice(notice.into());
            }
            Call::SessionDelegation { .. } => {
                let mode: rexy_protocol::DelegationMode =
                    serde_json::from_value(result["mode"].clone())?;
                self.delegation = Some(mode);
                self.local_notice(format!(
                    "Sub-agent delegation is {} for this session.",
                    mode.name()
                ));
            }
            Call::SessionVerification { enabled, .. } => {
                self.verification = Some(enabled);
                let setting = if enabled { "on" } else { "off" };
                self.local_notice(format!("Task verification {setting} for this session."));
            }
            Call::ModelSelect { session, model, .. } => {
                self.model_select_reply(&session, model, &result);
                self.refresh(connection)?;
            }
            _ => return Err(io::Error::other("Unexpected session policy reply")),
        }
        Ok(())
    }

    pub(super) fn share_reply(&mut self, call: &Call, result: Value) -> io::Result<()> {
        let text = match call {
            Call::SessionShare { enabled: true, .. } => format!(
                "Shared transcript {}",
                result["id"].as_str().unwrap_or_default()
            ),
            Call::SessionShare { enabled: false, .. } if result["removed"] == true => {
                "Revoked the shared transcript.".into()
            }
            Call::SessionShare { .. } => "No shared transcript to revoke.".into(),
            Call::SharedCatalog => {
                let shares = serde_json::from_value(result)?;
                self.result = Some(ResultView {
                    choices: None,
                    title: "Shared sessions",
                    text: "No transcripts shared with this workspace.".into(),
                    scroll: 0,
                    shares,
                    profile_cursor: None,
                    suggestion: None,
                    improvement_actions: crate::improvements::Actions::default(),
                    task_source: None,
                    task_edits: None,
                    proposal: None,
                });
                return Ok(());
            }
            Call::SharedRead { .. } => {
                let snapshot: rexy_protocol::SharedTranscript = serde_json::from_value(result)?;
                let mut text = format!(
                    "Shared snapshot of {} from {}",
                    snapshot.share.session, snapshot.share.workspace
                );
                for message in snapshot.messages {
                    let sender = if message.assistant { "Rexy" } else { "User" };
                    let _ = write!(text, "\n\n{sender}\n{}", message.text);
                }
                text
            }
            _ => return Err(io::Error::other("Invalid shared transcript reply")),
        };
        match call {
            Call::SharedRead { .. } => self.show_result("Shared transcript", text),
            _ => self.local_notice(text),
        }
        Ok(())
    }

    /// Sends `/permissions` to the server, or reports how to use it.
    pub(super) fn permissions(
        &mut self,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.as_deref() else {
            return Ok(false);
        };
        match crate::permissions::call(session, arguments) {
            Ok(call) => {
                connection.send(call)?;
                Ok(true)
            }
            Err(usage) => {
                self.error = Some(usage);
                Ok(false)
            }
        }
    }

    pub(super) fn permissions_reply(&mut self, call: Call, result: Value) -> io::Result<()> {
        if let Call::PermissionsUntrust { program } = call {
            if result["changed"] == true {
                self.status = Some(format!("Removed workspace trust for {program}."));
            } else {
                self.error = Some(format!(
                    "No workspace trust for {program}. See /permissions."
                ));
            }
            return Ok(());
        }
        if let Call::PermissionsForget { rule } = call {
            if result["changed"] == true {
                self.status = Some(format!("Removed allow rule \"{rule}\"."));
            } else {
                self.error = Some(format!("No saved rule \"{rule}\". See /permissions."));
            }
            return Ok(());
        }
        let info: rexy_protocol::PermissionsInfo = serde_json::from_value(result)?;
        if let Call::SessionPermissions { session, .. } = call {
            if self.session.as_ref() != Some(&session) {
                return Ok(());
            }
            self.permission_profile = info.profile;
            // A delayed save must not reopen a dismissed picker.
            if self.unanswered.remove(&Unanswered::PermissionChange)
                && self
                    .result
                    .as_ref()
                    .and_then(|view| view.profile_cursor)
                    .is_none()
            {
                return Ok(());
            }
        }
        self.show_result("Permissions", crate::permissions::text(&info));
        if let Some(view) = &mut self.result {
            view.profile_cursor = crate::permissions::PROFILES
                .iter()
                .position(|(profile, _)| Some(*profile) == info.profile);
        }
        Ok(())
    }

    pub(super) fn extension_catalog(&mut self, entries: &[rexy_protocol::Extension]) {
        let text = if entries.is_empty() {
            "No extensions enabled.".into()
        } else {
            entries
                .iter()
                .map(|entry| format!("{}:{}  {}", entry.kind, entry.name, entry.detail))
                .collect::<Vec<_>>()
                .join("\n")
        };
        self.show_result("Extensions", text);
    }

    pub(super) fn memory_reply(&mut self, call: Call, result: Value) -> io::Result<()> {
        match call {
            Call::MemorySearch { .. } => {
                let items: Vec<rexy_protocol::MemoryItem> = serde_json::from_value(result)?;
                let summary = if items.is_empty() {
                    "No matching memories.".into()
                } else {
                    items
                        .into_iter()
                        .map(|item| {
                            format!("{} (revision {})\n{}", item.key, item.revision, item.text)
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n")
                };
                self.show_result("Workspace memory", summary);
            }
            Call::MemorySave { key, .. } => self.local_notice(format!("Saved memory {key}.")),
            Call::MemoryForget { key } => {
                let action = if result["removed"] == true {
                    "Removed"
                } else {
                    "Could not find"
                };
                self.local_notice(format!("{action} memory {key}."));
            }
            Call::MemoryShare { key, enabled, .. } => {
                let action = if result["changed"] != true {
                    "No change for"
                } else if enabled {
                    "Shared"
                } else {
                    "Revoked access to"
                };
                self.local_notice(format!("{action} memory {key}."));
            }
            _ => return Err(io::Error::other("Invalid memory reply")),
        }
        Ok(())
    }

    pub(super) fn accept_server(
        &mut self,
        info: ServerInfo,
        connection: &Connection,
    ) -> io::Result<()> {
        if info.version != VERSION {
            return Err(io::Error::other("Rexy protocol version is incompatible"));
        }
        if self
            .info
            .as_ref()
            .is_some_and(|previous| previous.workspace != info.workspace)
        {
            self.disconnected();
            self.error = Some("The endpoint now serves a different workspace.".into());
            return Ok(());
        }
        self.info = Some(info);
        if let Some(session) = self.requested_session.clone() {
            self.open(session, connection)?;
        } else {
            connection.send(Call::List)?;
        }
        if let (false, Some(store), Some(info)) = (
            self.mode == ConnectionMode::Attached,
            &self.recent_workspaces,
            &self.info,
        ) {
            // History is best effort; failing to save it must not prevent a connection.
            let _ = store.remember(&info.workspace);
        }
        Ok(())
    }

    pub(super) fn update_workspace_policy(&mut self, page: &mut EventPage) {
        if let (Some(info), Some(sandbox)) = (self.info.as_mut(), page.sandbox.take()) {
            info.commands_unavailable.clone_from(&sandbox.unavailable);
            info.sandbox = sandbox;
        }
        self.workspace_mode = page.mode;
        self.permission_profile = page.permission_profile;
        if let Some(request) = &self.access {
            let replaced = page
                .access
                .as_ref()
                .is_none_or(|next| next.id != request.id);
            if replaced && self.access_sending.is_none() && !page.more {
                self.status = Some("Review ended or was resolved elsewhere.".into());
            }
        }
        self.access = page.access.take();
        if self.access.as_ref().map(|request| &request.id) != self.access_sending.as_ref() {
            self.access_sending = None;
        }
        if self
            .access_review
            .as_ref()
            .is_some_and(|(id, _)| self.access.as_ref().is_none_or(|request| &request.id != id))
        {
            self.access_review = None;
        }
        self.title = page.title.take();
        self.fallback_title = page.fallback_title.take();
    }
}
