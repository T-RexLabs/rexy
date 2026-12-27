//! Tests how the continuous worker shrinks a long conversation: it clears old tool
//! results first, then has the model summarize, and falls back to excerpts.

use harness_runtime::{
    gateway::{Capability, Context, Gateway, Tool},
    model::{self, Content, Proposal, Provider, Request, Response, Selection, Usage},
    worker::{Limits, Outcome, Worker},
};
use harness_store::{
    ActivationStatus, ContractPin, EventKind, GoalKind, Message, Store, Submission,
};
use serde_json::{json, Value};
use std::{num::NonZeroU32, time::Duration};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const SESSION: &str = "compaction-session";
const READ: Capability<'static> = Capability {
    name: "fixture.read",
    version: "1",
};
const SUMMARY_TEXT: &str = "SUMMARY-TEXT goals: finish the audit. findings: see #5.";
const RESULT_BYTES: usize = 3_000;
/// Tool calls that fill a 9,000-token window past the summary threshold once.
const SUMMARY_CALLS: usize = 30;

/// A tool whose result is recognizable by its number and large enough to fill a small window.
struct Numbered(usize);

impl Tool for Numbered {
    fn capability(&self) -> Capability<'static> {
        READ
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn execute(&mut self, _: &Context<'_>, arguments: &Value) -> harness_runtime::gateway::Outcome {
        self.0 += 1;
        let bytes = arguments["size"]
            .as_u64()
            .and_then(|bytes| usize::try_from(bytes).ok())
            .unwrap_or(RESULT_BYTES);
        let output = format!("RESULT-{}-{}", self.0, "x".repeat(bytes));
        harness_runtime::gateway::Outcome::Succeeded(json!({ "output": output }))
    }
}

struct Probe<F> {
    answer: F,
    overhead: u32,
    reported: Option<u32>,
    selection: Selection,
    plan: bool,
}

impl<F: FnMut(&Request) -> Result<Response, model::Error>> Provider for Probe<F> {
    fn selection(&self) -> Selection {
        self.selection.clone()
    }

    fn response_cache(&self) -> Option<model::ResponseCache> {
        self.plan.then_some(model::ResponseCache::AppendOnly)
    }

    fn enforces_output_limit(&self) -> bool {
        !self.plan
    }

    fn context_window(&self) -> Option<u32> {
        self.reported
    }

    fn estimate_input_tokens(&self, request: &Request) -> Option<u32> {
        if self.overhead == 0 {
            return None;
        }
        let bytes = serde_json::to_vec(request).ok()?;
        Some(
            u32::try_from(bytes.len().saturating_mul(4).div_ceil(13))
                .ok()?
                .saturating_add(self.overhead),
        )
    }

    fn complete(&mut self, request: &Request, _: Duration) -> Result<Response, model::Error> {
        (self.answer)(request)
    }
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

/// One session with a goal whose model reads a numbered result on each call.
struct Session {
    dir: tempfile::TempDir,
    now_ms: i64,
    summaries: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
    store: Store,
    goal: i64,
    selection: Selection,
    plan: bool,
}

impl Session {
    fn start() -> Result<Self, Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path().join("harness.db"))?;
        let admitted = store.submit_with_tools(
            &Submission {
                actor: "owner",
                session: SESSION,
                source: "compaction-fixture",
                idempotency_key: "request-1",
                kind: GoalKind::new("fixture"),
                contract: ContractPin {
                    id: "fixture-verification",
                    digest: "sha256:approved",
                },
                payload: b"audit the repository",
            },
            &[READ],
            1,
        )?;
        store.activate(SESSION, 1)?;
        Ok(Self {
            dir,
            now_ms: 2,
            summaries: std::sync::Arc::default(),
            store,
            goal: admitted.goal_id,
            plan: false,
            selection: Selection {
                provider: "scripted".into(),
                model: "fixture-model".into(),
                reasoning_effort: None,
            },
        })
    }

    fn read_call(&self) -> Response {
        let call = Proposal {
            goal_id: self.goal,
            name: READ.name.to_owned(),
            arguments: json!({ "path": "src/lib.rs" }),
        };
        response(Content::Tools { calls: vec![call] }, "read")
    }

    /// Runs the worker with a window of `window` tokens until it stops.
    fn run(
        &mut self,
        window: u32,
        numbered: usize,
        answer: &mut dyn FnMut(&Request) -> Result<Response, model::Error>,
    ) -> Result<Outcome, Box<dyn std::error::Error>> {
        self.run_with_overhead(window, numbered, 0, answer)
    }

    fn run_with_overhead(
        &mut self,
        window: u32,
        numbered: usize,
        overhead: u32,
        answer: &mut dyn FnMut(&Request) -> Result<Response, model::Error>,
    ) -> Result<Outcome, Box<dyn std::error::Error>> {
        self.run_with_reported_window(NonZeroU32::new(window), None, numbered, overhead, answer)
    }

    fn run_with_reported_window(
        &mut self,
        cap: Option<NonZeroU32>,
        reported: Option<u32>,
        numbered: usize,
        overhead: u32,
        answer: &mut dyn FnMut(&Request) -> Result<Response, model::Error>,
    ) -> Result<Outcome, Box<dyn std::error::Error>> {
        let mut gateway = Gateway::new();
        gateway.register(Numbered(numbered))?;
        let limits = Limits {
            model_calls: 500,
            tokens: 10_000_000,
            tool_calls: 500,
            context_bytes_per_record: 32 * 1024,
            ..Limits::default()
        };
        let summaries = self.summaries.clone();
        Ok(Worker::new(limits)?
            .with_summary_observer(move |session, active| {
                assert_eq!(session, SESSION);
                summaries
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(active);
            })
            .with_continuous_context()
            .with_context_token_limit(cap)
            .run_next(
                &mut self.store,
                &mut Probe {
                    answer,
                    overhead,
                    reported,
                    selection: self.selection.clone(),
                    plan: self.plan,
                },
                &mut gateway,
                &|| self.now_ms,
            )?)
    }

    fn follow_up(&mut self, id: &str) -> TestResult {
        self.store.enqueue(
            &Message {
                session: SESSION,
                actor: "owner",
                id,
                payload: b"one more thing",
            },
            self.now_ms,
        )?;
        self.store.activate(SESSION, self.now_ms)?;
        Ok(())
    }
}

