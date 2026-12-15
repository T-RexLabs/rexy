//! Restricted Lua state for Rexy configuration and client extensions.

use mlua::{HookTriggers, Lua, LuaOptions, LuaSerdeExt, StdLib, Value, VmState};
use serde::de::DeserializeOwned;
use std::{cell::Cell, path::Path, rc::Rc};

pub use mlua;

/// Default Lua heap allowance in bytes.
pub const DEFAULT_MEMORY_BYTES: usize = 8 * 1024 * 1024;
const MAX_SOURCE: usize = 256 * 1024;
const INSTRUCTIONS_PER_HOOK: u32 = 1_000;
/// Default instruction allowance for each evaluation.
pub const DEFAULT_INSTRUCTIONS: u32 = 100_000;

/// The VM stopped after it consumed its instruction allowance.
#[derive(Debug)]
pub struct InstructionLimit;

impl std::fmt::Display for InstructionLimit {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Lua instruction limit exceeded")
    }
}

impl std::error::Error for InstructionLimit {}

/// A Lua interpreter with bounded memory and an explicit instruction budget.
pub struct Engine {
    lua: Lua,
    remaining: Rc<Cell<u32>>,
    hook_budget: u32,
}

impl Engine {
    /// Starts a VM with common data functions and no external libraries.
    /// # Errors
    /// Returns an error if Lua cannot initialize or enforce its limits.
    pub fn new() -> mlua::Result<Self> {
        Self::with_limits(DEFAULT_MEMORY_BYTES, DEFAULT_INSTRUCTIONS)
    }

    /// Check limits before creating a VM. A zero allocator limit would disable accounting.
    /// # Errors
    /// Returns an error for an invalid memory or instruction allowance.
    pub fn validate_limits(memory_bytes: usize, instructions: u32) -> Result<(), &'static str> {
        if !(1024 * 1024..=64 * 1024 * 1024).contains(&memory_bytes) {
            return Err("memory_bytes must be between 1048576 and 67108864");
        }
        if !(INSTRUCTIONS_PER_HOOK..=10_000_000).contains(&instructions)
            || instructions % INSTRUCTIONS_PER_HOOK != 0
        {
            return Err("instructions must be a multiple of 1000 between 1000 and 10000000");
        }
        Ok(())
    }

    /// Start a restricted VM with explicit heap and instruction allowances.
    /// # Errors
    /// Returns an error for invalid allowances or if Lua cannot enforce them.
    pub fn with_limits(memory_bytes: usize, instructions: u32) -> mlua::Result<Self> {
        Self::validate_limits(memory_bytes, instructions).map_err(mlua::Error::runtime)?;
        let hook_budget = instructions / INSTRUCTIONS_PER_HOOK;
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8,
            LuaOptions::default(),
        )?;
        lua.set_memory_limit(memory_bytes)?;
        for name in [
            "dofile", "load", "loadfile", "print", "warn", "pcall", "xpcall",
        ] {
            lua.globals().set(name, Value::Nil)?;
        }
        let remaining = Rc::new(Cell::new(hook_budget));
        let budget = Rc::clone(&remaining);
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(INSTRUCTIONS_PER_HOOK),
            move |_, _| {
                // The hook fires after each block of instructions has run.
                if budget.get() <= 1 {
                    return Err(mlua::Error::external(InstructionLimit));
                }
                budget.set(budget.get() - 1);
                Ok(VmState::Continue)
            },
        )?;
        Ok(Self {
            lua,
            remaining,
            hook_budget,
        })
    }

    /// Gives an embedding client access to the restricted VM.
    #[must_use]
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Begins a new allowance for one host-controlled callback.
    pub fn reset_budget(&self) {
        self.remaining.set(self.hook_budget);
    }

    /// Evaluates bounded source as text and returns its deserialized result.
    /// # Errors
    /// Returns an error when the source fails or the result has the wrong shape.
    pub fn evaluate<T: DeserializeOwned>(&self, source: &[u8], name: &Path) -> mlua::Result<T> {
        let value = self.evaluate_value(source, name)?;
        self.lua.from_value(value)
    }

    /// Evaluates bounded Lua source that can return callbacks.
    /// # Errors
    /// Returns an error if the source exceeds the limit or cannot run.
    pub fn evaluate_value(&self, source: &[u8], name: &Path) -> mlua::Result<Value> {
        if source.len() > MAX_SOURCE {
            return Err(mlua::Error::RuntimeError(
                "Lua source exceeds its size limit".into(),
            ));
        }
        self.reset_budget();
        self.lua
            .load(source)
            // The "@" prefix marks a file name, so errors read "ui.lua:6:"
            // instead of quoting the start of the path as source text.
            .set_name(format!("@{}", name.display()))
            .set_mode(mlua::ChunkMode::Text)
            .eval()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Fixture {
        count: u32,
    }

    #[test]
    fn restricts_host_access_and_recovers_after_the_instruction_limit() -> mlua::Result<()> {
        let engine = Engine::new()?;
        let name = Path::new("fixture.lua");
        assert!(engine
            .evaluate::<Fixture>(b"return os.getenv('SECRET')", name)
            .is_err());
        assert!(engine
            .evaluate::<Fixture>(b"return io.open('file')", name)
            .is_err());
        assert!(engine
            .evaluate::<Fixture>(b"while true do end", name)
            .is_err());
        let located = engine
            .evaluate::<Fixture>(b"\nerror('broken')", name)
            .err()
            .map(|error| error.to_string());
        assert!(
            located
                .as_deref()
                .is_some_and(|error| error.contains("fixture.lua:2: broken")),
            "{located:?}"
        );
        let value = engine.evaluate::<Fixture>(b"return { count = 1 + 2 }", name)?;
        assert_eq!(value.count, 3);
        Ok(())
    }
}
