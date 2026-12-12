//! Program values must survive a round trip without dropping any records.
use super::{mlua, Error, Lua, ProgramError, Result, Value, MAX_LINE};
use mlua::{LuaSerdeExt, Table, Value as LuaValue};
use serde_json::Map;
use std::{cell::Cell, rc::Rc};

const OBJECT: &str = "program.json.object";

fn invalid() -> Error {
    Error::external(ProgramError::InvalidValue)
}

pub(super) fn api(lua: &Lua, nested: Rc<Cell<bool>>) -> Result<Table> {
    let object = lua.create_table()?;
    // A missing field is still nil. Warn once if the same key exists one
    // level down. Bound the work and keep both names and values private.
    object.set(
        "__index",
        lua.create_function(move |_, (row, key): (Table, LuaValue)| {
            if !nested.get() && key.is_string() {
                for pair in row.pairs::<LuaValue, LuaValue>().take(32) {
                    if let LuaValue::Table(child) = pair?.1 {
                        if !child.raw_get::<LuaValue>(&key)?.is_nil() {
                            nested.set(true);
                            break;
                        }
                    }
                }
            }
            Ok(LuaValue::Nil)
        })?,
    )?;
    lua.set_named_registry_value(OBJECT, object)?;
    let api = lua.create_table()?;
    api.set("null", LuaValue::NULL)?;
    api.set("array", lua.create_function(|lua, ()| tagged(lua, true))?)?;
    api.set("object", lua.create_function(|lua, ()| tagged(lua, false))?)?;
    api.set(
        "decode",
        lua.create_function(|lua, text: mlua::String| {
            let bytes = text.as_bytes();
            if bytes.len() > MAX_LINE {
                return Err(Error::external(ProgramError::InvalidJson));
            }
            let value = serde_json::from_slice(&bytes)
                .map_err(|_| Error::external(ProgramError::InvalidJson))?;
            input(lua, &value)
        })?,
    )?;
    api.set(
        "encode",
        lua.create_function(|lua, value| Ok(output(lua, &value, true)?.to_string()))?,
    )?;
    Ok(api)
}

fn tagged(lua: &Lua, array: bool) -> Result<Table> {
    let table = lua.create_table()?;
    let tag = if array {
        lua.array_metatable()
    } else {
        lua.named_registry_value(OBJECT)?
    };
    table.set_metatable(Some(tag))?;
    Ok(table)
}

pub(super) fn input(lua: &Lua, value: &Value) -> Result<LuaValue> {
    match value {
        Value::Array(values) => {
            let table = tagged(lua, true)?;
            for (i, item) in values.iter().enumerate() {
                table.raw_set(i + 1, input(lua, item)?)?;
            }
            Ok(LuaValue::Table(table))
        }
        Value::Object(values) => {
            let table = tagged(lua, false)?;
            for (key, item) in values {
                table.raw_set(key.as_str(), input(lua, item)?)?;
            }
            Ok(LuaValue::Table(table))
        }
        Value::Number(n) if n.is_u64() && !n.is_i64() => {
            Err(Error::external(ProgramError::InvalidJson))
        }
        Value::Null => Ok(LuaValue::NULL),
        _ => lua.to_value(value),
    }
}

pub(super) fn output(lua: &Lua, value: &LuaValue, empty_array: bool) -> Result<Value> {
    let mut budget = MAX_LINE;
    super::super::check_expansion(value, 0, &mut budget).map_err(|_| invalid())?;
    convert(lua, value, empty_array)
}

fn convert(lua: &Lua, value: &LuaValue, empty_array: bool) -> Result<Value> {
    match value {
        LuaValue::Table(table) => table_value(lua, table, empty_array),
        LuaValue::Number(n) if n.is_finite() => Ok(Value::from(*n)),
        LuaValue::Integer(n) => Ok(Value::from(*n)),
        LuaValue::Boolean(b) => Ok(Value::from(*b)),
        LuaValue::String(text) => Ok(Value::from(text.to_str().map_err(|_| invalid())?.as_ref())),
        _ if *value == LuaValue::NULL => Ok(Value::Null),
        _ => Err(invalid()),
    }
}

fn table_value(lua: &Lua, table: &Table, empty_array: bool) -> Result<Value> {
    let mut array = table.metatable().map(|tag| tag == lua.array_metatable());
    let mut object = Map::new();
    let mut count = 0;
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (key, item) = pair?;
        match key {
            LuaValue::String(name) if array != Some(true) => {
                array = Some(false);
                object.insert(
                    name.to_str().map_err(|_| invalid())?.to_string(),
                    convert(lua, &item, empty_array)?,
                );
            }
            LuaValue::Integer(i) if i > 0 && array != Some(false) => {
                array = Some(true);
                count += 1;
            }
            _ => return Err(invalid()),
        }
    }
    if !array.unwrap_or(empty_array) {
        return Ok(Value::Object(object));
    }
    // Count actual keys before indexing. A sparse key must never size an allocation.
    (1..=count)
        .map(|i| convert(lua, &table.raw_get(i)?, empty_array))
        .collect::<Result<Vec<_>>>()
        .map(Value::Array)
}
