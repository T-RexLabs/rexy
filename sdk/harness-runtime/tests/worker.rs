//! Tests the worker's model boundaries with a file-backed store.

use harness_runtime::{
    gateway::{Capability, Context, Gateway, Tool},
    model::{self, Content, Proposal, Provider, Request, Response, Scripted, Selection, Usage},
    worker::{Limits, Outcome, Worker, LEASE_LOST, SHUTDOWN_REQUESTED},
};
use harness_store::{
    ActivationReason, ActivationStatus, ClaimScope, ContractPin, EventKind, GoalKind, GoalStatus,
    Message, Store, Submission,
};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const SESSION: &str = "fixture-session";
const NOTIFY: Capability<'static> = Capability {
    name: "fixture.notify",
    version: "1",
};

fn submission() -> Submission<'static> {
    Submission {
        actor: "owner",
        session: SESSION,
        source: "worker-fixture",
        idempotency_key: "request-104",
        kind: GoalKind::new("fixture"),
        contract: ContractPin {
            id: "fixture-verification",
            digest: "sha256:approved",
        },
        payload: b"start",
    }
}

fn enqueue(store: &mut Store, id: &str, payload: &[u8]) -> Result<(), harness_store::Error> {
    store.enqueue(
        &Message {
            session: SESSION,
            actor: "owner",
            id,
            payload,
        },
        2,
    )?;
    store.activate(SESSION, 2)?;
    Ok(())
}

fn response(content: Content, request_id: &str) -> Response {
    Response {
        prompt_revision: None,
        cache_trace: None,
        update: harness_runtime::model::ModelUpdate::default(),
        native_output: None,
        schema: model::SCHEMA,
        request_id: request_id.to_owned(),
        model: "fixture-model".to_owned(),
        content,
        usage: Usage {
            input_tokens: 2,
            output_tokens: 1,
            cached_input_tokens: 0,
            cache_write_tokens: None,
        },
    }
}

fn reply(text: &str) -> Response {
    response(
        Content::Reply {
            text: text.to_owned(),
        },
        text,
    )
}

struct Probe<F>(F);

impl<F: FnMut(&Request) -> Result<Response, model::Error>> Provider for Probe<F> {
    fn selection(&self) -> Selection {
        Selection {
            provider: "scripted".to_owned(),
            model: "fixture-model".to_owned(),
            reasoning_effort: None,
        }
    }

    fn complete(&mut self, request: &Request, timeout: Duration) -> Result<Response, model::Error> {
        assert!(!timeout.is_zero());
        (self.0)(request)
    }
}

#[test]
fn a_child_worker_runs_during_the_parent_model_boundary() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let mut child_store = Store::open(&path)?;
    let parent_request = Submission {
        payload: b"parent-only instructions",
        ..submission()
    };
    let parent = store.submit(&parent_request, 1)?;
    let child = Submission {
        session: "child-session",
        idempotency_key: "child-request",
        payload: b"answer the delegated question",
        ..submission()
    };
    child_store.submit_child(parent.goal_id, &child, &[], 1)?;
    child_store.activate(child.session, 1)?;
    store.activate(SESSION, 1)?;

    let child_worker = Worker::new(Limits::default())?.with_claim_scope(ClaimScope::Child);
    let mut child_model = Probe(|request: &Request| {
        assert!(request.tools.is_empty());
        assert!(request
            .messages
            .iter()
            .any(|message| message.text.contains("delegated question")));
        assert!(request
            .messages
            .iter()
            .all(|message| !message.text.contains("parent-only instructions")));
        Ok(reply("Child observation"))
    });
    let mut parent_model = Probe(|request: &Request| {
        assert!(request
            .messages
            .iter()
            .any(|message| message.text.contains("parent-only instructions")));
        assert!(request
            .messages
            .iter()
            .all(|message| !message.text.contains("delegated question")));
        let outcome = child_worker.run_next(
            &mut child_store,
            &mut child_model,
            &mut Gateway::new(),
            &|| 2,
        );
        assert!(matches!(outcome, Ok(Outcome::Finished)), "{outcome:?}");
        Ok(reply("Parent answer"))
    });

    let parent_worker = Worker::new(Limits::default())?.with_claim_scope(ClaimScope::Root);
    assert_eq!(
        parent_worker.run_next(&mut store, &mut parent_model, &mut Gateway::new(), &|| 2)?,
        Outcome::Finished
    );
    Ok(())
}

#[test]
fn imports_a_message_arriving_during_the_next_model_boundary() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let admitted = store.submit(&submission(), 1)?;
    let mut client = Store::open(&path)?;
    let mut seen = Vec::<Request>::new();
    let mut model = Probe(|request: &Request| {
        if seen.is_empty() {
            let delivered = enqueue(&mut client, "followup", b"new details");
            assert!(delivered.is_ok());
            let current = client.events(SESSION, 0);
            assert!(current
                .is_ok_and(|events| events.iter().all(|event| event.kind != EventKind::Message)));
        }
        seen.push(request.clone());
        Ok(reply("The goal is complete"))
    });

    let worker = Worker::new(Limits::default())?;
    assert_eq!(
        worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(seen.len(), 2);
    assert!(seen
        .iter()
        .flat_map(|request| &request.messages)
        .all(|message| !matches!(message.kind.as_str(), "run_started" | "run_ended")));
    assert!(seen[0]
        .messages
        .iter()
        .all(|message| message.text != "new details"));
    assert_eq!(
        seen[1]
            .messages
            .iter()
            .filter(|message| message.text == "new details")
            .count(),
        1
    );
    let log = store.events(SESSION, 0)?;
    let kinds: Vec<_> = log.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::RunStarted,
            EventKind::Request,
            EventKind::ModelInput,
            EventKind::ModelOutput,
            EventKind::Message,
            EventKind::ModelInput,
            EventKind::ModelOutput,
            EventKind::RunEnded
        ]
    );
    let goal = store.goal(admitted.goal_id)?.ok_or("missing goal")?;
    assert_eq!(goal.status, GoalStatus::Queued);
    let manifest: Request =
        serde_json::from_slice(&store.event_payload(SESSION, log[5].sequence)?)?;
    assert_eq!(manifest, seen[1]);
    Ok(())
}

