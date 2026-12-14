//! Concurrent-read tool calls run together but keep the durable protocol's order.

use harness_runtime::{
    gateway::{
        Capability, ConcurrentRead, Gateway, Outcome as ToolOutcome, ReadContext, TurnContext,
        TurnTool,
    },
    model::{self, Content, Provider, Request, Response, Selection, TurnProposal, Usage},
    worker::{Limits, Outcome, Worker, LEASE_LOST, SHUTDOWN_REQUESTED},
};
use harness_store::{ActionState, EventKind, Message, Store};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const SESSION: &str = "parallel-fixture";
const SLEEP: Duration = Duration::from_millis(300);
/// Event sequence of the saved model response that carries the batch.
const OUTPUT_SEQUENCE: i64 = 4;

fn pin(name: &'static str) -> Capability<'static> {
    Capability { name, version: "1" }
}

/// What a fixture tool observed in the durable log when it started executing.
#[derive(Default)]
struct Seen {
    intents: AtomicUsize,
    results: AtomicUsize,
}

impl Seen {
    fn observe(&self, database: &Path) {
        let events = Store::open(database)
            .and_then(|store| store.events(SESSION, 0))
            .unwrap_or_default();
        let count = |kind| events.iter().filter(|event| event.kind == kind).count();
        self.intents
            .store(count(EventKind::ToolIntent), Ordering::SeqCst);
        self.results
            .store(count(EventKind::ToolResult), Ordering::SeqCst);
    }
}

/// A read that sleeps, then reports what the log held when it started.
struct SlowRead {
    name: &'static str,
    database: PathBuf,
    seen: Arc<Seen>,
    sleep: Duration,
}

impl ConcurrentRead for SlowRead {
    fn execute_read(&self, _: &ReadContext<'_>, _: &Value) -> ToolOutcome {
        self.seen.observe(&self.database);
        thread::sleep(self.sleep);
        ToolOutcome::Succeeded(json!({"read": self.name}))
    }
}

impl TurnTool for SlowRead {
    fn capability(&self) -> Capability<'_> {
        pin(self.name)
    }
    fn description(&self) -> &'static str {
        "A slow read"
    }
    fn argument_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn concurrent_read(&self) -> Option<&dyn ConcurrentRead> {
        Some(self)
    }
    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> ToolOutcome {
        context.run_read(self, arguments)
    }
    fn reconcile(&mut self, _: &TurnContext<'_>) -> Option<ToolOutcome> {
        Some(ToolOutcome::Failed("fixture_read_interrupted"))
    }
}

/// A read that never declares itself concurrent, so it keeps the sequential path.
struct SequentialRead {
    name: &'static str,
    sleep: Duration,
}

impl TurnTool for SequentialRead {
    fn capability(&self) -> Capability<'_> {
        pin(self.name)
    }
    fn description(&self) -> &'static str {
        "A slow sequential call"
    }
    fn argument_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn execute(&mut self, _: &TurnContext<'_>, _: &Value) -> ToolOutcome {
        thread::sleep(self.sleep);
        ToolOutcome::Succeeded(json!({"ran": self.name}))
    }
}

/// A mutating call. It records the log it saw and can raise the worker's stop flag.
struct Mutation {
    database: PathBuf,
    seen: Arc<Seen>,
    stop: Option<Arc<AtomicBool>>,
}

impl TurnTool for Mutation {
    fn capability(&self) -> Capability<'_> {
        pin("fixture.mutate")
    }
    fn description(&self) -> &'static str {
        "A mutating call"
    }
    fn argument_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn execute(&mut self, _: &TurnContext<'_>, _: &Value) -> ToolOutcome {
        self.seen.observe(&self.database);
        if let Some(stop) = &self.stop {
            stop.store(true, Ordering::SeqCst);
        }
        ToolOutcome::Succeeded(json!({"mutated": true}))
    }
}

/// A read that waits for the session's pause request, which only the worker thread can see.
struct WaitsForPause;

impl ConcurrentRead for WaitsForPause {
    fn execute_read(&self, context: &ReadContext<'_>, _: &Value) -> ToolOutcome {
        let started = Instant::now();
        while !context.pause_requested() && started.elapsed() < Duration::from_secs(10) {
            thread::sleep(Duration::from_millis(5));
        }
        if context.pause_requested() {
            ToolOutcome::Failed("fixture_paused")
        } else {
            ToolOutcome::Succeeded(json!({"paused": false}))
        }
    }
}

