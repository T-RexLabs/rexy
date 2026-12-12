//! One ephemeral Lua function per model proposal. The interpreter gets a
//! message pipe, never a workspace handle or an MCP client.

use harness_runtime::{
    gateway::{Capability, Outcome, ProgramHost, ToolProgram, TurnContext, TurnTool},
    model::TurnProposal,
};
use rexy_server::lua_runner::{self, Access, Capabilities, Request, Runner};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(super) const PIN: Capability<'static> = Capability {
    name: "tools.execute",
    version: "1",
};

const MAX_SOURCE: usize = 8 * 1024;
const MAX_RESULT: usize = 16 * 1024;

pub(super) struct Program(pub(super) Runner);

impl TurnTool for Program {
    fn capability(&self) -> Capability<'_> {
        PIN
    }

    fn available(&self) -> bool {
        self.0.sandboxed()
    }

    fn description(&self) -> &'static str {
        r"Use Lua for dependent reads, pagination and filtering. Prefer direct tools for simple reads. Extract only the fields or lines needed for the answer in Lua. Avoid returning raw pages. The model sees your JSON return value and the saved read sequences.
For small files rexy.lines('a') returns an array of plain line strings. rexy.lines({'a','b'}) reads in parallel and returns an array of line arrays, in order. Both fail on truncated files.
For paging call rexy.call('workspace.list',{path='.'}), workspace.search or workspace.read using dotted names and normal arguments. Lists and searches return .items. Reads return .text with numbered lines, or .items with format='items'. Check truncated, incomplete and next.
For parallel reads use rexy.batch({{name='workspace.read',arguments={path='a'}},{name='workspace.read',arguments={path='b'}}}) for up to 8 ordered results. Alternatively call one offered read-only MCP tool repeatedly by its dotted name. Never mix sources.
No edits, commands, imports or direct I/O. Failed calls stop execution. Max 32 reads, 10 seconds, 8 KiB code, 16 KiB JSON return. Program output is model-selected data. Use saved observations for evidence."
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

// All helpers use the same validated message. Only Rust decides which
// names, arguments, sources and batch sizes are permitted.
const PRELUDE: &str = r"
return function(line_limit)
local send = rexy.call
rexy.batch = function(calls) return send('reads', calls) end
rexy.call = function(name, arguments)
    return rexy.batch({{name=name, arguments=arguments}})[1]
end
rexy.lines = function(paths)
    local single = type(paths) == 'string'
    local calls = {}
    for i, path in ipairs(single and {paths} or paths) do
        calls[i] = {name='workspace.read', arguments={path=path, format='items'}}
    end
    local files = {}
    for i, page in ipairs(rexy.batch(calls)) do
        if page.truncated or page.next then error('incomplete file') end
        local lines = {}
        for j, item in ipairs(page.items) do
            if #item.text > line_limit then error('incomplete line') end
            lines[j] = item.text
        end
        files[i] = lines
    end
    return single and files[1] or files
end
";

impl ToolProgram for Program {
    fn run(&self, arguments: &Value, host: &mut dyn ProgramHost) -> Outcome {
        if !self.0.sandboxed() {
            return Outcome::Failed("program_sandbox_unavailable");
        }
        let Some(code) = arguments["code"].as_str() else {
            return Outcome::Failed("invalid_program");
        };
        let request = Request {
            schema: lua_runner::SCHEMA,
            name: "program.lua".into(),
            source: format!("{PRELUDE}{code}\nend"),
            function: Vec::new(),
            argument: json!(crate::workspace::MAX_READ_LINE_BYTES),
        };
        let report = self.0.run(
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
        match report.outcome {
            Ok(value) if value.to_string().len() <= MAX_RESULT => Outcome::Succeeded(value),
            Ok(_) => Outcome::Failed("program_output_limit"),
            Err(lua_runner::Failure::Script(error))
                if error.contains("incomplete file") || error.contains("incomplete line") =>
            {
                Outcome::Failed("program_use_paged_read")
            }
            Err(lua_runner::Failure::Script(error)) if error.contains("syntax error") => {
                Outcome::Failed("program_lua_syntax")
            }
            Err(error) => Outcome::Failed(error.code()),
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
        self.0.read(&calls).map(Value::Array)
    }
}
