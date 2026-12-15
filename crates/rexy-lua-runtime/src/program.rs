//! One ephemeral Lua function per model proposal. The interpreter gets a
//! message pipe, never a workspace handle or an MCP client.

use crate::lua_runner::{self, Access, Capabilities, Request, Runner};
use harness_runtime::{
    gateway::{
        Capability, Outcome, ProgramHost, ProgramLimits, ToolProgram, TurnContext, TurnTool,
    },
    model::TurnProposal,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Session pin for the read-only program adapter.
pub const PIN: Capability<'static> = Capability {
    name: "tools.execute",
    version: "1",
};

/// A read-only program adapter. An unavailable runner keeps old pins resolvable.
#[derive(Clone)]
pub struct LuaProgram {
    runner: Option<Runner>,
    limits: ProgramLimits,
}

impl LuaProgram {
    /// Use a configured runner, or disable new programs with `None`.
    /// An unconfined runner is never offered to a model.
    #[must_use]
    pub fn new(runner: Option<Runner>) -> Self {
        Self {
            runner,
            limits: ProgramLimits::default(),
        }
    }

    /// Restrict this adapter and its worker reads to the given budgets.
    #[must_use]
    pub fn with_limits(mut self, limits: ProgramLimits) -> Self {
        self.limits = limits.bounded();
        self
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
        self.runner.as_ref().is_some_and(Runner::sandboxed)
    }

    fn description(&self) -> &'static str {
        r"Use read-only Lua for dependent reads, pagination and filtering. Return one JSON value with just the selected fields, counts and gaps.
Use rexy.tools.search('keyword') or rexy.tools.list('namespace', 0) for up to 10 permitted tools in .tools and a .total count. rexy.tools.describe('name') returns metadata with .arguments or nil. Call eligible names via rexy.call(name, arguments). Catalog lookups share the 32 host request limit with reads.
For entire files use for line,n in rexy.each_line('path') do ... end (text, line number). It follows actual pages and joins clipped lines with revision checks. rexy.lines('a') returns plain strings for a small file. rexy.lines({'a','b'}) reads small files in parallel and returns ordered line arrays. On program_use_paged_read switch to each_line.
Use rexy.json.decode(line) for JSON or JSONL and rexy.json.encode(value) for text. JSON null is rexy.json.null (truthy), missing is nil. Return dense arrays or string-keyed objects, never mixed or sparse. Empty {} results are arrays. Use rexy.json.object() or rexy.json.array() for explicit empty containers.
rexy.call('workspace.list',{path='.'}), workspace.search and workspace.read use ordinary arguments. Check truncated, incomplete and next. rexy.batch({{name='workspace.read',arguments={path='a'}},{name='workspace.read',arguments={path='b'}}}) returns ordered results. Alternatively call an advertised MCP Lua read name sequentially. Stop on nil OR rexy.json.null cursors. Never mix sources except an explicitly shared MCP group.
Lua string, table, math and utf8 are available. No pcall, xpcall, require, load, commands, edits or direct I/O. Failed calls stop execution. Use saved observations for evidence."
    }

    fn session_description(&self, _: &harness_store::Store, _: &str) -> Option<String> {
        let limits = self.limits;
        Some(format!(
            "Limits are {} reads, {} per batch, {} ms, {} source bytes, {} result bytes and {} total read bytes.",
            limits.max_reads, limits.max_batch, limits.duration_ms, limits.max_source_bytes,
            limits.max_result_bytes, limits.max_total_read_bytes
        ))
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object", "additionalProperties":false, "required":["code"],
            "properties":{"code":{"type":"string","minLength":1,"maxLength":self.limits.max_source_bytes,
                "description":"Lua body ending in return. No function wrapper or markdown."}}
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        if arguments.as_object().is_some_and(|args| args.len() == 1)
            && arguments["code"].as_str().is_some_and(|code| {
                !code.trim().is_empty() && code.len() <= self.limits.max_source_bytes
            })
        {
            Ok(())
        } else {
            Err("invalid_program")
        }
    }

    fn program(&self) -> Option<Box<dyn ToolProgram>> {
        Some(Box::new(self.clone()))
    }

    fn execute(&mut self, _: &TurnContext<'_>, _: &Value) -> Outcome {
        Outcome::Failed("program_host_required")
    }
}

impl ToolProgram for LuaProgram {
    fn limits(&self) -> ProgramLimits {
        self.limits
    }

    fn run(&self, arguments: &Value, host: &mut dyn ProgramHost) -> Outcome {
        let Some(runner) = self.runner.as_ref().filter(|r| r.sandboxed()) else {
            return Outcome::Failed("program_sandbox_unavailable");
        };
        let Some(code) = arguments["code"].as_str() else {
            return Outcome::Failed("invalid_program");
        };
        if code.len() > self.limits.max_source_bytes {
            return Outcome::Failed("invalid_program");
        }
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
                granted: &["reads".to_owned(), "catalog".to_owned()],
                capabilities: &mut Bridge(host),
                deadline: Instant::now()
                    + Duration::from_millis(u64::from(self.limits.duration_ms)),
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
            Ok(value) if value.to_string().len() <= self.limits.max_result_bytes => {
                Outcome::Succeeded(value)
            }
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

    fn call(&mut self, capability: &str, argument: &Value) -> Result<Value, &'static str> {
        if capability == "catalog" {
            let query =
                serde_json::from_value(argument.clone()).map_err(|_| "invalid_program_query")?;
            return self.0.discover(query);
        }
        if capability != "reads" {
            return Err("program_tool_denied");
        }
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
    fn source_budget_counts_utf8_bytes_and_cannot_raise_the_ceiling() {
        let limits = ProgramLimits {
            max_reads: 2,
            max_source_bytes: 4,
            max_result_bytes: usize::MAX,
            ..ProgramLimits::default()
        };
        let program = LuaProgram::new(None).with_limits(limits);
        assert_eq!(program.limits().max_batch, 2);
        assert_eq!(program.limits().max_result_bytes, 16384);
        assert_eq!(
            program.argument_schema()["properties"]["code"]["maxLength"],
            4
        );
        assert!(program.validate(&json!({"code":"éé"})).is_ok());
        assert!(program.validate(&json!({"code":"ééa"})).is_err());
    }

    #[test]
    fn disabled_and_unconfined_runners_only_resolve_pins() {
        for runner in [None, Some(Runner::new("unused".into()))] {
            let program = LuaProgram::new(runner);
            assert_eq!(program.capability(), PIN);
            assert!(!program.available());
        }
    }
}
