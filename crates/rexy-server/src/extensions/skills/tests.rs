use super::super::Registry;
use crate::workspace::Workspace;
use harness_runtime::{
    gateway::Gateway,
    model::{self, Content, Provider, Request, Response, Selection, TurnProposal, Usage},
    worker::{Limits, Outcome as RunOutcome, Worker},
};
use harness_store::{Message, Store};
use std::time::Duration;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const SESSION: &str = "skills";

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

fn registry() -> Result<Registry, crate::Failure> {
    Registry::from_sources(
        &[
            (
                "notes".to_owned(),
                "---\nname: notes\ndescription: Write a note\n---\nRecord the approved line.\n"
                    .to_owned(),
            ),
            (
                "review".to_owned(),
                "---\nname: review\ndescription: Review a change\n---\nRead the diff first.\n"
                    .to_owned(),
            ),
        ]
        .into_iter()
        .collect(),
    )
}

/// Runs one session whose model makes the call `call` chooses on its first request.
fn run_session(
    pins: &[harness_store::ToolPin<'_>],
    registry: &Registry,
    call: impl Fn(&Request) -> (String, serde_json::Value),
) -> Result<Vec<Request>, Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", pins)?;
    store.enqueue_owned(
        &Message {
            session: SESSION,
            actor: "owner",
            id: "first",
            payload: b"use a skill",
        },
        1,
    )?;
    store.activate(SESSION, 1)?;
    let workspace = std::sync::Arc::new(Workspace::open(root.path())?);
    let mut gateway = Gateway::new();
    registry.register(&mut gateway, &workspace)?;
    let mut requests = Vec::<Request>::new();
    let mut provider = Probe(|request: &Request| {
        requests.push(request.clone());
        if requests.len() == 1 {
            let (name, arguments) = call(request);
            Content::TurnTools {
                calls: vec![TurnProposal { name, arguments }],
            }
        } else {
            Content::Reply {
                text: "done".into(),
            }
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        RunOutcome::Finished
    );
    Ok(requests)
}

fn tool_names(request: &Request) -> Vec<&str> {
    request
        .turn_tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect()
}

fn first_result(request: &Request) -> Result<&str, &'static str> {
    request
        .messages
        .iter()
        .find(|message| message.kind == "tool_result")
        .map(|message| message.text.as_str())
        .ok_or("missing tool result")
}

#[test]
fn skills_appear_in_the_loader_index_and_skill_load_returns_the_body() -> TestResult {
    let registry = registry()?;
    let requests = run_session(&registry.pins(), &registry, |_| {
        ("skill.load".into(), serde_json::json!({"name": "notes"}))
    })?;
    let names = tool_names(&requests[0]);
    assert!(names.contains(&"skill.load"));
    assert!(names.iter().all(|name| !name.starts_with("skill.notes.")));
    let loader = requests[0]
        .turn_tools
        .iter()
        .find(|tool| tool.name == "skill.load")
        .ok_or("missing loader")?;
    assert!(loader.description.contains("notes: Write a note"));
    assert!(loader.description.contains("review: Review a change"));
    let body: serde_json::Value = serde_json::from_str(first_result(&requests[1])?)?;
    assert_eq!(body["skill"], "notes");
    assert!(body["text"]
        .as_str()
        .is_some_and(|text| text.contains("Record the approved line.")));
    Ok(())
}

#[test]
fn a_session_pinned_to_a_per_skill_tool_still_reads_it() -> TestResult {
    let registry = registry()?;
    let old: Vec<_> = registry
        .pins()
        .into_iter()
        .filter(|pin| pin.name != "skill.load")
        .collect();
    let tool = old
        .iter()
        .find(|pin| pin.name.starts_with("skill.notes."))
        .ok_or("missing per-skill pin")?
        .name
        .to_owned();
    let requests = run_session(&old, &registry, |request| {
        assert!(tool_names(request).contains(&tool.as_str()));
        assert!(!tool_names(request).contains(&"skill.load"));
        (tool.clone(), serde_json::json!({}))
    })?;
    assert!(first_result(&requests[1])?.contains("Record the approved line."));
    Ok(())
}

#[test]
fn skill_load_refuses_a_skill_the_session_did_not_pin() -> TestResult {
    let registry = registry()?;
    let only_notes: Vec<_> = registry
        .pins()
        .into_iter()
        .filter(|pin| !pin.name.starts_with("skill.review."))
        .collect();
    let requests = run_session(&only_notes, &registry, |_| {
        ("skill.load".into(), serde_json::json!({"name": "review"}))
    })?;
    assert!(first_result(&requests[1])?.contains("unknown_skill"));
    Ok(())
}
