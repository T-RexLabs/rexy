//! One ephemeral Lua function per model proposal. The interpreter gets a
//! message pipe, never a workspace handle or an MCP client.

use crate::lua_runner::{self, Access, Capabilities, Request, Runner};
use harness_runtime::{
    gateway::{Capability, Outcome, ProgramHost, ToolProgram, TurnContext, TurnTool},
    model::TurnProposal,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Session pin for the read-only program adapter.
pub const PIN: Capability<'static> = Capability {
    name: "tools.execute",
    version: "1",
};

const MAX_SOURCE: usize = 8 * 1024;
const MAX_RESULT: usize = 16 * 1024;

/// A read-only program adapter. An unavailable runner keeps old pins resolvable.
pub struct LuaProgram(Option<Runner>);

impl LuaProgram {
    /// Use a configured runner, or disable new programs with `None`.
    /// An unconfined runner is never offered to a model.
    #[must_use]
    pub fn new(runner: Option<Runner>) -> Self {
        Self(runner)
    }

    /// Locate the helper next to the host executable.
    /// # Errors
    /// Returns an error when the executable path is unavailable.
    pub fn installed() -> std::io::Result<Self> {
        Runner::installed().map(|runner| Self::new(Some(runner)))
    }
}

impl TurnTool for LuaProgram {
    fn capability(&self) -> Capability<'_> {
        PIN
    }

    fn available(&self) -> bool {
        self.0.as_ref().is_some_and(Runner::sandboxed)
    }

    fn description(&self) -> &'static str {
        r"Use read-only Lua for dependent reads, pagination and filtering. Return one JSON value with just the selected fields, counts and gaps.
For entire files use for line,n in rexy.each_line('path') do ... end (text, line number). It follows actual pages and joins clipped lines with revision checks. rexy.lines('a') returns plain strings for a small file. rexy.lines({'a','b'}) reads small files in parallel and returns ordered line arrays. On program_use_paged_read switch to each_line.
Use rexy.json.decode(line) for JSON or JSONL and rexy.json.encode(value) for text. JSON null is rexy.json.null (truthy), missing is nil. Return dense arrays or string-keyed objects, never mixed or sparse. Empty {} results are arrays. Use rexy.json.object() or rexy.json.array() for explicit empty containers.
rexy.call('workspace.list',{path='.'}), workspace.search and workspace.read use ordinary arguments. Check truncated, incomplete and next. rexy.batch({{name='workspace.read',arguments={path='a'}},{name='workspace.read',arguments={path='b'}}}) returns up to 8 ordered results. Alternatively call an advertised MCP Lua read name sequentially. Stop on nil OR rexy.json.null cursors. Never mix sources except an explicitly shared MCP group.
Lua string, table, math and utf8 are available. No pcall, xpcall, require, load, commands, edits or direct I/O. Failed calls stop execution. Max 32 reads, 10 seconds, 8 KiB code, 16 KiB JSON return. Use saved observations for evidence."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object", "additionalProperties":false, "required":["code"],
            "properties":{"code":{"type":"string","minLength":1,"maxLength":MAX_SOURCE,
                "description":"Lua body ending in return. No function wrapper or markdown."}}
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        if arguments.as_object().is_some_and(|args| args.len() == 1)
            && arguments["code"]
                .as_str()
                .is_some_and(|code| !code.trim().is_empty() && code.len() <= MAX_SOURCE)
        {
            Ok(())
        } else {
            Err("invalid_program")
        }
    }

    fn program(&self) -> Option<Box<dyn ToolProgram>> {
        Some(Box::new(Self(self.0.clone())))
    }

    fn execute(&mut self, _: &TurnContext<'_>, _: &Value) -> Outcome {
        Outcome::Failed("program_host_required")
    }
}

impl ToolProgram for LuaProgram {
    fn run(&self, arguments: &Value, host: &mut dyn ProgramHost) -> Outcome {
        let Some(runner) = self.0.as_ref().filter(|r| r.sandboxed()) else {
            return Outcome::Failed("program_sandbox_unavailable");
        };
        let Some(code) = arguments["code"].as_str() else {
            return Outcome::Failed("invalid_program");
        };
        let request = Request {
            schema: lua_runner::PROGRAM_SCHEMA,
            name: "program.lua".into(),
            source: code.to_owned(),
            function: Vec::new(),
            argument: Value::Null,
        };
        let report = runner.run(
            &request,
            &mut Access {
                granted: &["reads".to_owned()],
                capabilities: &mut Bridge(host),
                deadline: Instant::now() + Duration::from_secs(10),
                cancelled: &|| false,
            },
        );
        if !report.denied.is_empty() {
            return Outcome::Failed("program_tool_denied");
        }
        if report.nested {
            host.nested_field_warning();
        }
        match report.outcome {
            Ok(value) if value.to_string().len() <= MAX_RESULT => Outcome::Succeeded(value),
            Ok(_) => Outcome::Failed("program_output_limit"),
            Err(error) => {
                if let lua_runner::Failure::Program(_, Some(line)) = &error {
                    host.failure_line(*line);
                }
                Outcome::Failed(error.code())
            }
        }
    }
}

struct Bridge<'a>(&'a mut dyn ProgramHost);

impl Capabilities for Bridge<'_> {
    fn cancelled(&self) -> bool {
        self.0.cancelled()
    }

    fn call(&mut self, _: &str, argument: &Value) -> Result<Value, &'static str> {
        let calls: Vec<TurnProposal> =
            serde_json::from_value(argument.clone()).map_err(|_| "invalid_program_read")?;
        let mut pages = self.0.read(&calls)?;
        // A missing workspace continuation is control flow. Preserve nil for
        // existing cursor loops, while retaining all explicit MCP data nulls.
        for (call, page) in calls.iter().zip(&mut pages) {
            if matches!(call.name.as_str(), "workspace.read" | "workspace.search")
                && page["next"].is_null()
            {
                if let Some(fields) = page.as_object_mut() {
                    fields.remove("next");
                }
            }
        }
        Ok(Value::Array(pages))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_and_unconfined_runners_only_resolve_pins() {
        for runner in [None, Some(Runner::new("unused".into()))] {
            let program = LuaProgram::new(runner);
            assert_eq!(program.capability(), PIN);
            assert!(!program.available());
        }
    }
}
