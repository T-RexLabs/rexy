//! `rexy.ui.select` and `rexy.ui.input`: dialogs that call back with the
//! user's answer.
//!
//! A request becomes an effect, so the client opens the dialog after the
//! callback that asked for it returns. The client then answers by ID, and the
//! stored callback runs with the choice, the text, or `nil` when cancelled.

use super::api::{Effect, SharedHost};
use rexy_lua::mlua::{self, Function, Lua, Table, Value};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

const MAX_ITEMS: usize = 200;
const MAX_LABEL: usize = 256;
const MAX_TITLE: usize = 120;

#[derive(Debug, PartialEq)]
pub(crate) struct Item {
    pub(crate) label: String,
    pub(crate) detail: String,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Kind {
    Select(Vec<Item>),
    Input { default: String },
}

/// A dialog a script asked the client to show.
#[derive(Debug, PartialEq)]
pub(crate) struct Request {
    pub(crate) id: u32,
    pub(crate) title: String,
    pub(crate) kind: Kind,
}

/// The user's answer to a request.
#[derive(Debug, PartialEq)]
pub(crate) enum Answer {
    /// The 0-based position of the chosen item.
    Chosen(usize),
    Text(String),
    Cancelled,
}

struct Waiting {
    callback: Function,
    /// The script's own item values, passed back as they were given.
    items: Option<Table>,
}

#[derive(Default)]
pub(crate) struct Prompts {
    next_id: u32,
    waiting: BTreeMap<u32, Waiting>,
}

pub(crate) type SharedPrompts = Rc<RefCell<Prompts>>;

impl Prompts {
    /// Removes a request and returns its callback and arguments.
    pub(crate) fn answer(
        &mut self,
        lua: &Lua,
        id: u32,
        answer: Answer,
    ) -> mlua::Result<Option<(Function, mlua::MultiValue)>> {
        use mlua::IntoLuaMulti;
        let Some(waiting) = self.waiting.remove(&id) else {
            return Ok(None);
        };
        let arguments = match (answer, waiting.items) {
            (Answer::Chosen(index), Some(items)) => {
                let item: Value = items.raw_get(index + 1)?;
                (item, index + 1).into_lua_multi(lua)?
            }
            (Answer::Text(text), None) => text.into_lua_multi(lua)?,
            _ => Value::Nil.into_lua_multi(lua)?,
        };
        Ok(Some((waiting.callback, arguments)))
    }

    /// Drops callbacks from a replaced script.
    pub(crate) fn clear(&mut self) {
        self.waiting.clear();
    }

    fn wait(&mut self, callback: Function, items: Option<Table>) -> u32 {
        self.next_id = self.next_id.wrapping_add(1);
        // Only the newest dialog is shown, so earlier callbacks never run.
        self.waiting.clear();
        self.waiting
            .insert(self.next_id, Waiting { callback, items });
        self.next_id
    }
}

/// Adds the `rexy.ui` table with `select` and `input`.
pub(crate) fn install(
    lua: &Lua,
    rexy: &Table,
    host: &SharedHost,
    prompts: &SharedPrompts,
) -> mlua::Result<()> {
    let ui = lua.create_table()?;

    let (selector, selections) = (Rc::clone(host), Rc::clone(prompts));
    ui.set(
        "select",
        lua.create_function(
            move |_, (items, options, callback): (Table, Option<Table>, Function)| {
                let title = title(options.as_ref(), "Choose")?;
                let rows = select_items(&items)?;
                let id = selections.borrow_mut().wait(callback, Some(items));
                selector.borrow_mut().push(Effect::Prompt(Request {
                    id,
                    title,
                    kind: Kind::Select(rows),
                }))
            },
        )?,
    )?;

    let (asker, inputs) = (Rc::clone(host), Rc::clone(prompts));
    ui.set(
        "input",
        lua.create_function(move |_, (options, callback): (Option<Table>, Function)| {
            let title = title(options.as_ref(), "Enter text")?;
            let default = options
                .as_ref()
                .map(|options| options.get::<Option<String>>("default"))
                .transpose()?
                .flatten()
                .unwrap_or_default();
            if default.len() > rexy_protocol::MAX_MESSAGE_BYTES
                || default.contains(char::is_control)
            {
                return Err(mlua::Error::runtime(
                    "rexy.ui.input needs a default of up to 4 KiB on one line",
                ));
            }
            let id = inputs.borrow_mut().wait(callback, None);
            asker.borrow_mut().push(Effect::Prompt(Request {
                id,
                title,
                kind: Kind::Input { default },
            }))
        })?,
    )?;
    rexy.set("ui", ui)
}

fn title(options: Option<&Table>, fallback: &str) -> mlua::Result<String> {
    let title = options
        .map(|options| options.get::<Option<String>>("prompt"))
        .transpose()?
        .flatten()
        .unwrap_or_else(|| fallback.to_owned());
    if title.is_empty() || title.len() > MAX_TITLE || title.contains(char::is_control) {
        return Err(mlua::Error::runtime(
            "A prompt needs 1 to 120 bytes on one line",
        ));
    }
    Ok(title)
}

/// Reads strings or `{ label, detail }` tables.
fn select_items(items: &Table) -> mlua::Result<Vec<Item>> {
    let count = items.raw_len();
    if count == 0 || count > MAX_ITEMS {
        return Err(mlua::Error::runtime("rexy.ui.select needs 1 to 200 items"));
    }
    let mut rows = Vec::with_capacity(count);
    for value in items.sequence_values::<Value>() {
        let (label, detail) = match value? {
            Value::String(text) => (text.to_str()?.to_owned(), String::new()),
            Value::Table(row) => (
                row.get::<String>("label")?,
                row.get::<Option<String>>("detail")?.unwrap_or_default(),
            ),
            _ => {
                return Err(mlua::Error::runtime(
                    "A select item is a string or { label, detail }",
                ))
            }
        };
        if label.is_empty()
            || label.len() > MAX_LABEL
            || detail.len() > MAX_LABEL
            || label.chars().chain(detail.chars()).any(char::is_control)
        {
            return Err(mlua::Error::runtime(
                "A select item needs a label and detail of up to 256 bytes on one line",
            ));
        }
        rows.push(Item { label, detail });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::Engine;
    use std::path::Path;

    struct Fixture {
        engine: Engine,
        host: SharedHost,
        prompts: SharedPrompts,
    }

    fn fixture() -> mlua::Result<Fixture> {
        let engine = Engine::new()?;
        let host = SharedHost::default();
        let prompts = SharedPrompts::default();
        super::super::api::install(engine.lua(), &host)?;
        let rexy: Table = engine.lua().globals().get("rexy")?;
        install(engine.lua(), &rexy, &host, &prompts)?;
        Ok(Fixture {
            engine,
            host,
            prompts,
        })
    }

    fn requests(host: &SharedHost) -> Vec<Request> {
        host.borrow_mut()
            .take_effects()
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::Prompt(request) => Some(request),
                _ => None,
            })
            .collect()
    }

