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

/// Resource allowances enforced inside the confined child process.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct LuaResources {
    /// Maximum CPU seconds for the entire helper, including native functions.
    pub cpu_seconds: u64,
    /// Lua allocator limit in bytes.
    pub memory_bytes: usize,
    /// Number of VM instructions, in multiples of 1,000.
    pub instructions: u32,
}

impl Default for LuaResources {
    fn default() -> Self {
        Self {
            cpu_seconds: 2,
            memory_bytes: rexy_lua::DEFAULT_MEMORY_BYTES,
            instructions: rexy_lua::DEFAULT_INSTRUCTIONS,
        }
    }
}

impl LuaResources {
    pub(crate) const MAX_CPU_SECONDS: u64 = 10;

    /// Check host budgets before launch and again in the child.
    /// # Errors
    /// Returns the offending field and permitted range.
    pub fn validate(self) -> Result<(), &'static str> {
        if !(1..=Self::MAX_CPU_SECONDS).contains(&self.cpu_seconds) {
            return Err("cpu_seconds must be between 1 and 10");
        }
        rexy_lua::Engine::validate_limits(self.memory_bytes, self.instructions)
    }
}

/// A read-only program adapter. An unavailable runner keeps old pins resolvable.
#[derive(Clone)]
pub struct LuaProgram {
    runner: Option<Runner>,
    workspace_examples: bool,
    limits: ProgramLimits,
    resources: LuaResources,
}

impl LuaProgram {
    /// Use a configured runner, or disable new programs with `None`.
    /// An unconfined runner is never offered to a model.
    #[must_use]
    pub fn new(runner: Option<Runner>) -> Self {
        Self {
            runner,
            workspace_examples: true,
            limits: ProgramLimits::default(),
            resources: LuaResources::default(),
        }
    }

    /// Omit project examples when the host does not expose a workspace.
    /// The host still enforces access independently for every read.
    #[must_use]
    pub fn without_workspace_examples(mut self) -> Self {
        self.workspace_examples = false;
        self
    }

    /// Apply CPU and Lua VM budgets to this program only.
    /// # Errors
    /// Returns an error if the requested limits fall outside the runner's bounds.
    pub fn with_resources(mut self, resources: LuaResources) -> Result<Self, &'static str> {
        resources.validate()?;
        self.resources = resources;
        Ok(self)
    }

    /// Set this adapter's deadline and worker read budgets.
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
        if !self.workspace_examples {
            return r"Read-only Lua function body. No project files, direct I/O, shell, load, require or edits.
Inspect allowed reads with rexy.tools.search(query).tools or rexy.tools.describe(name). Use rexy.call('namespace.tool', arguments) sequentially with dotted names. One source per program.
Use Lua string, table, math, utf8 and rexy.json.decode/encode. JSON null is rexy.json.null (truthy). Return selected JSON as dense arrays or string-keyed objects, with citations and gaps. Failed calls stop execution.";
        }
        r"Read-only Lua. Return selected JSON, counts and gaps.
rexy.tools.search(query), rexy.tools.list(namespace,0) return .tools (max 10), .total. rexy.tools.describe(name) returns metadata or nil. 32 host requests including lookups.
rexy.call('workspace.list',{path='.'}).items has {path,directory}. workspace.search uses .items with {path,line,text}. Check truncated, incomplete and next. Use long regex strings e.g. query=[=[a\.b]=],regex=true.
rexy.batch({{name='workspace.read',arguments={path='a'}}}) preserves order. Use one source or shared group. Read MCP sequentially.
rexy.lines('a') returns lines. files=rexy.lines({'a','b'}) reads in parallel into files[1], files[2]. rexy.each_line(path) yields text,n across revision-checked pages.
rexy.rows(path[,format]) yields row,startLine. csv/tsv use string values (tonumber for math), local rows,headers=rexy.rows(path) returns iterator and ordered column names, jsonl/ndjson yield decoded values. rexy.previous() checks file versions for the last recent workspace program in this chat and returns its selected result or nil.
rexy.regex.is_match, find_all, captures take (Rust pattern,text). captures returns nil or m with m[1] full match, m[2] first group.
rexy.json.decode(line), encode(value). null is rexy.json.null (truthy), missing is nil. Return dense arrays or string-keyed objects. {} is an array. rexy.json.object() makes an object.
Lua string, table, math, utf8. No pcall, xpcall, require, load, commands, edits or direct I/O. Failed calls stop execution. Cite saved observations."
    }

    fn session_description(&self, _: &harness_store::Store, _: &str) -> Option<String> {
        let limits = self.limits;
        Some(format!(
            "Limits {} reads, {} per batch, {} ms, {} CPU s, {} instructions, {} heap bytes, {} source bytes, {} result bytes, {} total read bytes.",
            limits.max_reads, limits.max_batch, limits.duration_ms, self.resources.cpu_seconds,
            self.resources.instructions, self.resources.memory_bytes, limits.max_source_bytes,
            limits.max_result_bytes, limits.max_total_read_bytes
        ))
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object", "additionalProperties":false, "required":["code"],
            "properties":{"code":{"type":"string","minLength":1,"maxLength":self.limits.max_source_bytes,
                "description":"Multiline Lua body ending in return. No function wrapper or markdown."}}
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
        let (schema, argument) = if self.resources == LuaResources::default() {
            (lua_runner::PROGRAM_SCHEMA, Value::Null)
        } else {
            let Ok(value) = serde_json::to_value(self.resources) else {
                return Outcome::Failed("invalid_program_limits");
            };
            (lua_runner::LIMITED_PROGRAM_SCHEMA, value)
        };
        let request = Request {
            schema,
            name: "program.lua".into(),
            source: code.to_owned(),
            function: Vec::new(),
            argument,
        };
        let report = runner.run(
            &request,
            &mut Access {
                granted: &[
                    "reads".to_owned(),
                    "catalog".to_owned(),
                    "previous".to_owned(),
                ],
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
        if capability == "previous" {
            return self.0.previous();
        }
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
