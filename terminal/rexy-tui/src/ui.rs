mod annotations;
mod api;
mod completion;
pub(crate) mod conversation;
mod events;
mod inspect;
mod keymap;
mod modules;
pub(crate) mod prompts;
mod store;
mod style;
mod theme;
mod timers;

pub(crate) use annotations::Message as AnnotatedMessage;
pub(crate) use api::{Effect, Level};
pub(crate) use completion::Choice;
pub(crate) use events::Submit;
pub(crate) use keymap::{KeyOutcome, Screen};
pub(crate) use style::StyledLine;

use crate::activity::LiveEvent;
use events::Hook;
use rexy_lua::mlua::{IntoLuaMulti, Lua, Value};

use crate::{
    actions::{self, Entry},
    activity::ToolVisibility,
    theme::Theme,
};
use crossterm::event::KeyEvent;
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

/// Client state that the `rexy` module reads and changes.
///
/// It outlives a script, so reloading keeps the message log and store.
#[derive(Clone, Default)]
struct Runtime {
    host: api::SharedHost,
    conversation: conversation::SharedConversation,
    prompts: prompts::SharedPrompts,
    store: store::SharedStore,
    timers: timers::SharedTimers,
}

impl Runtime {
    fn install(&self, lua: &Lua) -> mlua::Result<()> {
        api::install(lua, &self.host)?;
        let rexy: Table = lua.globals().get("rexy")?;
        conversation::install(lua, &rexy, &self.conversation)?;
        prompts::install(lua, &rexy, &self.host, &self.prompts)?;
        store::install(lua, &rexy, &self.store)?;
        timers::install(lua, &rexy, &self.timers)
    }
}

pub(crate) struct Ui {
    script: Option<Script>,
    runtime: Runtime,
    /// The file `/reload-ui` reads, even if it did not exist at startup.
    path: Option<PathBuf>,
    snapshot: Option<State>,
    /// Panels in drawing order. At most one panel replaces the transcript.
    pub(crate) panels: Vec<Panel>,
    pub(crate) status: Option<StyledLine>,
    pub(crate) max_width: Option<u16>,
    pub(crate) user_alignment: UserAlignment,
    pub(crate) model_alignment: ModelAlignment,
    pub(crate) tools: ToolVisibility,
    pub(crate) activity_notices: bool,
    pub(crate) theme: Theme,
    pub(crate) preference: crate::theme::Preference,
    pub(crate) error: Option<String>,
    /// Set when a callback may have changed what panels or the status show.
    view_dirty: bool,
    annotations: annotations::Annotations,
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
            runtime: Runtime::default(),
            path: None,
            view_dirty: false,
            snapshot: None,
            panels: Vec::new(),
            status: None,
            max_width: None,
            user_alignment: UserAlignment::default(),
            model_alignment: ModelAlignment::default(),
            tools: ToolVisibility::default(),
            activity_notices: true,
            theme: Theme::default(),
            preference: crate::theme::Preference::default(),
            error: None,
            annotations: annotations::Annotations::default(),
        }
    }
}

struct Script {
    max_width: Option<u16>,
    transcript: TranscriptSettings,
    composer: ComposerSettings,
    theme: Option<Theme>,
    engine: Engine,
    commands: BTreeMap<String, Command>,
    keymap: keymap::Keymap,
    on_change: Option<Function>,
    /// Panel callbacks in drawing order; `panel` comes before named `panels`.
    panels: Vec<Option<Function>>,
    status: Option<Function>,
    annotate: Option<Function>,
    handlers: BTreeMap<Hook, Function>,
}

/// A script callback that can be turned off without unloading the script.
#[derive(Clone, Copy)]
enum Slot {
    Command,
    OnChange,
    Panel(usize),
    Status,
    Hook(Hook),
    Timer(u32),
    Annotate,
}

impl Slot {
    fn label(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::OnChange => "on_change",
            Self::Panel(_) => "panel",
            Self::Status => "status",
            Self::Hook(hook) => hook.name(),
            Self::Timer(_) => "timer",
            Self::Annotate => "annotate",
        }
    }
}

struct Command {
    description: String,
    takes_arguments: bool,
    run: Function,
    complete: Option<Function>,
}