/// Every checkpoint the session saved, oldest first.
fn checkpoints(store: &Store) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    store
        .events(SESSION, 0)?
        .into_iter()
        .filter(|event| event.kind == EventKind::ContextCompacted)
        .map(|event| {
            Ok(serde_json::from_slice(
                &store.payload(&event.payload_digest)?,
            )?)
        })
        .collect()
}

fn asks_for_summary(request: &Request) -> bool {
    request
        .messages
        .iter()
        .any(|message| message.kind == "context_summary_request")
}

fn results(request: &Request) -> Vec<&model::Message> {
    request
        .messages
        .iter()
        .filter(|message| message.kind == "tool_result")
        .collect()
}

fn cleared(message: &model::Message) -> bool {
    message.text.starts_with("[output cleared to save context")
}

/// Messages a provider caches: everything except the per-turn work state.
fn stable_prefix(request: &Request) -> Vec<(i64, String, String)> {
    request
        .messages
        .iter()
        .filter(|message| message.kind != "work_state")
        .map(|message| (message.sequence, message.kind.clone(), message.text.clone()))
        .collect()
}

#[test]
fn old_tool_results_become_stubs_and_the_prefix_stays_identical_between_requests() -> TestResult {
    let mut session = Session::start()?;
    let call = session.read_call();
    let mut issued = 0;
    let mut requests = Vec::new();
    let mut answer = |request: &Request| {
        requests.push(request.clone());
        assert!(!asks_for_summary(request), "clearing should suffice");
        if issued < 24 {
            issued += 1;
            Ok(call.clone())
        } else {
            Ok(reply("done"))
        }
    };
    let outcome = session.run(20_000, 0, &mut answer)?;
    assert_eq!(outcome, Outcome::Finished);

    let last = requests.last().ok_or("no request")?;
    let kept = results(last);
    let first_whole = kept
        .iter()
        .position(|message| !cleared(message))
        .ok_or("every result was cleared")?;
    assert!(first_whole > 0, "old results should be stubs");
    assert!(
        kept.len() - first_whole >= 2,
        "the most recent results stay whole"
    );
    assert!(kept[first_whole..].iter().all(|message| !cleared(message)));
    assert!(kept[0].text.contains("fixture.read"));
    assert!(kept[0].text.contains("session.tool_result"));
    let newest = kept.last().ok_or("no result")?;
    assert!(newest.text.contains(&"x".repeat(RESULT_BYTES)));

    let steady = requests
        .windows(2)
        .filter(|pair| results(&pair[0]).iter().filter(|m| cleared(m)).count() > 0)
        .filter(|pair| {
            let before = results(&pair[0]).iter().filter(|m| cleared(m)).count();
            let after = results(&pair[1]).iter().filter(|m| cleared(m)).count();
            before == after
        })
        .collect::<Vec<_>>();
    eprintln!(
        "{:?}",
        requests
            .iter()
            .map(|r| (
                results(r).len(),
                results(r).iter().filter(|m| cleared(m)).count()
            ))
            .collect::<Vec<_>>()
    );
    assert!(!steady.is_empty(), "requests between clearings exist");
    for pair in steady {
        let first = stable_prefix(&pair[0]);
        assert_eq!(first, stable_prefix(&pair[1])[..first.len()]);
    }
    Ok(())
}

