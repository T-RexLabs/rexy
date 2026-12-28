//! Composer actions: editing, completion, sending prompts, and the submit hook.

use super::{clean, identifier, App, LineKind, Phase, Submission, Unanswered};
use crate::{
    actions, composer, composer::Composer, connection::Connection, references,
    references::Suggestion, references::Target, ui::Submit,
};
use crossterm::{event::KeyCode, event::KeyEvent, event::KeyModifiers};
use rexy_protocol::{Call, ImprovementCall, Reference};
use std::io;

impl App {
    pub(super) fn reference_reply(&mut self, prefix: &str, entries: Vec<Reference>) {
        let Some(target) = self.reference_target.take() else {
            return;
        };
        if target.prefix != prefix
            || Target::at(&self.composer.text, self.composer.cursor).as_ref() != Some(&target)
            || self.picker.is_some()
            || self.session_editor.is_some()
            || self.palette.is_some()
            || self.theme_picker.is_some()
            || self.search.is_some()
            || self.context.is_some()
            || self.queue.is_some()
            || self.show_workspace
            || self.commands.visible
            || self.edits.visible
            || self.activity.position.is_some()
        {
            return;
        }
        let mut entries: Vec<_> = entries
            .into_iter()
            .filter(|entry| !entry.path.contains('"'))
            .collect();
        match entries.len() {
            0 => self.error = Some("No matching workspace references.".into()),
            1 => self.insert_suggestion(&target, &Target::insertion(&entries.remove(0))),
            _ => {
                self.references = Some(references::Picker {
                    title: "Workspace files",
                    target,
                    entries: entries.iter().map(Suggestion::reference).collect(),
                    position: 0,
                });
            }
        }
    }

    pub(super) fn insert_suggestion(&mut self, target: &Target, insertion: &str) {
        if !self.composer.replace(target.start..target.end, insertion) {
            self.error = Some("Message limit is 4 KiB".into());
            return;
        }
        self.error = None;
    }

    pub(super) fn reference_key(&mut self, key: KeyCode) {
        let Some(picker) = &mut self.references else {
            return;
        };
        match key {
            KeyCode::Up => picker.position = picker.position.saturating_sub(1),
            KeyCode::Down => picker.position = (picker.position + 1).min(picker.entries.len() - 1),
            KeyCode::Esc => self.references = None,
            KeyCode::Enter => {
                if let Some(picker) = self.references.take() {
                    let insertion = &picker.entries[picker.position].insertion;
                    self.insert_suggestion(&picker.target, insertion);
                }
            }
            _ => {}
        }
    }

    pub(super) fn recall_prompt(&mut self) -> bool {
        // Do not replace a pending send or an existing draft.
        if self.sending_prompt()
            || self
                .command_draft
                .as_ref()
                .is_some_and(|draft| !draft.text.is_empty())
            || (!self.composer.text.is_empty() && self.composer.text.trim() != "/recall-prompt")
        {
            self.error = Some("Clear or send the current draft before recalling a prompt.".into());
            return false;
        }
        if let Some(prompt) = self
            .transcript
            .iter()
            .rev()
            .find(|line| line.kind == LineKind::User)
        {
            self.composer = Composer::at_end(prompt.text.clone());
            self.slash = None;
            self.command_draft = None;
            self.persist_draft();
        } else {
            self.error = Some("No sent prompt to recall.".into());
        }
        // The caller must preserve the composer instead of clearing it.
        false
    }

    pub(super) fn copy_reply(&mut self) -> bool {
        let Some(reply) = self
            .transcript
            .iter()
            .rev()
            .find(|line| line.kind == LineKind::Assistant)
        else {
            self.error = Some("No saved assistant reply to copy.".into());
            return false;
        };
        match crate::clipboard::copy(&reply.text) {
            Ok(message) => {
                self.status = Some(message.into());
                true
            }
            Err(error) => {
                self.error = Some(format!("Could not copy reply: {error}"));
                false
            }
        }
    }