#[derive(Clone, PartialEq, Serialize)]
pub(crate) struct State {
    pub(crate) workspace: Option<String>,
    pub(crate) session: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) mode: Option<&'static str>,
    pub(crate) phase: String,
    pub(crate) working: bool,
    pub(crate) transcript_lines: usize,
    pub(crate) columns: u16,
    pub(crate) rows: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Panel {
    pub(crate) placement: Placement,
    pub(crate) title: String,
    pub(crate) lines: Vec<StyledLine>,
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
        let Some(selected) = startup_path(explicit, offline) else {
            return Self::default();
        };
        let path = selected.as_ref();
        let runtime = Runtime::default();
        let mut ui = match Script::load(path, &runtime) {
            Ok(script) => Self::with_script(script, runtime),
            Err(error) if explicit.is_none() && error.kind() == io::ErrorKind::NotFound => {
                Self::default()
            }
            Err(error) => {
                let mut ui = Self {
                    runtime,
                    ..Self::default()
                };
                ui.fail(&error.to_string());
                ui
            }
        };
        ui.path = Some(path.to_path_buf());
        ui
    }

    /// Replaces the script with the current contents of its file.
    ///
    /// The running script stays active if the file cannot load. Startup
    /// settings for tool visibility and notices are not reapplied, so runtime
    /// toggles keep their state.
    pub(crate) fn reload(&mut self) -> Result<(), String> {
        let path = self
            .path
            .clone()
            .ok_or("Start Rexy with --ui-config to reload a UI file in offline mode.")?;
        let mark = self.runtime.host.borrow_mut().begin_callback();
        let script = Script::load(&path, &self.runtime).map_err(|error| {
            self.runtime.host.borrow_mut().discard_effects_from(mark);
            let message = format!("UI Lua: {error}");
            self.runtime.host.borrow_mut().log(&message);
            message
        })?;
        // Timers and open dialogs hold callbacks from the replaced script.
        self.runtime.timers.borrow_mut().clear();
        self.runtime.prompts.borrow_mut().clear();
        let runtime = self.runtime.clone();
        let tools = self.tools;
        let activity_notices = self.activity_notices;
        *self = Self {
            path: Some(path),
            tools,
            activity_notices,
            preference: std::mem::take(&mut self.preference),
            ..Self::with_script(script, runtime)
        };
        self.restore_theme();
        Ok(())
    }

    fn with_script(script: Script, runtime: Runtime) -> Self {
        Self {
            max_width: script.max_width,
            user_alignment: script.transcript.user_alignment,
            model_alignment: script.composer.model_alignment,
            tools: script.transcript.tools,
            activity_notices: script.transcript.activity_notices.unwrap_or(true),
            theme: script.theme.unwrap_or_default(),
            script: Some(script),
            runtime,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn from_source(source: &str) -> mlua::Result<Self> {
        let runtime = Runtime::default();
        let script = Script::from_source(source.as_bytes(), Path::new("ui.lua"), &runtime)?;
        Ok(Self::with_script(script, runtime))
    }

    /// Shows a script failure and keeps it in the Lua message log.
    fn fail(&mut self, error: &str) {
        let message = format!("UI Lua: {error}");
        self.runtime.host.borrow_mut().log(&message);
        self.error = Some(message);
    }

    /// Returns the effects that callbacks requested since the last call.
    pub(crate) fn take_effects(&self) -> Vec<Effect> {
        self.runtime.host.borrow_mut().take_effects()
    }

    /// Makes the current draft available to `rexy.composer.text()`.
    pub(crate) fn observe_composer(&self, text: &str) {
        self.runtime.host.borrow_mut().observe_composer(text);
    }

    /// Copies the messages scripts can read when the transcript changed.
    pub(crate) fn observe_messages<I>(
        &self,
        key: conversation::TranscriptKey,
        newest: impl FnOnce() -> I,
    ) where
        I: Iterator<Item = conversation::Message>,
    {
        self.runtime
            .conversation
            .borrow_mut()
            .observe_messages(key, newest);
    }

    /// Copies the edit list scripts can read when its revision changed.
    pub(crate) fn observe_edits(
        &self,
        revision: u64,
        edits: impl FnOnce() -> Vec<conversation::Edit>,
    ) {
        self.runtime
            .conversation
            .borrow_mut()
            .observe_edits(revision, edits);
    }

    /// Puts an earlier client's Lua messages before this client's messages.
    pub(crate) fn continue_log(&mut self, previous: &Self) {
        let earlier = previous.runtime.host.borrow().log_lines();
        self.runtime.host.borrow_mut().prepend_log(earlier);
    }

    pub(crate) fn log_text(&self) -> String {
        self.runtime.host.borrow().log_text()
    }

    pub(crate) fn entries(&self) -> Vec<Entry> {
        let mut entries: Vec<_> = actions::BUILTINS.iter().map(Entry::from).collect();
        if let Some(script) = &self.script {
            entries.extend(script.commands.iter().map(|(name, command)| Entry {
                name: name.clone(),
                description: command.description.clone(),
                title: command.description.clone(),
                group: "Lua",
                shortcut: script.keymap.shortcut(name),
                search_terms: &[],
                takes_arguments: command.takes_arguments,
            }));
            for entry in &mut entries {
                Self::show_mapped_shortcut(&script.keymap, entry);
            }
        }
        entries.sort_by_key(|entry| {
            ["Session", "Review", "Workspace", "Memory", "Sharing", "Lua"]
                .iter()
                .position(|group| *group == entry.group)
        });
        entries
    }

    /// Replaces a built-in shortcut that the script remapped or turned off.
    fn show_mapped_shortcut(keymap: &keymap::Keymap, entry: &mut Entry) {
        if entry.group == "Lua" && entry.shortcut.is_some() {
            return;
        }
        if let Some(keys) = keymap.shortcut(&entry.name) {
            entry.shortcut = Some(keys);
        } else if entry
            .shortcut
            .as_deref()
            .is_some_and(|keys| keymap.binds(&key_spelling(keys)))
        {
            entry.shortcut = None;
        }
    }

    /// Matches a key against the script's key maps.
    pub(crate) fn key(&mut self, screen: Screen, event: KeyEvent) -> Option<KeyOutcome> {
        self.script.as_mut()?.keymap.key(screen, event)
    }

    /// Runs a script command. `None` means no script command has that name.
    ///
    /// A command can return a built-in action to run, or `nil` when it acts
    /// only through the `rexy` module.
    pub(crate) fn run(&mut self, name: &str, arguments: &str) -> Option<CommandResult> {
        self.script.as_ref()?.commands.get(name)?;
        let state = self.snapshot.clone();
        let request = self.guarded(Slot::Command, |script, _| {
            script.run(&script.commands[name], arguments, state.as_ref())
        });
        Some(request.map_or(CommandResult::Failed, CommandResult::Completed))
    }

    /// Asks a command for argument choices. `None` means the command does not
    /// complete arguments or its callback failed.
    pub(crate) fn complete(&mut self, name: &str, arguments: &str) -> Option<Vec<Choice>> {
        let complete = self.script.as_ref()?.commands.get(name)?.complete.clone()?;
        let state = self.snapshot.clone();
        self.guarded(Slot::Command, |script, lua| {
            script.engine.reset_budget();
            completion::parse(complete.call((arguments, to_lua(lua, &state)?))?)
        })
    }

    /// Lets `on.submit` keep, rewrite, or hold a prompt before it is sent.
    pub(crate) fn submit(&mut self, text: &str) -> Submit {
        let state = self.snapshot.clone();
        self.call_hook(Hook::Submit, |lua| {
            (text.to_owned(), to_lua(lua, &state)?).into_lua_multi(lua)
        })
        .map_or(Ok(Submit::Keep), events::submit_decision)
        .unwrap_or_else(|error| {
            self.disable(Slot::Hook(Hook::Submit), &error);
            Submit::Keep
        })
    }

    /// Delivers live events and view changes to the script's callbacks.
    pub(crate) fn update(&mut self, state: State, live: Vec<LiveEvent>) {
        if self.script.is_none() {
            return;
        }
        for event in live {
            self.deliver(&event);
        }
        if self.snapshot.as_ref() != Some(&state) {
            if self.snapshot.as_ref().map(|previous| &previous.session) != Some(&state.session) {
                // Message sequences restart in another session.
                self.annotations.clear();
            }
            let previous = self.snapshot.replace(state);
            self.view_changed(previous.as_ref());
        } else if self.view_dirty {
            self.render_view();
        }
    }

    /// Lines `annotate` added under a message.
    pub(crate) fn annotation(&self, sequence: i64) -> &[StyledLine] {
        self.annotations.get(sequence)
    }

    /// Runs `annotate` for messages without a current annotation, newest
    /// first and at most `CALLS_PER_UPDATE` times. Reports whether any
    /// annotation changed.
    pub(crate) fn annotate<'a>(
        &mut self,
        newest: impl Iterator<Item = AnnotatedMessage<'a>>,
    ) -> bool {
        let Some(annotate) = self
            .script
            .as_ref()
            .and_then(|script| script.annotate.clone())
        else {
            return false;
        };
        let state = self.snapshot.clone();
        let mut calls = 0;
        for message in newest {
            if calls == annotations::CALLS_PER_UPDATE {
                break;
            }
            if self.annotations.is_current(&message) {
                continue;
            }
            calls += 1;
            let lines = self.guarded(Slot::Annotate, |script, lua| {
                script.engine.reset_budget();
                let table = lua.create_table()?;
                table.set("role", message.role.name())?;
                table.set("text", message.text)?;
                table.set("sequence", message.sequence)?;
                let value = annotate.call((table, to_lua(lua, &state)?))?;
                let lines: Option<Vec<StyledLine>> = lua.from_value(value)?;
                let lines = lines.unwrap_or_default();
                if lines.len() > annotations::MAX_LINES
                    || !lines.iter().all(StyledLine::within_limits)
                {
                    return Err(mlua::Error::runtime(
                        "annotate returns at most 8 lines of up to 512 bytes",
                    ));
                }
                Ok(lines)
            });
            let Some(lines) = lines else {
                break;
            };
            self.annotations.store(&message, lines);
        }
        calls > 0
    }

    /// Runs timers that are due. The view redraws on the next update.
    pub(crate) fn run_timers(&mut self, now: std::time::Instant) {
        if self.script.is_none() {
            return;
        }
        let due = self.runtime.timers.borrow_mut().take_due(now);
        for (id, callback) in due {
            self.guarded(Slot::Timer(id), |script, _| {
                script.engine.reset_budget();
                callback.call::<()>(())
            });
        }
    }

    /// Runs the callback of a `rexy.ui` dialog with the user's answer. An
    /// answer to a replaced or reloaded dialog does nothing.
    pub(crate) fn answer_prompt(&mut self, id: u32, answer: prompts::Answer) {
        let Some(script) = &self.script else {
            return;
        };
        let call = self
            .runtime
            .prompts
            .borrow_mut()
            .answer(script.engine.lua(), id, answer);
        match call {
            Ok(Some((callback, arguments))) => {
                self.guarded(Slot::Command, |script, _| {
                    script.engine.reset_budget();
                    callback.call::<()>(arguments)
                });
            }
            Ok(None) => {}
            Err(error) => self.disable(Slot::Command, &error),
        }
    }

    /// Opens the per-workspace `rexy.store` file.
    pub(crate) fn open_store(&mut self, state: &Path, target: &Path, mode: &str) {
        match store::Store::open(state, target, mode) {
            Ok(store) => *self.runtime.store.borrow_mut() = store,
            Err(error) => self.fail(&format!("rexy.store: {error}")),
        }
    }

    /// Writes store changes that callbacks made.
    pub(crate) fn flush_store(&mut self) {
        let result = self.runtime.store.borrow_mut().flush();
        if let Err(error) = result {
            self.fail(&format!("rexy.store: {error}"));
        }
    }

    fn deliver(&mut self, event: &LiveEvent) {
        let hook = match event {
            LiveEvent::Tool { .. } => Hook::Tool,
            LiveEvent::Edit { .. } => Hook::Edit,
        };
        let state = self.snapshot.clone();
        self.call_hook(hook, |lua| {
            (to_lua(lua, event)?, to_lua(lua, &state)?).into_lua_multi(lua)
        });
    }

    fn view_changed(&mut self, previous: Option<&State>) {
        let Some(state) = self.snapshot.clone() else {
            return;
        };
        self.guarded(Slot::OnChange, |script, lua| {
            let Some(on_change) = &script.on_change else {
                return Ok(());
            };
            script.engine.reset_budget();
            on_change.call::<()>((to_lua(lua, &state)?, to_lua(lua, &previous)?))
        });
        for hook in events::transitions(&state, previous) {
            let previous_session = previous.and_then(|previous| previous.session.clone());
            self.call_hook(hook, |lua| match hook {
                Hook::Session => (to_lua(lua, &state)?, previous_session).into_lua_multi(lua),
                _ => to_lua(lua, &state)?.into_lua_multi(lua),
            });
        }
        self.render_view();
    }

    fn render_view(&mut self) {
        let Some(state) = self.snapshot.clone() else {
            return;
        };
        self.render_panels(&state);
        self.status = self
            .guarded(Slot::Status, |script, _| script.render_status(&state))
            .flatten();
        self.view_dirty = false;
    }

    fn render_panels(&mut self, state: &State) {
        let count = self.script.as_ref().map_or(0, |script| script.panels.len());
        let mut panels = Vec::new();
        for index in 0..count {
            let panel = self.guarded(Slot::Panel(index), |script, _| {
                script.render_panel(index, state)
            });
            panels.extend(panel.flatten());
        }
        self.panels = panels;
    }

    /// Calls a handler if the script defines one and returns its result.
    fn call_hook(
        &mut self,
        hook: Hook,
        arguments: impl FnOnce(&Lua) -> mlua::Result<mlua::MultiValue>,
    ) -> Option<Value> {
        self.guarded(Slot::Hook(hook), |script, lua| {
            let Some(handler) = script.handlers.get(&hook) else {
                return Ok(None);
            };
            script.engine.reset_budget();
            handler.call::<Value>(arguments(lua)?).map(Some)
        })
        .flatten()
    }

    /// Runs one callback and turns off only that callback when it fails.
    ///
    /// Effects that the failed callback requested are discarded, so a
    /// failure never applies part of a callback's work.
    fn guarded<R>(
        &mut self,
        slot: Slot,
        call: impl FnOnce(&Script, &Lua) -> mlua::Result<R>,
    ) -> Option<R> {
        let script = self.script.as_ref()?;
        let mark = self.runtime.host.borrow_mut().begin_callback();
        let result = call(script, script.engine.lua());
        if !matches!(slot, Slot::Panel(_) | Slot::Status | Slot::Annotate) {
            self.view_dirty = true;
        }
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.runtime.host.borrow_mut().discard_effects_from(mark);
                self.disable(slot, &error);
                None
            }
        }
    }

    fn disable(&mut self, slot: Slot, error: &mlua::Error) {
        if let Some(script) = &mut self.script {
            match slot {
                Slot::Command => {}
                Slot::OnChange => script.on_change = None,
                Slot::Panel(index) => script.panels[index] = None,
                Slot::Status => {
                    script.status = None;
                    self.status = None;
                }
                Slot::Hook(hook) => {
                    script.handlers.remove(&hook);
                }
                Slot::Timer(id) => self.runtime.timers.borrow_mut().cancel(id),
                Slot::Annotate => script.annotate = None,
            }
        }
        let suffix = match slot {
            Slot::Command => "",
            _ => " Rexy turned it off until ui.lua reloads.",
        };
        self.fail(&format!("{} failed: {error}{suffix}", slot.label()));
    }
}