#[test]
fn restarted_model_switch_preserves_clearing_only_within_the_provider() -> TestResult {
    let mut session = Session::start()?;
    let call = session.read_call();
    let mut stub = None;
    session.run(20_000, 0, &mut |request| {
        stub = results(request)
            .into_iter()
            .find(|item| cleared(item))
            .cloned();
        if stub.is_some() {
            Ok(reply("audit complete"))
        } else {
            Ok(call.clone())
        }
    })?;
    let stub = stub.ok_or("no clearing checkpoint")?;
    let path = session.dir.path().join("harness.db");
    drop(session.store);
    session.store = Store::open(path)?;
    let saved = session
        .store
        .tool_result_page(SESSION, "session.tool_result", stub.sequence, 0, 4096)?
        .ok_or("missing durable result")?;
    assert!(String::from_utf8(saved.bytes)?.contains(&"x".repeat(RESULT_BYTES)));

    session.selection.model = "followup-model".into();
    for (provider, expect_stub) in [("scripted", true), ("other", false)] {
        session.selection.provider = provider.into();
        session.follow_up(provider)?;
        let mut observed = None;
        let outcome = session.run(272_000, 0, &mut |request| {
            assert!(request
                .messages
                .iter()
                .any(|item| item.text == "one more thing"));
            assert_eq!(request.tools.len(), 1);
            assert_eq!(request.tools[0].name, READ.name);
            observed = request
                .messages
                .iter()
                .find(|item| item.sequence == stub.sequence)
                .cloned();
            eprintln!(
                "{provider} follow-up: {} serialized request bytes",
                serde_json::to_vec(request)
                    .map_err(|_| model::Error::new("fixture_encode"))?
                    .len()
            );
            Ok(reply("done"))
        })?;
        assert_eq!(outcome, Outcome::Finished);
        assert_eq!(cleared(&observed.ok_or("missing result")?), expect_stub);
    }
    Ok(())
}

/// The same tool workload must not compact early with the actual account window.
#[test]
fn account_capacity_avoids_premature_compaction_without_disabling_the_guard() -> TestResult {
    for (reported, cap, should_compact) in [
        (None, None, true),
        (Some(272_000), None, false),
        (Some(272_000), NonZeroU32::new(32_768), true),
    ] {
        let mut session = Session::start()?;
        let call = session.read_call();
        let mut issued = 0;
        let mut answer = |request: &Request| {
            assert!(!asks_for_summary(request));
            if issued < 48 {
                issued += 1;
                Ok(call.clone())
            } else {
                Ok(reply("done"))
            }
        };
        assert_eq!(
            session.run_with_reported_window(cap, reported, 0, 1, &mut answer)?,
            Outcome::Finished
        );
        let saved = checkpoints(&session.store)?;
        assert_eq!(
            !saved.is_empty(),
            should_compact,
            "reported={reported:?}, cap={cap:?}"
        );
    }
    Ok(())
}

#[test]
fn crossing_the_summary_threshold_makes_one_call_and_keeps_recent_records_verbatim() -> TestResult {
    let mut session = Session::start()?;
    let call = session.read_call();
    let mut requests = Vec::new();
    let mut summaries = 0;
    let mut issued = 0;
    let mut answer = |request: &Request| {
        requests.push(request.clone());
        if asks_for_summary(request) {
            summaries += 1;
            return Ok(reply(SUMMARY_TEXT));
        }
        if issued < SUMMARY_CALLS {
            issued += 1;
            Ok(call.clone())
        } else {
            Ok(reply("done"))
        }
    };
    assert_eq!(session.run(9_000, 0, &mut answer)?, Outcome::Finished);
    assert_eq!(summaries, 1);

    assert_eq!(
        *session.summaries.lock().map_err(|_| "summary observer")?,
        [true, false]
    );
    let position = requests
        .iter()
        .position(asks_for_summary)
        .ok_or("no summary request")?;
    let instruction = requests[position]
        .messages
        .last()
        .ok_or("empty summary request")?;
    assert_eq!(instruction.kind, "context_summary_request");

    let after = &requests[position + 1];
    let summary = after
        .messages
        .iter()
        .find(|message| message.kind == "conversation_summary")
        .ok_or("the summary did not reach the next request")?;
    assert!(summary.text.contains(SUMMARY_TEXT));
    assert!(summary.text.contains("Files touched: src/lib.rs"));
    assert!(after
        .messages
        .iter()
        .all(|message| message.kind != "context_summary"));
    let recent = results(after);
    assert!(!recent.is_empty(), "recent results stay");
    assert!(recent.iter().all(|message| !message.truncated));
    let newest = recent.last().ok_or("no recent result")?;
    assert!(newest.text.contains(&"x".repeat(RESULT_BYTES)));
    Ok(())
}

