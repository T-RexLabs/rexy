//! Profile selection uses a durable user source and does not change tool authority.

use harness_runtime::{
    gateway::{Capability, Gateway, Outcome as ToolOutcome, TurnContext, TurnTool},
    model::{
        self, task_profile::TaskProfile, Content, Provider, Request, Response, Selection, Usage,
    },
    worker::{Finalizer, Limits, Outcome, Worker},
};
use harness_store::{Message, Store};
use serde_json::{json, Value};
use std::time::Duration;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const SESSION: &str = "profile-fixture";
const READ: Capability<'static> = Capability {
    name: "workspace.read",
    version: "1",
};

#[path = "task_profiles/roadmap.rs"]
mod roadmap;
#[path = "task_profiles/work_review.rs"]
mod work_review;

struct Fixture(Capability<'static>);
const READ_FIXTURE: Fixture = Fixture(READ);
impl TurnTool for Fixture {
    fn capability(&self) -> Capability<'_> {
        self.0
    }
    fn description(&self) -> &'static str {
        "Return a fixture result"
    }
    fn argument_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn execute(&mut self, _: &TurnContext<'_>, _: &Value) -> ToolOutcome {
        ToolOutcome::Succeeded(json!({"text":"fixture"}))
    }
}

/// A host that verifies requests, so profile selection is on offer.
struct Verifying;
impl Finalizer for Verifying {
    fn finish(
        &mut self,
        _: &mut Store,
        _: &harness_store::Lease,
        _: &dyn Fn() -> i64,
        _: i64,
    ) -> Result<bool, harness_runtime::worker::Error> {
        Ok(true)
    }
}

struct Probe<F>(F);
impl<F: FnMut(&Request) -> Response> Provider for Probe<F> {
    fn selection(&self) -> Selection {
        Selection {
            provider: "scripted".into(),
            model: "fixture".into(),
            reasoning_effort: None,
        }
    }
    fn complete(&mut self, request: &Request, _: Duration) -> Result<Response, model::Error> {
        Ok((self.0)(request))
    }
}

fn response(content: Content) -> Response {
    Response {
        prompt_revision: None,
        cache_trace: None,
        update: harness_runtime::model::ModelUpdate::default(),
        native_output: None,
        schema: model::SCHEMA,
        request_id: "fixture".into(),
        model: "fixture".into(),
        content,
        usage: Usage {
            input_tokens: 2,
            output_tokens: 1,
            cached_input_tokens: 0,
            cache_write_tokens: None,
        },
    }
}
fn state(request: &Request) -> Value {
    request
        .messages
        .iter()
        .find(|message| message.kind == "work_state")
        .and_then(|message| serde_json::from_str(&message.text).ok())
        .unwrap_or(Value::Null)
}
fn enqueue(store: &mut Store, id: &str, payload: &[u8], now: i64) -> TestResult {
    store.enqueue_owned(
        &Message {
            session: SESSION,
            actor: "owner",
            id,
            payload,
        },
        now,
    )?;
    store.activate(SESSION, now)?;
    Ok(())
}

#[test]
fn selects_guidance_for_the_current_request_and_resets_on_followup() -> TestResult {
    let root = tempfile::tempdir()?;
    let database = root.path().join("session.sqlite");
    let mut store = Store::open(&database)?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(
        &mut store,
        "first",
        b"Implement the referenced protocol specification",
        1,
    )?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(READ_FIXTURE)?;
    let mut source = 0;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        let work = state(request);
        assert_eq!(request.turn_tools.len(), 1);
        assert_eq!(request.turn_tools[0].name, READ.name);
        if calls == 1 {
            assert!(work.get("task_profile").is_none());
            assert_eq!(work["goal_proposals_available"], false);
            source = work["task_profile_source"].as_i64().unwrap_or_default();
            assert!(source > 0);
            response(Content::TaskProfile {
                source_sequence: source,
                profile: TaskProfile::StandardsImplementation,
            })
        } else {
            assert_eq!(work["task_profile"]["source_sequence"], source);
            assert_eq!(work["task_profile"]["profile"], "standards_implementation");
            assert!(work["task_profile"]["instructions"]
                .as_str()
                .is_some_and(|value| value.contains("coverage matrix")));
            response(Content::Reply {
                text: "Done".into(),
            })
        }
    });
    assert_eq!(
        worker.run_next_with(
            &mut store,
            &mut provider,
            &mut gateway,
            &|| 2,
            Some(&mut Verifying),
        )?,
        Outcome::Finished
    );
    assert_eq!(calls, 2);
    assert!(store.model_task_profile(SESSION, source)?.is_some());
    let turn = store.latest_model_turn(SESSION)?.ok_or("missing turn")?;
    assert_eq!(turn.owner_source, Some(source));
    drop(store);

    let mut store = Store::open(&database)?;
    enqueue(&mut store, "next", b"Review the documentation", 3)?;
    let mut next_source = None;
    let mut provider = Probe(|request: &Request| {
        let work = state(request);
        if let Some(sequence) = next_source {
            assert_eq!(work["task_profile"]["source_sequence"], sequence);
            assert_eq!(work["task_profile"]["profile"], "review");
            assert!(work["task_profile"]["instructions"]
                .as_str()
                .is_some_and(|value| value.contains("actionable findings")));
            response(Content::Reply {
                text: "Documentation review".into(),
            })
        } else {
            assert!(work.get("task_profile").is_none());
            let sequence = work["task_profile_source"].as_i64().unwrap_or_default();
            assert_ne!(sequence, source);
            next_source = Some(sequence);
            response(Content::TaskProfile {
                source_sequence: sequence,
                profile: TaskProfile::Review,
            })
        }
    });
    assert_eq!(
        worker.run_next_with(
            &mut store,
            &mut provider,
            &mut gateway,
            &|| 4,
            Some(&mut Verifying),
        )?,
        Outcome::Finished
    );
    let next_source = next_source.ok_or("missing new request source")?;
    assert!(store.model_task_profile(SESSION, next_source)?.is_some());
    Ok(())
}

