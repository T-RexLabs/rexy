//! `rexy.inspect`: a readable, bounded description of a Lua value.

use rexy_lua::mlua::{self, Lua, Table, Value};
use std::collections::BTreeSet;
use std::fmt::Write;

const MAX_DEPTH: usize = 4;
const MAX_ENTRIES: usize = 50;
const MAX_TEXT: usize = 1024;

/// Describes `value`. Tables list keys in order of their printed form, and nested tables
/// beyond four levels, repeated tables, and long output are shortened.
pub(crate) fn inspect(lua: &Lua, value: &Value) -> mlua::Result<String> {
    let mut text = String::new();
    describe(lua, value, 0, &mut BTreeSet::new(), &mut text)?;
    if text.len() > MAX_TEXT {
        let end = (0..=MAX_TEXT)
            .rev()
            .find(|index| text.is_char_boundary(*index))
            .unwrap_or_default();
        text.truncate(end);
        text.push('…');
    }
    Ok(text)
}

fn describe(
    lua: &Lua,
    value: &Value,
    depth: usize,
    open: &mut BTreeSet<usize>,
    out: &mut String,
) -> mlua::Result<()> {
    match value {
        Value::String(text) => {
            write!(out, "{:?}", text.to_string_lossy()).map_err(mlua::Error::external)
        }
        Value::Table(table) => describe_table(lua, table, depth, open, out),
        other => {
            let text: String = lua
                .globals()
                .get::<mlua::Function>("tostring")?
                .call(other)?;
            out.push_str(&text);
            Ok(())
        }
    }
}

fn describe_table(
    lua: &Lua,
    table: &Table,
    depth: usize,
    open: &mut BTreeSet<usize>,
    out: &mut String,
) -> mlua::Result<()> {
    let id = table.to_pointer() as usize;
    if depth >= MAX_DEPTH || !open.insert(id) {
        out.push_str("{…}");
        return Ok(());
    }
    let mut entries = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        entries.push(pair?);
    }
    let sequence = entries.len() == table.raw_len()
        && entries
            .iter()
            .enumerate()
            .all(|(index, (key, _))| key.as_integer() == i64::try_from(index + 1).ok());
    if !sequence {
        entries.sort_by_cached_key(|(key, _)| key_label(key));
    }
    out.push('{');
    for (index, (key, item)) in entries.iter().take(MAX_ENTRIES).enumerate() {
        out.push_str(if index == 0 { " " } else { ", " });
        if !sequence {
            out.push_str(&key_label(key));
            out.push_str(" = ");
        }
        describe(lua, item, depth + 1, open, out)?;
    }
    if entries.len() > MAX_ENTRIES {
        out.push_str(", …");
    }
    out.push_str(if entries.is_empty() { "}" } else { " }" });
    open.remove(&id);
    Ok(())
}

fn key_label(key: &Value) -> String {
    match key {
        Value::String(text) => {
            let text = text.to_string_lossy();
            let identifier = text
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
                && text
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
            if identifier {
                text
            } else {
                format!("[{text:?}]")
            }
        }
        Value::Integer(number) => format!("[{number}]"),
        Value::Number(number) => format!("[{number}]"),
        other => format!("[{}]", other.type_name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::Engine;
    use std::path::Path;

    fn run(source: &str) -> mlua::Result<String> {
        let engine = Engine::new()?;
        let value = engine.evaluate_value(source.as_bytes(), Path::new("fixture.lua"))?;
        inspect(engine.lua(), &value)
    }

    #[test]
    fn describes_sequences_maps_nesting_and_cycles() -> mlua::Result<()> {
        assert_eq!(run("return { 1, 'two', true }")?, r#"{ 1, "two", true }"#);
        assert_eq!(
            run("return { b = { 1 }, a = 'x', ['two words'] = 2 }")?,
            r#"{ ["two words"] = 2, a = "x", b = { 1 } }"#
        );
        assert_eq!(run("local t = {} t.self = t return t")?, "{ self = {…} }");
        assert_eq!(run("return { { { { { 1 } } } } }")?, "{ { { { {…} } } } }");
        assert_eq!(run("return {}")?, "{}");
        assert!(run("local t = {} for i = 1, 400 do t[i] = i end return t")?.ends_with("50, … }"));
        Ok(())
    }
}