/// A realistic summary grows with the requested budget, and a work session
/// keeps adding both sizeable edit arguments and read results.
#[test]
fn repeated_compaction_leaves_headroom_for_work() -> TestResult {
    let mut session = Session::start()?;
    let read = response(
        Content::Tools {
            calls: vec![Proposal {
                goal_id: session.goal,
                name: READ.name.to_owned(),
                arguments: json!({"path": "src/lib.rs", "size": 8_000}),
            }],
        },
        "read",
    );
    let edit = response(
        Content::Tools {
            calls: vec![Proposal {
                goal_id: session.goal,
                name: READ.name.to_owned(),
                arguments: json!({"path": "src/lib.rs", "text": "e".repeat(8_000), "size": 80}),
            }],
        },
        "edit",
    );
    let mut work = 0;
    let mut summary_positions = Vec::new();
    let mut summary_budgets = Vec::new();
    let mut answer = |request: &Request| {
        if asks_for_summary(request) {
            summary_positions.push(work);
            summary_budgets.push(request.max_output_tokens);
            let tokens = request.max_output_tokens.min(3_000);
            let text = format!(
                "{} {}",
                SUMMARY_TEXT,
                "detail ".repeat(tokens.saturating_sub(64) as usize * 3 / 7)
            );
            let mut result = reply(&text);
            result.usage.output_tokens = tokens;
            return Ok(result);
        }
        if work == 40 {
            return Ok(reply("done"));
        }
        work += 1;
        Ok(if work % 4 == 0 {
            edit.clone()
        } else {
            read.clone()
        })
    };
    assert_eq!(
        session.run_with_overhead(32_768, 0, 7_000, &mut answer)?,
        Outcome::Finished
    );
    eprintln!("summary positions: {summary_positions:?}; budgets: {summary_budgets:?}");
    assert!(!summary_positions.is_empty());
    assert!(
        summary_budgets.iter().all(|budget| *budget <= 1_536),
        "small windows should not request a near-window-sized summary: {summary_budgets:?}"
    );
    assert!(
        summary_positions.len() <= 4,
        "the matched 40-step trajectory must not spend seven calls on summaries: {summary_positions:?}"
    );
    assert!(
        summary_positions
            .windows(2)
            .all(|pair| pair[1] - pair[0] >= 6),
        "summaries must leave room for ordinary work: {summary_positions:?}"
    );
    let usage = session.store.conversation_usage(SESSION)?;
    assert_eq!(
        usage.responses,
        u64::try_from(work + 1 + summary_positions.len())?
    );
    Ok(())
}

#[test]
fn a_fitting_summary_uses_measured_tokens_before_byte_estimates() -> TestResult {
    let mut session = Session::start()?;
    let read = session.read_call();
    let mut issued = 0;
    let mut answer = |request: &Request| {
        if asks_for_summary(request) {
            // Four bytes per token exceeds the local estimate of 3.25.
            let mut result = reply(&"word".repeat(request.max_output_tokens as usize));
            result.usage.output_tokens = request.max_output_tokens;
            return Ok(result);
        }
        if issued < SUMMARY_CALLS {
            issued += 1;
            return Ok(read.clone());
        }
        Ok(reply("done"))
    };
    assert_eq!(session.run(9_000, 0, &mut answer)?, Outcome::Finished);
    let saved = checkpoints(&session.store)?;
    let checkpoint = saved
        .iter()
        .find(|it| it["summary_response"].is_object())
        .ok_or("missing summary")?;
    assert_eq!(checkpoint["kind"], "summary");
    Ok(())
}

#[test]
fn a_summary_that_ignores_the_output_budget_is_discarded() -> TestResult {
    let mut session = Session::start()?;
    let call = session.read_call();
    let oversized = "oversized summary ".repeat(1_000);
    let mut requests = Vec::new();
    let mut issued = 0;
    let mut answer = |request: &Request| {
        requests.push(request.clone());
        if asks_for_summary(request) {
            let mut result = reply(&oversized);
            result.usage.output_tokens = 5_000;
            return Ok(result);
        }
        if issued < SUMMARY_CALLS {
            issued += 1;
            Ok(call.clone())
        } else {
            Ok(reply("done"))
        }
    };
    assert_eq!(session.run(9_000, 0, &mut answer)?, Outcome::Finished);
    assert!(requests
        .iter()
        .filter(|request| !asks_for_summary(request))
        .flat_map(|request| &request.messages)
        .all(|message| !message.text.contains(&oversized)));
    let saved = checkpoints(&session.store)?;
    let discarded = saved
        .iter()
        .find(|checkpoint| checkpoint["fallback"] == "summary_insufficient_reduction")
        .ok_or("oversized response was not accounted for")?;
    assert_eq!(discarded["kind"], "excerpt");
    assert_eq!(
        discarded["summary_response"]["usage"]["output_tokens"],
        5_000
    );
    Ok(())
}

#[test]
fn insufficient_headroom_uses_excerpts_without_a_summary_call() -> TestResult {
    let mut session = Session::start()?;
    let call = session.read_call();
    let mut issued = 0;
    let mut answer = |request: &Request| {
        assert!(
            !asks_for_summary(request),
            "fixed request overhead leaves no summary budget"
        );
        if issued < 12 {
            issued += 1;
            Ok(call.clone())
        } else {
            Ok(reply("done"))
        }
    };
    assert_eq!(
        session.run_with_overhead(9_000, 0, 4_700, &mut answer)?,
        Outcome::Finished
    );
    let saved = checkpoints(&session.store)?;
    assert!(saved
        .iter()
        .any(|checkpoint| checkpoint["fallback"] == "summary_insufficient_headroom"));
    Ok(())
}

