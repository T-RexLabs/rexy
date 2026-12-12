//! Theme preview is local. Only Enter changes the saved preference.

use super::{App, Draft};
use crate::theme::Preset;
use crossterm::event::KeyCode;
use std::rc::Rc;

pub(crate) struct ThemePicker {
    pub(crate) choices: Vec<(&'static str, Option<Preset>)>,
    pub(crate) current: usize,
    pub(crate) position: usize,
}

impl App {
    pub(super) fn show_themes(&mut self) {
        let mut choices: Vec<_> = Preset::ALL
            .iter()
            .map(|&(name, preset)| (name, Some(preset)))
            .collect();
        if self.ui.configured_theme().is_some() {
            choices.push(("From ui.lua", None));
        }
        let current = choices
            .iter()
            .position(|(_, preset)| *preset == self.ui.preference.selected)
            .unwrap_or_default();
        self.theme_picker = Some(ThemePicker {
            choices,
            current,
            position: current,
        });
    }

    pub(super) fn theme_key(&mut self, key: KeyCode) {
        let Some(picker) = &mut self.theme_picker else {
            return;
        };
        let count = picker.choices.len();
        match key {
            KeyCode::Esc => {
                self.cancel_theme();
                self.palette = self.return_palette.take();
                return;
            }
            KeyCode::Enter => {
                let mut selection = picker.choices[picker.position].1;
                // With no Lua theme, Default also lets a future ui.lua take effect.
                if selection == Some(Preset::Default) && self.ui.configured_theme().is_none() {
                    selection = None;
                }
                self.return_palette = None;
                if let Err(error) = self.ui.preference.save(selection) {
                    self.cancel_theme();
                    self.error = Some(format!("Cannot save theme. {error}"));
                } else {
                    self.theme_picker = None;
                }
                return;
            }
            KeyCode::Up | KeyCode::BackTab => {
                picker.position = (picker.position + count - 1) % count;
            }
            KeyCode::Down | KeyCode::Tab => picker.position = (picker.position + 1) % count,
            _ => return,
        }
        self.ui.apply_theme(picker.choices[picker.position].1);
        self.refresh_markdown();
    }

    pub(super) fn cancel_theme(&mut self) {
        if self.theme_picker.take().is_some() {
            self.ui.restore_theme();
            self.refresh_markdown();
        }
    }

    /// Cached spans contain resolved colors. Rebuild saved replies lazily and
    /// retain both the streaming text and the frozen copy used while scrolling.
    pub(super) fn refresh_markdown(&mut self) {
        for entry in &mut self.transcript {
            entry.markdown.take();
        }
        for draft in [&mut self.draft, &mut self.scroll_draft]
            .into_iter()
            .flatten()
        {
            *draft = Rc::new(Draft::new(draft.text.clone(), self.ui.theme.markdown));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{Input, Phase},
        composer::Composer,
        connection::Connection,
        ui::Ui,
    };
    use crossterm::event::{KeyEvent, KeyModifiers};
    use std::{fs, io};

    fn key(code: KeyCode) -> Input {
        Input::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn preview_is_reversible_and_only_enter_saves() -> io::Result<()> {
        let state = tempfile::tempdir()?;
        let open = || {
            let mut ui = Ui::default();
            ui.load_preference(Some(state.path()));
            let mut app = App::new(None, ui);
            app.phase = Phase::Ready;
            app
        };
        let (connection, calls) = Connection::test_requests();
        let mut app = open();
        app.input(Input::Paste("/theme".into()), &connection)?;
        app.input(key(KeyCode::Enter), &connection)?;
        assert!(app.theme_picker.is_some());
        assert!(app.composer.text.is_empty());
        app.input(key(KeyCode::Down), &connection)?;
        assert_eq!(app.ui.theme.preset, Preset::FlightDeck);
        assert_eq!(open().ui.theme.preset, Preset::Default);
        app.input(key(KeyCode::Esc), &connection)?;
        assert_eq!(app.ui.theme.preset, Preset::Default);
        assert!(!state.path().join("theme.json").exists());

        app.info = Some(serde_json::from_value(serde_json::json!({
            "version": rexy_protocol::VERSION,
            "workspace": "/local/project",
            "model": "Offline",
            "sandbox": {"backend": "fixture"}
        }))?);
        app.composer = Composer::at_end("Keep this draft".into());
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
            &connection,
        )?;
        app.input(Input::Paste("theme".into()), &connection)?;
        app.input(key(KeyCode::Enter), &connection)?;
        app.input(key(KeyCode::Down), &connection)?;
        app.input(Input::Paste("hidden paste".into()), &connection)?;
        app.input(key(KeyCode::Enter), &connection)?;
        assert_eq!(app.composer.text, "Keep this draft");
        assert_eq!(open().ui.theme.preset, Preset::FlightDeck);
        assert!(!app.has_surface());
        assert!(calls.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn saved_preset_can_return_to_lua_without_editing_the_script() -> io::Result<()> {
        let state = tempfile::tempdir()?;
        let config = state.path().join("ui.lua");
        let source = "return {theme={surface={accent='red'}}}";
        fs::write(&config, source)?;
        let mut ui = Ui::load(Some(&config), true);
        ui.load_preference(Some(state.path()));
        let mut app = App::new(None, ui);
        let custom = app.ui.theme.surface.accent;
        app.show_themes();
        app.theme_key(KeyCode::Up);
        app.theme_key(KeyCode::Enter);
        assert_eq!(app.ui.theme.preset, Preset::Expedition);
        app.ui.reload().map_err(io::Error::other)?;
        assert_eq!(app.ui.theme.preset, Preset::Expedition);
        app.show_themes();
        app.theme_key(KeyCode::Down);
        app.theme_key(KeyCode::Enter);
        assert_eq!(app.ui.theme.surface.accent, custom);
        let mut reopened = Ui::load(Some(&config), true);
        reopened.load_preference(Some(state.path()));
        assert_eq!(reopened.theme.surface.accent, custom);
        assert_eq!(fs::read_to_string(config)?, source);
        Ok(())
    }

    #[test]
    fn failed_save_restores_the_original_theme_and_keeps_the_session() -> io::Result<()> {
        let state = tempfile::tempdir()?;
        let mut ui = Ui::default();
        ui.load_preference(Some(state.path()));
        fs::create_dir(state.path().join("theme.json"))?;
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        app.show_themes();
        app.theme_key(KeyCode::Down);
        app.theme_key(KeyCode::Enter);
        assert!(app
            .error
            .as_deref()
            .is_some_and(|s| s.contains("Cannot save theme")));
        assert_eq!(app.ui.theme.preset, Preset::Default);
        assert!(app.phase == Phase::Ready);
        Ok(())
    }
}