    pub(super) fn editor_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        if !composer::is_line_break(key)
            && !key
                .modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
            && !self.sending_prompt()
            && self.slash_key(key.code, connection)?
        {
            return Ok(());
        }
        match key.code {
            KeyCode::BackTab | KeyCode::Tab
                if key.code == KeyCode::BackTab || key.modifiers == KeyModifiers::SHIFT =>
            {
                self.switch_mode(connection)?;
            }
            KeyCode::F(1) if self.info.is_some() => self.show_workspace = true,
            KeyCode::F(2) if self.session.is_some() => self.commands.open(),
            KeyCode::F(3) if self.session.is_some() => self.edits.open(),
            KeyCode::F(6) if self.improvement_suggestion.is_some() => {
                if let Some(id) = self.improvement_suggestion {
                    self.request_improvement(ImprovementCall::ReviewSuggestion { id }, connection)?;
                }
            }
            KeyCode::F(8) if self.session.is_some() => {
                self.roadmap_command("", connection)?;
            }
            KeyCode::Up | KeyCode::Down if key.modifiers == KeyModifiers::ALT => {
                if key.code == KeyCode::Up && self.older.through > 0 {
                    self.defer_history(super::older::Pending::PreviousTurn, connection)?;
                } else {
                    self.navigate_turn(key.code == KeyCode::Down);
                }
            }
            KeyCode::Char('i') if key.modifiers == KeyModifiers::ALT => {
                if let Some(sequence) = self.viewport.last_summary() {
                    self.activity.toggle_summary(sequence);
                }
            }
            KeyCode::Char('t') if key.modifiers == KeyModifiers::ALT => {
                if let Some(turn) = self.viewport.last_activity() {
                    self.toggle_activity(turn, connection)?;
                }
            }
            KeyCode::Char('d')
                if key.modifiers == KeyModifiers::ALT && self.viewport.last_edit().is_some() =>
            {
                if let Some(id) = self.viewport.last_edit() {
                    self.open_applied_edit(id, connection)?;
                }
            }
            KeyCode::PageUp => self.scroll_transcript(false, 8),
            KeyCode::PageDown => self.scroll_transcript(true, 8),
            KeyCode::Esc if self.command_draft.is_some() => self.restore_command_draft(),
            KeyCode::Esc if self.jump.is_some() => self.follow_latest(),
            _ if self.phase == Phase::Connecting => {}
            _ if self.sending_prompt() => {}
            _ if composer::is_line_break(key) => self.insert("\n"),
            KeyCode::Enter if self.empty_composer() => self.open_pending(connection)?,
            KeyCode::Enter => self.send(connection)?,
            KeyCode::Tab => self.complete(connection)?,
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::ALT) => {
                if !character.is_control() {
                    let inserted = self.composer.type_text(character.encode_utf8(&mut [0; 4]));
                    self.finish_insert(inserted);
                }
            }
            KeyCode::Left => self.composer.left(),
            KeyCode::Right => self.composer.right(),
            KeyCode::Up => self.composer.move_wrapped(self.composer_width, false),
            KeyCode::Down => self.composer.move_wrapped(self.composer_width, true),
            KeyCode::Home => self.composer.home(),
            KeyCode::End => self.composer.end(),
            KeyCode::Backspace => {
                self.composer.backspace();
                self.refresh_slash();
            }
            KeyCode::Delete => {
                self.composer.delete();
                self.refresh_slash();
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn insert(&mut self, text: &str) {
        let inserted = self.composer.insert(&clean(text));
        self.finish_insert(inserted);
    }

    pub(super) fn finish_insert(&mut self, inserted: bool) {
        if inserted {
            self.refresh_slash();
        } else {
            self.error = Some("Message limit is 4 KiB".into());
        }
    }

    pub(super) fn refresh_slash(&mut self) {
        self.slash = actions::slash_prefix(&self.composer.text).map(|_| 0);
    }

    pub(super) fn send(&mut self, connection: &Connection) -> io::Result<()> {
        if matches!(self.phase, Phase::Connecting | Phase::Disconnected)
            || self.unanswered.contains(&Unanswered::Open)
            || self.composer.text.trim().is_empty()
        {
            return Ok(());
        }
        let input = self.composer.text.trim();
        if !self.composer.images.is_empty()
            && input.starts_with(['!', '/'])
            && !input.starts_with("/queue-next ")
            && !input.starts_with("/steer ")
        {
            self.error = Some("Remove the images before running a command.".into());
            return Ok(());
        }
        if let Some(command) = self.composer.text.strip_prefix('!') {
            return self.submit_text(command.trim().to_owned(), false, true, connection);
        }
        let (command, arguments) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
        if let Some(name) = actions::slash_prefix(command).filter(|name| !name.is_empty()) {
            let name = name.to_ascii_lowercase();
            let arguments = arguments.trim().to_owned();
            let sent = match name.as_str() {
                "improvements" => self.improvements(&arguments, connection)?,
                "draft-improvement" if !arguments.is_empty() => {
                    self.improvements(&format!("draft {arguments}"), connection)?
                }
                "draft-improvement" => {
                    self.error = Some("Describe the change after /draft-improvement.".into());
                    false
                }
                _ => self.run_local(&name, &arguments, connection)?,
            };
            if sent {
                self.composer = Composer::default();
                self.restore_command_draft();
                self.refresh_slash();
            }
            return Ok(());
        }
        if let Some(question) = &self.question {
            self.show_choices(
                "Send draft",
                format!("{}\n\n{}", question.text, self.composer.text),
                super::choices::Panel::SendDraft {
                    sequence: question.sequence,
                    can_answer: self.composer.images.is_empty(),
                },
                0,
            );
            return Ok(());
        }
        self.send_new_message(connection)
    }

    pub(super) fn send_new_message(&mut self, connection: &Connection) -> io::Result<()> {
        let text = self.composer.text.clone();
        let Some(text) = self.run_submit_hook(None, text) else {
            return Ok(());
        };
        self.send_prompt(text, false, connection)
    }

    pub(super) fn retrying_send(&self) -> bool {
        self.pending_send
            .as_ref()
            .is_some_and(|(_, draft)| draft == &self.composer.text)
    }

    /// Applies `on.submit` to a new prompt and returns the text to send, or
    /// `None` when the handler holds it.
    ///
    /// A rewrite replaces the draft, keeping a `/steer` or `/queue-next`
    /// prefix, so a retry resends the same text under the same message ID
    /// instead of running the handler again.
    pub(super) fn run_submit_hook(
        &mut self,
        command: Option<&str>,
        text: String,
    ) -> Option<String> {
        if self.retrying_send() {
            return Some(text);
        }
        match self.ui.submit(&text) {
            Submit::Keep => Some(text),
            Submit::Replace(text) => {
                let text = clean(&text);
                let draft =
                    command.map_or_else(|| text.clone(), |command| format!("{command} {text}"));
                if !self.composer.images.is_empty() && self.composer.text != draft {
                    self.error = Some("A submit hook cannot rewrite an image prompt.".into());
                    return None;
                }
                if self.composer.images.is_empty() {
                    self.composer = Composer::at_end(draft);
                }
                Some(text)
            }
            Submit::Block => {
                self.local_notice("ui.lua held this message.".into());
                None
            }
        }
    }

    pub(super) fn send_action(
        &mut self,
        arguments: &str,
        after_current: bool,
        connection: &Connection,
    ) -> io::Result<bool> {
        let command = if after_current {
            "/queue-next"
        } else {
            "/steer"
        };
        let source = self.composer.text.trim().split_once(char::is_whitespace);
        if arguments.trim().is_empty()
            || !source.is_some_and(|(name, text)| {
                name.eq_ignore_ascii_case(command) && text.trim() == arguments.trim()
            })
        {
            self.error = Some(format!("Enter {command} MESSAGE in the composer."));
            return Ok(false);
        }
        let Some(text) = self.run_submit_hook(Some(command), arguments.trim().to_owned()) else {
            return Ok(false);
        };
        self.send_prompt(text, after_current, connection)?;
        // Keep the command draft until the server acknowledges the message.
        Ok(false)
    }

    pub(super) fn send_prompt(
        &mut self,
        text: String,
        after_current: bool,
        connection: &Connection,
    ) -> io::Result<()> {
        self.submit_text(text, after_current, false, connection)
    }

    fn submit_text(
        &mut self,
        text: String,
        after_current: bool,
        operator_command: bool,
        connection: &Connection,
    ) -> io::Result<()> {
        if self.sending_prompt()
            || matches!(self.phase, Phase::Connecting | Phase::Disconnected)
            || self.unanswered.contains(&Unanswered::Open)
        {
            return Ok(());
        }
        if let Some(session) = self.session.clone() {
            // The original command text is the retry identity, not only its
            // payload, because /steer and /queue-next have different intent.
            let draft = self.composer.text.clone();
            let id = match &self.pending_send {
                Some((id, previous)) if previous == &draft => id.clone(),
                _ => identifier(16)?,
            };
            self.pending_send = Some((id.clone(), draft));
            self.error = None;
            self.status = None;
            self.activity.edit_notice = None;
            if !self.persist_draft() && !self.composer.images.is_empty() {
                self.error
                    .get_or_insert_with(|| "Could not save the image draft.".into());
                return Ok(());
            }
            let call = if operator_command {
                Call::OperatorCommand {
                    session,
                    message_id: id,
                    command: text,
                }
            } else if !self.composer.images.is_empty() {
                Call::SendImages {
                    session,
                    message_id: id,
                    text,
                    images: self
                        .composer
                        .images
                        .iter()
                        .map(|image| (*image.url).clone())
                        .collect(),
                    after_current,
                }
            } else if after_current {
                Call::SendAfter {
                    session,
                    message_id: id,
                    text,
                }
            } else {
                Call::Send {
                    session,
                    message_id: id,
                    text,
                }
            };
            connection.send(call)?;
            self.submission = Submission::Sending;
        }
        Ok(())
    }

    pub(super) fn restore_command_draft(&mut self) {
        if let Some(draft) = self.command_draft.take() {
            self.composer = draft;
            self.refresh_slash();
        }
    }
}