#[test]
fn continuous_worker_renews_its_lease_and_operation_timeout_between_calls() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(), 1)?;
    let mut client = Store::open(&path)?;
    let now = Cell::new(2);
    let mut calls = 0;
    let mut model = Probe(|_: &Request| {
        now.set(now.get() + 40_000);
        calls += 1;
        if calls < 3 {
            assert!(enqueue(&mut client, &format!("followup-{calls}"), b"continue").is_ok());
        }
        Ok(reply("Reply"))
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| now.get())?,
        Outcome::Finished
    );
    assert_eq!(calls, 3);
    assert_eq!(now.get(), 120_002);
    Ok(())
}

#[test]
fn a_worker_that_loses_its_lease_suspends_instead_of_failing() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(), 1)?;
    let mut rival = Store::open(&path)?;
    let now = Cell::new(2);
    let mut reclaimed = false;
    let mut model = Probe(|_: &Request| {
        // The call outlives the lease and another worker recovers the session meanwhile.
        now.set(now.get() + 10_000_000);
        assert!(rival.reconcile(now.get()).is_ok());
        reclaimed = matches!(rival.claim_next(now.get(), 60_000), Ok(Some(_)));
        Ok(reply("Late reply"))
    });
    let worker = Worker::new(Limits::default())?;
    assert_eq!(
        worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| now.get())?,
        Outcome::Suspended(LEASE_LOST)
    );
    assert!(reclaimed);
    Ok(())
}

#[test]
fn upgrading_an_unanswered_interactive_request_keeps_the_original_record() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(), 1)?;
    let mut interrupted = Probe(|_: &Request| Err(model::Error::new("provider_deadline")));
    let worker = Worker::new(Limits::default())?;
    assert_eq!(
        worker.run_next(&mut store, &mut interrupted, &mut Gateway::new(), &|| 2)?,
        Outcome::Suspended(harness_runtime::worker::DEADLINE_RETRY_SCHEDULED)
    );
    let turn = store
        .latest_model_turn(SESSION)?
        .ok_or("missing model request")?;
    let bytes = store.event_payload(SESSION, turn.input_sequence)?;
    let before: Request = serde_json::from_slice(&bytes)?;
    drop(store);

    let mut reopened = Store::open(&path)?;
    assert!(reopened.resume_worker(SESSION, 3)?);
    let mut resumed = Probe(|request: &Request| {
        let mut original = request.clone();
        let status = original.messages.remove(0);
        assert_eq!(status.kind, "work_state");
        assert_eq!(original, before);
        Ok(reply("The resumed request completed."))
    });
    assert_eq!(
        worker.with_continuous_context().run_next(
            &mut reopened,
            &mut resumed,
            &mut Gateway::new(),
            &|| 3
        )?,
        Outcome::Finished
    );
    let latest = reopened
        .latest_model_turn(SESSION)?
        .ok_or("missing resumed request")?;
    assert!(latest.input_sequence > turn.input_sequence && latest.handled);
    assert_eq!(reopened.event_payload(SESSION, turn.input_sequence)?, bytes);
    assert_eq!(
        reopened
            .events(SESSION, 0)?
            .iter()
            .filter(|event| event.kind == EventKind::ModelOutput)
            .count(),
        1
    );
    Ok(())
}

#[test]
fn retry_after_reopen_requires_authorization_for_the_exact_effort() -> TestResult {
    struct EffortProbe<'a> {
        effort: &'static str,
        seen: &'a mut Vec<Request>,
    }

    impl Provider for EffortProbe<'_> {
        fn selection(&self) -> Selection {
            Selection {
                provider: "scripted".into(),
                model: "fixture-model".into(),
                reasoning_effort: Some(self.effort.into()),
            }
        }

        fn complete(&mut self, request: &Request, _: Duration) -> Result<Response, model::Error> {
            self.seen.push(request.clone());
            Ok(reply("Completed with the selected effort"))
        }
    }

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(), 1)?;
    let worker = Worker::new(Limits::default())?;
    let mut interrupted =
        Probe(|_: &Request| Err(model::Error::new("provider_endpoint_not_found")));
    let mut gateway = Gateway::new();
    assert_eq!(
        worker.run_next(&mut store, &mut interrupted, &mut gateway, &|| 2)?,
        Outcome::Suspended("provider_endpoint_not_found")
    );
    let original = store
        .latest_model_turn(SESSION)?
        .ok_or("missing original request")?;
    let bytes = store.event_payload(SESSION, original.input_sequence)?;
    assert_eq!(
        store.select_session_model_with_effort(
            SESSION,
            "owner",
            "scripted",
            "fixture-model",
            Some("high")
        )?,
        Some(original.input_sequence)
    );
    drop(store);

    let mut store = Store::open(&path)?;
    let mut seen = Vec::new();
    let mut probe = EffortProbe {
        effort: "high",
        seen: &mut seen,
    };
    assert_eq!(
        worker.run_next(&mut store, &mut probe, &mut gateway, &|| 3)?,
        Outcome::Idle
    );
    assert_eq!(store.latest_model_turn(SESSION)?.as_ref(), Some(&original));

    assert!(store.resume_worker(SESSION, 4)?);
    probe.effort = "medium";
    assert_eq!(
        worker.run_next(&mut store, &mut probe, &mut gateway, &|| 4)?,
        Outcome::Suspended("provider_selection_changed")
    );
    assert_eq!(store.latest_model_turn(SESSION)?.as_ref(), Some(&original));
    assert!(probe.seen.is_empty());

    assert!(store.resume_worker(SESSION, 5)?);
    probe.effort = "high";
    assert_eq!(
        worker.run_next(&mut store, &mut probe, &mut gateway, &|| 5)?,
        Outcome::Finished
    );
    let latest = store
        .latest_model_turn(SESSION)?
        .ok_or("missing replacement request")?;
    assert!(latest.input_sequence > original.input_sequence && latest.handled);
    assert_eq!(
        store.event_payload(SESSION, original.input_sequence)?,
        bytes
    );
    let replacement: Request =
        serde_json::from_slice(&store.event_payload(SESSION, latest.input_sequence)?)?;
    assert_eq!(seen.as_slice(), std::slice::from_ref(&replacement));
    let mut expected: Request = serde_json::from_slice(&bytes)?;
    expected.selection.reasoning_effort = Some("high".into());
    assert_eq!(replacement, expected);
    Ok(())
}

