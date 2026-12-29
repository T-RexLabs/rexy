//! The Lua bridge: applying `ui.lua` effects and sharing app state with scripts.

use super::{clean, App, Phase};
use crate::{
    actions::Action, composer::Composer, connection::Connection, ui::AnnotatedMessage, ui::Effect,
    ui::Level, ui::State, view::Viewport,
};
use std::io;

impl App {
    /// Applies the client effects that `ui.lua` requested, in request order.
    ///
    /// Input handling calls this after a command finishes, so the command's own
    /// composer cleanup happens before the script's edits.
    pub(crate) fn apply_ui_effects(&mut self, connection: &Connection) -> io::Result<()> {
        for effect in self.ui.take_effects() {
            self.apply_ui_effect(effect, connection)?;
        }
        self.ui.flush_store();
        Ok(())
    }

    pub(super) fn apply_ui_effect(
        &mut self,
        effect: Effect,
        connection: &Connection,
    ) -> io::Result<()> {
        match effect {
            Effect::Notify {
                text,
                level: Level::Info,
            } => self.local_notice(text),
            Effect::Notify {
                text,
                level: Level::Error,
            } => self.error = Some(text),
            Effect::SetComposer(text) => {
                let all = 0..self.composer.text.len();
                self.edit_composer_from_lua(|composer| composer.replace(all, &clean(&text)));
            }
            Effect::InsertComposer(text) => {
                self.edit_composer_from_lua(|composer| composer.insert(&clean(&text)));
            }
            Effect::Send(text) => self.send_from_lua(&text, connection)?,
            Effect::Action { name, arguments } => {
                self.run_builtin(&name, &arguments, connection)?;
            }
            Effect::Prompt(request) => {
                self.palette = None;
                self.return_palette = None;
                self.references = None;
                self.lua_dialog = Some(crate::lua_dialog::Dialog::new(request));
            }
        }
        Ok(())
    }

    pub(super) fn edit_composer_from_lua(&mut self, edit: impl FnOnce(&mut Composer) -> bool) {
        if !edit(&mut self.composer) {
            self.error = Some("UI Lua: Message limit is 4 KiB".into());
        }
        self.refresh_slash();
    }

    /// Submits script text as if the user typed it, without replacing a draft.
    pub(super) fn send_from_lua(&mut self, text: &str, connection: &Connection) -> io::Result<()> {
        if !self.composer.text.trim().is_empty() && self.composer.text != text {
            self.error = Some("UI Lua: rexy.send kept your unsent draft.".into());
            return Ok(());
        }
        self.composer = Composer::at_end(clean(text));
        self.refresh_slash();
        self.send(connection)
    }

    /// Runs a client action that inspects or replaces the `ui.lua` script.
    pub(super) fn script_action(&mut self, action: Action) -> bool {
        if matches!(action, Action::LuaMessages) {
            self.show_result("Lua messages", self.ui.log_text());
            return true;
        }
        match self.ui.reload() {
            Ok(()) => {
                self.refresh_markdown();
                self.local_notice("Reloaded ui.lua.".into());
                true
            }
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }

    pub(crate) fn update_ui(&mut self, columns: u16, rows: u16) {
        self.composer_width = crate::view::composer_width(columns, self.ui.max_width);
        self.queue_editor_width = crate::view::queue_editor_width(columns);
        self.share_with_ui();
        let state = State {
            workspace: self.info.as_ref().map(|info| info.workspace.clone()),
            session: self.session.clone(),
            model: self
                .current_model
                .clone()
                .or_else(|| self.info.as_ref().map(|info| info.model.clone())),
            mode: self.workspace_mode.map(rexy_protocol::WorkspaceMode::name),
            phase: self.phase.label().into(),
            working: self.phase.can_pause() || self.phase == Phase::Pausing,
            transcript_lines: self.transcript.len() + self.tasks.len() + self.activity.tool_events,
            columns,
            rows,
        };
        self.ui.update(state, self.activity.take_events());
        self.ui
            .annotate(self.transcript.iter().rev().map(|line| AnnotatedMessage {
                sequence: line.sequence,
                role: line.kind.lua_role(),
                text: &line.text,
            }));
    }

    /// Shares what `ui.lua` may read: the draft, and the transcript and edit
    /// list when they changed.
    pub(super) fn share_with_ui(&self) {
        use crate::ui::conversation::{Edit, Message};
        self.ui.observe_composer(&self.composer.text);
        let key = self.transcript.last().map_or((0, 0, 0), |line| {
            (self.transcript.len(), line.sequence, line.text.len())
        });
        self.ui.observe_messages(key, || {
            self.transcript.iter().rev().map(|line| Message {
                role: line.kind.lua_role(),
                text: line.text.clone(),
                at_ms: line.metadata.at_ms,
            })
        });
        self.ui.observe_edits(self.edits.revision(), || {
            self.edits.items().iter().map(Edit::from_summary).collect()
        });
    }

    pub(crate) fn update_viewport(&mut self, viewport: Viewport) {
        if let Some(scroll) = viewport.rendered_scroll {
            if self.older.through > 0 && scroll < self.scroll {
                self.older.want_page = true;
            } else {
                self.scroll = scroll;
            }
            if self.scroll == 0 {
                self.follow_latest();
            }
        }
        if let Some(scroll) = viewport.rendered_command_scroll {
            self.commands.scroll = scroll;
        }
        if let Some(workspace) = &viewport.workspace {
            self.workspace_scroll = workspace.scroll;
        }
        if let Some(review) = self.inline.as_mut() {
            review.scroll = viewport.review_scroll;
        }
        self.viewport = viewport;
    }
}
