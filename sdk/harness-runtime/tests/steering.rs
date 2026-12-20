//! Accepted steering must survive ordinary history bounds.

use harness_runtime::{
    gateway::Gateway,
    model::{self, Content, Provider, Request, Response, Selection, Usage},
    worker::{Limits, Outcome, Worker},
};
use harness_store::{ClaimScope, EventKind, GoalKind, Lease, Message, Store, Submission};
use std::time::Duration;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const PARENT: &str = "parent";
const EXPLORER: &str = "explorer";
const FIRST: &str = "Inspect the café scheduler before answering.";
const SECOND: &str = "Prioritize the résumé of failed jobs.";

#[test]
fn bounded_requests_preserve_steering_beyond_history_limits() -> TestResult {
    check_steering_projection(false)
}

#[test]
fn continuous_requests_preserve_steering_beyond_history_limits() -> TestResult {
    check_steering_projection(true)
}

#[test]
fn bounded_requests_stop_when_required_steering_cannot_fit() -> TestResult {
    check_steering_does_not_fit(false)
}

#[test]
fn continuous_requests_stop_when_required_steering_cannot_fit() -> TestResult {
    check_steering_does_not_fit(true)
}

struct ExplorerRun {
    outcome: Outcome,
    instructions: Vec<i64>,
    observed: Vec<Request>,
    saved: Vec<Request>,
}

fn run_explorer(continuous: bool, steering_exceeds_window: bool) -> TestResult<ExplorerRun> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("harness.db");
    let mut store = Store::open(&path)?;
    let (parent, source, goal) = start_explorer(&mut store)?;
    let mut observer = SteeringProvider {
        store: Store::open(&path)?,
        parent,
        source,
        goal,
        requests: Vec::new(),
        steering_exceeds_window,
    };
    let worker = Worker::new(Limits {
        context_records: 1,
        context_bytes_per_record: 7,
        ..Limits::default()
    })?
    .with_claim_scope(ClaimScope::Explorer);
    let worker = if continuous {
        worker.with_continuous_context()
    } else {
        worker
    };
    let outcome = worker.run_next(&mut store, &mut observer, &mut Gateway::new(), &|| 10)?;

    let events = store.events(EXPLORER, 0)?;
    let instructions: Vec<_> = events
        .iter()
        .filter(|event| event.kind == EventKind::Message)
        .map(|event| event.sequence)
        .collect();
    let mut saved = Vec::new();
    for event in events
        .iter()
        .filter(|event| event.kind == EventKind::ModelInput)
    {
        let payload = store.event_payload(EXPLORER, event.sequence)?;
        saved.push(serde_json::from_slice::<Request>(&payload)?);
    }
    Ok(ExplorerRun {
        outcome,
        instructions,
        observed: observer.requests,
        saved,
    })
}

fn check_steering_projection(continuous: bool) -> TestResult {
    let ExplorerRun {
        outcome,
        instructions,
        observed,
        saved,
    } = run_explorer(continuous, false)?;
    assert_eq!(outcome, Outcome::Finished);
    assert_eq!(instructions.len(), 2);
    for requests in [&observed, &saved] {
        // The brief consumes the first delivery slot. The next request sees
        // the first steer, and the final one must retain it past that cursor.
        assert_eq!(requests.len(), 3);
        assert_instructions(&requests[0], &instructions, &[]);
        assert_instructions(&requests[1], &instructions, &[FIRST]);
        assert_instructions(&requests[2], &instructions, &[FIRST, SECOND]);
    }
    Ok(())
}

fn check_steering_does_not_fit(continuous: bool) -> TestResult {
    let ExplorerRun {
        outcome,
        instructions,
        observed,
        saved,
    } = run_explorer(continuous, true)?;
    assert_eq!(outcome, Outcome::Suspended("model_context_limit"));
    assert_eq!(instructions.len(), 1);
    for requests in [&observed, &saved] {
        assert_eq!(requests.len(), 1, "only the brief should be sent or saved");
        assert_instructions(&requests[0], &instructions, &[]);
    }
    Ok(())
}

