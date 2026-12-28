//! Session lifecycle: opening, parking drafts, switching, the picker, and session editing.

use super::{identifier, App, ConnectionMode, Phase, SessionDraft, Submission, Switch, Unanswered};
use crate::{
    actions::Action, commands::CommandPanel, composer::Composer, connection::Connection, drafts,
    edits::Edits, sessions, sessions::Picker, view::Viewport,
};
use crossterm::{event::KeyCode, event::KeyEvent, event::KeyModifiers};
use rexy_protocol::{Call, SessionSummary};
use std::{io, path::PathBuf};

impl App {
    pub(super) fn open_reply(
        &mut self,
        session: String,
        recent: Option<rexy_protocol::RecentHistory>,
        connection: &Connection,
    ) -> io::Result<()> {
        let profile = self
            .opening_training_profile
            .take()
            .filter(|(target, _)| target == &session);
        self.park_draft();
        self.recover_draft(&session);
        self.requested_session = None;
        self.queue = self
            .interrupted_queue
            .take()
            .filter(|(owner, _)| owner == &session)
            .map(|(_, queue)| queue);
        self.return_palette = None;
        let session_id = session.clone();
        self.session = Some(session);
        self.refresh_slash();
        self.title = None;
        self.fallback_title = None;
        self.session_editor = None;
        self.conversation = None;
        self.result = None;
        self.result_stack.clear();
        self.status =
            profile.map(|(_, id)| format!("Training profile {id} is active in this session."));
        self.submission = Submission::Idle;
        self.current_model = None;
        self.context_window_tokens = None;
        self.current_provider = None;
        self.cancel_theme();
        self.models = None;
        self.cursor = 0;
        self.older = super::older::Older::default();
        self.unanswered.remove(&Unanswered::History);
        self.suspension_detail = None;
        self.scroll_through = 0;
        self.scroll_height = None;
        self.scroll_draft = None;
        self.viewport = Viewport::default();
        self.jump = None;
        self.search = None;
        self.context = None;
        self.transcript.clear();
        self.tasks.clear();
        self.work_goal = None;
        self.references = None;
        self.reference_target = None;
        self.clear_draft();
        self.commands = CommandPanel::default();
        self.edits = Edits::default();
        self.workspace_mode = None;
        self.permission_profile = None;
        self.unanswered.remove(&Unanswered::PermissionChange);
        self.access = None;
        self.suspended_children = 0;
        self.inline = None;
        self.presented.clear();
        self.access_sending = None;
        self.child_reviews.clear();
        self.update_question(None);
        self.delegation = None;
        self.verification = None;
        self.access_review = None;
        self.activity.reset();
        self.scroll = 0;
        self.paused = false;
        self.replaying = true;
        self.unanswered.remove(&Unanswered::Open);
        self.phase = Phase::Ready;
        self.following.reset();
        if let (Some(queue), Some(session)) = (&mut self.queue, &self.session) {
            queue.waiting = true;
            queue.failure = None;
            queue.status = None;
            connection.send(Call::SessionQueue {
                session: session.clone(),
            })?;
        }
        let subscribe = Call::Subscribe {
            session: session_id,
        };
        if let Some(window) = recent {
            self.restore_window(window, connection)?;
            // Subscribe first so a write racing the catch-up read is also announced.
            connection.send(subscribe)?;
            return self.refresh(connection);
        }
        self.refresh(connection)?;
        connection.send(subscribe)
    }

    fn restore_window(
        &mut self,
        window: rexy_protocol::RecentHistory,
        connection: &Connection,
    ) -> io::Result<()> {
        if window.earlier_through < 0
            || window.earlier_through > window.page.through
            || window.page.more
        {
            return Err(io::Error::other(
                "Server returned an invalid opening history window",
            ));
        }
        self.older.through = window.earlier_through;
        self.events(window.page, connection)?;
        if self.older.through > 0 {
            self.older.recover_message = self.pending_send.as_ref().map(|(id, _)| id.clone());
        }
        Ok(())
    }

    pub(super) fn persist_draft(&mut self) -> bool {
        let (Some(store), Some(info), Some(session)) =
            (&self.draft_store, &self.info, &self.session)
        else {
            return false;
        };
        let active = self.command_draft.as_ref().unwrap_or(&self.composer);
        let current = drafts::Saved::current(active, self.pending_send.as_ref());
        if current == self.saved_composer {
            return true;
        }
        match store.save(
            &info.workspace,
            session,
            self.saved_composer.as_ref(),
            current.as_ref(),
        ) {
            Ok(()) => {
                self.saved_composer = current;
                true
            }
            Err(error) => {
                self.error
                    .get_or_insert_with(|| format!("Could not save draft. {error}"));
                false
            }
        }
    }

    pub(super) fn park_draft(&mut self) -> Option<String> {
        self.restore_command_draft();
        self.persist_draft();
        let session = self.session.take()?;
        self.session_drafts.insert(
            session.clone(),
            SessionDraft {
                composer: std::mem::take(&mut self.composer),
                pending: self.pending_send.take(),
                saved: self.saved_composer.take(),
            },
        );
        Some(session)
    }

