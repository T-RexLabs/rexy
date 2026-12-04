//! Argument choices that a `ui.lua` command offers through `complete`.

use rexy_lua::mlua::{self, Value};

const MAX_CHOICES: usize = 50;
const MAX_VALUE: usize = 256;
const MAX_DESCRIPTION: usize = 120;

/// One argument a command offers. `value` replaces the arguments typed so far.
#[derive(Debug, PartialEq)]
pub(crate) struct Choice {
    pub(crate) value: String,
    pub(crate) description: String,
}

/// Reads a list of strings or `{ value, description }` tables.
pub(crate) fn parse(value: Value) -> mlua::Result<Vec<Choice>> {
    let invalid = || {
        mlua::Error::runtime(
            "complete must return up to 50 strings or { value, description } tables",
        )
    };
    let table = match value {
        Value::Nil => return Ok(Vec::new()),
        Value::Table(table) => table,
        _ => return Err(invalid()),
    };
    if table.raw_len() > MAX_CHOICES {
        return Err(invalid());
    }
    let mut choices = Vec::new();
    for item in table.sequence_values::<Value>() {
        let (value, description) = match item? {
            Value::String(text) => (text.to_str()?.to_owned(), String::new()),
            Value::Table(row) => (
                row.get::<String>("value")?,
                row.get::<Option<String>>("description")?
                    .unwrap_or_default(),
            ),
            _ => return Err(invalid()),
        };
        if value.is_empty()
            || value.len() > MAX_VALUE
            || description.len() > MAX_DESCRIPTION
            || value
                .chars()
                .chain(description.chars())
                .any(char::is_control)
        {
            return Err(mlua::Error::runtime(
                "A choice needs a value of 1 to 256 bytes and a description of up to 120 bytes, without control characters",
            ));
        }
        choices.push(Choice { value, description });
    }
    Ok(choices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::Engine;
    use std::path::Path;

    fn run(source: &str) -> mlua::Result<Vec<Choice>> {
        let engine = Engine::new()?;
        parse(engine.evaluate_value(source.as_bytes(), Path::new("fixture.lua"))?)
    }

    #[test]
    fn reads_strings_and_described_choices() -> mlua::Result<()> {
        assert_eq!(
            run("return { 'main', { value = 'dev', description = 'Daily builds' } }")?,
            vec![
                Choice {
                    value: "main".into(),
                    description: String::new(),
                },
                Choice {
                    value: "dev".into(),
                    description: "Daily builds".into(),
                },
            ]
        );
        assert!(run("return nil")?.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_malformed_or_oversized_choices() {
        for source in [
            "return 'main'",
            "return { 1 }",
            "return { '' }",
            "return { 'a\\nb' }",
            "local t = {} for i = 1, 51 do t[i] = 'x' end return t",
            "return { string.rep('x', 257) }",
        ] {
            assert!(run(source).is_err(), "{source}");
        }
    }
}