#[test]
fn a_failed_summary_falls_back_to_excerpts_and_the_run_continues() -> TestResult {
    let mut session = Session::start()?;
    let call = session.read_call();
    let mut requests = Vec::new();
    let mut issued = 0;
    let mut answer = |request: &Request| {
        requests.push(request.clone());
        if asks_for_summary(request) {
            return Err(model::Error::new("provider_http_status"));
        }
        if issued < SUMMARY_CALLS {
            issued += 1;
            Ok(call.clone())
        } else {
            Ok(reply("done"))
        }
    };
    assert_eq!(session.run(9_000, 0, &mut answer)?, Outcome::Finished);

    assert_eq!(
        *session.summaries.lock().map_err(|_| "summary observer")?,
        [true, false]
    );
    let position = requests
        .iter()
        .position(asks_for_summary)
        .ok_or("no summary request")?;
    let after = &requests[position + 1];
    assert!(after
        .messages
        .iter()
        .any(|message| message.kind == "context_summary"));
    assert!(after
        .messages
        .iter()
        .all(|message| message.kind != "conversation_summary"));
    let saved = checkpoints(&session.store)?;
    let fallback = saved
        .iter()
        .find(|checkpoint| checkpoint["kind"] == "excerpt")
        .ok_or("no excerpt checkpoint")?;
    assert_eq!(fallback["fallback"], "provider_http_status");
    Ok(())
}

#[test]
fn a_restart_after_a_summary_reuses_it_without_calling_the_model_for_one() -> TestResult {
    let mut session = Session::start()?;
    let call = session.read_call();
    let mut issued = 0;
    let mut first = |request: &Request| {
        if asks_for_summary(request) {
            return Ok(reply(SUMMARY_TEXT));
        }
        if issued < SUMMARY_CALLS {
            issued += 1;
            Ok(call.clone())
        } else {
            Ok(reply("done"))
        }
    };
    assert_eq!(session.run(9_000, 0, &mut first)?, Outcome::Finished);
    let saved = checkpoints(&session.store)?;
    let written = saved
        .iter()
        .find(|checkpoint| checkpoint["kind"] == "summary")
        .ok_or("no summary checkpoint")?;
    assert_eq!(written["summary_response"]["content"]["text"], SUMMARY_TEXT);

    session.follow_up("after-restart")?;
    let mut requests = Vec::new();
    let mut second = |request: &Request| {
        requests.push(request.clone());
        Ok(reply("noted"))
    };
    assert_eq!(session.run(9_000, 20, &mut second)?, Outcome::Finished);
    assert_eq!(requests.len(), 1);
    assert!(!asks_for_summary(&requests[0]));
    assert!(requests[0].messages.iter().any(
        |message| message.kind == "conversation_summary" && message.text.contains(SUMMARY_TEXT)
    ));
    Ok(())
}

impl Session {
    /// Build a tool history that fits in the window, then time out the next call.
    fn deadline_after_reads(&mut self) -> TestResult {
        let read = self.read_call();
        let mut remaining = 12_u32;
        let outcome = self.run(100_000, 0, &mut |_| {
            if remaining == 0 {
                return Err(model::Error::new("provider_deadline"));
            }
            remaining -= 1;
            Ok(read.clone())
        })?;
        assert_eq!(
            outcome,
            Outcome::Suspended(harness_runtime::worker::DEADLINE_RETRY_SCHEDULED)
        );
        let activations = self.store.activations(SESSION)?;
        let retry = activations.last().ok_or("missing retry")?;
        assert_eq!(retry.status, ActivationStatus::Pending);
        assert_eq!(retry.ready_at_ms, self.now_ms + 1_000);
        self.now_ms = retry.ready_at_ms;
        self.store = Store::open(self.dir.path().join("harness.db"))?;
        Ok(())
    }
}

#[test]
fn an_unavailable_connection_does_not_hide_the_original_timeout() -> TestResult {
    let mut session = Session::start()?;
    session.deadline_after_reads()?;
    let now = session.now_ms;
    let lease = session
        .store
        .claim_next(now, 10_000)?
        .ok_or("missing retry")?;
    session.store.hold_worker(
        &lease,
        &harness_store::Suspension::new("provider_connection_unavailable"),
        now,
    )?;
    session.store.resume_worker(SESSION, now)?;
    let result = session.run(100_000, 12, &mut |request| {
        assert!(results(request).len() < 12);
        assert!(request
            .messages
            .iter()
            .any(|message| message.kind == "model_deadline_retry"));
        Ok(reply("recovered"))
    })?;
    assert_eq!(result, Outcome::Finished);
    Ok(())
}

#[test]
fn replacing_a_timed_out_input_does_not_reset_the_retry_budget() -> TestResult {
    let mut session = Session::start()?;
    session.deadline_after_reads()?;
    let before = session.store.activations(SESSION)?.len();
    let stopped = session.run(100_000, 12, &mut |request| {
        assert!(results(request).len() < 12);
        Err(model::Error::new("provider_deadline"))
    })?;
    assert_eq!(stopped, Outcome::Suspended("provider_deadline"));
    assert_eq!(session.store.activations(SESSION)?.len(), before);
    Ok(())
}