    pub(super) fn recover_draft(&mut self, session: &str) {
        if let Some(cached) = self.session_drafts.remove(session) {
            self.composer = cached.composer;
            self.pending_send = cached.pending;
            self.saved_composer = cached.saved;
            return;
        }
        let (Some(store), Some(info)) = (&self.draft_store, &self.info) else {
            return;
        };
        match store.load(&info.workspace, session) {
            Ok(Some(saved)) => {
                self.composer = Composer::from_draft(saved.text.clone(), saved.cursor);
                self.composer.images.clone_from(&saved.images);
                self.pending_send = saved.pending_id.clone().map(|id| (id, saved.text.clone()));
                self.saved_composer = Some(saved);
            }
            Ok(None) => {}
            Err(error) => self.error = Some(format!("Could not read draft. {error}")),
        }
    }

    pub(super) fn session_catalog(
        &mut self,
        mut sessions: Vec<SessionSummary>,
        connection: &Connection,
    ) -> io::Result<()> {
        self.unanswered.remove(&Unanswered::List);
        if self.session.is_none() {
            return self.open(
                sessions
                    .into_iter()
                    .next()
                    .map_or_else(|| "main".into(), |item| item.session),
                connection,
            );
        }
        // Opening an empty workspace session creates a catalog entry with no
        // activity. Do not anchor the picker to that row below the oldest work.
        sessions.retain(|item| {
            if item.activity_ms.is_some()
                || item.preview.is_some()
                || item.title.is_some()
                || item.fallback_title.is_some()
                || !item.tags.is_empty()
            {
                return true;
            }
            if self.session.as_ref() == Some(&item.session) {
                return !self
                    .command_draft
                    .as_ref()
                    .unwrap_or(&self.composer)
                    .text
                    .is_empty()
                    || self.pending_send.is_some()
                    || !self.transcript.is_empty();
            }
            if !item
                .session
                .strip_prefix("session-")
                .is_some_and(|id| id.len() == 10 && id.bytes().all(|c| c.is_ascii_hexdigit()))
            {
                return true;
            }
            if let Some(draft) = self.session_drafts.get(&item.session) {
                return !draft.composer.text.is_empty() || draft.pending.is_some();
            }
            match (&self.draft_store, &self.info) {
                (Some(store), Some(info)) => {
                    !matches!(store.load(&info.workspace, &item.session), Ok(None))
                }
                _ => true,
            }
        });
        self.show_sessions(sessions);
        Ok(())
    }

    pub(super) fn show_sessions(&mut self, sessions: Vec<SessionSummary>) {
        let position = sessions
            .iter()
            .position(|item| Some(&item.session) == self.session.as_ref())
            .unwrap_or_default();
        self.picker = Some(Picker {
            sessions,
            position,
            ..Picker::default()
        });
    }

    pub(super) fn open(&mut self, session: String, connection: &Connection) -> io::Result<()> {
        self.request_open(session, None, connection)
    }

    pub(super) fn request_open(
        &mut self,
        session: String,
        inherit_from: Option<String>,
        connection: &Connection,
    ) -> io::Result<()> {
        self.history_findings.clear();
        self.pending_findings = 0;
        self.error = None;
        self.unanswered.insert(Unanswered::Open);
        connection.send(Call::Open {
            session,
            inherit_from,
            recent: true,
        })
    }

    pub(super) fn observe_sent_draft(&mut self, message_id: &str) {
        if self.sending_prompt() {
            return;
        }
        if let Some((id, text)) = &self.pending_send {
            if id == message_id {
                let editor = self.command_draft.as_mut().unwrap_or(&mut self.composer);
                if editor.text == *text {
                    *editor = Composer::default();
                    self.refresh_slash();
                }
                self.pending_send = None;
            }
        }
    }

    pub(super) fn session_dialog_key(
        &mut self,
        key: KeyEvent,
        connection: &Connection,
    ) -> io::Result<()> {
        if self.search.is_some() {
            self.search_key(key, connection)?;
        } else if self.context.is_some() {
            self.context_key(key);
        } else {
            self.queue_key(key, connection)?;
        }
        if key.code == KeyCode::Esc && !self.has_surface() {
            self.palette = self.return_palette.take();
            self.refresh_slash();
        }
        Ok(())
    }

    pub(super) fn request_session_catalog(&mut self, connection: &Connection) -> io::Result<()> {
        if !self.unanswered.contains(&Unanswered::List) && !self.sending_prompt() {
            self.unanswered.insert(Unanswered::List);
            connection.send(Call::SessionCatalog)?;
        }
        Ok(())
    }

    pub(super) fn request_switch(&mut self, action: Action, arguments: &str) -> bool {
        let path = PathBuf::from(arguments);
        if !path.is_absolute() {
            self.error = Some("Enter an absolute workspace or endpoint path.".into());
            return false;
        }
        if matches!(action, Action::SwitchWorkspace) && self.mode == ConnectionMode::Attached {
            self.error = Some("Use /attach ENDPOINT to switch from an attached server.".into());
            return false;
        }
        self.switch = Some(if matches!(action, Action::Attach) {
            Switch::Endpoint(path)
        } else {
            Switch::Workspace(path)
        });
        true
    }

