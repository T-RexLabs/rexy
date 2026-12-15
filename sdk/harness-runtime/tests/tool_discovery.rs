//! Extension tools are deferred behind `tool_search` and never displace built-in tools.
#[path = "tool_discovery/programs.rs"]
mod programs;

use harness_runtime::{
    gateway::{
        Capability, Exposure, Gateway, Outcome as ToolOutcome, ToolSearch, TurnContext, TurnTool,
        TOOL_SEARCH,
    },
    model::{self, Content, Provider, Request, Response, Selection, TurnProposal, Usage},
    worker::{Limits, Outcome, Worker},
};
use harness_store::{Message, Store};
use serde_json::{json, Value};
use std::{cell::Cell, path::Path, rc::Rc, time::Duration};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const SESSION: &str = "discovery-fixture";
const BUILT_INS: [&str; 3] = ["workspace.read", "workspace.list", "session.tool_result"];

/// A tool with a fixed name that counts its executions.
struct Fixture {
    name: String,
    description: String,
    exposure: Exposure,
    executed: Rc<Cell<usize>>,
}

impl TurnTool for Fixture {
    fn capability(&self) -> Capability<'_> {
        Capability {
            name: &self.name,
            version: "1",
        }
    }
    fn exposure(&self, _: &Store, _: &str) -> Exposure {
        self.exposure
    }
    fn allow_deferred_program_calls(&self) -> bool {
        self.name == "mcp.docs.tool00.aaaaaaaaaaaa"
    }
    fn program_access(&self) -> harness_runtime::gateway::ProgramAccess<'_> {
        use harness_runtime::gateway::ProgramAccess;
        match self.name.as_str() {
            "fixture.compute" => ProgramAccess::Pure,
            "fixture.other" => ProgramAccess::Read("other"),
            "session.tool_result" => ProgramAccess::Denied,
            _ => ProgramAccess::Read("fixtures"),
        }
    }
    fn description(&self) -> &'static str {
        "Fixture tool"
    }
    fn argument_schema(&self) -> Value {
        json!({"type":"object","description":self.description,"properties":{"keyword":{"type":"string"}}})
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn execute(&mut self, _: &TurnContext<'_>, _: &Value) -> ToolOutcome {
        self.executed.set(self.executed.get() + 1);
        ToolOutcome::Succeeded(json!({"ran": self.name}))
    }
}

struct Session {
    executed: Rc<Cell<usize>>,
    names: Vec<String>,
}

/// Builds the gateway and pins for built-in tools and `extensions` extension tools.
fn setup(
    store: &mut Store,
    extensions: usize,
    keyword_at: Option<usize>,
) -> Result<(Gateway<'static>, Session), Box<dyn std::error::Error>> {
    let executed = Rc::new(Cell::new(0));
    let mut gateway = Gateway::new();
    let mut names: Vec<String> = BUILT_INS.iter().map(|name| (*name).to_owned()).collect();
    for name in BUILT_INS {
        gateway.register_turn_tool(Fixture {
            name: name.to_owned(),
            description: "Built in".to_owned(),
            exposure: Exposure::Core,
            executed: executed.clone(),
        })?;
    }
    for index in 0..extensions {
        let name = format!("mcp.docs.tool{index:02}.aaaaaaaaaaaa");
        let description = if keyword_at == Some(index) {
            "Finds zebra migration records".to_owned()
        } else {
            format!("Reads ordinary record number {index}")
        };
        gateway.register_turn_tool(Fixture {
            name: name.clone(),
            description,
            exposure: Exposure::Extension,
            executed: executed.clone(),
        })?;
        names.push(name);
    }
    gateway.register_turn_tool(ToolSearch)?;
    names.push(TOOL_SEARCH.name.to_owned());
    store.open_session(SESSION, "owner")?;
    for name in &names {
        let version = if name == TOOL_SEARCH.name {
            TOOL_SEARCH.version
        } else {
            "1"
        };
        store.pin_session_tools(SESSION, "owner", &[Capability { name, version }])?;
    }
    Ok((gateway, Session { executed, names }))
}

