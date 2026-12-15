//! An offline model runs one Lua program over a host's build results.
use harness_runtime::{
    gateway::{Capability, Gateway, InvocationSource, Outcome, TurnContext, TurnTool},
    model::{self, Content, Provider, Request, Response, Selection, TurnProposal, Usage},
    worker::{Limits, Worker},
};
use harness_store::{Message, Store};
use rexy_lua_runtime::{LuaProgram, PIN};
use serde_json::{json, Value};
use std::time::Duration;

#[path = "builds/benchmark.rs"]
mod benchmark;

type Error = Box<dyn std::error::Error>;

struct Builds {
    rows: Value,
    nested: bool,
}

impl TurnTool for Builds {
    fn capability(&self) -> Capability<'_> {
        Capability {
            name: "builds.list",
            version: "1",
        }
    }

    fn program_source(&self) -> Option<&str> {
        Some("builds")
    }

    fn description(&self) -> &'static str {
        "List recent builds and whether each passed."
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object","properties":{},"additionalProperties":false})
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        if arguments == &json!({}) {
            Ok(())
        } else {
            Err("unexpected_arguments")
        }
    }

    fn execute(&mut self, context: &TurnContext<'_>, _: &Value) -> Outcome {
        if self.nested {
            assert!(matches!(
                context.source,
                InvocationSource::Program {
                    read_index: Some(0),
                    ..
                }
            ));
        } else {
            assert_eq!(context.source, InvocationSource::Model);
        }
        Outcome::Succeeded(self.rows.clone())
    }
}

const SOURCE: &str = r"
local listed = rexy.tools.list('builds')
assert(listed.total == 1)
local first = rexy.tools.search('builds').tools[1]
local tool = rexy.tools.describe(first.name)
assert(tool.arguments.type == 'object')
assert(rexy.tools.describe('tools.execute') == nil)
local failed = rexy.json.array()
for _, build in ipairs(rexy.call(tool.name, {})) do
    if not build.passed then
        failed[#failed + 1] = build.name
    end
end
return failed";

struct Offline {
    proposal: TurnProposal,
    result: Option<String>,
}

impl Provider for Offline {
    fn selection(&self) -> Selection {
        Selection {
            provider: "scripted".into(),
            model: "fixture".into(),
            reasoning_effort: None,
        }
    }

    fn complete(&mut self, request: &Request, _: Duration) -> Result<Response, model::Error> {
        let content =
            if let Some(message) = request.messages.iter().find(|m| m.kind == "tool_result") {
                assert!(!message.truncated);
                if self.proposal.name == PIN.name {
                    assert!(request
                        .messages
                        .iter()
                        .all(|m| !m.text.contains("private detail")));
                }
                self.result = Some(message.text.clone());
                Content::Reply {
                    text: "done".into(),
                }
            } else {
                Content::TurnTools {
                    calls: vec![self.proposal.clone()],
                }
            };

        Ok(Response {
            schema: model::SCHEMA,
            request_id: format!("fixture-{}", request.messages.len()),
            model: "fixture".into(),
            prompt_revision: None,
            cache_trace: None,
            update: model::ModelUpdate::default(),
            native_output: None,
            content,
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
                cached_input_tokens: 0,
                cache_write_tokens: None,
            },
        })
    }
}

fn run(rows: Value, proposal: TurnProposal) -> Result<String, Error> {
    let builds = Builds {
        rows,
        nested: proposal.name == PIN.name,
    };
    let program = LuaProgram::installed()?;
    if !program.available() {
        return Err("Build both examples and enable OS confinement for rexy-lua-runner".into());
    }
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(program)?;

    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("builds.sqlite"))?;
    store.open_session("demo", "owner")?;
    store.pin_session_tools("demo", "owner", &[PIN, builds.capability()])?;
    gateway.register_turn_tool(builds)?;
    store.enqueue_owned(
        &Message {
            session: "demo",
            actor: "owner",
            id: "first",
            payload: b"Which builds failed?",
        },
        1,
    )?;
    store.activate("demo", 1)?;

    let mut provider = Offline {
        proposal,
        result: None,
    };
    // Compare complete results even when a log exceeds the default context window.
    let worker = Worker::new(Limits {
        context_bytes_per_record: 65_536,
        ..Limits::default()
    })?;
    worker.run_next(&mut store, &mut provider, &mut gateway, &|| 1)?;
    provider.result.ok_or_else(|| "missing tool result".into())
}

fn program_call() -> TurnProposal {
    TurnProposal {
        name: PIN.name.into(),
        arguments: json!({"code": SOURCE}),
    }
}

fn main() -> Result<(), Error> {
    match std::env::args().nth(1).as_deref() {
        Some("--benchmark") => return benchmark::compare(false),
        Some("--payloads") => return benchmark::compare(true),
        Some(_) => return Err("expected --benchmark or --payloads".into()),
        None => {}
    }
    let builds = json!([
        {"name":"unit","passed":true,"log":"private detail"},
        {"name":"lint","passed":false,"log":"private detail"}
    ]);
    let result: Value = serde_json::from_str(&run(builds, program_call())?)?;
    assert_eq!(result["result"], json!(["lint"]));
    assert_eq!(result["reads"].as_array().map(Vec::len), Some(1));
    println!("{result}");
    Ok(())
}