fn assert_instructions(request: &Request, sequences: &[i64], text: &[&str]) {
    let projected: Vec<_> = request
        .messages
        .iter()
        .filter(|message| message.kind == "message" && sequences.contains(&message.sequence))
        .map(|message| (message.sequence, message.text.as_str(), message.truncated))
        .collect();
    let expected: Vec<_> = sequences
        .iter()
        .zip(text)
        .map(|(&sequence, &text)| (sequence, text, false))
        .collect();
    assert_eq!(projected, expected);
}

fn start_explorer(store: &mut Store) -> TestResult<(Lease, i64, i64)> {
    store.open_session(PARENT, "owner")?;
    store.enqueue_owned(
        &Message {
            session: PARENT,
            actor: "owner",
            id: "initial",
            payload: b"Investigate the scheduler",
        },
        1,
    )?;
    store.activate(PARENT, 1)?;
    let parent = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("missing parent lease")?;
    store.import_inbox(&parent, 2)?;
    let (source, _) = store.latest_user_message(PARENT)?.ok_or("missing brief")?;
    let input = store.begin_model_turn_for_owner_source(&parent, source, Some(source), b"{}", 3)?;
    let explorer = store.submit_turn_explorer_with_tools(
        &parent,
        input,
        &Submission {
            actor: "owner",
            session: EXPLORER,
            source: "subagent.spawn",
            idempotency_key: "explore-once",
            kind: GoalKind::new(harness_store::EXPLORER_KIND),
            contract: harness_store::EXPLORER_CONTRACT,
            payload: b"Explore the project",
        },
        &[],
        4,
    )?;
    assert!(store.steer_turn_child(&parent, input, "owner", explorer.goal_id, FIRST, 5)?);
    store.record_model_response(&parent, input, b"{}", false, 6)?;
    store.finish_model_turn(&parent, input, false, 7)?;
    Ok((parent, source, explorer.goal_id))
}

struct SteeringProvider {
    store: Store,
    parent: Lease,
    source: i64,
    goal: i64,
    requests: Vec<Request>,
    steering_exceeds_window: bool,
}

impl SteeringProvider {
    fn send_follow_up(&mut self) -> TestResult {
        let input = self.store.begin_model_turn_for_owner_source(
            &self.parent,
            self.source,
            Some(self.source),
            b"{}",
            10,
        )?;
        assert!(self.store.steer_turn_child(
            &self.parent,
            input,
            "owner",
            self.goal,
            SECOND,
            10
        )?);
        Ok(())
    }
}

impl Provider for SteeringProvider {
    fn context_window(&self) -> Option<u32> {
        self.steering_exceeds_window.then_some(4096)
    }

    fn estimate_input_tokens(&self, request: &Request) -> Option<u32> {
        self.steering_exceeds_window.then(|| {
            if request.messages.iter().any(|message| message.text == FIRST) {
                8192
            } else {
                16
            }
        })
    }

    fn selection(&self) -> Selection {
        Selection {
            provider: "scripted".to_owned(),
            model: "steering-fixture".to_owned(),
            reasoning_effort: None,
        }
    }

    fn complete(&mut self, request: &Request, _: Duration) -> Result<Response, model::Error> {
        if self.requests.is_empty() && !self.steering_exceeds_window {
            self.send_follow_up().map_err(|error| model::Error {
                detail: Some(error.to_string()),
                ..model::Error::new("steering_fixture_enqueue_failed")
            })?;
        }
        self.requests.push(request.clone());
        Ok(Response {
            schema: model::SCHEMA,
            content: Content::Reply {
                text: "Scheduler observation".to_owned(),
            },
            request_id: format!("steering-{}", self.requests.len()),
            model: self.selection().model,
            usage: Usage::default(),
            prompt_revision: None,
            cache_trace: None,
            update: model::ModelUpdate::default(),
            native_output: None,
        })
    }
}
