//! Key routing: the terminal event entry point and the keys of each screen.

use super::{App, Input, Phase, Unanswered};
use crate::{actions, composer, connection::Connection, keys, ui::KeyOutcome, ui::Screen};
use crossterm::{event::KeyCode, event::KeyEvent, event::KeyEventKind, event::KeyModifiers};
use std::io;

enum Modal<'a> {
    AccessReview,
    Lua(&'a mut crate::lua_dialog::Dialog),
}

impl App {
    fn active_modal(&mut self) -> Option<Modal<'_>> {
        if self.access_review.is_some() {
            Some(Modal::AccessReview)
        } else {
            self.lua_dialog.as_mut().map(Modal::Lua)
        }
    }

    pub(crate) fn input(&mut self, input: Input, connection: &Connection) -> io::Result<bool> {
        self.cancel_history_action();
        let result = self
            .handle_input(input, connection)
            .and_then(|quit| self.apply_ui_effects(connection).map(|()| quit));
        self.persist_draft();
        result
    }

    pub(super) fn handle_input(
        &mut self,
        input: Input,
        connection: &Connection,
    ) -> io::Result<bool> {
        if let Input::Paste(text) = &input {
            self.inline = None;
            if self.access_review.is_none() && self.lua_dialog.is_none() {
                if !text.is_empty() {
                    self.start_custom_answer();
                }
                if let Some(editor) = self.choice_editor() {
                    editor.insert(text);
                    return Ok(false);
                }
            }
            if self.theme_picker.is_some() {
                return Ok(false);
            }
            if let Some(modal) = self.active_modal() {
                if let Modal::Lua(dialog) = modal {
                    dialog.insert(text);
                }
                return Ok(false);
            }
        }

        match input {
            Input::Key(key) if key.kind != KeyEventKind::Release => self.key(key, connection),
            Input::Paste(text) if self.search.is_some() => {
                if let Some(search) = &mut self.search {
                    search.insert(&text);
                }
                Ok(false)
            }
            Input::Paste(text) if self.queue.is_some() => {
                if let Some(queue) = &mut self.queue {
                    queue.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
                }
                Ok(false)
            }
            Input::Paste(text) if self.session_editor.is_some() => {
                if let Some(editor) = self
                    .session_editor
                    .as_mut()
                    .filter(|_| !self.unanswered.contains(&Unanswered::SessionEdit))
                {
                    editor.insert(&text);
                }
                Ok(false)
            }
            Input::Paste(text) if self.picker.is_some() => {
                if let Some(picker) = &mut self.picker {
                    picker.insert(&text);
                }
                Ok(false)
            }
            Input::Paste(text) if self.palette.is_some() || self.models.is_some() => {
                if let Some(palette) = &mut self.palette {
                    actions::filter_text(&mut palette.query, &text, 128);
                    palette.position = 0;
                } else if let Some(picker) = &mut self.models {
                    picker.insert(&text);
                }
                Ok(false)
            }
            Input::Paste(text)
                if self.phase != Phase::Connecting
                    && self.phase != Phase::Disconnected
                    && self.picker.is_none()
                    && self.result.is_none()
                    && self.context.is_none()
                    && self.activity.position.is_none()
                    && self.references.is_none()
                    && !self.show_workspace
                    && !self.commands.visible
                    && !self.edits.visible
                    && !self.sending_prompt() =>
            {
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                self.paste_prompt(&text);
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    fn paste_prompt(&mut self, text: &str) {
        let before = &self.composer.text[..self.composer.cursor];
        if !self.composer.text.trim_start().starts_with(['!', '/'])
            && before.chars().next_back().is_none_or(char::is_whitespace)
        {
            if let Some(info) = &self.info {
                if let Some(paste) =
                    crate::paste::files(std::path::Path::new(&info.workspace), text)
                {
                    self.insert_paste(paste);
                    return;
                }
            }
        }
        self.insert(text);
    }

    fn insert_paste(&mut self, paste: io::Result<crate::images::Paste>) {
        match paste.and_then(|paste| self.composer.paste(paste).map_err(io::Error::other)) {
            Ok(()) => {
                self.pending_send = None;
                self.error = None;
                self.refresh_slash();
            }
            Err(error) => self.error = Some(format!("Could not paste: {error}")),
        }
    }

    pub(super) fn key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<bool> {
        if key.code == KeyCode::Char('q') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Ok(true);
        }
        if self.phase == Phase::Disconnected {
            return Ok(false);
        }
        if self.inline_key(key, connection)? || self.modal_key(key, connection)? {
            return Ok(false);
        }
        if composer::is_word_erase(key) {
            self.erase_active_word();
            return Ok(false);
        }
        let key = self.list_navigation_key(key);
        if self.screen_mapped_key(key, connection)? {
            return Ok(false);
        }
        if self.search.is_some() || self.context.is_some() || self.queue.is_some() {
            self.session_dialog_key(key, connection)?;
            return Ok(false);
        }
        if self.activity.position.is_some() && self.result.is_none() {
            self.activity_key(key, connection)?;
            return Ok(false);
        }
        if self.edits.visible && key.code == KeyCode::F(2) {
            self.edits.visible = false;
            self.commands.open();
        } else if self.commands.visible && key.code == KeyCode::F(3) {
            self.commands.visible = false;
            self.edits.open();
        } else if self.edits.visible {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                let action = self.edits.key(key.code);
                self.edit_action(action, connection)?;
            }
        } else if self.commands.visible {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                let action = self.commands.key(key.code);
                self.command_action(action, connection)?;
            }
        } else if self.show_workspace {
            self.workspace_key(key.code);
        } else if self.session_editor.is_some() {
            self.session_editor_key(key, connection)?;
        } else if self.picker.is_some() {
            self.picker_key(key, connection)?;
        } else if self.result.is_some() {
            self.result_key(key, connection)?;
        } else if self.models.is_some() {
            self.model_picker_key(key, connection)?;
        } else if self.palette.is_some() {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                self.palette_key(key.code, connection)?;
            }
        } else if self.references.is_some() {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                self.reference_key(key.code);
            }
        } else if let Some(outcome) = self.ui.key(Screen::Conversation, key) {
            self.mapped_key(outcome, connection)?;
        } else if key.modifiers.contains(KeyModifiers::CONTROL) && !composer::is_line_break(key) {
            self.control_key(key.code, connection)?;
        } else {
            self.editor_key(key, connection)?;
        }
        if key.code == KeyCode::Esc && !self.has_surface() {
            if self.palette.is_none() && self.return_palette.is_none() {
                // Script errors stay on screen until dismissed, since a failed
                // panel or hook only reports once; /lua-messages keeps them.
                self.error = None;
                self.ui.error = None;
            }
            self.palette = self.return_palette.take();
        }
        Ok(false)
    }

    fn model_picker_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') => {
                    self.control_key(key.code, connection)?;
                    if let Some(picker) = &mut self.models {
                        picker.failure = None;
                    }
                }
                KeyCode::Char('r') => {
                    self.refresh_model_catalog(connection)?;
                }
                _ => {}
            }
        } else if !key.modifiers.contains(KeyModifiers::ALT) {
            self.model_key(key.code, connection)?;
        }
        Ok(())
    }

    /// Runs a `ui.lua` key map for the open screen. Reports whether one ran.
    pub(super) fn screen_mapped_key(
        &mut self,
        key: KeyEvent,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(outcome) = self
            .key_screen()
            .and_then(|screen| self.ui.key(screen, key))
        else {
            return Ok(false);
        };
        self.mapped_key(outcome, connection)?;
        Ok(true)
    }

    /// The open screen whose `ui.lua` key maps apply before its own keys. The
    /// conversation's maps apply later, after dialogs and menus had the key.
    pub(super) fn key_screen(&self) -> Option<Screen> {
        if self.search.is_some() {
            Some(Screen::History)
        } else if self.queue.is_some() {
            Some(Screen::Queue)
        } else if self.context.is_some() || self.activity.position.is_some() {
            None
        } else if self.edits.visible {
            Some(Screen::Edits)
        } else if self.commands.visible {
            Some(Screen::Commands)
        } else if self.show_workspace
            || self.session_editor.is_some()
            || self.picker.is_some()
            || self.result.is_some()
            || self.models.is_some()
        {
            None
        } else {
            self.palette.as_ref().map(|_| Screen::Palette)
        }
    }

    fn workspace_key(&mut self, code: KeyCode) {
        let page = self
            .viewport
            .workspace
            .as_ref()
            .map_or(1, |view| view.page_height);
        match code {
            KeyCode::Esc | KeyCode::F(1) => {
                self.show_workspace = false;
                self.workspace_scroll = 0;
            }
            KeyCode::Up => self.workspace_scroll = self.workspace_scroll.saturating_sub(1),
            KeyCode::Down => self.workspace_scroll = self.workspace_scroll.saturating_add(1),
            KeyCode::PageUp => self.workspace_scroll = self.workspace_scroll.saturating_sub(page),
            KeyCode::PageDown => self.workspace_scroll = self.workspace_scroll.saturating_add(page),
            _ => {}
        }
    }

    /// Applies a `ui.lua` key map, which takes precedence over built-in keys.
    pub(super) fn mapped_key(
        &mut self,
        outcome: KeyOutcome,
        connection: &Connection,
    ) -> io::Result<()> {
        match outcome {
            KeyOutcome::Run(command) => {
                self.run_local(&command, "", connection)?;
            }
            KeyOutcome::Pending(keys) => self.local_notice(format!("{keys} …")),
            KeyOutcome::Disabled | KeyOutcome::Cancelled => self.status = None,
        }
        Ok(())
    }

    /// Gives a key to a dialog that takes every key: an access review or a
    /// `rexy.ui` dialog. Reports whether one did.
    pub(super) fn modal_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<bool> {
        if self.theme_picker.is_some() {
            self.theme_key(self.list_navigation_key(key).code);
            return Ok(true);
        }
        if key.code == KeyCode::F(7) && self.access_review.is_none() {
            self.access_review = self.access.as_ref().map(|request| (request.id.clone(), 0));
            return Ok(true);
        }

        match self.active_modal() {
            Some(Modal::AccessReview) => self.access_key(key, connection),
            Some(Modal::Lua(dialog)) => {
                if composer::is_word_erase(key) {
                    dialog.erase_word();
                } else if let Some(answer) = dialog.key(key.code) {
                    let id = dialog.request.id;
                    self.lua_dialog = None;
                    self.ui.answer_prompt(id, answer);
                }
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn access_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<bool> {
        if let Some((id, scroll)) = &mut self.access_review {
            match key.code {
                KeyCode::Esc | KeyCode::F(7) => self.access_review = None,
                KeyCode::Up => *scroll = scroll.saturating_sub(1),
                KeyCode::Down => *scroll = scroll.saturating_add(1),
                KeyCode::PageUp => *scroll = scroll.saturating_sub(8),
                KeyCode::PageDown => *scroll = scroll.saturating_add(8),
                KeyCode::Char('a' | 'A' | 'd' | 'D')
                    if key.modifiers.is_empty() && key.kind == KeyEventKind::Press =>
                {
                    if let Some(session) = self.session.clone() {
                        let id = id.clone();
                        self.access_review = None;
                        self.send_access(
                            session,
                            id,
                            matches!(key.code, KeyCode::Char('a' | 'A')),
                            connection,
                        )?;
                    }
                }
                _ => {}
            }
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn list_navigation_key(&self, key: KeyEvent) -> KeyEvent {
        if self.has_surface() || self.slash.is_some() {
            keys::list_navigation(key)
        } else {
            key
        }
    }

    pub(super) fn erase_active_word(&mut self) {
        if let Some(editor) = self.choice_editor() {
            editor.erase_word();
            return;
        }
        if let Some(search) = &mut self.search {
            search.erase_word();
            return;
        }
        if let Some(queue) = &mut self.queue {
            if let Some(editor) = queue.editor.as_mut().filter(|_| !queue.waiting) {
                editor.erase_word();
            }
            return;
        }
        if self.activity.position.is_some()
            || self.edits.visible
            || self.commands.visible
            || self.show_workspace
        {
            return;
        }
        if let Some(editor) = &mut self.session_editor {
            if !self.unanswered.contains(&Unanswered::SessionEdit) {
                editor.erase_word();
            }
            return;
        }
        if let Some(picker) = &mut self.picker {
            composer::erase_word(&mut picker.query);
            picker.position = 0;
            return;
        }
        if self.result.is_some() || self.context.is_some() {
            return;
        }
        if let Some(picker) = &mut self.models {
            picker.erase_word();
        } else if let Some(palette) = &mut self.palette {
            composer::erase_word(&mut palette.query);
            palette.position = 0;
        } else if self.references.is_none() && !self.sending_prompt() {
            self.composer.erase_word();
            self.refresh_slash();
        }
    }

    pub(crate) fn has_surface(&self) -> bool {
        self.inline.is_some()
            || self.theme_picker.is_some()
            || self.session_editor.is_some()
            || self.picker.is_some()
            || self.search.is_some()
            || self.context.is_some()
            || self.queue.is_some()
            || self.result.is_some()
            || self.models.is_some()
            || self.palette.is_some()
            || self.references.is_some()
            || self.lua_dialog.is_some()
            || self.show_workspace
            || self.edits.visible
            || self.commands.visible
            || self.activity.position.is_some()
    }

    pub(super) fn control_key(&mut self, key: KeyCode, connection: &Connection) -> io::Result<()> {
        if self.phase == Phase::Disconnected
            || self.info.is_none()
            || self.unanswered.contains(&Unanswered::Open)
        {
            return Ok(());
        }
        match key {
            KeyCode::Char('v')
                if !self.has_surface()
                    && !self.sending_prompt()
                    && !self.composer.text.trim_start().starts_with(['!', '/']) =>
            {
                self.insert_paste(crate::images::clipboard());
            }
            KeyCode::Char('p') => self.open_command_palette(),
            KeyCode::Char('l') => self.show_models(connection)?,
            KeyCode::Char('f') => {
                self.run_builtin("history", "", connection)?;
            }
            KeyCode::Char('g') => self.show_queue(connection)?,
            KeyCode::End => self.follow_latest(),
            KeyCode::Char('n') => self.new_session(connection)?,
            KeyCode::Char('_' | '/') if !self.sending_prompt() => {
                self.composer.undo();
                self.refresh_slash();
            }
            KeyCode::Char('s') => {
                self.run_builtin("sessions", "", connection)?;
            }
            KeyCode::Char('t') => {
                self.run_builtin("activity", "", connection)?;
            }
            KeyCode::Char('c') => {
                self.run_builtin("pause", "", connection)?;
            }
            KeyCode::Char('r') => {
                self.run_builtin("resume", "", connection)?;
            }
            _ => {}
        }
        Ok(())
    }
}