impl TurnTool for WaitsForPause {
    fn capability(&self) -> Capability<'_> {
        pin("fixture.wait")
    }
    fn description(&self) -> &'static str {
        "Waits for a pause"
    }
    fn argument_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn concurrent_read(&self) -> Option<&dyn ConcurrentRead> {
        Some(self)
    }
    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> ToolOutcome {
        context.run_read(self, arguments)
    }
}

struct Scripted<F>(F);

impl<F: FnMut(&Request) -> Response> Provider for Scripted<F> {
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

fn calls(names: &[&str]) -> Content {
    Content::TurnTools {
        calls: names
            .iter()
            .map(|name| TurnProposal {
                name: (*name).to_owned(),
                arguments: json!({}),
            })
            .collect(),
    }
}

/// Answers the first request with `batch` and every later request with a reply.
fn batch_then_reply(batch: Content) -> impl FnMut(&Request) -> Response {
    let mut batch = Some(batch);
    move |_| {
        response(batch.take().unwrap_or(Content::Reply {
            text: "done".into(),
        }))
    }
}

fn session(path: &Path, pins: &[Capability<'_>]) -> Result<Store, Box<dyn std::error::Error>> {
    let mut store = Store::open(path)?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", pins)?;
    store.enqueue_owned(
        &Message {
            session: SESSION,
            actor: "owner",
            id: "first",
            payload: b"Read three things",
        },
        1,
    )?;
    store.activate(SESSION, 1)?;
    Ok(store)
}

fn slow_reads(database: &Path, seen: &Arc<Seen>, sleep: Duration) -> Vec<SlowRead> {
    ["fixture.read_a", "fixture.read_b", "fixture.read_c"]
        .into_iter()
        .map(|name| SlowRead {
            name,
            database: database.to_owned(),
            seen: Arc::clone(seen),
            sleep,
        })
        .collect()
}

fn register(gateway: &mut Gateway<'_>, tools: Vec<impl TurnTool + 'static>) -> TestResult {
    for tool in tools {
        gateway.register_turn_tool(tool)?;
    }
    Ok(())
}

/// Kinds and action IDs of the tool events, in log order.
fn tool_log(store: &Store) -> Result<Vec<(EventKind, String)>, Box<dyn std::error::Error>> {
    Ok(store
        .events(SESSION, 0)?
        .into_iter()
        .filter(|event| matches!(event.kind, EventKind::ToolIntent | EventKind::ToolResult))
        .map(|event| (event.kind, event.action_id.unwrap_or_default()))
        .collect())
}

fn action_id(index: usize) -> String {
    format!("model:{SESSION}:{OUTPUT_SEQUENCE}:{index}")
}

#[test]
fn three_slow_reads_in_one_response_overlap_instead_of_adding_up() -> TestResult {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("session.sqlite");
    let names = ["fixture.read_a", "fixture.read_b", "fixture.read_c"];
    let pins: Vec<_> = names.into_iter().map(pin).collect();
    let mut store = session(&database, &pins)?;
    let seen = Arc::new(Seen::default());
    let mut gateway = Gateway::new();
    register(&mut gateway, slow_reads(&database, &seen, SLEEP))?;
    let mut provider = Scripted(batch_then_reply(calls(&names)));

    let started = Instant::now();
    let outcome = Worker::new(Limits::default())?
        .with_continuous_context()
        .run_next(&mut store, &mut provider, &mut gateway, &|| 2)?;
    let elapsed = started.elapsed();

    assert_eq!(outcome, Outcome::Finished);
    assert!(
        elapsed < Duration::from_millis(750),
        "three 300 ms reads took {elapsed:?}; they ran one after another"
    );
    let log = tool_log(&store)?;
    assert_eq!(log.len(), 6);
    Ok(())
}

#[test]
fn a_tool_without_the_capability_still_runs_one_call_at_a_time() -> TestResult {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("session.sqlite");
    let names = ["fixture.read_a", "fixture.read_b", "fixture.read_c"];
    let pins: Vec<_> = names.into_iter().map(pin).collect();
    let mut store = session(&database, &pins)?;
    let mut gateway = Gateway::new();
    register(
        &mut gateway,
        names
            .into_iter()
            .map(|name| SequentialRead { name, sleep: SLEEP })
            .collect(),
    )?;
    let mut provider = Scripted(batch_then_reply(calls(&names)));

    let started = Instant::now();
    let outcome = Worker::new(Limits::default())?
        .with_continuous_context()
        .run_next(&mut store, &mut provider, &mut gateway, &|| 2)?;

    assert_eq!(outcome, Outcome::Finished);
    assert!(started.elapsed() >= SLEEP * 3);
    Ok(())
}

#[test]
fn every_intent_is_committed_before_any_read_executes() -> TestResult {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("session.sqlite");
    let names = ["fixture.read_a", "fixture.read_b", "fixture.read_c"];
    let pins: Vec<_> = names.into_iter().map(pin).collect();
    let mut store = session(&database, &pins)?;
    let seen: Vec<_> = names.iter().map(|_| Arc::new(Seen::default())).collect();
    let mut gateway = Gateway::new();
    register(
        &mut gateway,
        names
            .into_iter()
            .zip(&seen)
            .map(|(name, seen)| SlowRead {
                name,
                database: database.clone(),
                seen: Arc::clone(seen),
                sleep: Duration::from_millis(20),
            })
            .collect(),
    )?;
    let mut provider = Scripted(batch_then_reply(calls(&names)));

    let outcome = Worker::new(Limits::default())?
        .with_continuous_context()
        .run_next(&mut store, &mut provider, &mut gateway, &|| 2)?;

    assert_eq!(outcome, Outcome::Finished);
    for seen in &seen {
        assert_eq!(seen.intents.load(Ordering::SeqCst), 3);
        assert_eq!(seen.results.load(Ordering::SeqCst), 0);
    }
    let kinds: Vec<_> = tool_log(&store)?
        .into_iter()
        .map(|(kind, _)| kind)
        .collect();
    assert_eq!(
        kinds,
        [
            EventKind::ToolIntent,
            EventKind::ToolIntent,
            EventKind::ToolIntent,
            EventKind::ToolResult,
            EventKind::ToolResult,
            EventKind::ToolResult,
        ]
    );
    Ok(())
}

#[test]
fn a_mutating_call_between_reads_is_a_barrier_and_records_stay_in_order() -> TestResult {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("session.sqlite");
    let names = ["fixture.read_a", "fixture.mutate", "fixture.read_b"];
    let pins: Vec<_> = names.into_iter().map(pin).collect();
    let mut store = session(&database, &pins)?;
    let read_seen = [Arc::new(Seen::default()), Arc::new(Seen::default())];
    let mutation_seen = Arc::new(Seen::default());
    let mut gateway = Gateway::new();
    for (name, seen) in ["fixture.read_a", "fixture.read_b"]
        .into_iter()
        .zip(&read_seen)
    {
        gateway.register_turn_tool(SlowRead {
            name,
            database: database.clone(),
            seen: Arc::clone(seen),
            sleep: Duration::from_millis(20),
        })?;
    }
    gateway.register_turn_tool(Mutation {
        database: database.clone(),
        seen: Arc::clone(&mutation_seen),
        stop: None,
    })?;
    let mut provider = Scripted(batch_then_reply(calls(&names)));

    let outcome = Worker::new(Limits::default())?
        .with_continuous_context()
        .run_next(&mut store, &mut provider, &mut gateway, &|| 2)?;

    assert_eq!(outcome, Outcome::Finished);
    let log = tool_log(&store)?;
    let expected: Vec<_> = (0..3)
        .flat_map(|index| {
            [
                (EventKind::ToolIntent, action_id(index)),
                (EventKind::ToolResult, action_id(index)),
            ]
        })
        .collect();
    assert_eq!(log, expected);
    // The first read finished before the mutation began, and the mutation before the second read.
    assert_eq!(read_seen[0].results.load(Ordering::SeqCst), 0);
    assert_eq!(mutation_seen.results.load(Ordering::SeqCst), 1);
    assert_eq!(read_seen[1].results.load(Ordering::SeqCst), 2);
    Ok(())
}

#[test]
fn a_stop_request_before_a_later_call_leaves_it_unstarted() -> TestResult {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("session.sqlite");
    let names = ["fixture.read_a", "fixture.mutate", "fixture.read_b"];
    let pins: Vec<_> = names.into_iter().map(pin).collect();
    let mut store = session(&database, &pins)?;
    let stop = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Seen::default());
    let mut gateway = Gateway::new();
    for name in ["fixture.read_a", "fixture.read_b"] {
        gateway.register_turn_tool(SlowRead {
            name,
            database: database.clone(),
            seen: Arc::clone(&seen),
            sleep: Duration::from_millis(20),
        })?;
    }
    gateway.register_turn_tool(Mutation {
        database: database.clone(),
        seen: Arc::clone(&seen),
        stop: Some(Arc::clone(&stop)),
    })?;
    let mut provider = Scripted(batch_then_reply(calls(&names)));
    let stopping = || stop.load(Ordering::SeqCst);

    let outcome = Worker::new(Limits::default())?
        .with_continuous_context()
        .run_next_until(
            &mut store,
            &mut provider,
            &mut gateway,
            &|| 2,
            None,
            &stopping,
        )?;

    assert_eq!(outcome, Outcome::Suspended(SHUTDOWN_REQUESTED));
    let started: Vec<_> = tool_log(&store)?
        .into_iter()
        .filter(|(kind, _)| *kind == EventKind::ToolIntent)
        .map(|(_, id)| id)
        .collect();
    assert_eq!(started, [action_id(0), action_id(1)]);
    Ok(())
}

#[test]
fn a_pause_during_a_batch_reaches_every_running_read() -> TestResult {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("session.sqlite");
    let mut store = session(&database, &[pin("fixture.wait")])?;
    let mut gateway = Gateway::new();
    gateway.register_turn_tool(WaitsForPause)?;
    let mut provider = Scripted(batch_then_reply(calls(&["fixture.wait", "fixture.wait"])));
    let requester = {
        let database = database.clone();
        thread::spawn(move || -> Result<(), harness_store::Error> {
            thread::sleep(Duration::from_millis(150));
            Store::open(database)?.request_worker_pause(SESSION, 2)?;
            Ok(())
        })
    };

    let started = Instant::now();
    let outcome = Worker::new(Limits::default())?
        .with_continuous_context()
        .run_next(&mut store, &mut provider, &mut gateway, &|| 2)?;
    requester.join().map_err(|_| "pause thread panicked")??;

    assert_eq!(outcome, Outcome::Suspended("user_paused"));
    assert!(started.elapsed() < Duration::from_secs(5));
    for index in 0..2 {
        let action = store
            .turn_action(&action_id(index))?
            .ok_or("missing action")?;
        assert_eq!(action.state, ActionState::Failed);
    }
    Ok(())
}

/// The first read to start advances the clock past the worker's lease, as if the process had
/// died before any result was written.
struct Outlives(SlowRead, Arc<AtomicI64>);

impl ConcurrentRead for Outlives {
    fn execute_read(&self, context: &ReadContext<'_>, arguments: &Value) -> ToolOutcome {
        self.1.store(10_000_000, Ordering::SeqCst);
        self.0.execute_read(context, arguments)
    }
}

impl TurnTool for Outlives {
    fn capability(&self) -> Capability<'_> {
        self.0.capability()
    }
    fn description(&self) -> &'static str {
        self.0.description()
    }
    fn argument_schema(&self) -> Value {
        self.0.argument_schema()
    }
    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        self.0.validate(arguments)
    }
    fn concurrent_read(&self) -> Option<&dyn ConcurrentRead> {
        Some(self)
    }
    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> ToolOutcome {
        context.run_read(self, arguments)
    }
    fn reconcile(&mut self, context: &TurnContext<'_>) -> Option<ToolOutcome> {
        self.0.reconcile(context)
    }
}