#[test]
fn a_new_worker_replays_the_interrupted_call_with_its_exact_context() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "wait_in_the_second_model_call", "--nocapture"])
        .env("HARNESS_MODEL_TEST_DB", &path)
        .stdout(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()?;
    let out = child.stdout.take().ok_or("missing child output")?;
    let reached = BufReader::new(out)
        .lines()
        .any(|line| line.is_ok_and(|line| line.ends_with("second model call recorded")));
    if reached {
        child.kill()?;
    }
    let status = child.wait()?;
    assert!(reached);
    assert!(!status.success());

    let mut store = Store::open(&path)?;
    let turn = store
        .latest_model_turn(SESSION)?
        .ok_or("missing model request")?;
    assert!(turn.output_sequence.is_none());
    let original: Request =
        serde_json::from_slice(&store.event_payload(SESSION, turn.input_sequence)?)?;
    assert!(original
        .messages
        .iter()
        .any(|message| message.text == "waiting"));
    let mut provider = Probe(|request: &Request| {
        assert_eq!(*request, original);
        Ok(reply("recovered"))
    });
    let worker = Worker::new(Limits::default())?;
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut Gateway::new(), &|| 70_000)?,
        Outcome::Finished
    );

    let history = store.events(SESSION, 0)?;
    let kinds: Vec<_> = history.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::RunStarted,
            EventKind::Request,
            EventKind::ModelInput,
            EventKind::ModelOutput,
            EventKind::Message,
            EventKind::ModelInput,
            EventKind::RunEnded,
            EventKind::RunStarted,
            EventKind::ModelRetry,
            EventKind::ModelOutput,
            EventKind::RunEnded,
        ]
    );
    assert_ne!(history[3].run_id, history[9].run_id);
    let latest = store
        .latest_model_turn(SESSION)?
        .ok_or("missing recovered turn")?;
    assert_eq!(latest.input_sequence, turn.input_sequence);
    assert!(latest.handled);
    Ok(())
}

#[test]
fn wait_in_the_second_model_call() -> TestResult {
    let Some(path) = std::env::var_os("HARNESS_MODEL_TEST_DB") else {
        return Ok(());
    };
    let path = Path::new(&path);
    let mut store = Store::open(path)?;
    store.submit(&submission(), 1)?;
    let mut client = Store::open(path)?;
    let mut first = true;
    let mut provider = Probe(|_request: &Request| {
        if first {
            first = false;
            enqueue(&mut client, "waiting", b"waiting")
                .map_err(|_| model::Error::new("fixture_enqueue"))?;
            return Ok(reply("first reply"));
        }
        println!("second model call recorded");
        let _ = io::stdout().flush();
        let _ = io::stdin().read_line(&mut String::new());
        Err(model::Error::new("fixture_should_stop"))
    });
    Worker::new(Limits::default())?.run_next(
        &mut store,
        &mut provider,
        &mut Gateway::new(),
        &|| 2,
    )?;
    Err("fixture worker should have been killed".into())
}

struct Notify<'a>(&'a Cell<usize>);

impl Tool for Notify<'_> {
    fn capability(&self) -> Capability<'static> {
        NOTIFY
    }
    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        if arguments == &json!({"fixture": "record-104"}) {
            Ok(())
        } else {
            Err("invalid_record")
        }
    }
    fn execute(&mut self, context: &Context<'_>, _: &Value) -> harness_runtime::gateway::Outcome {
        assert_eq!(context.actor, "owner");
        assert!(context.deadline_ms.is_some());
        self.0.set(self.0.get() + 1);
        harness_runtime::gateway::Outcome::Succeeded(json!({"notification": "stored"}))
    }
}

#[test]
fn shutdown_releases_the_claim_and_resumes_at_the_first_unfinished_boundary() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let admitted = store.submit_with_tools(&submission(), &[NOTIFY], 1)?;
    store.activate(SESSION, 1)?;
    let stopping = Cell::new(false);
    let model_calls = Cell::new(0);
    let mut model = Probe(|_: &Request| {
        model_calls.set(model_calls.get() + 1);
        if model_calls.get() == 1 {
            stopping.set(true);
            let calls = (0..2)
                .map(|_| Proposal {
                    goal_id: admitted.goal_id,
                    name: NOTIFY.name.to_owned(),
                    arguments: json!({"fixture":"record-104"}),
                })
                .collect();
            Ok(response(Content::Tools { calls }, "two-intents"))
        } else {
            Ok(reply("Two outcomes recorded."))
        }
    });
    let count = Cell::new(0);
    let mut gateway = Gateway::new();
    gateway.register(Notify(&count))?;
    let worker = Worker::new(Limits::default())?;
    assert_eq!(
        worker.run_next_until(&mut store, &mut model, &mut gateway, &|| 2, None, &|| {
            stopping.get()
        },)?,
        Outcome::Suspended(SHUTDOWN_REQUESTED)
    );
    assert_eq!(count.get(), 0);
    let turn = store
        .latest_model_turn(SESSION)?
        .ok_or("unfinished turn disappeared")?;
    assert!(turn.output_sequence.is_some() && !turn.handled);

    let mut reopened = Store::open(&path)?;
    let activations = reopened.activations(SESSION)?;
    assert_eq!(activations[1].reason, ActivationReason::WorkerDeferred);
    assert_eq!(activations[1].status, ActivationStatus::Pending);
    assert_eq!(
        worker.run_next_until(
            &mut reopened,
            &mut model,
            &mut gateway,
            &|| 2,
            None,
            &|| count.get() == 1,
        )?,
        Outcome::Suspended(SHUTDOWN_REQUESTED)
    );
    assert_eq!(count.get(), 1);
    assert_eq!(model_calls.get(), 1);
    assert_eq!(
        worker.run_next(&mut reopened, &mut model, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(count.get(), 2);
    assert_eq!(model_calls.get(), 2);
    let history = reopened.events(SESSION, 0)?;
    assert_eq!(
        history
            .iter()
            .filter(|event| event.kind == EventKind::ToolResult)
            .count(),
        2
    );
    assert_eq!(
        history
            .iter()
            .filter(|event| event.kind == EventKind::RunSuspended)
            .count(),
        2
    );
    Ok(())
}

#[test]
fn worker_exposes_pinned_tools_and_rejects_foreign_goal_proposals() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    let admitted = store.submit_with_tools(&submission(), &[NOTIFY], 1)?;
    let foreign = Submission {
        session: "other",
        idempotency_key: "foreign",
        ..submission()
    };
    let foreign = store.submit_with_tools(&foreign, &[NOTIFY], 1)?;
    store.activate(SESSION, 1)?;
    let mut observed = Vec::<Request>::new();
    let mut provider = Probe(|request: &Request| {
        observed.push(request.clone());
        if observed.len() == 1 {
            let calls = [foreign.goal_id, admitted.goal_id].map(|goal_id| Proposal {
                goal_id,
                name: NOTIFY.name.to_owned(),
                arguments: json!({"fixture":"record-104"}),
            });
            Ok(response(
                Content::Tools {
                    calls: calls.to_vec(),
                },
                "tools",
            ))
        } else {
            Ok(reply("notification recorded"))
        }
    });
    let count = Cell::new(0);
    let mut gateway = Gateway::new();
    gateway.register(Notify(&count))?;
    let worker = Worker::new(Limits::default())?;
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(count.get(), 1);
    assert_eq!(observed[0].tools.len(), 1);
    assert_eq!(observed[0].tools[0].version, NOTIFY.version);
    assert_eq!(observed[0].tools[0].goal_id, admitted.goal_id);
    assert!(observed[1]
        .messages
        .iter()
        .any(|message| message.kind == "tool_rejected"));
    assert!(observed[1]
        .messages
        .iter()
        .any(|message| message.kind == "tool_result"
            && message.action_state.as_deref() == Some("succeeded")
            && message.action_id.is_some()));
    let pins = store.goal_tools(admitted.goal_id)?;
    assert_eq!(pins[0].version, "1");
    let new_version = Capability {
        version: "2",
        ..NOTIFY
    };
    assert!(matches!(
        store.submit_with_tools(&submission(), &[new_version], 3),
        Err(harness_store::Error::IdempotencyConflict)
    ));
    Ok(())
}

