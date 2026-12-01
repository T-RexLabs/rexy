use crate::{
    actions::{self, Entry},
    activity::ToolVisibility,
    theme::Theme,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rexy_lua::{
    mlua::{self, Function, LuaSerdeExt, Table},
    Engine,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_SOURCE: u64 = 256 * 1024;

pub(crate) struct Ui {
    script: Option<Script>,
    snapshot: Option<State>,
    pub(crate) panel: Option<Panel>,
    pub(crate) max_width: Option<u16>,
    pub(crate) user_alignment: UserAlignment,
    pub(crate) model_alignment: ModelAlignment,
    pub(crate) tools: ToolVisibility,
    pub(crate) activity_notices: bool,
    pub(crate) theme: Theme,
    pub(crate) error: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LayoutSettings {
    max_width: Option<WidthValue>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WidthValue {
    Columns(u16),
    Keyword(String),
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UserAlignment {
    #[default]
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ModelAlignment {
    Left,
    #[default]
    Right,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ComposerSettings {
    model_alignment: ModelAlignment,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TranscriptSettings {
    user_alignment: UserAlignment,
    tools: ToolVisibility,
    activity_notices: Option<bool>,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            script: None,
            snapshot: None,
            panel: None,
            max_width: None,
            user_alignment: UserAlignment::default(),
            model_alignment: ModelAlignment::default(),
            tools: ToolVisibility::default(),
            activity_notices: true,
            theme: Theme::default(),
            error: None,
        }
    }
}

struct Script {
    max_width: Option<u16>,
    transcript: TranscriptSettings,
    composer: ComposerSettings,
    theme: Theme,
    engine: Engine,
    commands: BTreeMap<String, Command>,
    mappings: BTreeMap<String, String>,
    on_change: Option<Function>,
    panel: Option<Function>,
}

struct Command {
    description: String,
    takes_arguments: bool,
    run: Function,
}

#[derive(Clone, PartialEq, Serialize)]
pub(crate) struct State {
    pub(crate) workspace: Option<String>,
    pub(crate) session: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) phase: String,
    pub(crate) transcript_lines: usize,
    pub(crate) columns: u16,
    pub(crate) rows: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Panel {
    pub(crate) placement: Placement,
    pub(crate) title: String,
    pub(crate) lines: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Placement {
    Top,
    Bottom,
    Left,
    Right,
    Replace,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ActionRequest {
    pub(crate) action: String,
    #[serde(default)]
    pub(crate) arguments: String,
}

impl Ui {
    pub(crate) fn load(explicit: Option<&Path>, offline: bool) -> Self {
        let implicit = (!offline).then(default_path).flatten();
        let Some(path) = explicit.or(implicit.as_deref()) else {
            return Self::default();
        };
        match Script::load(path) {
            Ok(script) => Self {
                max_width: script.max_width,
                user_alignment: script.transcript.user_alignment,
                model_alignment: script.composer.model_alignment,
                tools: script.transcript.tools,
                activity_notices: script.transcript.activity_notices.unwrap_or(true),
                theme: script.theme,
                script: Some(script),
                ..Self::default()
            },
            Err(error) if explicit.is_none() && error.kind() == io::ErrorKind::NotFound => {
                Self::default()
            }
            Err(error) => Self {
                error: Some(format!("UI Lua: {error}")),
                ..Self::default()
            },
        }
    }

    pub(crate) fn entries(&self) -> Vec<Entry> {
        let mut entries: Vec<_> = actions::BUILTINS.iter().map(Entry::from).collect();
        if let Some(script) = &self.script {
            entries.extend(script.commands.iter().map(|(name, command)| {
                Entry {
                    name: name.clone(),
                    description: command.description.clone(),
                    title: command.description.clone(),
                    group: "Lua",
                    shortcut: script
                        .mappings
                        .iter()
                        .find_map(|(key, mapped)| (mapped == name).then(|| key.clone())),
                    takes_arguments: command.takes_arguments,
                }
            }));
        }
        entries.sort_by_key(|entry| {
            ["Session", "Review", "Workspace", "Memory", "Sharing", "Lua"]
                .iter()
                .position(|group| *group == entry.group)
        });
        entries
    }

    pub(crate) fn key(&self, event: KeyEvent) -> Option<&str> {
        let token = key_token(event)?;
        self.script
            .as_ref()?
            .mappings
            .get(&token)
            .map(String::as_str)
    }

    pub(crate) fn run(&self, name: &str, arguments: &str) -> Option<Result<ActionRequest, String>> {
        let script = self.script.as_ref()?;
        let command = script.commands.get(name)?;
        Some(
            script
                .run(command, arguments, self.snapshot.as_ref())
                .map_err(|error| format!("UI Lua: {error}")),
        )
    }

    pub(crate) fn update(&mut self, state: State) {
        let Some(script) = &self.script else { return };
        if self.snapshot.as_ref() == Some(&state) {
            return;
        }
        let previous = self.snapshot.replace(state);
        let Some(state) = &self.snapshot else { return };
        match script.update(state, previous.as_ref()) {
            Ok(panel) => self.panel = panel,
            Err(error) => {
                self.panel = None;
                self.error = Some(format!("UI Lua: {error}"));
                self.script = None;
            }
        }
    }
}

impl Script {
    fn load(path: &Path) -> io::Result<Self> {
        let mut source = Vec::new();
        File::open(path)?
            .take(MAX_SOURCE + 1)
            .read_to_end(&mut source)?;
        Self::from_source(&source, path).map_err(|error| io::Error::other(error.to_string()))
    }

    fn from_source(source: &[u8], path: &Path) -> mlua::Result<Self> {
        let engine = Engine::new()?;
        let config: Table = engine.lua().unpack(engine.evaluate_value(source, path)?)?;
        let layout: Option<LayoutSettings> = engine.lua().from_value(config.get("layout")?)?;
        let max_width = match layout.and_then(|layout| layout.max_width) {
            None => None,
            Some(WidthValue::Columns(columns @ 12..)) => Some(columns),
            Some(WidthValue::Keyword(value)) if value == "full" => Some(u16::MAX),
            _ => {
                return Err(mlua::Error::runtime(
                    "Set layout.max_width to 12–65535 columns or 'full'",
                ))
            }
        };
        let transcript: Option<TranscriptSettings> =
            engine.lua().from_value(config.get("transcript")?)?;
        let composer: Option<ComposerSettings> =
            engine.lua().from_value(config.get("composer")?)?;
        let theme: Option<Theme> = engine.lua().from_value(config.get("theme")?)?;
        let mut commands = BTreeMap::new();
        if let Some(registered) = config.get::<Option<Table>>("commands")? {
            for item in registered.pairs::<String, Table>() {
                let (name, command) = item?;
                let description: String = command.get("description")?;
                if commands.len() >= 32
                    || !valid_name(&name)
                    || actions::find(&name).is_some()
                    || description.is_empty()
                    || description.len() > 120
                    || description.chars().any(char::is_control)
                {
                    return Err(mlua::Error::runtime(
                        "Invalid or reserved command registration",
                    ));
                }
                commands.insert(
                    name,
                    Command {
                        description,
                        takes_arguments: command
                            .get::<Option<bool>>("takes_arguments")?
                            .unwrap_or(false),
                        run: command.get("run")?,
                    },
                );
            }
        }
        let mut mappings = BTreeMap::new();
        if let Some(keymaps) = config.get::<Option<Table>>("keymaps")? {
            for item in keymaps.pairs::<String, String>() {
                let (key, label) = item?;
                let valid = actions::find(&label).is_some_and(|item| item.arguments.is_none())
                    || commands
                        .get(&label)
                        .is_some_and(|command| !command.takes_arguments);
                if mappings.len() >= 32 || !valid || !valid_mapping(&key) {
                    return Err(mlua::Error::runtime(
                        "Invalid key mapping or command requires arguments",
                    ));
                }
                mappings.insert(key, label);
            }
        }
        Ok(Self {
            max_width,
            transcript: transcript.unwrap_or_default(),
            composer: composer.unwrap_or_default(),
            theme: theme.unwrap_or_default(),
            engine,
            commands,
            mappings,
            on_change: config.get("on_change")?,
            panel: config.get("panel")?,
        })
    }

    fn run(
        &self,
        command: &Command,
        arguments: &str,
        state: Option<&State>,
    ) -> mlua::Result<ActionRequest> {
        self.engine.reset_budget();
        let lua = self.engine.lua();
        let result = command.run.call((arguments, lua.to_value(&state)?))?;
        let request: ActionRequest = lua.from_value(result)?;
        if actions::find(&request.action).is_none()
            || request.arguments.len() > rexy_protocol::MAX_MESSAGE_BYTES
        {
            return Err(mlua::Error::runtime(
                "Return a registered built-in action and valid arguments",
            ));
        }
        Ok(request)
    }

    fn update(&self, state: &State, previous: Option<&State>) -> mlua::Result<Option<Panel>> {
        let lua = self.engine.lua();
        if let Some(event) = &self.on_change {
            self.engine.reset_budget();
            event.call::<()>((lua.to_value(state)?, lua.to_value(&previous)?))?;
        }
        let Some(render) = &self.panel else {
            return Ok(None);
        };
        self.engine.reset_budget();
        let value = render.call(lua.to_value(state)?)?;
        let panel: Option<Panel> = lua.from_value(value)?;
        if panel.as_ref().is_some_and(|panel| {
            panel.title.len() > 100
                || panel.lines.len() > 32
                || panel.lines.iter().any(|line| line.len() > 512)
        }) {
            return Err(mlua::Error::runtime("Panel content exceeds its size limit"));
        }
        Ok(panel)
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_mapping(key: &str) -> bool {
    key.strip_prefix("Alt+")
        .is_some_and(|letter| letter.len() == 1 && letter.as_bytes()[0].is_ascii_lowercase())
        || key
            .strip_prefix('F')
            .and_then(|number| number.parse::<u8>().ok())
            .is_some_and(|number| (4..=12).contains(&number))
}

fn key_token(key: KeyEvent) -> Option<String> {
    match (key.code, key.modifiers) {
        (KeyCode::Char(letter), KeyModifiers::ALT) if letter.is_ascii_lowercase() => {
            Some(format!("Alt+{letter}"))
        }
        (KeyCode::F(number), KeyModifiers::NONE) if (4..=12).contains(&number) => {
            Some(format!("F{number}"))
        }
        _ => None,
    }
}

fn default_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    Some(base?.join("rexy").join("ui.lua"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_commands_keymaps_and_layout_through_restricted_callbacks() -> mlua::Result<()> {
        let script = Script::from_source(br"
            local changes = 0
            return {
                commands = { notes = { description = 'Find notes', run = function(q)
                    return { action = 'memory', arguments = q }
                end } },
                keymaps = { F4 = 'notes' },
                on_change = function() changes = changes + 1 end,
                panel = function(s) return { placement = 'left', title = s.phase, lines = { tostring(changes) } } end,
            }
        ", Path::new("fixture.lua"))?;
        let state = State {
            workspace: None,
            session: None,
            model: None,
            phase: "Ready".into(),
            transcript_lines: 0,
            columns: 48,
            rows: 24,
        };
        assert_eq!(script.mappings["F4"], "notes");
        assert_eq!(
            script
                .run(&script.commands["notes"], "build", Some(&state))?
                .arguments,
            "build"
        );
        assert_eq!(
            script.update(&state, None)?.map(|panel| panel.lines),
            Some(vec!["1".into()])
        );
        Ok(())
    }

    #[test]
    fn loads_default_capped_and_full_width_layouts() -> mlua::Result<()> {
        let path = Path::new("ui.lua");
        for (source, width) in [
            ("return {}", None),
            ("return { layout = { max_width = 120 } }", Some(120)),
            ("return { layout = { max_width = 'full' } }", Some(u16::MAX)),
        ] {
            assert_eq!(
                Script::from_source(source.as_bytes(), path)?.max_width,
                width
            );
        }
        for source in [
            "return { layout = { max_width = 0 } }",
            "return { layout = { max_width = 'wide' } }",
        ] {
            assert!(
                Script::from_source(source.as_bytes(), path).is_err(),
                "{source}"
            );
        }
        Ok(())
    }

    #[test]
    fn loads_transcript_alignment_with_a_left_default() -> mlua::Result<()> {
        let path = Path::new("fixture.lua");
        for (source, alignment) in [
            ("return {}", UserAlignment::Left),
            (
                "return { transcript = { user_alignment = 'left' } }",
                UserAlignment::Left,
            ),
            (
                "return { transcript = { user_alignment = 'right' } }",
                UserAlignment::Right,
            ),
        ] {
            assert_eq!(
                Script::from_source(source.as_bytes(), path)?
                    .transcript
                    .user_alignment,
                alignment
            );
        }
        assert!(Script::from_source(
            b"return { transcript = { user_alignment = 'center' } }",
            path
        )
        .is_err());
        Ok(())
    }

    #[test]
    fn loads_composer_model_alignment_with_a_right_default() -> mlua::Result<()> {
        let path = Path::new("fixture.lua");
        assert_eq!(Ui::default().model_alignment, ModelAlignment::Right);
        let script =
            Script::from_source(b"return { composer = { model_alignment = 'left' } }", path)?;
        assert_eq!(script.composer.model_alignment, ModelAlignment::Left);
        assert!(Script::from_source(
            b"return { composer = { model_alignment = 'center' } }",
            path,
        )
        .is_err());
        Ok(())
    }

    #[test]
    fn loads_activity_defaults_and_lua_overrides() -> mlua::Result<()> {
        let path = Path::new("fixture.lua");
        let defaults = Ui::default();
        assert_eq!(defaults.tools, ToolVisibility::Summary);
        assert!(defaults.activity_notices);
        let script = Script::from_source(
            b"return { transcript = { tools = 'hidden', activity_notices = false } }",
            path,
        )?;
        assert_eq!(script.transcript.tools, ToolVisibility::Hidden);
        assert_eq!(script.transcript.activity_notices, Some(false));
        assert!(Script::from_source(b"return { transcript = { tools = 'all' } }", path).is_err());
        Ok(())
    }

    #[test]
    fn theme_overrides_keep_defaults_and_invalid_themes_fall_back() -> io::Result<()> {
        use ratatui_core::style::Color;

        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(
            file.path(),
            "return { theme = { metadata = '214', markdown = { heading = 'light cyan' }, activity = { notice = 'reset' } } }",
        )?;
        let ui = Ui::load(Some(file.path()), true);
        assert!(ui.error.is_none(), "{:?}", ui.error);
        assert_eq!(ui.theme.metadata, Color::Indexed(214));
        assert_eq!(ui.theme.markdown.heading, Color::LightCyan);
        assert_eq!(ui.theme.activity.notice, Color::Reset);
        assert_eq!(ui.theme.markdown.link, Theme::default().markdown.link);

        for config in [
            "return { theme = { metadata = '#wrong' } }",
            "return { theme = { activity = { susccess = 'cyan' } } }",
        ] {
            std::fs::write(file.path(), config)?;
            let ui = Ui::load(Some(file.path()), true);
            assert!(ui
                .error
                .as_deref()
                .is_some_and(|error| error.starts_with("UI Lua:")));
            assert_eq!(ui.theme.metadata, Theme::default().metadata);
        }
        Ok(())
    }

    #[test]
    fn rejects_reserved_commands_and_bounds_callbacks() -> mlua::Result<()> {
        let path = Path::new("fixture.lua");
        assert!(Script::from_source(b"return { keymaps = { F3 = 'edits' } }", path).is_err());
        let script =
            Script::from_source(b"return { panel = function() while true do end end }", path)?;
        let state = State {
            workspace: None,
            session: None,
            model: None,
            phase: "Ready".into(),
            transcript_lines: 0,
            columns: 48,
            rows: 24,
        };
        let mut ui = Ui {
            script: Some(script),
            ..Ui::default()
        };
        ui.update(state);
        assert!(ui.panel.is_none());
        assert!(ui
            .error
            .is_some_and(|error| error.contains("instruction limit")));
        Ok(())
    }
}