pub(crate) enum CommandResult {
    Completed(Option<ActionRequest>),
    Failed,
}

impl Script {
    fn load(path: &Path, runtime: &Runtime) -> io::Result<Self> {
        let mut source = Vec::new();
        File::open(path)?
            .take(MAX_SOURCE + 1)
            .read_to_end(&mut source)?;
        Self::from_source(&source, path, runtime)
            .map_err(|error| io::Error::other(error.to_string()))
    }

    fn from_source(source: &[u8], path: &Path, runtime: &Runtime) -> mlua::Result<Self> {
        let engine = Engine::new()?;
        runtime.install(engine.lua())?;
        let modules = path.parent().map(|directory| directory.join("lua"));
        modules::install(engine.lua(), modules)?;
        // Name the chunk by file name alone so error locations stay short
        // enough for the footer, like `lua/<module>.lua` for modules.
        let name = path.file_name().map_or(path, Path::new);
        let config: Table = engine.lua().unpack(engine.evaluate_value(source, name)?)?;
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
        let theme = theme::parse(engine.lua(), &config)?;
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
                let takes_arguments = command
                    .get::<Option<bool>>("takes_arguments")?
                    .unwrap_or(false);
                let complete: Option<Function> = command.get("complete")?;
                if complete.is_some() && !takes_arguments {
                    return Err(mlua::Error::runtime(format!(
                        "Command {name} has complete but does not take arguments"
                    )));
                }
                commands.insert(
                    name,
                    Command {
                        description,
                        takes_arguments,
                        run: command.get("run")?,
                        complete,
                    },
                );
            }
        }
        let keymap = keymap::Keymap::parse(config.get("keymaps")?, |label| {
            actions::find(label).is_some_and(|item| item.arguments.is_none())
                || commands
                    .get(label)
                    .is_some_and(|command| !command.takes_arguments)
        })?;
        Ok(Self {
            max_width,
            transcript: transcript.unwrap_or_default(),
            composer: composer.unwrap_or_default(),
            theme,
            engine,
            commands,
            keymap,
            on_change: config.get("on_change")?,
            panels: panel_callbacks(&config)?,
            status: config.get("status")?,
            annotate: config.get("annotate")?,
            handlers: events::parse(config.get("on")?)?,
        })
    }

    fn run(
        &self,
        command: &Command,
        arguments: &str,
        state: Option<&State>,
    ) -> mlua::Result<Option<ActionRequest>> {
        self.engine.reset_budget();
        let lua = self.engine.lua();
        let result = command.run.call((arguments, to_lua(lua, &state)?))?;
        let Some(request): Option<ActionRequest> = lua.from_value(result)? else {
            return Ok(None);
        };
        if actions::find(&request.action).is_none()
            || request.arguments.len() > rexy_protocol::MAX_MESSAGE_BYTES
        {
            return Err(mlua::Error::runtime(
                "Return a registered built-in action and valid arguments",
            ));
        }
        Ok(Some(request))
    }

    fn render_panel(&self, index: usize, state: &State) -> mlua::Result<Option<Panel>> {
        let lua = self.engine.lua();
        let Some(render) = &self.panels[index] else {
            return Ok(None);
        };
        self.engine.reset_budget();
        let value = render.call(to_lua(lua, state)?)?;
        let panel: Option<Panel> = lua.from_value(value)?;
        if panel.as_ref().is_some_and(|panel| {
            panel.title.len() > 100
                || panel.lines.len() > 32
                || !panel.lines.iter().all(StyledLine::within_limits)
        }) {
            return Err(mlua::Error::runtime("Panel content exceeds its size limit"));
        }
        Ok(panel)
    }

    fn render_status(&self, state: &State) -> mlua::Result<Option<StyledLine>> {
        let lua = self.engine.lua();
        let Some(render) = &self.status else {
            return Ok(None);
        };
        self.engine.reset_budget();
        let value = render.call(to_lua(lua, state)?)?;
        let status: Option<StyledLine> = lua.from_value(value)?;
        if status
            .as_ref()
            .is_some_and(|status| !status.within_limits())
        {
            return Err(mlua::Error::runtime(
                "Status content exceeds its size limit",
            ));
        }
        Ok(status)
    }
}