#[test]
fn a_missing_pin_preserves_the_request_until_the_adapter_returns() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let admitted = store.submit_with_tools(&submission(), &[NOTIFY], 1)?;
    let calls = Cell::new(0);
    let mut provider = Probe(|request: &Request| {
        calls.set(calls.get() + 1);
        assert_eq!(request.tools.len(), 1);
        assert_eq!(request.tools[0].version, NOTIFY.version);
        Ok(reply("finished"))
    });
    let worker = Worker::new(Limits::default())?;
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut Gateway::new(), &|| 2)?,
        Outcome::Suspended("pinned_tool_unavailable")
    );
    assert_eq!(calls.get(), 0);
    assert!(store.latest_model_turn(SESSION)?.is_none());
    let events = store.events(SESSION, 0)?;
    let suspension = events
        .iter()
        .find(|event| event.kind == EventKind::RunSuspended)
        .ok_or("missing durable suspension")?;
    assert_eq!(
        store.payload(&suspension.payload_digest)?,
        b"pinned_tool_unavailable"
    );
    assert_eq!(
        store.goal(admitted.goal_id)?.ok_or("missing goal")?.status,
        GoalStatus::Queued
    );
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut Gateway::new(), &|| 3)?,
        Outcome::Idle
    );

    drop(store);
    let mut store = Store::open(&path)?;
    let count = Cell::new(0);
    let mut gateway = Gateway::new();
    gateway.register(Notify(&count))?;
    assert!(store.resume_worker(SESSION, 4)?);
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 4)?,
        Outcome::Finished
    );
    assert_eq!(calls.get(), 1);
    Ok(())
}

#[test]
fn a_saved_tool_proposal_remains_unhandled_while_its_pin_is_missing() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let admitted = store.submit_with_tools(&submission(), &[NOTIFY], 1)?;
    let proposal = response(
        Content::Tools {
            calls: vec![Proposal {
                goal_id: admitted.goal_id,
                name: NOTIFY.name.to_owned(),
                arguments: json!({"fixture":"record-104"}),
            }],
        },
        "notification",
    );
    let mut provider = Scripted::new("fixture-model", [proposal, reply("finished")]);
    let count = Cell::new(0);
    let mut gateway = Gateway::new();
    gateway.register(Notify(&count))?;
    let first = Worker::new(Limits {
        tool_calls: 0,
        ..Limits::default()
    })?;
    assert_eq!(
        first.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("tool_call_limit")
    );
    let pending = store
        .latest_model_turn(SESSION)?
        .ok_or("missing saved proposal")?;
    assert!(!pending.handled && pending.output_sequence.is_some());

    let worker = Worker::new(Limits::default())?;
    assert!(store.resume_worker(SESSION, 3)?);
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut Gateway::new(), &|| 3)?,
        Outcome::Suspended("pinned_tool_unavailable")
    );
    assert_eq!(store.latest_model_turn(SESSION)?, Some(pending));
    assert_eq!(count.get(), 0);
    assert!(store
        .events(SESSION, 0)?
        .iter()
        .all(|event| event.kind != EventKind::ToolRejected));
    assert!(store.resume_worker(SESSION, 4)?);
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 4)?,
        Outcome::Finished
    );
    assert_eq!(count.get(), 1);
    Ok(())
}