    fn answer(fixture: &Fixture, id: u32, answer: Answer) -> mlua::Result<()> {
        let call = fixture
            .prompts
            .borrow_mut()
            .answer(fixture.engine.lua(), id, answer)?;
        if let Some((callback, arguments)) = call {
            callback.call::<()>(arguments)?;
        }
        Ok(())
    }

    #[test]
    fn select_passes_back_the_chosen_item_and_its_position() -> mlua::Result<()> {
        let fixture = fixture()?;
        fixture.engine.evaluate_value(
            br"
                rexy.ui.select(
                    { 'main', { label = 'dev', detail = 'Daily', branch = 'dev' } },
                    { prompt = 'Branch' },
                    function(item, index)
                        picked = item and (item.branch or item) .. index or 'none'
                    end
                )
            ",
            Path::new("fixture.lua"),
        )?;
        let request = requests(&fixture.host).remove(0);
        assert_eq!(request.title, "Branch");
        assert_eq!(
            request.kind,
            Kind::Select(vec![
                Item {
                    label: "main".into(),
                    detail: String::new(),
                },
                Item {
                    label: "dev".into(),
                    detail: "Daily".into(),
                },
            ])
        );
        answer(&fixture, request.id, Answer::Chosen(1))?;
        let picked: String = fixture.engine.lua().globals().get("picked")?;
        assert_eq!(picked, "dev2");
        // An answered request does not run again.
        answer(&fixture, request.id, Answer::Chosen(0))?;
        let picked: String = fixture.engine.lua().globals().get("picked")?;
        assert_eq!(picked, "dev2");
        Ok(())
    }

    #[test]
    fn input_returns_text_or_nil_and_a_newer_prompt_replaces_an_older_one() -> mlua::Result<()> {
        let fixture = fixture()?;
        fixture.engine.evaluate_value(
            br"
                rexy.ui.input({ prompt = 'Name', default = 'x' }, function(text) first = text end)
                rexy.ui.input(nil, function(text) second = text or 'cancelled' end)
            ",
            Path::new("fixture.lua"),
        )?;
        let requests = requests(&fixture.host);
        assert_eq!(
            requests[0].kind,
            Kind::Input {
                default: "x".into()
            }
        );
        assert_eq!(requests[1].title, "Enter text");
        answer(&fixture, requests[0].id, Answer::Text("ignored".into()))?;
        answer(&fixture, requests[1].id, Answer::Cancelled)?;
        let globals = fixture.engine.lua().globals();
        assert_eq!(globals.get::<Option<String>>("first")?, None);
        assert_eq!(globals.get::<String>("second")?, "cancelled");
        Ok(())
    }

    #[test]
    fn rejects_empty_oversized_or_malformed_requests() -> mlua::Result<()> {
        let fixture = fixture()?;
        for source in [
            "rexy.ui.select({}, nil, function() end)",
            "rexy.ui.select({ 1 }, nil, function() end)",
            "rexy.ui.select({ 'a\\nb' }, nil, function() end)",
            "rexy.ui.select({ 'a' }, { prompt = '' }, function() end)",
            "rexy.ui.input({ default = 'a\\nb' }, function() end)",
            "rexy.ui.input(nil, 'not a function')",
        ] {
            assert!(
                fixture
                    .engine
                    .evaluate_value(source.as_bytes(), Path::new("fixture.lua"))
                    .is_err(),
                "{source}"
            );
        }
        Ok(())
    }
}
