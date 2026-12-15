//! Resolve a Lua theme without changing the tables owned by the script.

use super::Ui;
use crate::theme::{Preset, Theme};
use rexy_lua::mlua::{self, Lua, LuaSerdeExt, Table, Value};
use std::path::Path;

pub(super) fn parse(lua: &Lua, config: &Table) -> mlua::Result<Option<Theme>> {
    let Some(settings) = config.get::<Option<Table>>("theme")? else {
        return Ok(None);
    };
    let preset = lua
        .from_value::<Option<Preset>>(settings.raw_get("preset")?)?
        .unwrap_or_default();
    let base: Table = lua.unpack(lua.to_value(&preset.theme())?)?;
    overlay(&base, &settings)?;
    let theme: Theme = lua.from_value(Value::Table(base))?;
    if !(40..=1000).contains(&theme.components.activity.interval_ms) {
        return Err(mlua::Error::runtime(
            "Set theme.components.activity.interval_ms to 40–1000",
        ));
    }
    Ok(Some(theme))
}

/// Recurse only into groups defined by the preset. The typed decoder rejects unknown keys.
fn overlay(base: &Table, overrides: &Table) -> mlua::Result<()> {
    for pair in overrides.pairs::<String, Value>() {
        let (key, value) = pair?;
        match (base.raw_get::<Value>(key.as_str())?, value) {
            (Value::Table(group), Value::Table(fields)) => overlay(&group, &fields)?,
            (_, value) => base.raw_set(key, value)?,
        }
    }
    Ok(())
}

impl Ui {
    pub(crate) fn load_preference(&mut self, state: Option<&Path>) {
        if let Err(error) = self.preference.load(state) {
            self.error
                .get_or_insert_with(|| format!("Cannot read theme. {error}"));
        }
        self.restore_theme();
    }

    pub(crate) fn configured_theme(&self) -> Option<Theme> {
        self.script.as_ref()?.theme
    }

    pub(crate) fn restore_theme(&mut self) {
        self.apply_theme(self.preference.selected);
    }

    pub(crate) fn apply_theme(&mut self, selection: Option<Preset>) {
        self.theme = selection
            .map(Preset::theme)
            .or_else(|| self.configured_theme())
            .unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Border, ComposerFrame};
    use ratatui_core::style::Color;
    use std::io;

    #[test]
    fn picker_presets_round_trip_through_lua_and_saved_preferences() -> io::Result<()> {
        let state = tempfile::tempdir()?;
        let mut ui = Ui::default();
        ui.load_preference(Some(state.path()));
        for &(_, preset) in Preset::ALL {
            let name = serde_json::to_string(&preset)?;
            let config = format!("return {{theme={{preset={name}}}}}");
            let configured =
                Ui::from_source(&config).map_err(|error| io::Error::other(error.to_string()))?;
            ui.preference.save(Some(preset))?;
            let mut reopened = Ui::default();
            reopened.load_preference(Some(state.path()));
            assert!(reopened.error.is_none());
            assert_eq!(reopened.theme.preset, preset);
            assert_eq!(
                serde_json::to_value(configured.theme)?,
                serde_json::to_value(reopened.theme)?,
                "{name}"
            );
        }
        Ok(())
    }

    #[test]
    fn overrides_keep_the_rest_of_the_preset_and_leave_lua_tables_untouched() -> mlua::Result<()> {
        let ui = Ui::from_source(
            "local surface = { accent = '214' }
             return {
                theme = {
                    preset = 'flight-deck',
                    surface = surface,
                    markdown = { diff = { added = '#123456' } },
                    components = { activity = { interval_ms = 120 } },
                },
                status = function() return surface.background or 'unchanged' end,
             }",
        )?;
        let mut app = crate::app::App::new(None, ui);
        app.update_ui(80, 24);
        let theme = app.ui.theme;
        assert_eq!(
            app.ui
                .status
                .as_ref()
                .map(|line| line.render(&theme).to_string())
                .as_deref(),
            Some("unchanged")
        );
        let base = Preset::FlightDeck.theme();
        assert_eq!(theme.surface.background, base.surface.background);
        assert_eq!(theme.surface.accent, Color::Indexed(214));
        assert_eq!(theme.markdown.diff.added, Color::Rgb(18, 52, 86));
        assert_eq!(theme.markdown.diff.removed, base.markdown.diff.removed);
        assert!(theme.components.menu.border == Border::Square);
        assert!(theme.components.composer.frame == ComposerFrame::Instrument);
        assert_eq!(theme.components.activity.interval_ms, 120);
        Ok(())
    }

    #[test]
    fn invalid_presets_and_component_options_are_rejected() {
        for setting in [
            "preset = 'missing'",
            "components = { menu = { border = 'weird' } }",
            "components = { composer = { frame = 'unknown' } }",
            "components = { header = 'unknown' }",
            "components = { activity = { spinner = 'unknown' } }",
            "components = { activity = { interval_ms = 0 } }",
            "components = { activity = { interval_ms = 1001 } }",
            "components = { activity = { interval = 80 } }",
            "preset = 'flight-deck', markdown = { diff = { typo = 'blue' } }",
        ] {
            let config = format!("return {{ theme = {{ {setting} }} }}");
            assert!(Ui::from_source(&config).is_err(), "{setting}");
        }
    }
}
