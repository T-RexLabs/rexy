//! Confined, per-proposal API. Each read, including a continuation, crosses
//! the same host pipe. No workspace handles or remote clients enter this VM.
#[path = "program/json.rs"]
mod json;
mod patterns;

use super::{read, write, Engine, Message, Reply, Value, MAX_LINE};
use crate::{lua_runner::ProgramError, LuaResources};
use rexy_lua::mlua::{self, Error, Lua, Result, Value as LuaValue};
use serde_json::json;
use std::{cell::Cell, collections::VecDeque, rc::Rc};

pub(super) fn run(source: &str, resources: LuaResources) -> Message {
    match execute(source, resources) {
        Ok((value, nested)) => Message::Returned { value, nested },
        Err(error) => {
            let line = error
                .to_string()
                .lines()
                .find_map(|frame| {
                    frame
                        .split_once("program.lua:")?
                        .1
                        .split_once(':')?
                        .0
                        .parse::<u32>()
                        .ok()
                })
                .filter(|&n| n > 0 && n <= 8193);
            Message::ProgramFailed {
                kind: category(&error),
                line,
            }
        }
    }
}

fn category(error: &Error) -> ProgramError {
    if let Some(kind) = error.downcast_ref::<ProgramError>() {
        return *kind;
    }
    if error.downcast_ref::<rexy_lua::InstructionLimit>().is_some() {
        return ProgramError::Instructions;
    }
    match error {
        Error::CallbackError { cause, .. } => category(cause),
        Error::MemoryError(_) => ProgramError::Memory,
        Error::SyntaxError { message, .. } if message.contains("invalid escape sequence") => {
            ProgramError::InvalidEscape
        }
        Error::SyntaxError { .. } => ProgramError::Syntax,
        Error::RuntimeError(text) if text.contains("attempt to call a nil value") => {
            ProgramError::UnavailableFunction
        }
        _ => ProgramError::Script,
    }
}

fn execute(source: &str, resources: LuaResources) -> Result<(Value, bool)> {
    let engine = Engine::with_limits(resources.memory_bytes, resources.instructions)?;
    let lua = engine.lua();
    // A program cannot replace the JSON container tags.
    for name in ["setmetatable", "getmetatable"] {
        lua.globals().set(name, LuaValue::Nil)?;
    }
    // User error text must never be confused with a VM diagnostic.
    lua.globals().set(
        "error",
        lua.create_function(|_, ()| -> Result<()> { Err(Error::external(ProgramError::Script)) })?,
    )?;
    lua.globals().set(
        "assert",
        lua.create_function(|_, args: mlua::MultiValue| {
            if matches!(
                args.front(),
                None | Some(LuaValue::Nil | LuaValue::Boolean(false))
            ) {
                return Err(Error::external(ProgramError::Script));
            }
            Ok(args)
        })?,
    )?;
    let api = lua.create_table()?;
    let nested = Rc::new(Cell::new(false));
    api.set("regex", patterns::api(lua)?)?;
    api.set("tools", catalog(lua)?)?;
    api.set("json", json::api(lua, Rc::clone(&nested))?)?;
    api.set(
        "call",
        lua.create_function(|lua, (name, args): (String, LuaValue)| {
            let args = json::output(lua, &args, false)?;
            json::input(lua, &one(&name, &args)?)
        })?,
    )?;
    api.set(
        "batch",
        lua.create_function(|lua, calls| {
            json::input(lua, &batch(json::output(lua, &calls, false)?)?)
        })?,
    )?;
    api.set(
        "lines",
        lua.create_function(|lua, paths| lines(lua, &paths))?,
    )?;
    api.set(
        "each_line",
        lua.create_function(|lua, path: String| each_line(lua, &path))?,
    )?;
    let invalid_row = lua.create_function(|_, ()| -> Result<()> {
        Err(Error::external(ProgramError::InvalidRow))
    })?;
    let rows = lua
        .load(include_str!("program/rows.lua"))
        .set_name("@rows.lua")
        .call::<mlua::Function>((api.clone(), invalid_row))?;
    api.set("rows", rows)?;
    api.set(
        "previous",
        lua.create_function(|lua, ()| {
            let saved = request("previous", Value::Null)?;
            match saved.get("result") {
                Some(value) => json::input(lua, value),
                None => Ok(LuaValue::Nil),
            }
        })?,
    )?;
    lua.globals().set("rexy", api)?;
    let values = lua
        .load(source)
        .set_name("@program.lua")
        .set_mode(mlua::ChunkMode::Text)
        .call::<mlua::MultiValue>(())?;
    let values = values.into_vec();
    let [value] = values.as_slice() else {
        return Err(Error::external(ProgramError::InvalidValue));
    };
    Ok((json::output(lua, value, true)?, nested.get()))
}