#[test]
fn projection_limit_preserves_waiting_deliveries_across_suspension() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    store.submit(&submission(), 1)?;
    enqueue(&mut store, "second", b"second event")?;
    enqueue(&mut store, "third", b"third event")?;
    let limits = Limits {
        context_records: 1,
        context_bytes_per_record: 5,
        model_calls: 1,
        ..Limits::default()
    };
    let mut provider = Scripted::new("fixture-model", [reply("first")]);
    let worker = Worker::new(limits)?;
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut Gateway::new(), &|| 2)?,
        Outcome::Suspended("model_call_limit")
    );
    assert_eq!(
        store
            .latest_model_turn(SESSION)?
            .ok_or("missing turn")?
            .source_through,
        2
    );
    let events = store.events(SESSION, 0)?;
    let final_kinds: Vec<_> = events
        .iter()
        .rev()
        .take(2)
        .map(|event| event.kind)
        .collect();
    assert_eq!(final_kinds, [EventKind::RunEnded, EventKind::RunSuspended]);

    drop(store);
    let mut reopened = Store::open(&path)?;
    assert!(reopened.resume_worker(SESSION, 3)?);
    let activations = reopened.activations(SESSION)?;
    assert_eq!(activations[1].reason, ActivationReason::WorkerResume);
    assert_eq!(activations[1].status, ActivationStatus::Pending);
    let mut seen = Vec::<Request>::new();
    let mut observer = Probe(|request: &Request| {
        seen.push(request.clone());
        Ok(reply("continued"))
    });
    let worker = Worker::new(Limits {
        model_calls: 2,
        ..limits
    })?;
    assert_eq!(
        worker.run_next(&mut reopened, &mut observer, &mut Gateway::new(), &|| 3)?,
        Outcome::Finished
    );
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].messages[0].text,
        "se\n[... 7 bytes omitted ...]\nent"
    );
    assert_eq!(
        seen[1].messages[0].text,
        "th\n[... 6 bytes omitted ...]\nent"
    );
    assert!(seen.iter().all(|turn| turn.messages[0].truncated));
    Ok(())
}

#[test]
fn token_overrun_keeps_the_response_for_audit_without_dispatching_it_on_resume() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let admitted = store.submit_with_tools(&submission(), &[NOTIFY], 1)?;
    let content = Content::Tools {
        calls: vec![Proposal {
            goal_id: admitted.goal_id,
            name: NOTIFY.name.to_owned(),
            arguments: json!({"fixture": "record-104"}),
        }],
    };
    let mut overrun = response(content, "excess");
    overrun.usage.output_tokens = 18;
    let mut provider = Scripted::new("fixture-model", [overrun]);
    let count = Cell::new(0);
    let mut gateway = Gateway::new();
    gateway.register(Notify(&count))?;

    let worker = Worker::new(Limits {
        tokens: 12,
        ..Limits::default()
    })?;
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("provider_token_overrun")
    );
    let turn = store.latest_model_turn(SESSION)?.ok_or("missing turn")?;
    let output = turn.output_sequence.ok_or("missing audit response")?;
    assert!(turn.handled && turn.followup);
    assert!(store.model_output_suppressed(SESSION, output)?);
    let saved: Response = serde_json::from_slice(&store.event_payload(SESSION, output)?)?;
    assert_eq!(saved.request_id, "excess");
    drop(store);

    let mut reopened = Store::open(&path)?;
    assert!(reopened.resume_worker(SESSION, 3)?);
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        assert!(request
            .messages
            .iter()
            .any(|message| message.text == "start"));
        assert!(request
            .messages
            .iter()
            .all(|message| message.sequence != output));
        Ok(reply("finished on the new allowance"))
    });
    assert_eq!(
        worker.run_next(&mut reopened, &mut provider, &mut gateway, &|| 3)?,
        Outcome::Finished
    );
    assert_eq!(calls, 1);
    assert_eq!(count.get(), 0);
    Ok(())
}

#[test]
fn ongoing_tool_work_keeps_the_prompt_and_later_steering() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let mut client = Store::open(&path)?;
    let admitted = store.submit_with_tools(&submission(), &[NOTIFY], 1)?;
    let proposal = Proposal {
        goal_id: admitted.goal_id,
        name: NOTIFY.name.to_owned(),
        arguments: json!({"fixture": "record-104"}),
    };
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        assert!(request.messages.iter().any(|item| item.text == "start"));
        if calls == 1 {
            assert!(enqueue(&mut client, "steer", b"Keep the original file name.").is_ok());
        } else {
            assert!(request
                .messages
                .iter()
                .any(|item| item.text == "Keep the original file name."));
        }
        if calls == 3 {
            return Ok(reply("finished"));
        }
        Ok(response(
            Content::Tools {
                calls: vec![proposal.clone(), proposal.clone()],
            },
            "tools",
        ))
    });
    let count = Cell::new(0);
    let mut gateway = Gateway::new();
    gateway.register(Notify(&count))?;
    let worker = Worker::new(Limits {
        context_records: 3,
        ..Limits::default()
    })?;
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(calls, 3);
    assert_eq!(count.get(), 4);
    let turn = store.latest_model_turn(SESSION)?.ok_or("missing turn")?;
    assert_eq!(
        turn.owner_source, None,
        "steering did not settle prior work"
    );
    Ok(())
}

#[test]
fn an_oversized_request_does_not_consume_a_model_call() -> TestResult {
    struct SizedProvider {
        window: u32,
        calls: usize,
    }
    impl Provider for SizedProvider {
        fn selection(&self) -> Selection {
            Selection {
                provider: "fixture".to_owned(),
                model: "fixture-model".to_owned(),
                reasoning_effort: None,
            }
        }

        fn estimate_input_tokens(&self, _request: &Request) -> Option<u32> {
            Some(475)
        }

        fn context_window(&self) -> Option<u32> {
            Some(self.window)
        }

        fn complete(
            &mut self,
            request: &Request,
            _timeout: Duration,
        ) -> Result<Response, model::Error> {
            self.calls += 1;
            assert_eq!(request.max_output_tokens, self.window - 475);
            assert!(request.messages.iter().any(|item| item.text == "start"));
            Ok(reply("finished"))
        }
    }
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let worker = Worker::new(Limits::default())?;
    let mut provider = SizedProvider {
        window: 500,
        calls: 0,
    };
    let mut tools = Gateway::new();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut tools, &|| 2)?,
        Outcome::Suspended("model_context_limit")
    );
    assert_eq!(provider.calls, 0);
    assert!(store.latest_model_turn(SESSION)?.is_none());

    assert!(store.resume_worker(SESSION, 3)?);
    provider.window = 1_000;
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut tools, &|| 3)?,
        Outcome::Finished
    );
    assert_eq!(provider.calls, 1);
    Ok(())
}