fn enqueue(store: &mut Store, id: &str, now: i64) -> TestResult {
    store.enqueue_owned(
        &Message {
            session: SESSION,
            actor: "owner",
            id,
            payload: b"find the zebra records",
        },
        now,
    )?;
    store.activate(SESSION, now)?;
    Ok(())
}

struct Probe<F>(F);
impl<F: FnMut(&Request) -> Content> Provider for Probe<F> {
    fn selection(&self) -> Selection {
        Selection {
            provider: "scripted".into(),
            model: "fixture".into(),
            reasoning_effort: None,
        }
    }
    fn complete(&mut self, request: &Request, _: Duration) -> Result<Response, model::Error> {
        Ok(Response {
            prompt_revision: None,
            cache_trace: None,
            update: harness_runtime::model::ModelUpdate::default(),
            native_output: None,
            schema: model::SCHEMA,
            request_id: "fixture".into(),
            model: "fixture".into(),
            content: (self.0)(request),
            usage: Usage {
                input_tokens: 2,
                output_tokens: 1,
                cached_input_tokens: 0,
                cache_write_tokens: None,
            },
        })
    }
}

fn run(
    store: &mut Store,
    gateway: &mut Gateway<'_>,
    probe: impl FnMut(&Request) -> Content,
    now: i64,
) -> TestResult {
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut provider = Probe(probe);
    let outcome = worker.run_next(store, &mut provider, gateway, &|| now)?;
    assert_eq!(outcome, Outcome::Finished);
    Ok(())
}

fn offered(request: &Request) -> Vec<String> {
    request
        .turn_tools
        .iter()
        .filter(|tool| !tool.deferred)
        .map(|tool| tool.name.clone())
        .collect()
}

fn deferred(request: &Request) -> usize {
    request
        .turn_tools
        .iter()
        .filter(|tool| tool.deferred)
        .count()
}

fn work_state(request: &Request) -> Value {
    request
        .messages
        .iter()
        .find(|message| message.kind == "work_state")
        .and_then(|message| serde_json::from_str(&message.text).ok())
        .unwrap_or(Value::Null)
}

fn call(name: &str, arguments: Value) -> Content {
    Content::TurnTools {
        calls: vec![TurnProposal {
            name: name.to_owned(),
            arguments,
        }],
    }
}

fn reply() -> Content {
    Content::Reply {
        text: "done".into(),
    }
}

fn database(root: &tempfile::TempDir) -> std::path::PathBuf {
    root.path().join("session.sqlite")
}

fn open(path: &Path) -> Result<Store, harness_store::Error> {
    Store::open(path)
}

#[test]
fn seventy_extension_tools_never_displace_the_built_ins_and_the_deferral_is_reported() -> TestResult
{
    let root = tempfile::tempdir()?;
    let mut store = open(&database(&root))?;
    let (mut gateway, _) = setup(&mut store, 70, None)?;
    enqueue(&mut store, "first", 1)?;
    let mut seen = None;
    run(
        &mut store,
        &mut gateway,
        |request| {
            seen = Some(request.clone());
            reply()
        },
        2,
    )?;
    let request = seen.ok_or("no request")?;
    let mut expected: Vec<String> = BUILT_INS.iter().map(|name| (*name).to_owned()).collect();
    expected.sort();
    expected.push("tool_search".to_owned());
    assert_eq!(offered(&request), expected);
    assert_eq!(deferred(&request), 70);
    let discovery = &work_state(&request)["tool_discovery"];
    assert_eq!(discovery["deferred_tools"], 70);
    assert_eq!(discovery["find_with"], "tool_search");
    Ok(())
}

#[test]
fn few_extension_tools_are_offered_directly_without_a_search_tool() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = open(&database(&root))?;
    let (mut gateway, session) = setup(&mut store, 3, None)?;
    enqueue(&mut store, "first", 1)?;
    let mut seen = None;
    run(
        &mut store,
        &mut gateway,
        |request| {
            seen = Some(request.clone());
            reply()
        },
        2,
    )?;
    let request = seen.ok_or("no request")?;
    let mut names = offered(&request);
    names.sort();
    let mut expected = session.names;
    expected.retain(|name| name != "tool_search");
    expected.sort();
    assert_eq!(names, expected);
    assert_eq!(deferred(&request), 0);
    assert!(work_state(&request).get("tool_discovery").is_none());
    Ok(())
}

