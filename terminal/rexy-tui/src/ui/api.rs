//! The `rexy` module that `ui.lua` uses to request client effects.
//!
//! Lua callbacks run while the client draws or handles input, so they cannot
//! act on the client directly. Each function records an effect that the client
//! applies after the callback returns, in the order the script requested it.

use crate::actions;
use rexy_lua::mlua::{self, Lua, MultiValue, Table, Value};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

/// Increases when the `rexy` module or `ui.lua` callbacks change, so a
/// script can check for a feature before it uses it.
pub(crate) const API_VERSION: u32 = 2;
const MAX_EFFECTS: usize = 16;
const MAX_TEXT: usize = rexy_protocol::MAX_MESSAGE_BYTES;
const MAX_LOG_LINES: usize = 200;
const MAX_LOG_LINE: usize = 512;

/// A client change that a script requested.
#[derive(Debug, PartialEq)]
pub(crate) enum Effect {
    Notify { text: String, level: Level },
    SetComposer(String),
    InsertComposer(String),
    Send(String),
    Action { name: String, arguments: String },
    Prompt(super::prompts::Request),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Level {
    Info,
    Error,
}

/// State shared between the client and the functions in the `rexy` module.
#[derive(Default)]
pub(crate) struct Host {
    effects: Vec<Effect>,
    callback_start: usize,
    log: VecDeque<String>,
    composer: String,
}

pub(crate) type SharedHost = Rc<RefCell<Host>>;

impl Host {
    pub(crate) fn take_effects(&mut self) -> Vec<Effect> {
        self.callback_start = 0;
        std::mem::take(&mut self.effects)
    }

    /// Starts a callback's effect allowance and returns its first position.
    pub(crate) fn begin_callback(&mut self) -> usize {
        self.callback_start = self.effects.len();
        self.callback_start
    }

    pub(crate) fn discard_effects_from(&mut self, mark: usize) {
        self.effects.truncate(mark);
    }

    pub(crate) fn observe_composer(&mut self, text: &str) {
        if self.composer != text {
            text.clone_into(&mut self.composer);
        }
    }

    pub(crate) fn log(&mut self, line: &str) {
        if self.log.len() == MAX_LOG_LINES {
            self.log.pop_front();
        }
        let mut line = line.replace(char::is_control, " ");
        if line.len() > MAX_LOG_LINE {
            let end = (0..=MAX_LOG_LINE)
                .rev()
                .find(|index| line.is_char_boundary(*index))
                .unwrap_or_default();
            line.truncate(end);
        }
        self.log.push_back(line);
    }

    pub(crate) fn log_lines(&self) -> Vec<String> {
        self.log.iter().cloned().collect()
    }

    /// Adds older lines before the current ones, keeping the newest lines.
    pub(crate) fn prepend_log(&mut self, earlier: Vec<String>) {
        for line in earlier.into_iter().rev() {
            if self.log.len() == MAX_LOG_LINES {
                break;
            }
            self.log.push_front(line);
        }
    }