#[test]
fn rejects_an_unadvertised_profile_without_dispatching_tools() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    enqueue(&mut store, "first", b"Explain a concept", 1)?;
    let mut provider = Probe(|request: &Request| {
        assert!(state(request).get("task_profile_source").is_none());
        let source = request
            .messages
            .iter()
            .find(|message| message.kind == "message")
            .map_or(0, |message| message.sequence);
        response(Content::TaskProfile {
            source_sequence: source,
            profile: TaskProfile::Feature,
        })
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut Gateway::new(), &|| 2)?,
        Outcome::Suspended("invalid_task_profile")
    );
    let source = store
        .latest_user_message(SESSION)?
        .ok_or("missing message")?
        .0;
    assert!(store.model_task_profile(SESSION, source)?.is_none());
    Ok(())
}

#[test]
fn a_second_selection_cannot_replace_the_accepted_profile() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "first", b"Refactor this module", 1)?;
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(READ_FIXTURE)?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        let source = state(request)["task_profile_source"]
            .as_i64()
            .unwrap_or_default();
        let profile = if calls == 1 {
            TaskProfile::Refactoring
        } else {
            TaskProfile::Feature
        };
        response(Content::TaskProfile {
            source_sequence: source,
            profile,
        })
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next_with(
            &mut store,
            &mut provider,
            &mut gateway,
            &|| 2,
            Some(&mut Verifying),
        )?,
        Outcome::Suspended("invalid_task_profile")
    );
    assert_eq!(calls, 2);
    let source = store
        .latest_user_message(SESSION)?
        .ok_or("missing source")?
        .0;
    let bytes = store
        .model_task_profile(SESSION, source)?
        .ok_or("missing profile")?;
    let accepted: Response = serde_json::from_slice(&bytes)?;
    assert!(matches!(
        accepted.content,
        Content::TaskProfile {
            profile: TaskProfile::Refactoring,
            ..
        }
    ));
    Ok(())
}

struct Interrupted {
    selected: bool,
}

impl Provider for Interrupted {
    fn selection(&self) -> Selection {
        Selection {
            provider: "scripted".into(),
            model: "fixture".into(),
            reasoning_effort: None,
        }
    }

    fn complete(&mut self, request: &Request, _: Duration) -> Result<Response, model::Error> {
        if self.selected {
            assert_eq!(state(request)["task_profile"]["profile"], "bug_fix");
            return Err(model::Error::new("provider_deadline"));
        }
        self.selected = true;
        let source = state(request)["task_profile_source"]
            .as_i64()
            .unwrap_or_default();
        Ok(response(Content::TaskProfile {
            source_sequence: source,
            profile: TaskProfile::BugFix,
        }))
    }
}

#[test]
fn resumes_the_selected_profile_after_an_interrupted_model_call() -> TestResult {
    let root = tempfile::tempdir()?;
    let database = root.path().join("session.sqlite");
    let mut store = Store::open(&database)?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "first", b"Fix the incorrect total", 1)?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(READ_FIXTURE)?;
    let mut provider = Interrupted { selected: false };
    assert_eq!(
        worker.run_next_with(
            &mut store,
            &mut provider,
            &mut gateway,
            &|| 2,
            Some(&mut Verifying),
        )?,
        Outcome::Suspended(harness_runtime::worker::DEADLINE_RETRY_SCHEDULED)
    );
    let source = store
        .latest_user_message(SESSION)?
        .ok_or("missing source")?
        .0;
    assert!(store.model_task_profile(SESSION, source)?.is_some());
    drop(store);

    let mut store = Store::open(&database)?;
    assert!(store.resume_worker(SESSION, 3)?);
    let mut provider = Probe(|request: &Request| {
        let work = state(request);
        assert_eq!(work["task_profile"]["source_sequence"], source);
        assert_eq!(work["task_profile"]["profile"], "bug_fix");
        assert!(work["task_profile"]["instructions"]
            .as_str()
            .is_some_and(|text| text.contains("Reproduce")));
        response(Content::Reply {
            text: "Resumed".into(),
        })
    });
    assert_eq!(
        worker.run_next_with(
            &mut store,
            &mut provider,
            &mut gateway,
            &|| 4,
            Some(&mut Verifying),
        )?,
        Outcome::Finished
    );
    Ok(())
}

#[test]
fn plain_work_is_offered_no_profile_selection_turn() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "first", b"Implement the referenced protocol", 1)?;
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(READ_FIXTURE)?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        let work = state(request);
        for key in [
            "task_profile_source",
            "task_rules_available",
            "host_owned_verification",
            "task_rule_schema",
        ] {
            assert!(work.get(key).is_none(), "{key}");
        }
        response(Content::Reply {
            text: "Done".into(),
        })
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(calls, 1);
    Ok(())
}