#[test]
fn a_search_loads_one_tool_and_the_next_request_appends_it_after_the_stable_list() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = open(&database(&root))?;
    let (mut gateway, session) = setup(&mut store, 20, Some(13))?;
    enqueue(&mut store, "first", 1)?;
    let target = "mcp.docs.tool13.aaaaaaaaaaaa";
    let mut requests = Vec::<Request>::new();
    run(
        &mut store,
        &mut gateway,
        |request| {
            requests.push(request.clone());
            match requests.len() {
                1 => call("tool_search", json!({"query": "zebra"})),
                2 => call(target, json!({"keyword": "zebra"})),
                _ => reply(),
            }
        },
        2,
    )?;
    assert_eq!(requests.len(), 3);
    let first = offered(&requests[0]);
    assert!(first.iter().all(|name| !name.starts_with("mcp.")));
    assert_eq!(deferred(&requests[0]), 20);
    let second = offered(&requests[1]);
    assert_eq!(second[..first.len()], first[..]);
    assert_eq!(second[first.len()..], [target.to_owned()]);
    assert_eq!(deferred(&requests[1]), 19);
    let found = requests[1]
        .messages
        .iter()
        .find(|message| message.kind == "tool_result" && message.text.contains("matches"))
        .ok_or("the search result did not reach the model")?;
    assert!(found.text.contains(target) && found.text.contains("zebra migration"));
    assert_eq!(session.executed.get(), 1);
    Ok(())
}

#[test]
fn a_deferred_tool_that_was_never_loaded_cannot_run_and_the_diagnostic_names_tool_search(
) -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = open(&database(&root))?;
    let (mut gateway, session) = setup(&mut store, 20, None)?;
    enqueue(&mut store, "first", 1)?;
    let mut requests = Vec::<Request>::new();
    run(
        &mut store,
        &mut gateway,
        |request| {
            requests.push(request.clone());
            if requests.len() == 1 {
                call("mcp.docs.tool05.aaaaaaaaaaaa", json!({}))
            } else {
                reply()
            }
        },
        2,
    )?;
    assert_eq!(session.executed.get(), 0);
    let rejection = requests[1]
        .messages
        .iter()
        .find(|message| message.kind == "tool_rejected")
        .ok_or("the rejection did not reach the model")?;
    assert!(rejection.text.contains("tool_not_loaded"));
    assert!(rejection.text.contains("tool_search"));
    Ok(())
}

#[test]
fn a_restart_keeps_the_tools_a_search_loaded() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = database(&root);
    let target = "mcp.docs.tool07.aaaaaaaaaaaa";
    {
        let mut store = open(&path)?;
        let (mut gateway, _) = setup(&mut store, 20, Some(7))?;
        enqueue(&mut store, "first", 1)?;
        let mut turns = 0;
        run(
            &mut store,
            &mut gateway,
            |_| {
                turns += 1;
                if turns == 1 {
                    call("tool_search", json!({"query": "zebra"}))
                } else {
                    reply()
                }
            },
            2,
        )?;
    }
    let mut store = open(&path)?;
    let mut gateway = Gateway::new();
    let executed = Rc::new(Cell::new(0));
    for name in BUILT_INS
        .iter()
        .map(|name| (*name).to_owned())
        .chain((0..20).map(|index| format!("mcp.docs.tool{index:02}.aaaaaaaaaaaa")))
    {
        let exposure = if name.starts_with("mcp.") {
            Exposure::Extension
        } else {
            Exposure::Core
        };
        gateway.register_turn_tool(Fixture {
            description: "Finds zebra migration records".into(),
            name,
            exposure,
            executed: executed.clone(),
        })?;
    }
    gateway.register_turn_tool(ToolSearch)?;
    enqueue(&mut store, "second", 3)?;
    let mut seen = None;
    run(
        &mut store,
        &mut gateway,
        |request| {
            seen = Some(request.clone());
            reply()
        },
        4,
    )?;
    let request = seen.ok_or("no request after the restart")?;
    assert_eq!(offered(&request).last().map(String::as_str), Some(target));
    assert_eq!(deferred(&request), 19);
    Ok(())
}