fn catalog(lua: &Lua) -> Result<mlua::Table> {
    let tools = lua.create_table()?;
    for operation in ["search", "describe"] {
        tools.set(
            operation,
            lua.create_function(move |lua, key: String| {
                let value = request("catalog", json!({(operation):key}))?;
                if value.is_null() {
                    return Ok(LuaValue::Nil);
                }
                json::input(lua, &value)
            })?,
        )?;
    }
    tools.set(
        "list",
        lua.create_function(|lua, (namespace, offset): (String, Option<usize>)| {
            let value = request(
                "catalog",
                json!({"list":{"namespace":namespace, "offset":offset.unwrap_or_default()}}),
            )?;
            json::input(lua, &value)
        })?,
    )?;
    Ok(tools)
}

fn batch(calls: Value) -> Result<Value> {
    request("reads", calls)
}

fn request(capability: &str, calls: Value) -> Result<Value> {
    write(&Message::Call {
        capability: capability.into(),
        argument: calls,
    })
    .map_err(Error::external)?;
    match read::<Reply>().map_err(Error::external)? {
        Reply::Value(value) => Ok(value),
        Reply::Error(_) => Err(Error::external(ProgramError::Script)),
    }
}

fn one(name: &str, args: &Value) -> Result<Value> {
    let mut pages = batch(json!([{"name":name, "arguments":args}]))?;
    Ok(pages[0].take())
}

fn lines(lua: &Lua, paths: &LuaValue) -> Result<LuaValue> {
    let paths = json::output(lua, paths, true)?;
    let single = paths.is_string();
    let paths = paths
        .as_array()
        .map_or_else(|| std::slice::from_ref(&paths), Vec::as_slice);
    let calls = paths
        .iter()
        .map(|path| json!({"name":"workspace.read","arguments":{"path":path,"format":"items"}}))
        .collect();
    let pages = batch(Value::Array(calls))?;
    let mut files = Vec::new();
    for page in pages.as_array().ok_or_else(paging)? {
        if page["truncated"] != false || !page["next"].is_null() {
            return Err(paging());
        }
        let items = page["items"].as_array().ok_or_else(paging)?;
        files.push(Value::Array(
            items.iter().map(|i| i["text"].clone()).collect(),
        ));
    }
    if single {
        json::input(lua, files.first().ok_or_else(paging)?)
    } else {
        json::input(lua, &Value::Array(files))
    }
}

fn paging() -> Error {
    Error::external(ProgramError::Paging)
}

fn each_line(lua: &Lua, path: &str) -> Result<mlua::Function> {
    let mut next = Some(json!({"path":path,"format":"items","first":1,"offset":0}));
    let mut ready = VecDeque::new();
    let mut partial = String::new();
    lua.create_function_mut(move |_, ()| {
        while ready.is_empty() {
            let Some(mut args) = next.take() else {
                return Ok((None, None));
            };
            let page = one("workspace.read", &args)?;
            let cursor = &page["next"];
            for item in page["items"].as_array().ok_or_else(paging)? {
                let number = item["line"].as_u64().ok_or_else(paging)?;
                let text = item["text"].as_str().ok_or_else(paging)?;
                if cursor["first"] == number {
                    // Ignore the human-readable continuation marker.
                    let end = cursor["offset"].as_u64().ok_or_else(paging)?;
                    let start = if args["first"] == number {
                        args["offset"].as_u64().ok_or_else(paging)?
                    } else {
                        0
                    };
                    let len = usize::try_from(end.checked_sub(start).ok_or_else(paging)?)
                        .map_err(|_| paging())?;
                    partial.push_str(text.get(..len).ok_or_else(paging)?);
                } else {
                    partial.push_str(text);
                    ready.push_back((std::mem::take(&mut partial), number));
                }
            }
            if !cursor.is_null() {
                args["first"] = cursor["first"].clone();
                args["offset"] = cursor["offset"].clone();
                args["revision"] = page["revision"].clone();
                next = Some(args);
            } else if page["truncated"] != false || !partial.is_empty() {
                return Err(paging());
            }
        }
        Ok(ready.pop_front().unzip())
    })
}