#[test]
fn tool_followups_keep_the_reduced_context_and_deadline_budget() -> TestResult {
    let mut session = Session::start()?;
    session.deadline_after_reads()?;
    let before = session.store.activations(SESSION)?.len();
    let read = session.read_call();
    let mut requests = Vec::new();
    let stopped = session.run(100_000, 12, &mut |request| {
        requests.push(request.clone());
        if requests.len() <= 2 {
            Ok(read.clone())
        } else {
            Err(model::Error::new("provider_deadline"))
        }
    })?;
    assert_eq!(stopped, Outcome::Suspended("provider_deadline"));
    assert_eq!(requests.len(), 3);
    let retained = results(&requests[0]);
    assert!((4..12).contains(&retained.len()));
    for (number, item) in (9..=12).rev().zip(retained.iter().rev()) {
        assert!(item.text.contains(&format!("RESULT-{number}-")));
    }
    for (offset, request) in requests.iter().enumerate().skip(1) {
        let next = results(request);
        assert_eq!(next.len(), retained.len() + offset);
        assert!(next.starts_with(&retained));
        assert!(next
            .last()
            .is_some_and(|item| item.text.contains(&format!("RESULT-{}-", 12 + offset))));
        assert!(request
            .messages
            .iter()
            .any(|item| item.text == "audit the repository"));
        assert!(!request
            .messages
            .iter()
            .any(|item| item.kind == "model_deadline_retry"));
        assert_eq!(
            request
                .messages
                .iter()
                .filter(|item| item.kind == "work_state")
                .count(),
            1
        );
    }
    assert_eq!(session.store.activations(SESSION)?.len(), before);
    let saved = checkpoints(&session.store)?;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["kind"], "excerpt");
    assert!(session.store.resume_worker(SESSION, session.now_ms)?);
    let finished = session.run(100_000, 14, &mut |_| Ok(reply("done")))?;
    assert_eq!(finished, Outcome::Finished);
    session.follow_up("second")?;
    let scheduled = session.run(100_000, 14, &mut |_| {
        Err(model::Error::new("provider_deadline"))
    })?;
    assert_eq!(
        scheduled,
        Outcome::Suspended(harness_runtime::worker::DEADLINE_RETRY_SCHEDULED)
    );
    assert!(session
        .store
        .activations(SESSION)?
        .last()
        .is_some_and(|wake| wake.status == ActivationStatus::Pending));
    Ok(())
}

#[test]
fn progress_earns_a_retry_but_does_not_remove_the_delivery_cap() -> TestResult {
    let mut session = Session::start()?;
    session.deadline_after_reads()?;
    let read = session.read_call();
    for round in 1..=3 {
        let mut steps = 0;
        let outcome = session.run(100_000, 12 + (round - 1) * 3, &mut |_| {
            steps += 1;
            if steps <= 3 {
                Ok(read.clone())
            } else {
                Err(model::Error::new("provider_deadline"))
            }
        })?;
        if round == 3 {
            assert_eq!(outcome, Outcome::Suspended("provider_deadline"));
        } else {
            assert_eq!(
                outcome,
                Outcome::Suspended(harness_runtime::worker::DEADLINE_RETRY_SCHEDULED)
            );
            session.now_ms += 1_000;
            session.store = Store::open(session.dir.path().join("harness.db"))?;
        }
    }
    Ok(())
}

/// Encrypted reasoning can exceed the ordinary record budget before the
/// provider window fills. A restart must still replay the exact saved items.
#[test]
fn append_only_replays_opaque_history_until_the_window_needs_a_summary() -> TestResult {
    let mut session = Session::start()?;
    session.plan = true;
    let mut call = session.read_call();
    let mut reads = 0;
    let mut answer = |request: &Request| {
        assert!(
            !asks_for_summary(request),
            "opaque bytes forced an early summary"
        );
        if reads == 34 {
            return Ok(reply("pause"));
        }
        reads += 1;
        call.native_output = Some(model::NativeOutput {
            selection: Some(request.selection.clone()),
            items: vec![
                json!({"type":"reasoning","encrypted_content":format!("{reads}{}", "x".repeat(30_000))}),
            ],
        });
        Ok(call.clone())
    };
    assert_eq!(session.run(500_000, 0, &mut answer)?, Outcome::Finished);
    assert!(checkpoints(&session.store)?.is_empty());
    session.store = Store::open(session.dir.path().join("harness.db"))?;
    session.follow_up("second")?;
    let mut summaries = 0;
    let mut answer = |request: &Request| {
        assert!(request.messages.iter().any(|m| m.text == "one more thing"));
        if asks_for_summary(request) {
            summaries += 1;
            assert_eq!(request.max_output_tokens, 8_192);
            assert!(request.messages.last().is_some_and(|message| {
                message.text.contains("under 1500 tokens")
                    && message.text.contains("12 short bullets")
                    && message.text.contains("latest user request")
            }));
            // The plan endpoint can exceed the requested length. Keep a
            // useful answer that still meets the safety and reduction limits.
            let mut summary = reply(SUMMARY_TEXT);
            summary.usage.output_tokens = 2_500;
            return Ok(summary);
        }
        if reads == 34 {
            assert!(serde_json::to_vec(request).is_ok_and(|bytes| bytes.len() > 1_048_576));
            let replay: Vec<_> = request
                .messages
                .iter()
                .filter(|m| m.kind == "model_output")
                .filter_map(|m| {
                    serde_json::from_str::<Response>(&m.text)
                        .ok()?
                        .native_output
                })
                .collect();
            assert_eq!(replay.len(), 34);
            for (index, output) in replay.iter().enumerate() {
                assert_eq!(
                    output.items[0]["encrypted_content"],
                    format!("{}{}", index + 1, "x".repeat(30_000))
                );
            }
        }
        if reads == 50 {
            assert!(request
                .messages
                .iter()
                .any(|m| m.text.contains(SUMMARY_TEXT)));
            return Ok(reply("done"));
        }
        reads += 1;
        Ok(call.clone())
    };
    assert_eq!(session.run(500_000, 34, &mut answer)?, Outcome::Finished);
    assert_eq!(summaries, 1);
    Ok(())
}