#[test]
fn tool_budget_resumes_at_the_first_unhandled_proposal() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    let admitted = store.submit_with_tools(&submission(), &[NOTIFY], 1)?;
    let proposal = Proposal {
        goal_id: admitted.goal_id,
        name: NOTIFY.name.to_owned(),
        arguments: json!({"fixture": "record-104"}),
    };
    let proposals = response(
        Content::Tools {
            calls: vec![proposal.clone(), proposal],
        },
        "two",
    );
    let mut provider = Scripted::new("fixture-model", [proposals, reply("finished")]);
    let count = Cell::new(0);
    let mut gateway = Gateway::new();
    gateway.register(Notify(&count))?;
    let worker = Worker::new(Limits {
        tool_calls: 1,
        ..Limits::default()
    })?;

    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("tool_call_limit")
    );
    assert_eq!(count.get(), 1);
    assert!(store.resume_worker(SESSION, 3)?);
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 3)?,
        Outcome::Finished
    );
    assert_eq!(count.get(), 2);
    Ok(())
}

/// Runs one continuous session whose model answers each call with `answers`.
fn run_with_answers(
    answers: &mut dyn FnMut(usize, &Request) -> Response,
) -> Result<(Outcome, Vec<Request>), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let mut seen = Vec::new();
    let mut model = Probe(|request: &Request| {
        seen.push(request.clone());
        Ok(answers(seen.len(), request))
    });
    let outcome = Worker::new(Limits::default())?
        .with_continuous_context()
        .run_next(&mut store, &mut model, &mut Gateway::new(), &|| 2)?;
    Ok((outcome, seen))
}

#[test]
fn a_standalone_plan_continues_with_its_saved_next_step() -> TestResult {
    let (outcome, seen) = run_with_answers(&mut |call, _| {
        if call == 1 {
            standalone_plan()
        } else {
            reply("Finished.")
        }
    })?;
    assert_eq!(outcome, Outcome::Finished);
    assert_eq!(seen.len(), 2);
    let state = seen[1]
        .messages
        .iter()
        .rev()
        .find(|m| m.kind == "work_state")
        .ok_or("missing work state")?;
    let state: Value = serde_json::from_str(&state.text)?;
    assert_eq!(
        state["progress"]["next_step"],
        "Inspect the command service"
    );
    Ok(())
}

fn standalone_plan() -> Response {
    response(
        Content::Work {
            progress: model::WorkProgress {
                updates: Vec::new(),
                focus: None,
                goal_change: None,
                goal_source: None,
                objective: "Implement operator commands".into(),
                intent: None,
                findings: Vec::new(),
                next_step: "Inspect the command service".into(),
            },
            calls: Vec::new(),
        },
        "plan",
    )
}

#[test]
fn implementation_plan_recap_gets_one_chance_to_start_work() -> TestResult {
    use model::task_profile::TaskProfile;

    for (mode, profile, repair) in [
        ("work", TaskProfile::Feature, true),
        ("plan", TaskProfile::Feature, false),
        ("read_only", TaskProfile::BugFix, false),
        ("work", TaskProfile::Research, false),
    ] {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path().join("harness.db"))?;
        let admitted = store.submit_with_tools(&submission(), &[NOTIFY], 1)?;
        let count = Cell::new(0);
        let mut gateway = Gateway::new();
        gateway.set_host_status(json!({"workspace_mode": mode}));
        gateway.register(Notify(&count))?;
        let mut calls = 0;
        let mut model = Probe(|request: &Request| {
            calls += 1;
            Ok(match calls {
                1 => {
                    let mut plan = standalone_plan();
                    if let Content::Work { progress, .. } = &mut plan.content {
                        progress.intent = Some(model::WorkIntent {
                            milestones: vec![],
                            profile,
                            steps: vec!["Inspect the command service".into(), "Build it".into()],
                            acceptance: vec!["Command result is recorded".into()],
                            constraints: vec![],
                            review: None,
                        });
                    }
                    plan
                }
                2 => reply("I will start building. The plan is recorded."),
                3 => {
                    assert!(request.messages.iter().any(|message| {
                        message.kind == "work_review_required"
                            && message.text.contains("plan_without_action")
                    }));
                    response(
                        Content::Tools {
                            calls: vec![Proposal {
                                goal_id: admitted.goal_id,
                                name: NOTIFY.name.into(),
                                arguments: json!({"fixture":"record-104"}),
                            }],
                        },
                        "action",
                    )
                }
                _ => reply("Command result is recorded."),
            })
        });
        let outcome = Worker::new(Limits::default())?
            .with_continuous_context()
            .run_next(&mut store, &mut model, &mut gateway, &|| 2)?;
        assert_eq!(outcome, Outcome::Finished);
        assert_eq!(count.get(), usize::from(repair));
        assert_eq!(calls, if repair { 4 } else { 2 });
    }
    Ok(())
}

#[test]
fn commentary_waits_for_the_answer_and_cannot_loop() -> TestResult {
    for repeat in [false, true] {
        let (outcome, seen) = run_with_answers(&mut |call, _| {
            assert!(call <= 2);
            if call == 2 && !repeat {
                return reply("Done.");
            }
            let mut update = response(Content::Commentary, "progress");
            update.update.commentary = "Checking the input.".into();
            update
        })?;
        let expected = if repeat {
            Outcome::Suspended("repeated_commentary_without_action")
        } else {
            Outcome::Finished
        };
        assert_eq!(outcome, expected);
        assert_eq!(seen.len(), 2);
    }
    Ok(())
}

#[test]
fn consecutive_standalone_plans_stop_without_an_inference_loop() -> TestResult {
    let (outcome, seen) = run_with_answers(&mut |call, _| {
        assert!(call <= 2);
        standalone_plan()
    })?;
    assert_eq!(outcome, Outcome::Suspended("repeated_plan_without_action"));
    assert_eq!(seen.len(), 2);
    Ok(())
}

