//! Native regex work runs inside the child. Lua's instruction hook and allocator
//! do not charge Rust work, so all three operations share one per-program budget.
use super::{json, mlua, Error, Lua, LuaValue, ProgramError, Result, Value};
use regex::{Regex, RegexBuilder};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

const PATTERN_BYTES: usize = 1024;
const COMPILED_BYTES: usize = 256 * 1024;
const PATTERNS: usize = 16;

struct Budget {
    compiled: BTreeMap<String, Regex>,
    calls: usize,
    input: usize,
    matches: usize,
    output: usize,
}

fn limit() -> Error {
    Error::external(ProgramError::RegexLimit)
}

fn charge(left: &mut usize, amount: usize) -> Result<()> {
    *left = left.checked_sub(amount).ok_or_else(limit)?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Operation {
    IsMatch,
    Captures,
    FindAll,
}

pub(super) fn api(lua: &Lua) -> Result<mlua::Table> {
    let budget = Rc::new(RefCell::new(Budget {
        compiled: BTreeMap::new(),
        calls: 4096,
        input: 2 * 1024 * 1024,
        matches: 1000,
        output: 16 * 1024,
    }));
    let api = lua.create_table()?;
    for (name, operation) in [
        ("is_match", Operation::IsMatch),
        ("captures", Operation::Captures),
        ("find_all", Operation::FindAll),
    ] {
        let budget = Rc::clone(&budget);
        api.set(
            name,
            lua.create_function(move |lua, (pattern, text): (mlua::String, mlua::String)| {
                let value = budget.borrow_mut().apply(operation, &pattern, &text)?;
                match value {
                    Some(value) => json::input(lua, &value),
                    None => Ok(LuaValue::Nil),
                }
            })?,
        )?;
    }
    Ok(api)
}

impl Budget {
    fn apply(
        &mut self,
        operation: Operation,
        pattern: &mlua::String,
        text: &mlua::String,
    ) -> Result<Option<Value>> {
        charge(&mut self.calls, 1)?;
        charge(&mut self.input, text.as_bytes().len())?;
        if pattern.as_bytes().len() > PATTERN_BYTES {
            return Err(limit());
        }
        let invalid = |_| Error::external(ProgramError::InvalidRegex);
        let pattern = pattern.to_str().map_err(invalid)?;
        let text = text
            .to_str()
            .map_err(|_| Error::external(ProgramError::InvalidValue))?;
        let count = self.compiled.len();
        let regex = match self.compiled.entry(pattern.to_string()) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                if count >= PATTERNS {
                    return Err(limit());
                }
                let regex = RegexBuilder::new(&pattern)
                    .size_limit(COMPILED_BYTES)
                    .dfa_size_limit(COMPILED_BYTES)
                    .build()
                    .map_err(|_| Error::external(ProgramError::InvalidRegex))?;
                entry.insert(regex)
            }
        };
        // Charge before copying. Nested groups may refer to the same bytes,
        // and even an empty match consumes a result slot.
        let mut extract = |item: Option<regex::Match<'_>>| {
            charge(&mut self.matches, 1)?;
            let Some(found) = item else {
                return Ok(Value::Null);
            };
            charge(&mut self.output, found.len())?;
            Ok(Value::String(found.as_str().to_owned()))
        };
        let value = match operation {
            Operation::IsMatch => Value::Bool(regex.is_match(&text)),
            Operation::Captures => {
                let Some(groups) = regex.captures(&text) else {
                    return Ok(None);
                };
                Value::Array(groups.iter().map(&mut extract).collect::<Result<_>>()?)
            }
            Operation::FindAll => Value::Array(
                regex
                    .find_iter(&text)
                    .map(|found| extract(Some(found)))
                    .collect::<Result<_>>()?,
            ),
        };
        Ok(Some(value))
    }
}