#[test]
fn large_fixed_context_does_not_clear_a_single_result_on_every_turn() -> TestResult {
    let mut session = Session::start()?;
    let mut read = session.read_call();
    if let Content::Tools { calls } = &mut read.content {
        calls[0].arguments = json!({"size":12_000});
    }
    let mut calls = 0;
    let mut answer = |request: &Request| {
        if asks_for_summary(request) {
            return Ok(reply(SUMMARY_TEXT));
        }
        if calls == 30 {
            return Ok(reply("done"));
        }
        calls += 1;
        Ok(read.clone())
    };
    assert_eq!(
        session.run_with_overhead(64_000, 0, 17_000, &mut answer)?,
        Outcome::Finished
    );
    let saved = checkpoints(&session.store)?;
    let passes = saved.iter().filter(|c| c["kind"] == "clearing").count();
    assert!(
        passes > 0 && passes <= 15,
        "{passes} clearing passes in 30 reads"
    );
    Ok(())
}

#[test]
fn small_savings_near_the_record_limit_do_not_repeat_within_two_turns() -> TestResult {
    let mut session = Session::start()?;
    let mut read = session.read_call();
    let mut count = 0;
    let mut answer = |request: &Request| {
        if asks_for_summary(request) {
            return Ok(reply(SUMMARY_TEXT));
        }
        if count == 95 {
            return Ok(reply("done"));
        }
        count += 1;
        // Most bytes are in replayed calls. Clearing the results alone cannot
        // keep the next few inputs below the record threshold.
        if let Content::Tools { calls } = &mut read.content {
            calls[0].arguments = json!({"text":"x".repeat(6_000), "size":6_000});
        }
        Ok(read.clone())
    };
    assert_eq!(session.run(500_000, 0, &mut answer)?, Outcome::Finished);
    let saved = checkpoints(&session.store)?;
    let passes = saved
        .iter()
        .map(|c| {
            (
                c["through"].as_i64().unwrap_or_default(),
                c["kind"].as_str().unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    assert!(
        passes.iter().any(|(_, kind)| *kind == "summary"),
        "{passes:?}"
    );
    assert!(
        !passes
            .windows(2)
            .any(|p| p[0].1 == "clearing" && p[1].1 == "clearing" && p[1].0 - p[0].0 <= 9),
        "{passes:?}"
    );
    Ok(())
}

/// Opaque output stays in the saved request even when old tool results are cleared.
#[test]
fn byte_limit_compacts_native_history_before_the_token_window_fills() -> TestResult {
    let mut session = Session::start()?;
    let mut call = session.read_call();
    let mut reads = 0;
    let mut summaries = 0;
    let mut answer = |request: &Request| {
        if asks_for_summary(request) {
            summaries += 1;
            assert_eq!(request.max_output_tokens, 2_048);
            return Ok(reply(SUMMARY_TEXT));
        }
        if reads == 36 {
            return Ok(reply("done"));
        }
        reads += 1;
        call.native_output = Some(model::NativeOutput {
            selection: Some(request.selection.clone()),
            items: vec![
                json!({"type":"reasoning","encrypted_content":format!("{reads}{}", "x".repeat(30_000))}),
            ],
        });
        Ok(call.clone())
    };
    assert_eq!(session.run(500_000, 0, &mut answer)?, Outcome::Finished);
    assert_eq!(summaries, 1);
    let history = checkpoints(&session.store)?;
    assert!(
        !history
            .windows(3)
            .any(|batch| batch.iter().all(|c| c["kind"] == "clearing")),
        "clearing results cannot make room for a growing native history"
    );
    let inputs: Vec<_> = session
        .store
        .events(SESSION, 0)?
        .into_iter()
        .filter(|event| event.kind == EventKind::ModelInput)
        .collect();
    assert_eq!(inputs.len(), 37);
    let reopened = Store::open(session.dir.path().join("harness.db"))?;
    for event in &inputs {
        let bytes = reopened.payload(&event.payload_digest)?;
        assert!(bytes.len() <= 1_048_576);
        let request: Request = serde_json::from_slice(&bytes)?;
        assert!(request
            .messages
            .iter()
            .any(|m| m.text == "audit the repository"));
    }
    let last = inputs.last().ok_or("missing final request")?;
    let saved: Request = serde_json::from_slice(&reopened.event_payload(SESSION, last.sequence)?)?;
    assert!(saved.messages.iter().any(|m| m.text.contains(SUMMARY_TEXT)));
    assert!(results(&saved)
        .last()
        .is_some_and(|m| m.text.contains("RESULT-36-")));
    Ok(())
}

#[test]
fn a_large_clearing_checkpoint_recovers_even_if_the_summary_fails() -> TestResult {
    let mut session = Session::start()?;
    let lease = session.store.claim_next(2, 1_000)?.ok_or("claim")?;
    session.store.import_inbox(&lease, 3)?;
    let mut messages = Vec::new();
    for index in 0..32 {
        let text = format!("saved output {index} {}", "x".repeat(32_400));
        let sequence = session.store.append_model_event(
            &lease,
            harness_store::ModelEventKind::Output,
            text.as_bytes(),
            4,
        )?;
        messages
            .push(json!({"sequence":sequence,"kind":"model_output","text":text,"truncated":false}));
    }
    let through = messages.last().ok_or("history")?["sequence"].clone();
    let checkpoint = serde_json::to_vec(&json!({
        "selection":session.selection,"through":through,"messages":messages,"kind":"clearing"
    }))?;
    assert!((1_030_000..1_048_576).contains(&checkpoint.len()));
    session
        .store
        .save_context_checkpoint(&lease, &checkpoint, 5)?;
    session
        .store
        .suspend_worker(&lease, "projection_size_limit", 6)?;
    session.store = Store::open(session.dir.path().join("harness.db"))?;
    session.now_ms = 7;
    assert!(session.store.resume_worker(SESSION, 7)?);
    let mut attempts = 0;
    let mut answer = |request: &Request| {
        if asks_for_summary(request) {
            attempts += 1;
            return Err(model::Error::new("provider_http_status"));
        }
        assert!(request.messages.iter().any(|m| m.kind == "context_summary"));
        assert!(request
            .messages
            .iter()
            .any(|m| m.text == "audit the repository"));
        assert!(request
            .messages
            .iter()
            .any(|m| m.text.starts_with("saved output 31 ")));
        Ok(reply("done"))
    };
    assert_eq!(session.run(500_000, 0, &mut answer)?, Outcome::Finished);
    assert_eq!(attempts, 1);
    let saved = session
        .store
        .context_checkpoint(SESSION)?
        .ok_or("checkpoint")?;
    let excerpt: Value = serde_json::from_slice(&saved)?;
    assert_eq!(excerpt["kind"], "excerpt");
    assert_eq!(excerpt["fallback"], "provider_http_status");
    Ok(())
}

/// An unanswered input can predate the work-state message. Adding it during
/// resume must not strand the turn or change the original saved request.
#[test]
fn refresh_at_the_byte_limit_reduces_only_removable_history() -> TestResult {
    for removable in [true, false] {
        let mut session = Session::start()?;
        let lease = session.store.claim_next(2, 1_000)?.ok_or("claim")?;
        session.store.import_inbox(&lease, 3)?;
        let mut request: Request = serde_json::from_value(json!({
            "schema": model::SCHEMA, "session": SESSION, "selection": session.selection,
            "messages": [
                {"sequence":1, "kind":if removable {"model_output"} else {"message"}, "text":"", "truncated":false},
                {"sequence":2, "kind":"request", "text":"audit the repository", "truncated":false}
            ],
            "tools":[], "max_output_tokens":16_384
        }))?;
        request.messages[0].text = "x".repeat(1_048_576 - serde_json::to_vec(&request)?.len());
        let original = serde_json::to_vec(&request)?;
        let input = session.store.begin_model_turn(&lease, 2, &original, 4)?;
        session
            .store
            .suspend_worker(&lease, "projection_size_limit", 5)?;
        assert!(session.store.resume_worker(SESSION, 6)?);
        session.now_ms = 6;
        let mut calls = 0;
        let outcome = session.run(500_000, 0, &mut |current| {
            calls += 1;
            assert!(current.messages.iter().any(|m| m.kind == "work_state"));
            assert!(current.messages.iter().any(|m| m.kind == "context_summary"));
            assert_eq!(current.messages.last(), request.messages.last());
            Ok(reply("done"))
        })?;
        if removable {
            assert_eq!(outcome, Outcome::Finished);
            assert_eq!(calls, 1);
        } else {
            assert_eq!(outcome, Outcome::Suspended("projection_size_limit"));
            assert_eq!(calls, 0);
        }
        assert!(session.store.event_payload(SESSION, input)? == original);
    }
    Ok(())
}