#[test]
fn an_interrupted_batch_recovers_through_the_existing_reconcile_path() -> TestResult {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("session.sqlite");
    let names = ["fixture.read_a", "fixture.read_b", "fixture.read_c"];
    let pins: Vec<_> = names.into_iter().map(pin).collect();
    let mut store = session(&database, &pins)?;
    let clock = Arc::new(AtomicI64::new(2));
    let seen = Arc::new(Seen::default());
    let mut gateway = Gateway::new();
    for (index, tool) in slow_reads(&database, &seen, Duration::from_millis(20))
        .into_iter()
        .enumerate()
    {
        if index == 0 {
            gateway.register_turn_tool(Outlives(tool, Arc::clone(&clock)))?;
        } else {
            gateway.register_turn_tool(tool)?;
        }
    }
    let mut provider = Scripted(batch_then_reply(calls(&names)));
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let outcome = worker.run_next(&mut store, &mut provider, &mut gateway, &|| {
        clock.load(Ordering::SeqCst)
    })?;

    assert_eq!(outcome, Outcome::Suspended(LEASE_LOST));
    let log = tool_log(&store)?;
    assert_eq!(log.len(), 3);
    assert!(log.iter().all(|(kind, _)| *kind == EventKind::ToolIntent));
    for index in 0..3 {
        let action = store.turn_action(&action_id(index))?.ok_or("missing")?;
        assert_eq!(action.state, ActionState::Dispatched);
    }

    let later = 20_000_000;
    store.reconcile(later)?;
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| later)?,
        Outcome::Finished
    );
    for index in 0..3 {
        let action = store.turn_action(&action_id(index))?.ok_or("missing")?;
        assert_eq!(action.state, ActionState::Failed);
    }
    let kinds: Vec<_> = tool_log(&store)?
        .into_iter()
        .map(|(kind, _)| kind)
        .collect();
    assert_eq!(
        kinds
            .iter()
            .filter(|kind| **kind == EventKind::ToolResult)
            .count(),
        3
    );
    Ok(())
}