#[test]
fn resuming_an_old_empty_tool_stop_recovers_only_a_standalone_plan() -> TestResult {
    let dir = tempfile::tempdir()?;
    for (name, previous, should_continue) in [
        ("plan", standalone_plan(), true),
        (
            "empty-tools",
            response(Content::TurnTools { calls: vec![] }, "empty"),
            false,
        ),
    ] {
        let path = dir.path().join(name);
        let mut store = Store::open(&path)?;
        store.open_session(SESSION, "owner")?;
        enqueue(&mut store, "go", b"go ahead then")?;
        let lease = store.claim_next(2, 1000)?.ok_or("missing run")?;
        store.import_inbox(&lease, 2)?;
        let (source, _) = store
            .latest_user_message(SESSION)?
            .ok_or("missing request")?;
        let input = store.begin_model_turn(&lease, source, b"{}", 2)?;
        store.record_model_response(&lease, input, &serde_json::to_vec(&previous)?, false, 2)?;
        store.finish_model_turn(&lease, input, false, 2)?;
        store.suspend_worker(&lease, "empty_tool_response", 2)?;
        drop(store);

        let mut store = Store::open(&path)?;
        store.resume_worker(SESSION, 3)?;
        assert_eq!(
            store.settled_model_source(SESSION)? < source,
            should_continue
        );
        let mut continued = false;
        let mut model = Probe(|_: &Request| {
            continued = true;
            Ok(reply("Finished."))
        });
        let worker = Worker::new(Limits::default())?.with_continuous_context();
        assert_eq!(
            worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| 3)?,
            Outcome::Finished
        );
        assert_eq!(continued, should_continue);
    }
    Ok(())
}

#[test]
fn a_reply_cut_off_at_its_output_limit_is_retried_once_with_more_room() -> TestResult {
    let (outcome, seen) = run_with_answers(&mut |call, _| {
        if call == 1 {
            response(Content::Limit, "cut-off")
        } else {
            reply("Finished in a smaller step.")
        }
    })?;
    assert_eq!(outcome, Outcome::Finished);
    assert_eq!(seen.len(), 2);
    assert!(seen[1].max_output_tokens > seen[0].max_output_tokens);
    assert!(seen[1]
        .messages
        .iter()
        .any(|message| message.kind == "output_limit_retry"));
    assert!(!seen[0]
        .messages
        .iter()
        .any(|message| message.kind == "output_limit_retry"));
    Ok(())
}

#[test]
fn a_retry_that_reaches_the_output_limit_again_suspends() -> TestResult {
    let (outcome, seen) =
        run_with_answers(&mut |call, _| response(Content::Limit, &format!("cut-off-{call}")))?;
    assert_eq!(outcome, Outcome::Suspended("provider_output_limit"));
    assert_eq!(seen.len(), 2);
    Ok(())
}

#[test]
fn recovered_pending_qualification_without_baseline_cannot_recapture_live_work() -> TestResult {
    use harness_runtime::worker::Finalizer;
    use harness_store::TaskQualification;

    struct LostBaseline;
    impl Finalizer for LostBaseline {
        fn task_rules_available(&self) -> bool {
            true
        }
        fn unverified_after_rejections(&self) -> Option<i64> {
            Some(2)
        }

        fn finish(
            &mut self,
            _store: &mut Store,
            _lease: &harness_store::Lease,
            _clock: &dyn Fn() -> i64,
            _deadline_ms: i64,
        ) -> Result<bool, harness_runtime::worker::Error> {
            Ok(true)
        }
    }

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pending.sqlite3");
    let mut store = Store::open(&path)?;
    store.open_session(SESSION, "owner")?;
    enqueue(&mut store, "request", b"implement greeting")?;
    let lease = store.claim_next(2, 9)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 3)?;
    let (source, _) = store
        .latest_user_message(SESSION)?
        .ok_or("missing source")?;
    let input = store.begin_model_turn(&lease, source, b"{}", 4)?;
    let draft = response(
        Content::TaskRequest {
            source_sequence: source,
            rules: json!([]),
            coverage: vec![],
        },
        "proposal",
    );
    let proposal_sequence =
        store.record_model_response(&lease, input, &serde_json::to_vec(&draft)?, false, 5)?;
    store.start_task_qualification(
        &lease,
        input,
        &TaskQualification {
            source_sequence: source,
            proposal_sequence,
            baseline_revision: "original".into(),
            host_owned: false,
        },
        6,
    )?;
    drop(store);

    let mut store = Store::open(&path)?;
    let mut finalizer = LostBaseline;
    let mut model = Probe(|request: &Request| {
        let state: Value = serde_json::from_str(
            &request
                .messages
                .iter()
                .find(|m| m.kind == "work_state")
                .ok_or(model::Error::new("missing_work_state"))?
                .text,
        )
        .map_err(|_| model::Error::new("invalid_work_state"))?;
        assert!(state["task_qualification"].is_null());
        assert_eq!(state["task_admission"]["code"], "task_baseline_lost");
        assert_eq!(state["task_admission"]["retrying"], false);
        assert_eq!(state["task_admission"]["unverified"], true);
        assert_eq!(state["task_rules_available"], false);
        Ok(reply(
            "The original baseline was lost; the result is unverified.",
        ))
    });
    let outcome = Worker::new(Limits::default())?
        .with_continuous_context()
        .run_next_with(
            &mut store,
            &mut model,
            &mut Gateway::new(),
            &|| 12,
            Some(&mut finalizer),
        )?;
    assert_eq!(outcome, Outcome::Finished);
    assert!(store.session_goals(SESSION)?.is_empty());
    assert!(store.pending_task_qualification(SESSION, source)?.is_none());
    assert!(store.task_admission_decision(SESSION, source)?.is_some());
    Ok(())
}

/// A tool that returns a 20 KiB result with a recognizable start and end.
struct Bulky;

impl Tool for Bulky {
    fn capability(&self) -> Capability<'static> {
        NOTIFY
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn execute(&mut self, _: &Context<'_>, _: &Value) -> harness_runtime::gateway::Outcome {
        let output = format!("BEGIN-{}-FINISH", "x".repeat(20 * 1024));
        harness_runtime::gateway::Outcome::Succeeded(json!({ "output": output }))
    }
}

/// A tool result as the model received it.
struct SeenResult {
    text: String,
    truncated: bool,
}

