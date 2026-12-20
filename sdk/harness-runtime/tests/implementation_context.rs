//! Only a leased model turn can admit or resolve an implementation assignment.

use harness_runtime::{
    gateway::{Capability, Gateway, Outcome as ToolOutcome, TurnContext, TurnTool},
    model::{Content, Response, Scripted, TurnProposal, Usage},
    worker::{Limits, Worker},
};
use harness_store::{
    ClaimScope, GoalKind, Message, Store, Submission, IMPLEMENTATION_CONTRACT, IMPLEMENTATION_KIND,
    IMPLEMENTATION_TOOLS,
};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const PARENT: &str = "implementation-parent";
const CHILD: &str = "implementation-child";
const ASSIGNMENT: &[u8] = b"server-owned assignment";
const ADMIT: Capability<'static> = Capability {
    name: "fixture.admit",
    version: "1",
};
const RESOLVE: Capability<'static> = Capability {
    name: "subagent.patch",
    version: "1",
};

fn submission(actor: &str) -> Submission<'_> {
    Submission {
        actor,
        session: CHILD,
        source: ADMIT.name,
        idempotency_key: "fixture-once",
        kind: GoalKind::new(IMPLEMENTATION_KIND),
        contract: IMPLEMENTATION_CONTRACT,
        payload: ASSIGNMENT,
    }
}

struct Probe {
    tool: Capability<'static>,
    check: Box<dyn FnMut(&TurnContext<'_>) -> ToolOutcome>,
}

impl TurnTool for Probe {
    fn capability(&self) -> Capability<'_> {
        self.tool
    }

    fn description(&self) -> &'static str {
        "Check assignment authority"
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object"})
    }

    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }

    fn execute(&mut self, context: &TurnContext<'_>, _: &Value) -> ToolOutcome {
        (self.check)(context)
    }
}

fn call_then_reply(tool: Capability<'_>) -> Scripted {
    let call = Content::TurnTools {
        calls: vec![TurnProposal {
            name: tool.name.into(),
            arguments: json!({}),
        }],
    };
    let reply = Content::Reply {
        text: "done".into(),
    };
    Scripted::new(
        "fixture",
        [
            Response::new("call", "fixture", call, Usage::new(2, 1)),
            Response::new("reply", "fixture", reply, Usage::new(2, 1)),
        ],
    )
}

fn admit(database: &Path, context: &TurnContext<'_>) -> Result<i64, harness_store::Error> {
    let mut store = Store::open(database)?;
    assert_eq!(context.implementation_assignment(2)?, None);
    assert!(context
        .submit_implementation(&mut store, &submission("other"), 2)
        .is_err());
    let receipt = context.submit_implementation(&mut store, &submission(context.actor), 2)?;
    Ok(receipt.goal_id)
}

#[test]
fn assignment_resolves_only_in_the_implementation_turn() -> TestResult {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("session.sqlite");
    let mut store = Store::open(&database)?;
    store.open_session(PARENT, "owner")?;
    store.pin_session_tools(PARENT, "owner", &[ADMIT])?;
    store.enqueue_owned(
        &Message {
            session: PARENT,
            actor: "owner",
            id: "first",
            payload: b"Prepare a patch",
        },
        1,
    )?;
    store.activate(PARENT, 1)?;

    let admitted = Rc::new(RefCell::new(None));
    let receipt = Rc::clone(&admitted);
    let mut parent_gateway = Gateway::new();
    parent_gateway.register_turn_tool(Probe {
        tool: ADMIT,
        check: Box::new(move |context| {
            let result = admit(&database, context);
            let outcome = if result.is_ok() {
                ToolOutcome::Succeeded(json!({"checked":true}))
            } else {
                ToolOutcome::Failed("fixture_admission_failed")
            };
            receipt.replace(Some(result));
            outcome
        }),
    })?;
    Worker::new(Limits::default())?
        .with_claim_scope(ClaimScope::Root)
        .run_next(
            &mut store,
            &mut call_then_reply(ADMIT),
            &mut parent_gateway,
            &|| 2,
        )?;

    let goal = admitted.take().ok_or("missing admission receipt")??;
    let resolved = Rc::new(Cell::new(false));
    let seen = Rc::clone(&resolved);
    let unexpected = Rc::new(Cell::new(false));
    let mut child_gateway = Gateway::new();
    for tool in IMPLEMENTATION_TOOLS {
        if tool.name != RESOLVE.name {
            let unexpected = Rc::clone(&unexpected);
            child_gateway.register_turn_tool(Probe {
                tool,
                check: Box::new(move |_| {
                    unexpected.set(true);
                    ToolOutcome::Failed("unexpected_fixture_tool")
                }),
            })?;
        }
    }
    child_gateway.register_turn_tool(Probe {
        tool: RESOLVE,
        check: Box::new(move |context| {
            let Ok(assignment) = context.implementation_assignment(3) else {
                return ToolOutcome::Failed("fixture_assignment_failed");
            };
            assert_eq!(assignment, Some((goal, ASSIGNMENT.to_vec())));
            seen.set(true);
            ToolOutcome::Succeeded(json!({"checked":true}))
        }),
    })?;
    Worker::new(Limits::default())?
        .with_claim_scope(ClaimScope::Implementation)
        .run_next(
            &mut store,
            &mut call_then_reply(RESOLVE),
            &mut child_gateway,
            &|| 3,
        )?;
    assert!(
        resolved.get(),
        "the implementation turn must reach the tool"
    );
    assert!(!unexpected.get(), "only the scripted tool should run");
    Ok(())
}
