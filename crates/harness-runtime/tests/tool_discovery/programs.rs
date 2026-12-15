//! Exercise worker policy independently of the OS-specific interpreter.
use super::*;
use harness_runtime::gateway::{ProgramHost, ProgramLimits, ToolProgram};

#[derive(Clone, Copy, Default)]
struct Program(ProgramLimits);

impl TurnTool for Program {
    fn capability(&self) -> Capability<'_> {
        Capability {
            name: "tools.execute",
            version: "1",
        }
    }
    fn description(&self) -> &'static str {
        "Exercise program reads"
    }
    fn argument_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn program(&self) -> Option<Box<dyn ToolProgram>> {
        Some(Box::new(*self))
    }
    fn execute(&mut self, _: &TurnContext<'_>, _: &Value) -> ToolOutcome {
        ToolOutcome::Failed("program_host_required")
    }
}

impl ToolProgram for Program {
    fn limits(&self) -> ProgramLimits {
        self.0
    }

    fn run(&self, args: &Value, host: &mut dyn ProgramHost) -> ToolOutcome {
        let Some(names) = args["reads"].as_array() else {
            return ToolOutcome::Failed("invalid_fixture");
        };
        for name in names {
            let Some(name) = name.as_str() else {
                return ToolOutcome::Failed("invalid_fixture");
            };
            let proposal = TurnProposal {
                name: name.to_owned(),
                arguments: json!({}),
            };
            if host.read(&[proposal]).is_err() {
                return ToolOutcome::Failed("stopped");
            }
        }
        ToolOutcome::Succeeded(json!("done"))
    }
}

fn exercise(limits: ProgramLimits, args: &Value, expected: &str, count: usize) -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = open(&database(&root))?;
    let (mut gateway, session) = setup(&mut store, 10, None)?;
    for name in ["fixture.compute", "fixture.other"] {
        store.pin_session_tools(SESSION, "owner", &[Capability { name, version: "1" }])?;
        gateway.register_turn_tool(Fixture {
            name: name.into(),
            description: name.into(),
            exposure: Exposure::Core,
            executed: session.executed.clone(),
        })?;
    }
    let program = Program(limits);
    store.pin_session_tools(SESSION, "owner", &[program.capability()])?;
    gateway.register_turn_tool(program)?;
    enqueue(&mut store, "read", 1)?;
    let mut result = None;
    run(
        &mut store,
        &mut gateway,
        |request| {
            if let Some(message) = request.messages.iter().find(|m| m.kind == "tool_result") {
                result = Some(message.text.clone());
                assert_eq!(deferred(request), 10);
                reply()
            } else {
                call("tools.execute", args.clone())
            }
        },
        2,
    )?;
    let result = result.ok_or("missing program outcome")?;
    assert!(result.contains(expected), "{result}");
    assert_eq!(session.executed.get(), count);
    Ok(())
}

#[test]
fn byte_budget_is_cumulative_and_stops_before_a_third_read() -> TestResult {
    let size = json!({"ran":"workspace.read"}).to_string().len();
    let limits = ProgramLimits {
        max_total_read_bytes: 2 * size - 1,
        ..ProgramLimits::default()
    };
    exercise(
        limits,
        &json!({"reads":["workspace.read","workspace.read","workspace.read"]}),
        "program_read_byte_limit",
        2,
    )?;
    exercise(
        ProgramLimits {
            max_total_read_bytes: 2 * size,
            ..limits
        },
        &json!({"reads":["workspace.read","workspace.read"]}),
        "done",
        2,
    )
}

#[test]
fn read_limit_is_checked_before_dispatch() -> TestResult {
    exercise(
        ProgramLimits {
            max_reads: 1,
            ..ProgramLimits::default()
        },
        &json!({"reads":["workspace.read","workspace.read"]}),
        "program_call_limit",
        1,
    )
}

#[test]
fn pure_calls_neither_select_nor_clear_a_read_source() -> TestResult {
    exercise(
        ProgramLimits::default(),
        &json!({"reads":["fixture.compute","workspace.read","fixture.compute"]}),
        "done",
        3,
    )?;
    exercise(
        ProgramLimits::default(),
        &json!({"reads":["workspace.read","fixture.compute","fixture.other"]}),
        "program_source_changed",
        2,
    )?;
    exercise(
        ProgramLimits::default(),
        &json!({"reads":["fixture.compute","session.tool_result"]}),
        "program_tool_denied",
        1,
    )
}