/// Runs `Bulky` with the given per-record context limit and returns the
/// result the next model request carried.
fn bulky_result_seen_with(bytes_per_record: u32) -> Result<SeenResult, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    let admitted = store.submit_with_tools(&submission(), &[NOTIFY], 1)?;
    store.activate(SESSION, 1)?;
    let mut observed = Vec::<Request>::new();
    let mut provider = Probe(|request: &Request| {
        observed.push(request.clone());
        if observed.len() == 1 {
            let call = Proposal {
                goal_id: admitted.goal_id,
                name: NOTIFY.name.to_owned(),
                arguments: json!({}),
            };
            Ok(response(Content::Tools { calls: vec![call] }, "tools"))
        } else {
            Ok(reply("done"))
        }
    });
    let mut gateway = Gateway::new();
    gateway.register(Bulky)?;
    let worker = Worker::new(Limits {
        context_bytes_per_record: bytes_per_record,
        ..Limits::default()
    })?;
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    let message = observed[1]
        .messages
        .iter()
        .find(|message| message.kind == "tool_result")
        .ok_or("the tool result did not reach the model")?;
    Ok(SeenResult {
        text: message.text.clone(),
        truncated: message.truncated,
    })
}

#[test]
fn a_clipped_tool_result_keeps_its_start_and_end_around_an_omission_marker() -> TestResult {
    let seen = bulky_result_seen_with(8 * 1024)?;
    assert!(seen.truncated);
    assert!(seen.text.contains("BEGIN-"), "start was lost");
    assert!(seen.text.ends_with("-FINISH\"}"), "end was lost");
    assert!(seen
        .text
        .contains("bytes omitted; session.tool_result can retrieve the full result"));
    Ok(())
}

#[test]
fn a_20_kib_tool_result_reaches_the_model_whole_at_the_interactive_record_size() -> TestResult {
    let seen = bulky_result_seen_with(32 * 1024)?;
    assert!(!seen.truncated);
    assert!(seen.text.contains("BEGIN-") && seen.text.ends_with("-FINISH\"}"));
    assert!(!seen.text.contains("bytes omitted"));
    Ok(())
}

#[test]
fn a_model_with_published_limits_gets_a_large_reply_cap_and_a_larger_retry() -> TestResult {
    struct LargeModel<'a>(&'a mut Vec<u32>);
    impl Provider for LargeModel<'_> {
        fn selection(&self) -> Selection {
            Selection {
                provider: "scripted".to_owned(),
                model: "large-model".to_owned(),
                reasoning_effort: None,
            }
        }
        fn context_window(&self) -> Option<u32> {
            Some(1_050_000)
        }
        fn max_output_tokens(&self) -> Option<u32> {
            Some(128_000)
        }
        fn complete(&mut self, request: &Request, _: Duration) -> Result<Response, model::Error> {
            self.0.push(request.max_output_tokens);
            Ok(if self.0.len() == 1 {
                response(Content::Limit, "cut-off")
            } else {
                reply("finished")
            })
        }
    }
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    store.submit(&submission(), 1)?;
    let mut caps = Vec::new();
    let outcome = Worker::new(Limits::default())?
        .with_continuous_context()
        .run_next(
            &mut store,
            &mut LargeModel(&mut caps),
            &mut Gateway::new(),
            &|| 2,
        )?;
    assert_eq!(outcome, Outcome::Finished);
    assert_eq!(caps, [32_000, 128_000]);
    Ok(())
}

#[test]
fn cancelled_advice_does_not_spend_a_model_call() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("harness.db"))?;
    let parent = store.submit(&submission(), 1)?;
    let brief = Submission {
        session: "isolated",
        idempotency_key: "child",
        kind: GoalKind::new(harness_store::ADVISORY_KIND),
        contract: harness_store::ADVISORY_CONTRACT,
        ..submission()
    };
    let child = store.submit_child(parent.goal_id, &brief, &[], 2)?;
    store.activate(brief.session, 2)?;
    let link = store.child_parent(child.goal_id)?.ok_or("missing link")?;
    store.cancel_child(&link, "owner", child.goal_id, 3)?;
    let mut calls = 0;
    let mut model = Probe(|_: &Request| {
        calls += 1;
        Ok(reply("Cancelled work"))
    });
    let worker = Worker::new(Limits::default())?
        .with_continuous_context()
        .with_claim_scope(ClaimScope::Advisory);
    worker.run_next(&mut store, &mut model, &mut Gateway::new(), &|| 4)?;
    assert_eq!(
        store.goal(child.goal_id)?.ok_or("child")?.status,
        GoalStatus::Cancelled
    );
    assert_eq!(calls, 0);
    Ok(())
}

#[test]
fn retry_projects_an_intervening_message_before_the_first_call() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.sqlite");
    let mut store = Store::open(&path)?;
    store.open_session(SESSION, "owner")?;
    let message = |id, payload| Message {
        session: SESSION,
        actor: "owner",
        id,
        payload,
    };
    store.enqueue_owned(&message("first", b"Inspect the build"), 1)?;
    store.activate(SESSION, 1)?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut disconnected = Probe(|_: &Request| Err(model::Error::new("disconnected")));
    assert_eq!(
        worker.run_next(&mut store, &mut disconnected, &mut Gateway::new(), &|| 2)?,
        Outcome::Suspended("disconnected")
    );
    let old = store
        .latest_model_turn(SESSION)?
        .ok_or("no turn")?
        .input_sequence;
    let original = store.event_payload(SESSION, old)?;
    drop(store);
    let mut store = Store::open(&path)?;
    store.enqueue_owned(&message("second", b"Use the checked out version"), 3)?;
    store.resume_worker(SESSION, 3)?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        let messages: Vec<_> = request
            .messages
            .iter()
            .filter(|m| m.kind == "message")
            .map(|m| m.text.as_str())
            .collect();
        assert_eq!(
            messages,
            ["Inspect the build", "Use the checked out version"]
        );
        Ok(reply("received"))
    });
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut Gateway::new(), &|| 4)?,
        Outcome::Finished
    );
    assert_eq!(calls, 1);
    assert_eq!(store.event_payload(SESSION, old)?, original);
    assert!(store
        .events(SESSION, old)?
        .iter()
        .any(|e| e.kind == EventKind::ModelReplaced));
    Ok(())
}