    pub(super) fn new_session(&mut self, connection: &Connection) -> io::Result<()> {
        if self.sending_prompt() || self.unanswered.contains(&Unanswered::Open) {
            return Ok(());
        }
        self.picker = None;
        self.return_palette = None;
        self.request_open(
            format!("session-{}", identifier(5)?),
            self.session.clone(),
            connection,
        )
    }

    pub(super) fn tag_active(
        &mut self,
        tag: &str,
        enabled: bool,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        if self.unanswered.contains(&Unanswered::SessionEdit) {
            return Ok(false);
        }
        if tag.is_empty() {
            let command = if enabled { "tag" } else { "untag" };
            self.error = Some(format!("Use /{command} NAME"));
            return Ok(false);
        }
        self.send_session_edit(
            Call::SessionTag {
                session,
                tag: tag.into(),
                enabled,
            },
            connection,
        )?;
        Ok(true)
    }

    pub(super) fn rename_active(
        &mut self,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        if self.unanswered.contains(&Unanswered::SessionEdit) {
            return Ok(false);
        }
        let text = if arguments.is_empty() {
            self.title.clone().unwrap_or_default()
        } else {
            arguments.into()
        };
        self.session_editor = Some(sessions::Editor::rename(session, text));
        if !arguments.is_empty() {
            self.submit_session_edit(connection)?;
        }
        Ok(true)
    }

    pub(super) fn session_editor_key(
        &mut self,
        key: KeyEvent,
        connection: &Connection,
    ) -> io::Result<()> {
        if self.unanswered.contains(&Unanswered::SessionEdit) {
            return Ok(());
        }
        match key.code {
            KeyCode::Esc => {
                self.session_editor = None;
                self.error = None;
            }
            KeyCode::Enter => self.submit_session_edit(connection)?,
            _ => {
                if let Some(editor) = &mut self.session_editor {
                    editor.key(key);
                }
            }
        }
        Ok(())
    }

    pub(super) fn submit_session_edit(&mut self, connection: &Connection) -> io::Result<()> {
        if let Some(call) = self
            .session_editor
            .as_ref()
            .and_then(sessions::Editor::request)
        {
            self.send_session_edit(call, connection)?;
        }
        Ok(())
    }

    pub(super) fn send_session_edit(
        &mut self,
        call: Call,
        connection: &Connection,
    ) -> io::Result<()> {
        if !self.unanswered.contains(&Unanswered::SessionEdit) {
            connection.send(call)?;
            self.unanswered.insert(Unanswered::SessionEdit);
            self.error = None;
        }
        Ok(())
    }

    pub(super) fn picker_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        let Some(picker) = &mut self.picker else {
            return Ok(());
        };
        let selected = picker.matches().get(picker.position).copied();
        if key.modifiers == KeyModifiers::CONTROL {
            if let Some(item) = selected {
                self.session_editor = match key.code {
                    KeyCode::Char('e') => Some(sessions::Editor::rename(
                        item.session.clone(),
                        item.title.clone().unwrap_or_default(),
                    )),
                    KeyCode::Char('t') => Some(picker.tag_editor(item)),
                    _ => None,
                };
            }
            return Ok(());
        }
        match key.code {
            KeyCode::F(5) => self.new_session(connection)?,
            KeyCode::Up => picker.position = picker.position.saturating_sub(1),
            KeyCode::Down => {
                picker.position =
                    (picker.position + 1).min(picker.matches().len().saturating_sub(1));
            }
            KeyCode::Esc => self.picker = None,
            KeyCode::Backspace => {
                picker.query.pop();
                picker.position = 0;
            }
            KeyCode::Enter => {
                let Some(item) = selected else {
                    return Ok(());
                };
                let session = item.session.clone();
                self.picker = None;
                self.return_palette = None;
                if self.session.as_ref() != Some(&session) {
                    self.open(session, connection)?;
                }
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::ALT) => {
                picker.insert(ch.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn run_share(
        &mut self,
        action: Action,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let call = match action {
            Action::ShareSession | Action::UnshareSession => {
                let Some(session) = self.session.clone() else {
                    return Ok(false);
                };
                if !PathBuf::from(arguments).is_absolute() {
                    self.error = Some("Enter an absolute workspace directory.".into());
                    return Ok(false);
                }
                Call::SessionShare {
                    session,
                    workspace: arguments.into(),
                    enabled: matches!(action, Action::ShareSession),
                }
            }
            Action::SharedCatalog => Call::SharedCatalog,
            Action::SharedRead if !arguments.is_empty() => Call::SharedRead {
                id: arguments.into(),
            },
            _ => {
                self.error = Some("Use /read-shared SNAPSHOT_ID".into());
                return Ok(false);
            }
        };
        connection.send(call)?;
        Ok(true)
    }
}