    pub(crate) fn log_text(&self) -> String {
        if self.log.is_empty() {
            return "No Lua messages. Use rexy.log or print in ui.lua.".into();
        }
        self.log.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    pub(crate) fn push(&mut self, effect: Effect) -> mlua::Result<()> {
        if self.effects.len() - self.callback_start >= MAX_EFFECTS {
            return Err(mlua::Error::runtime(
                "A callback can request at most 16 client effects",
            ));
        }
        self.effects.push(effect);
        Ok(())
    }
}

/// Defines the `rexy` global and routes `print` to the Lua message log.
pub(crate) fn install(lua: &Lua, host: &SharedHost) -> mlua::Result<()> {
    let rexy = lua.create_table()?;
    rexy.set("notify", notify(lua, host)?)?;
    rexy.set("log", log(lua, host)?)?;
    rexy.set("send", send(lua, host)?)?;
    rexy.set("run", run(lua, host)?)?;
    rexy.set("composer", composer(lua, host)?)?;
    rexy.set("api_version", API_VERSION)?;
    rexy.set("version", env!("CARGO_PKG_VERSION"))?;
    rexy.set(
        "inspect",
        lua.create_function(|lua, value: Value| super::inspect::inspect(lua, &value))?,
    )?;
    lua.globals().set("print", log(lua, host)?)?;
    lua.globals().set("rexy", rexy)
}

fn notify(lua: &Lua, host: &SharedHost) -> mlua::Result<mlua::Function> {
    let host = Rc::clone(host);
    lua.create_function(move |_, (text, level): (String, Option<String>)| {
        let level = match level.as_deref() {
            None | Some("info") => Level::Info,
            Some("error") => Level::Error,
            Some(_) => return Err(mlua::Error::runtime("Use 'info' or 'error' as the level")),
        };
        let text = bounded(text)?;
        host.borrow_mut().push(Effect::Notify { text, level })
    })
}

fn log(lua: &Lua, host: &SharedHost) -> mlua::Result<mlua::Function> {
    let host = Rc::clone(host);
    lua.create_function(move |lua, values: MultiValue| {
        let mut parts = Vec::with_capacity(values.len());
        for value in values {
            parts.push(display(lua, value)?);
        }
        host.borrow_mut().log(&parts.join(" "));
        Ok(())
    })
}

fn send(lua: &Lua, host: &SharedHost) -> mlua::Result<mlua::Function> {
    let host = Rc::clone(host);
    lua.create_function(move |_, text: String| {
        let text = bounded(text)?;
        if text.trim().is_empty() {
            return Err(mlua::Error::runtime("rexy.send needs message text"));
        }
        host.borrow_mut().push(Effect::Send(text))
    })
}

fn run(lua: &Lua, host: &SharedHost) -> mlua::Result<mlua::Function> {
    let host = Rc::clone(host);
    lua.create_function(move |_, (name, arguments): (String, Option<String>)| {
        if actions::find(&name).is_none() {
            return Err(mlua::Error::runtime(format!(
                "rexy.run: '{name}' is not a built-in action"
            )));
        }
        let arguments = bounded(arguments.unwrap_or_default())?;
        host.borrow_mut().push(Effect::Action { name, arguments })
    })
}

fn composer(lua: &Lua, host: &SharedHost) -> mlua::Result<Table> {
    let table = lua.create_table()?;

    let reader = Rc::clone(host);
    table.set(
        "text",
        lua.create_function(move |_, ()| Ok(reader.borrow().composer.clone()))?,
    )?;

    let setter = Rc::clone(host);
    table.set(
        "set",
        lua.create_function(move |_, text: String| {
            let text = bounded(text)?;
            setter.borrow_mut().push(Effect::SetComposer(text))
        })?,
    )?;

    let inserter = Rc::clone(host);
    table.set(
        "insert",
        lua.create_function(move |_, text: String| {
            let text = bounded(text)?;
            inserter.borrow_mut().push(Effect::InsertComposer(text))
        })?,
    )?;
    Ok(table)
}

fn bounded(text: String) -> mlua::Result<String> {
    if text.len() > MAX_TEXT {
        return Err(mlua::Error::runtime("Text exceeds the 4 KiB message limit"));
    }
    Ok(text)
}

fn display(lua: &Lua, value: Value) -> mlua::Result<String> {
    match value {
        Value::String(text) => Ok(text.to_string_lossy()),
        table @ Value::Table(_) => super::inspect::inspect(lua, &table),
        other => lua
            .globals()
            .get::<mlua::Function>("tostring")?
            .call::<String>(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::Engine;
    use std::path::Path;

    fn engine(host: &SharedHost) -> mlua::Result<Engine> {
        let engine = Engine::new()?;
        install(engine.lua(), host)?;
        Ok(engine)
    }

    #[test]
    fn records_effects_in_request_order() -> mlua::Result<()> {
        let host = SharedHost::default();
        host.borrow_mut().observe_composer("draft");
        let engine = engine(&host)?;
        engine.evaluate_value(
            br"
                rexy.composer.set(rexy.composer.text() .. '!')
                rexy.composer.insert(' more')
                rexy.notify('done')
                rexy.notify('failed', 'error')
                rexy.run('mode')
                rexy.send('hello')
            ",
            Path::new("fixture.lua"),
        )?;
        assert_eq!(
            host.borrow_mut().take_effects(),
            vec![
                Effect::SetComposer("draft!".into()),
                Effect::InsertComposer(" more".into()),
                Effect::Notify {
                    text: "done".into(),
                    level: Level::Info
                },
                Effect::Notify {
                    text: "failed".into(),
                    level: Level::Error
                },
                Effect::Action {
                    name: "mode".into(),
                    arguments: String::new()
                },
                Effect::Send("hello".into()),
            ]
        );
        assert!(host.borrow_mut().take_effects().is_empty());
        Ok(())
    }

    #[test]
    fn rejects_unknown_actions_levels_and_effect_floods() -> mlua::Result<()> {
        let host = SharedHost::default();
        let engine = engine(&host)?;
        let name = Path::new("fixture.lua");
        for source in [
            "rexy.run('format-disk')",
            "rexy.notify('x', 'panic')",
            "rexy.send('   ')",
            "for _ = 1, 17 do rexy.notify('x') end",
        ] {
            assert!(
                engine.evaluate_value(source.as_bytes(), name).is_err(),
                "{source}"
            );
        }
        Ok(())
    }

    #[test]
    fn print_and_log_write_bounded_single_lines() -> mlua::Result<()> {
        let host = SharedHost::default();
        let engine = engine(&host)?;
        engine.evaluate_value(
            b"print('a', 1, true, nil) rexy.log('two\\nlines') print({ k = 1 })",
            Path::new("fixture.lua"),
        )?;
        assert_eq!(
            host.borrow().log_text(),
            "a 1 true nil\ntwo lines\n{ k = 1 }"
        );
        for _ in 0..MAX_LOG_LINES {
            host.borrow_mut().log("x");
        }
        assert_eq!(host.borrow().log.len(), MAX_LOG_LINES);
        assert!(!host.borrow().log_text().contains("two lines"));
        Ok(())
    }
}