/// Reads `panel` and up to four named `panels`, sorted by name.
fn panel_callbacks(config: &Table) -> mlua::Result<Vec<Option<Function>>> {
    let mut callbacks = vec![config.get::<Option<Function>>("panel")?];
    if let Some(named) = config.get::<Option<Table>>("panels")? {
        let mut named = named
            .pairs::<String, Function>()
            .collect::<mlua::Result<Vec<_>>>()?;
        if named.len() > 4 {
            return Err(mlua::Error::runtime("Define at most four named panels"));
        }
        named.sort_by(|(left, _), (right, _)| left.cmp(right));
        callbacks.extend(named.into_iter().map(|(_, callback)| Some(callback)));
    }
    callbacks.retain(Option::is_some);
    Ok(callbacks)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Loads a UI file outside the terminal and runs its view callbacks once.
///
/// Returns a summary of what the file defines, or the first error.
pub(crate) fn check(explicit: Option<&Path>) -> Result<String, String> {
    let path = explicit
        .map(Path::to_path_buf)
        .or_else(default_path)
        .ok_or("Pass --ui-config PATH; Rexy could not find a configuration directory.")?;
    let runtime = Runtime::default();
    let script =
        Script::load(&path, &runtime).map_err(|error| format!("{}: {error}", path.display()))?;
    let summary = format!(
        "{}: {} commands, {} key maps, {} event handlers, {} panels{}",
        path.display(),
        script.commands.len(),
        script.keymap.len(),
        script.handlers.len(),
        script.panels.len(),
        if script.status.is_some() {
            ", status line"
        } else {
            ""
        },
    );
    let mut ui = Ui::with_script(script, runtime);
    ui.update(
        State {
            workspace: Some("/workspace".into()),
            session: Some("check".into()),
            model: Some("model".into()),
            mode: Some("work"),
            phase: "Ready".into(),
            working: false,
            transcript_lines: 0,
            columns: 120,
            rows: 40,
        },
        Vec::new(),
    );
    match ui.error {
        Some(error) => Err(format!("{}: {error}", path.display())),
        None => Ok(summary),
    }
}

/// Converts a value for a callback, with absent fields as `nil`.
///
/// mlua's default turns `None` into a `NULL` value that is truthy and not
/// equal to `nil`, so `state.session == nil` would never match.
fn to_lua<T: Serialize + ?Sized>(lua: &Lua, value: &T) -> mlua::Result<Value> {
    let options = mlua::SerializeOptions::new().serialize_none_to_null(false);
    lua.to_value_with(value, options)
}

/// Converts a palette shortcut such as `Ctrl+L` to key map spelling.
fn key_spelling(shortcut: &str) -> String {
    match shortcut.rsplit_once('+') {
        Some((modifiers, key)) if key.len() == 1 => {
            format!("{modifiers}+{}", key.to_ascii_lowercase())
        }
        _ => shortcut.to_owned(),
    }
}

pub(crate) fn startup_path(
    explicit: Option<&Path>,
    offline: bool,
) -> Option<std::borrow::Cow<'_, Path>> {
    explicit.map(std::borrow::Cow::Borrowed).or_else(|| {
        (!offline)
            .then(default_path)
            .flatten()
            .map(std::borrow::Cow::Owned)
    })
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

    fn parse(source: &[u8], path: &Path) -> mlua::Result<Script> {
        Script::from_source(source, path, &Runtime::default())
    }

    fn plain_lines(panel: &Panel) -> Vec<String> {
        panel
            .lines
            .iter()
            .map(|line| match line {
                StyledLine::Plain(text) => text.clone(),
                StyledLine::Spans(_) => "<spans>".into(),
            })
            .collect()
    }

    #[test]
    fn renders_named_panels_in_order_and_a_status_line() -> mlua::Result<()> {
        let mut ui = Ui::from_source(
            "return {
                panels = {
                    zeta = function() return { placement = 'right', title = 'Z', lines = {} } end,
                    alpha = function() return { placement = 'top', title = 'A', lines = {
                        { { text = 'ok', role = 'success' } },
                    } } end,
                },
                status = function(s) return { { text = s.phase, role = 'working' } } end,
            }",
        )?;
        ui.update(ready_state(), Vec::new());
        let titles: Vec<_> = ui.panels.iter().map(|panel| panel.title.as_str()).collect();
        assert_eq!(titles, ["A", "Z"]);
        assert_eq!(ui.status.as_ref().map(StyledLine::width), Some(5));
        assert!(Ui::from_source(
            "local f = function() end
            return { panels = { a = f, b = f, c = f, d = f, e = f } }"
        )
        .is_err());
        Ok(())
    }

    fn ready_state() -> State {
        State {
            workspace: None,
            session: None,
            model: None,
            mode: None,
            phase: "Ready".into(),
            working: false,
            transcript_lines: 0,
            columns: 48,
            rows: 24,
        }
    }

    #[test]
    fn delivers_events_and_turns_off_only_the_failing_handler() -> mlua::Result<()> {
        let mut ui = Ui::from_source(
            "local seen = {}
            return {
                on = {
                    submit = function(text)
                        if text == 'hold' then return false end
                        if text == 'boom' then error('bad submit') end
                        return text .. '!'
                    end,
                    session = function(s, previous) table.insert(seen, 'session:' .. s.session) end,
                    turn_start = function() table.insert(seen, 'start') end,
                    turn_end = function() table.insert(seen, 'end') end,
                    tool = function(event) table.insert(seen, event.name .. ':' .. event.outcome) end,
                    edit = function(event) table.insert(seen, 'edit:' .. event.files[1]) end,
                },
                panel = function() return { placement = 'top', title = 'Seen', lines = seen } end,
            }",
        )?;
        let session = State {
            session: Some("a".into()),
            ..ready_state()
        };
        ui.update(session.clone(), Vec::new());
        ui.update(
            State {
                working: true,
                ..session.clone()
            },
            vec![LiveEvent::Tool {
                name: "workspace.read".into(),
                outcome: "succeeded",
            }],
        );
        ui.update(
            session,
            vec![LiveEvent::Edit {
                files: vec!["src/lib.rs".into()],
            }],
        );
        assert_eq!(
            ui.panels.first().map(plain_lines),
            Some(vec![
                "session:a".into(),
                "workspace.read:succeeded".into(),
                "start".into(),
                "edit:src/lib.rs".into(),
                "end".into(),
            ])
        );

        assert_eq!(ui.submit("hi"), Submit::Replace("hi!".into()));
        assert_eq!(ui.submit("hold"), Submit::Block);
        assert_eq!(ui.submit("boom"), Submit::Keep);
        assert!(ui
            .error
            .as_deref()
            .is_some_and(|error| error.contains("submit failed")));
        assert_eq!(ui.submit("hi"), Submit::Keep);
        assert!(!ui.panels.is_empty(), "other callbacks keep running");
        Ok(())
    }

    #[test]
    fn reload_replaces_the_script_and_keeps_it_when_the_file_breaks() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("ui.lua");
        std::fs::create_dir(directory.path().join("lua"))?;
        std::fs::write(directory.path().join("lua/width.lua"), "return 100")?;
        std::fs::write(&path, "return { layout = { max_width = 80 } }")?;
        let mut ui = Ui::load(Some(&path), true);
        assert_eq!(ui.max_width, Some(80));
        ui.tools = ToolVisibility::Hidden;

        std::fs::write(
            &path,
            "return { layout = { max_width = require('width') } }",
        )?;
        assert_eq!(ui.reload(), Ok(()));
        assert_eq!(ui.max_width, Some(100));
        assert_eq!(ui.tools, ToolVisibility::Hidden);

        std::fs::write(&path, "return {")?;
        assert!(ui.reload().is_err());
        assert_eq!(ui.max_width, Some(100));
        assert!(ui.log_text().contains("UI Lua"));
        Ok(())
    }

    #[test]
    fn timers_refresh_panels_and_failing_timers_stop() -> mlua::Result<()> {
        let mut ui = Ui::from_source(
            "local ticks = 0
            rexy.every(100, function() ticks = ticks + 1 end)
            rexy.defer(0, function() error('late failure') end)
            return { panel = function()
                return { placement = 'top', title = 'Ticks', lines = { tostring(ticks) } }
            end }",
        )?;
        ui.update(ready_state(), Vec::new());
        assert_eq!(
            ui.panels.first().map(plain_lines),
            Some(vec!["0".to_owned()])
        );

        let later = std::time::Instant::now() + std::time::Duration::from_millis(150);
        ui.run_timers(later);
        ui.update(ready_state(), Vec::new());
        assert_eq!(
            ui.panels.first().map(plain_lines),
            Some(vec!["1".to_owned()])
        );
        assert!(ui.log_text().contains("timer failed: "));
        assert!(ui.log_text().contains("late failure"));

        ui.run_timers(later + std::time::Duration::from_millis(100));
        ui.update(ready_state(), Vec::new());
        assert_eq!(
            ui.panels.first().map(plain_lines),
            Some(vec!["2".to_owned()])
        );
        Ok(())
    }

    #[test]
    fn errors_name_the_file_without_its_directory() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("ui.lua");
        std::fs::write(&path, "\nerror('broken')")?;
        let error = check(Some(&path)).err().unwrap_or_default();
        let location = error.rsplit_once(": runtime error: ").map(|(_, rest)| rest);
        assert!(
            location.is_some_and(|rest| rest.starts_with("ui.lua:2: broken")),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn check_reports_definitions_and_view_callback_failures() -> io::Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(
            file.path(),
            "return {
                commands = { a = { description = 'A', run = function() end } },
                keymaps = { ['Ctrl+k'] = 'a' },
                on = { submit = function() end },
                status = function() return 'ok' end,
            }",
        )?;
        let summary = check(Some(file.path())).map_err(io::Error::other)?;
        assert!(
            summary.ends_with("1 commands, 1 key maps, 1 event handlers, 0 panels, status line"),
            "{summary}"
        );

        std::fs::write(
            file.path(),
            "return { panel = function() error('no panel') end }",
        )?;
        assert!(check(Some(file.path())).is_err_and(|error| error.contains("no panel")));
        std::fs::write(
            file.path(),
            "return { keymaps = { ['Ctrl+c'] = 'history' } }",
        )?;
        assert!(check(Some(file.path())).is_err_and(|error| error.contains("built-in")));
        Ok(())
    }

    #[test]
    fn absent_state_fields_are_nil_in_callbacks() -> mlua::Result<()> {
        let mut ui = Ui::from_source(
            "return {
                panel = function(state)
                    return { placement = 'top', title = 'State', lines = {
                        tostring(state.session == nil), state.mode or 'no mode',
                    } }
                end,
                status = function(state) return { { text = state.model or '?', role = 'muted' } } end,
            }",
        )?;
        ui.update(ready_state(), Vec::new());
        assert_eq!(
            ui.panels.first().map(plain_lines),
            Some(vec!["true".to_owned(), "no mode".to_owned()])
        );
        assert!(ui.status.is_some(), "{:?}", ui.error);
        Ok(())
    }

    #[test]
    fn a_workspace_switch_keeps_earlier_lua_messages() -> mlua::Result<()> {
        let before = Ui::from_source("print('first workspace') return {}")?;
        let mut after = Ui::from_source("print('second workspace') return {}")?;
        after.continue_log(&before);
        assert_eq!(after.log_text(), "first workspace\nsecond workspace");
        Ok(())
    }

    #[test]
    fn rejects_unknown_events() {
        assert!(parse(
            b"return { on = { tick = function() end } }",
            Path::new("ui.lua")
        )
        .is_err());
    }

    #[test]
    fn commands_can_act_through_the_rexy_module_and_failures_are_logged() -> mlua::Result<()> {
        let mut ui = Ui::from_source(
            "return { commands = {
                stamp = { description = 'Stamp', run = function()
                    rexy.composer.insert('ok')
                end },
                broken = { description = 'Broken', run = function()
                    rexy.notify('partial')
                    error('boom')
                end },
            } }",
        )?;
        assert!(matches!(
            ui.run("stamp", ""),
            Some(CommandResult::Completed(None))
        ));
        assert_eq!(ui.take_effects(), vec![Effect::InsertComposer("ok".into())]);
        assert!(matches!(ui.run("broken", ""), Some(CommandResult::Failed)));
        assert!(ui.take_effects().is_empty());
        assert!(ui.log_text().contains("boom"));
        assert!(ui.run("missing", "").is_none());
        Ok(())
    }

    #[test]
    fn exposes_commands_keymaps_and_layout_through_restricted_callbacks() -> mlua::Result<()> {
        let script = parse(br"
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
        let state = ready_state();
        assert_eq!(script.keymap.shortcut("notes").as_deref(), Some("F4"));
        assert_eq!(
            script
                .run(&script.commands["notes"], "build", Some(&state))?
                .map(|request| request.arguments),
            Some("build".into())
        );
        let mut ui = Ui::with_script(script, Runtime::default());
        ui.update(state, Vec::new());
        assert_eq!(
            ui.panels.first().map(plain_lines),
            Some(vec!["1".to_owned()])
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
            assert_eq!(parse(source.as_bytes(), path)?.max_width, width);
        }
        for source in [
            "return { layout = { max_width = 0 } }",
            "return { layout = { max_width = 'wide' } }",
        ] {
            assert!(parse(source.as_bytes(), path).is_err(), "{source}");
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
                parse(source.as_bytes(), path)?.transcript.user_alignment,
                alignment
            );
        }
        assert!(parse(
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
        let script = parse(b"return { composer = { model_alignment = 'left' } }", path)?;
        assert_eq!(script.composer.model_alignment, ModelAlignment::Left);
        assert!(parse(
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
        let script = parse(
            b"return { transcript = { tools = 'hidden', activity_notices = false } }",
            path,
        )?;
        assert_eq!(script.transcript.tools, ToolVisibility::Hidden);
        assert_eq!(script.transcript.activity_notices, Some(false));
        assert!(parse(b"return { transcript = { tools = 'all' } }", path).is_err());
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
        assert!(parse(b"return { keymaps = { F3 = 'edits' } }", path).is_err());
        assert!(parse(
            b"return { commands = { a = { description = 'A', run = function() end,
                complete = function() end } } }",
            path
        )
        .is_err());
        let script = parse(b"return { panel = function() while true do end end }", path)?;
        let state = ready_state();
        let mut ui = Ui {
            script: Some(script),
            ..Ui::default()
        };
        ui.update(state, Vec::new());
        assert!(ui.panels.is_empty());
        assert!(ui
            .error
            .is_some_and(|error| error.contains("instruction limit")));
        Ok(())
    }
}
