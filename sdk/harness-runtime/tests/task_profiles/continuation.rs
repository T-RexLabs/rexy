use super::{
    enqueue, report, response, review, session_roadmap, state, tasks, update, Content, Fixture,
    Gateway, Limits, Outcome, Probe, Request, Response, Store, TestResult, TurnProposal, Worker,
    READ, SESSION,
};
use harness_runtime::gateway::{
    Capability, Outcome as ToolOutcome, SavedToolResult, TurnContext, TurnTool, SAVED_TOOL_RESULT,
};
use harness_runtime::model::work_review::{Disposition, TaskUpdate};
use serde_json::{json, Value};

fn result(request: &Request) -> i64 {
    request
        .messages
        .iter()
        .find(|m| m.kind == "tool_result")
        .map_or(0, |m| m.sequence)
}

fn call(tool: &str, arguments: Value) -> Response {
    response(Content::TurnTools {
        calls: vec![TurnProposal {
            name: tool.into(),
            arguments,
        }],
    })
}

#[test]
fn partial_review_drives_the_next_task_before_a_final_reply() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "one", b"Build all four features", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        let work = state(request);
        let focus = &work["continuation"];
        match calls {
            1 => update(None, Some(tasks(0..4)), true),
            2 => {
                assert_eq!(focus["task"], 0);
                update(None, Some(review(request, 0..2, false)), false)
            }
            3 => {
                assert_eq!(focus["task"], 2);
                assert!(focus.get("action").is_none());
                assert_eq!(focus["outcome"], "Task 2");
                report()
            }
            4 => {
                assert_eq!(focus["task"], 2);
                assert_eq!(focus["rejections"], 1);
                call(READ.name, json!({}))
            }
            5 => update(None, Some(review(request, 2..3, false)), false),
            6 => {
                assert_eq!(focus["task"], 3);
                assert_eq!(work["roadmap"]["tasks"][0]["status"], "done");
                update(None, Some(review(request, 3..4, false)), false)
            }
            _ => {
                assert_eq!(calls, 7);
                assert!(focus.is_null());
                report()
            }
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(calls, 7);
    Ok(())
}

#[test]
fn repeated_reads_retain_context_then_stop_and_a_status_question_stays_separate() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "one", b"Build both features", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        assert!(calls <= 25);
        match calls {
            1 => update(None, Some(tasks(0..2)), true),
            2 => update(None, Some(review(request, 0..1, false)), false),
            _ => {
                let focus = &state(request)["continuation"];
                assert_eq!(focus["task"], 1);
                if calls == 15 {
                    assert!(focus.get("action").is_none());
                    assert!(state(request)["repeated_results"].is_array());
                    let results = request
                        .messages
                        .iter()
                        .filter(|m| m.kind == "tool_result")
                        .count();
                    assert_eq!(results, 13, "loop warnings must preserve the history");
                    assert!(request
                        .messages
                        .iter()
                        .any(|m| m.kind == "message" && m.text == "Build both features"));
                }
                call(READ.name, json!({}))
            }
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("repeated_work")
    );
    assert_eq!(calls, 25);
    enqueue(&mut store, "status", b"Where are we?", 3)?;
    let mut status = Probe(|request: &Request| {
        assert!(state(request)["continuation"].is_null());
        assert_eq!(state(request)["roadmap"]["tasks"][1]["status"], "pending");
        report()
    });
    assert_eq!(
        worker.run_next(&mut store, &mut status, &mut gateway, &|| 4)?,
        Outcome::Finished
    );
    Ok(())
}

#[test]
fn correcting_a_lookup_reference_allows_the_next_independent_task() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("session.sqlite");
    let mut store = Store::open(&path)?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ, SAVED_TOOL_RESULT])?;
    enqueue(
        &mut store,
        "continue",
        b"Continue until all tasks are done",
        1,
    )?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    gateway.register_turn_tool(SavedToolResult)?;
    let mut turn = 0;
    let mut provider = Probe(|request: &Request| {
        turn += 1;
        assert!(turn <= 9);
        match turn {
            1 => update(None, Some(tasks([0, 1, 11].into_iter())), true),
            2 => call(SAVED_TOOL_RESULT.name, json!({"sequence":result(request)})),
            3 => update(
                None,
                Some(review(request, [0, 11].into_iter(), true)),
                false,
            ),
            5 => {
                let original = result(request);
                let goal = &state(request)["roadmap"];
                assert_eq!(goal["tasks"][0]["status"], "pending");
                assert_eq!(goal["tasks"][2]["status"], "blocked");
                assert!(request
                    .messages
                    .iter()
                    .any(|m| m.kind == "work_review_required"
                        && m.text.contains(&format!("check original #{original}"))
                        && m.text.contains("Open task IDs: 0, 1")));
                let mut fixed = review(request, 0..1, false);
                if let Some(review) = &mut fixed.review {
                    review.coverage[0].evidence = vec![original];
                }
                update(None, Some(fixed), false)
            }
            7 => {
                assert_eq!(state(request)["roadmap"]["tasks"][0]["status"], "done");
                call(READ.name, json!({}))
            }
            8 => update(None, Some(review(request, 1..2, false)), false),
            _ => report(),
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(turn, 9);
    drop(store);
    let reopened = Store::open_read_only(&path)?;
    let saved = session_roadmap(&reopened, SESSION, None)?.ok_or("lost roadmap")?;
    assert_eq!(saved["tasks"][0]["status"], "done");
    assert_eq!(saved["tasks"][1]["status"], "done");
    assert_eq!(saved["tasks"][2]["status"], "blocked");
    Ok(())
}

struct Command(Capability<'static>, Value);

impl TurnTool for Command {
    fn capability(&self) -> Capability<'_> {
        self.0
    }
    fn description(&self) -> &'static str {
        "Return a command receipt"
    }
    fn argument_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn validate(&self, _: &Value) -> Result<(), &'static str> {
        Ok(())
    }
    fn execute(&mut self, _: &TurnContext<'_>, _: &Value) -> ToolOutcome {
        if let Some(timing) = self.1.get_mut("timing") {
            timing["elapsed_ms"] = json!(timing["elapsed_ms"].as_u64().unwrap_or_default() + 1);
        }
        ToolOutcome::Succeeded(self.1.clone())
    }
}

#[test]
fn fresh_checkout_needs_a_matching_clone_and_later_check() -> TestResult {
    let clone = json!({"created":"scratch","head":"abc","at_ms":10});
    for (setup, check, accepted) in [
        (
            clone.clone(),
            json!({"operation":"test","checked":"scratch","head":"abc","at_ms":11}),
            false,
        ),
        (Value::Null, Value::Null, false),
        (
            clone.clone(),
            json!({"operation":"build","checked":"other","head":"abc","at_ms":11}),
            false,
        ),
        (
            clone.clone(),
            json!({"operation":"build","checked":"scratch","head":"def","at_ms":11}),
            false,
        ),
        (
            clone.clone(),
            json!({"operation":"build","checked":"scratch","head":"abc","at_ms":9}),
            false,
        ),
        (
            clone,
            json!({"operation":"build","checked":"scratch","head":"abc","at_ms":11}),
            true,
        ),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("session.sqlite");
        let mut store = Store::open(&path)?;
        store.open_session(SESSION, "owner")?;
        let start = Capability {
            name: "workspace.command",
            version: "1",
        };
        let end = Capability {
            name: "workspace.command_result",
            version: "1",
        };
        store.pin_session_tools(SESSION, "owner", &[start, end])?;
        enqueue(&mut store, "test", b"Build from a fresh checkout", 1)?;
        let mut gateway = Gateway::new();
        gateway.set_host_status(json!({"workspace_mode":"work"}));
        for (tool, checkout) in [(start, setup), (end, check)] {
            gateway.register_turn_tool(Command(
                tool,
                json!({
                    "state":"succeeded","output":{"exit_code":0,"stdout":"fresh checkout passed"},
                    "checkout":checkout
                }),
            ))?;
        }
        let mut turn = 0;
        let mut provider = Probe(|request: &Request| {
            turn += 1;
            match turn {
                1 => call(start.name, json!({})),
                2 => call(end.name, json!({})),
                3 => {
                    let mut plan = review(request, 0..1, false);
                    plan.steps.truncate(1);
                    plan.acceptance[0] = "Fresh checkout builds via mise".into();
                    if let Some(review) = &mut plan.review {
                        review.coverage[0].evidence.push(result(request));
                    }
                    update(None, Some(plan), false)
                }
                _ => report(),
            }
        });
        let outcome = Worker::new(Limits::default())?
            .with_continuous_context()
            .run_next(&mut store, &mut provider, &mut gateway, &|| 2)?;
        assert_eq!(
            outcome,
            if accepted {
                Outcome::Finished
            } else {
                Outcome::Suspended("work_review_required")
            }
        );
        drop(store);
        let store = Store::open_read_only(&path)?;
        let saved = session_roadmap(&store, SESSION, None)?.ok_or("lost roadmap")?;
        assert_eq!(
            saved["tasks"][0]["status"],
            if accepted { "done" } else { "pending" }
        );
    }
    Ok(())
}

#[test]
fn a_command_receipt_needs_a_confirmed_successful_exit() -> TestResult {
    for (name, receipt, success) in [
        (
            "workspace.command",
            json!({"state":"failed","output":{"exit_code":101}}),
            false,
        ),
        (
            "workspace.command",
            json!({"approval_required":true}),
            false,
        ),
        (
            "workspace.command",
            json!({"state":"running","output":null}),
            false,
        ),
        (
            "workspace.command_result",
            json!({"state":"succeeded","output":{"exit_code":1}}),
            false,
        ),
        (
            "workspace.command_result",
            json!({"state":"succeeded","output":{}}),
            false,
        ),
        (
            "workspace.command_result",
            json!({"state":"failed","output":{"exit_code":0}}),
            false,
        ),
        (
            "workspace.command_result",
            json!({"state":"succeeded","output":{"exit_code":0}}),
            true,
        ),
        (
            "workspace.command",
            json!({"state":"succeeded","output":{"exit_code":0}}),
            true,
        ),
    ] {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(root.path().join("session.sqlite"))?;
        store.open_session(SESSION, "owner")?;
        let capability = Capability { name, version: "1" };
        store.pin_session_tools(SESSION, "owner", &[capability])?;
        enqueue(&mut store, "run", b"Run the checks", 1)?;
        let mut gateway = Gateway::new();
        gateway.set_host_status(json!({"workspace_mode":"work"}));
        gateway.register_turn_tool(Command(capability, receipt))?;
        let mut turn = 0;
        let mut provider = Probe(|request: &Request| {
            turn += 1;
            assert!(turn <= 4);
            match turn {
                1 => call(name, json!({})),
                2 => update(None, Some(review(request, 0..1, false)), false),
                4 => {
                    assert!(request
                        .messages
                        .iter()
                        .any(|m| m.kind == "work_review_required"
                            && m.text.contains("command lacks a successful exit")));
                    report()
                }
                _ => report(),
            }
        });
        let worker = Worker::new(Limits::default())?.with_continuous_context();
        let outcome = worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?;
        assert_eq!(
            outcome,
            if success {
                Outcome::Finished
            } else {
                Outcome::Suspended("work_review_required")
            }
        );
        let saved = session_roadmap(&store, SESSION, None)?.ok_or("missing roadmap")?;
        assert_eq!(
            saved["tasks"][0]["status"],
            if success { "done" } else { "pending" }
        );
    }
    Ok(())
}

#[test]
fn retry_after_exhausted_review_reopens_only_the_saved_request() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.sqlite");
    let mut store = Store::open(&path)?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "one", b"Finish both tasks", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut calls = 0;
    let mut provider = Probe(|_: &Request| {
        calls += 1;
        assert!(calls <= 3);
        if calls == 1 {
            update(None, Some(tasks(0..2)), true)
        } else {
            report()
        }
    });
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("work_review_required")
    );
    drop(store);
    let mut store = Store::open(&path)?;
    assert!(store.resume_worker(SESSION, 1000)?);
    let mut resumed = 0;
    let mut retry = Probe(|request: &Request| {
        resumed += 1;
        assert!(resumed <= 2);
        if resumed == 1 {
            assert!(state(request)["continuation"].get("action").is_none());
            assert_eq!(state(request)["continuation"]["rejections"], 2);
            assert!(request
                .messages
                .iter()
                .any(|m| m.kind == "work_review_required"));
            update(None, Some(review(request, 0..2, false)), false)
        } else {
            report()
        }
    });
    assert_eq!(
        worker.run_next(&mut store, &mut retry, &mut gateway, &|| 1001)?,
        Outcome::Finished
    );
    assert_eq!(resumed, 2);
    let latest = store.latest_model_turn(SESSION)?.ok_or("missing turn")?;
    assert_eq!(
        store.turn_started_at(SESSION, latest.output_sequence.ok_or("no reply")?)?,
        Some(1001)
    );
    let goal = session_roadmap(&store, SESSION, None)?.ok_or("missing goal")?;
    assert_eq!(goal["tasks"][1]["status"], "done");
    assert_eq!(store.succeeded_tool_outputs(SESSION, READ.name)?.len(), 1);
    Ok(())
}

#[test]
fn an_applied_change_and_passing_check_can_extend_one_pending_task() -> TestResult {
    let edit = Capability {
        name: "workspace.apply_patch",
        version: "1",
    };
    let check = Capability {
        name: "workspace.command",
        version: "1",
    };
    // A failed command stops at the second review. An identical patch
    // earns no further retry. Distinct edits exhaust the two-step allowance.
    for (exit, repeat, expected) in [(1, false, 6), (0, true, 9), (0, false, 12)] {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path().join("session.sqlite"))?;
        store.open_session(SESSION, "owner")?;
        store.pin_session_tools(SESSION, "owner", &[READ, edit, check])?;
        enqueue(&mut store, "one", b"Finish both tasks", 1)?;
        let mut gateway = Gateway::new();
        gateway.set_host_status(json!({"workspace_mode":"work"}));
        gateway.register_turn_tool(Fixture(READ))?;
        gateway.register_turn_tool(Command(edit, json!({"edit_id":1,"state":"applied"})))?;
        gateway.register_turn_tool(Command(
            check,
            json!({"command_id":1,"state":"succeeded","output":{"exit_code":exit}}),
        ))?;
        let mut calls = 0;
        let mut provider = Probe(|request: &Request| {
            calls += 1;
            assert!(calls <= expected);
            match calls {
                1 => update(None, Some(tasks(0..2)), true),
                2 => update(None, Some(review(request, 0..1, false)), false),
                4 | 7 | 10 => {
                    let change = if repeat { 1 } else { calls };
                    call(edit.name, json!({"patch":format!("change {change}")}))
                }
                5 | 8 | 11 => call(check.name, json!({"argv":["cargo","test"]})),
                _ => report(),
            }
        });
        let worker = Worker::new(Limits {
            model_calls: 16,
            ..Limits::default()
        })?
        .with_continuous_context();
        assert_eq!(
            worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
            Outcome::Suspended("work_review_required")
        );
        assert_eq!(calls, expected);
        let goal = session_roadmap(&store, SESSION, None)?.ok_or("missing goal")?;
        assert_eq!(goal["tasks"][1]["status"], "pending");
    }
    Ok(())
}

fn select_task(task: usize, next: &str, decision: &str) -> Response {
    let mut reply = update(None, Some(tasks(0..3)), true);
    if let Content::Work { progress, .. } = &mut reply.content {
        progress.next_step = next.into();
        progress.focus = Some(Box::new(harness_runtime::model::TaskFocus {
            task,
            question: String::new(),
            decision: decision.into(),
        }));
    }
    reply
}

#[test]
fn a_blocker_followed_by_a_task_switch_allows_the_next_tool() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "one", b"Build three features", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        match calls {
            1 => select_task(2, "Check deployment", ""),
            2 => {
                let mut reply = update(None, None, false);
                if let Content::Work { progress, .. } = &mut reply.content {
                    progress.updates.push(TaskUpdate {
                        id: 2,
                        status: Disposition::Blocked,
                        note: "Deployment requires host access".into(),
                        evidence: vec![result(request)],
                    });
                }
                reply
            }
            3 => {
                assert_eq!(state(request)["roadmap"]["tasks"][2]["status"], "blocked");
                let mut reply = update(None, None, false);
                if let Content::Work { progress, .. } = &mut reply.content {
                    progress.next_step = "Inspect playback".into();
                    progress.focus = Some(Box::new(harness_runtime::model::TaskFocus {
                        task: 1,
                        question: String::new(),
                        decision: String::new(),
                    }));
                }
                reply
            }
            4 => {
                assert_eq!(state(request)["continuation"]["task"], 1);
                call(READ.name, json!({}))
            }
            5 => update(None, Some(review(request, 0..2, false)), false),
            _ => {
                assert_eq!(calls, 6);
                report()
            }
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(store.succeeded_tool_outputs(SESSION, READ.name)?.len(), 2);
    Ok(())
}

#[test]
fn task_switches_keep_steps_and_decisions_on_the_selected_outcome() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "one", b"Build three features", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        let work = state(request);
        let focus = &work["continuation"];
        match calls {
            1 => select_task(2, "Test restart", "Save the answer"),
            2 => {
                assert_eq!(focus["task"], 2);
                assert_eq!(work["roadmap"]["next_step"], "Test restart");
                select_task(1, "Start a child", "Use a separate worker")
            }
            3 => {
                assert_eq!(focus["task"], 1);
                assert_eq!(focus["memory"]["decision"], "Use a separate worker");
                select_task(2, "Check replay", "")
            }
            4 => {
                assert_eq!(focus["task"], 2);
                assert_eq!(focus["memory"]["decision"], "Save the answer");
                assert_eq!(work["roadmap"]["next_step"], "Check replay");
                select_task(99, "Wrong task", "Discard")
            }
            5 => {
                assert_eq!(focus["task"], 0);
                assert_eq!(work["roadmap"]["next_step"], "");
                assert_eq!(focus["memory"]["decision"], "");
                update(None, Some(review(request, 0..3, false)), false)
            }
            _ => {
                assert_eq!(calls, 6);
                report()
            }
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    Ok(())
}

#[test]
fn repeated_command_receipts_and_exits_are_bounded() -> TestResult {
    for receipt in [
        json!({"command_id":7,"state":"running","timing":{"elapsed_ms":1}}),
        json!({"state":"running"}),
        json!({"state":"failed","output":{"exit_code":1}}),
        json!({"state":"succeeded","output":{"exit_code":0}}),
    ] {
        let polling = receipt.get("timing").is_some();
        let command = Capability {
            name: if polling {
                "workspace.command_result"
            } else {
                "workspace.command"
            },
            version: "1",
        };
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path().join("session.sqlite"))?;
        store.open_session(SESSION, "owner")?;
        store.pin_session_tools(SESSION, "owner", &[READ, command])?;
        enqueue(&mut store, "one", b"Build both tasks", 1)?;
        let mut gateway = Gateway::new();
        gateway.set_host_status(json!({"workspace_mode":"work"}));
        gateway.register_turn_tool(Fixture(READ))?;
        gateway.register_turn_tool(Command(command, receipt))?;
        let mut calls = 0;
        let mut provider = Probe(|request: &Request| {
            calls += 1;
            assert!(calls <= 27);
            match calls {
                1 => update(None, Some(tasks(0..2)), true),
                2 => update(None, Some(review(request, 0..1, false)), false),
                _ => {
                    let focus = &state(request)["continuation"];
                    assert!(focus.get("action").is_none());
                    let args = if polling {
                        json!({"id":7})
                    } else {
                        json!({"argv":["cargo","test"]})
                    };
                    call(command.name, args)
                }
            }
        });
        let worker = Worker::new(Limits::default())?.with_continuous_context();
        assert_eq!(
            worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
            Outcome::Suspended("repeated_work")
        );
        assert_eq!(calls, 27);
    }
    Ok(())
}

#[test]
fn a_new_decision_supersedes_an_older_check_and_unrelated_stale_finding() -> TestResult {
    let command = Capability {
        name: "workspace.command",
        version: "1",
    };
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ, command])?;
    enqueue(&mut store, "one", b"Build three features", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    gateway.register_turn_tool(Command(
        command,
        json!({"state":"succeeded","output":{"exit_code":0}}),
    ))?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        match calls {
            1 => select_task(2, "Investigate", ""),
            2 => {
                let mut reply = select_task(2, "Run the check", "Use the old source");
                if let Content::Work { progress, calls } = &mut reply.content {
                    progress.findings.push(harness_runtime::model::Finding {
                        sequence: result(request),
                        note: "Old source".into(),
                    });
                    calls[0].name = command.name.into();
                }
                reply
            }
            3 => {
                let mut reply = select_task(2, "Connect the finalizer", "Missing coverage");
                if let Content::Work { progress, calls } = &mut reply.content {
                    let check = request
                        .messages
                        .iter()
                        .rev()
                        .find(|m| m.kind == "tool_result")
                        .map_or(0, |m| m.sequence);
                    progress.findings.push(harness_runtime::model::Finding {
                        sequence: check,
                        note: "Uncovered path".into(),
                    });
                    calls.clear();
                }
                reply
            }
            4 => {
                let memory = &state(request)["continuation"]["memory"];
                assert_eq!(memory["decision"], "Missing coverage");
                assert!(memory.get("phase").is_none());
                update(None, Some(review(request, 0..3, false)), false)
            }
            _ => {
                assert_eq!(calls, 5);
                report()
            }
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    Ok(())
}

#[test]
fn one_question_can_reopen_a_decision_but_a_third_plan_still_stops() -> TestResult {
    for repeat in [true, false] {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path().join("session.sqlite"))?;
        store.open_session(SESSION, "owner")?;
        store.pin_session_tools(SESSION, "owner", &[READ])?;
        enqueue(&mut store, "one", b"Build three features", 1)?;
        let mut gateway = Gateway::new();
        gateway.set_host_status(json!({"workspace_mode":"work"}));
        gateway.register_turn_tool(Fixture(READ))?;
        let mut calls = 0;
        let mut provider = Probe(|request: &Request| {
            calls += 1;
            assert!(calls <= 5);
            if calls == 3 {
                assert_eq!(
                    state(request)["continuation"]["memory"]["question"],
                    "Which helper owns the transaction?"
                );
                if !repeat {
                    return call(READ.name, json!({}));
                }
            }
            if calls == 4 {
                return update(None, Some(review(request, 0..3, false)), false);
            }
            if calls == 5 {
                return report();
            }
            let mut answer = select_task(2, "Connect the finalizer", "Wire child replies");
            if let Content::Work {
                progress,
                calls: tools,
            } = &mut answer.content
            {
                tools.clear();
                if calls > 1 {
                    if let Some(focus) = &mut progress.focus {
                        focus.question = "Which helper owns the transaction?".into();
                        focus.decision.clear();
                    }
                }
            }
            answer
        });
        let result = Worker::new(Limits::default())?
            .with_continuous_context()
            .run_next(&mut store, &mut provider, &mut gateway, &|| 2)?;
        if repeat {
            assert_eq!(calls, 3);
            assert_eq!(result, Outcome::Suspended("repeated_plan_without_action"));
            assert!(store.resume_worker(SESSION, 3)?);
            let mut resumed = 0;
            let mut retry = Probe(|request: &Request| {
                resumed += 1;
                match resumed {
                    1 => {
                        let focus = &state(request)["continuation"];
                        assert_eq!(focus["task"], 2);
                        assert_eq!(
                            focus["memory"]["question"],
                            "Which helper owns the transaction?"
                        );
                        call(READ.name, json!({}))
                    }
                    2 => update(None, Some(review(request, 0..3, false)), false),
                    _ => report(),
                }
            });
            let retry_result = Worker::new(Limits::default())?
                .with_continuous_context()
                .run_next(&mut store, &mut retry, &mut gateway, &|| 4)?;
            assert_eq!(resumed, 3);
            assert_eq!(retry_result, Outcome::Finished);
            assert_eq!(store.succeeded_tool_outputs(SESSION, READ.name)?.len(), 1);
        } else {
            assert_eq!(calls, 5);
            assert_eq!(result, Outcome::Finished);
        }
    }
    Ok(())
}

#[test]
fn distinct_checks_extend_investigation_but_duplicate_exits_do_not() -> TestResult {
    let check = Capability {
        name: "workspace.command",
        version: "1",
    };
    let poll = Capability {
        name: "workspace.command_result",
        version: "1",
    };
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ, check, poll])?;
    enqueue(&mut store, "one", b"Build both tasks", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let receipt = json!({"command_id":3,"state":"succeeded","output":{"exit_code":0}});
    gateway.register_turn_tool(Command(check, receipt.clone()))?;
    gateway.register_turn_tool(Command(poll, receipt))?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        assert!(calls <= 30);
        match calls {
            1 => update(None, Some(tasks(0..2)), true),
            2 => update(None, Some(review(request, 0..1, false)), false),
            3 => call(check.name, json!({"argv":["cargo","fmt","--check"]})),
            4 => call(check.name, json!({"argv":["cargo","clippy"]})),
            5 => call(check.name, json!({"argv":["cargo","test"]})),
            _ => call(poll.name, json!({"id":3})),
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("repeated_work")
    );
    assert_eq!(calls, 30);
    Ok(())
}

#[test]
fn ambiguous_update_clears_the_previous_step_without_reassigning_it() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.sqlite");
    let mut store = Store::open(&path)?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "one", b"Build three features", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        match calls {
            1 => select_task(1, "Bind the API pool", "Pin the snapshot"),
            2 => {
                assert_eq!(state(request)["roadmap"]["next_step"], "Bind the API pool");
                let mut reply = update(None, Some(tasks(0..3)), true);
                if let Content::Work { progress, .. } = &mut reply.content {
                    progress.next_step = "Define specialist roles".into();
                }
                reply
            }
            3 => {
                let work = state(request);
                assert_eq!(work["roadmap"]["next_step"], "");
                assert_eq!(work["continuation"]["task"], 1);
                assert_eq!(
                    work["continuation"]["memory"]["decision"],
                    "Pin the snapshot"
                );
                select_task(1, "Define specialist roles", "")
            }
            4 => {
                assert_eq!(
                    state(request)["roadmap"]["next_step"],
                    "Define specialist roles"
                );
                update(None, Some(review(request, 0..3, false)), false)
            }
            _ => report(),
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(calls, 5);
    Ok(())
}

#[test]
fn distinct_commands_can_continue_past_the_old_source_timer() -> TestResult {
    let command = Capability {
        name: "workspace.command",
        version: "1",
    };
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ, command])?;
    enqueue(&mut store, "one", b"Build and test both features", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    gateway.register_turn_tool(Command(
        command,
        json!({"state":"succeeded","output":{"exit_code":0}}),
    ))?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        match calls {
            1 => update(None, Some(tasks(0..2)), true),
            2 => update(None, Some(review(request, 0..1, false)), false),
            3..=42 => call(
                command.name,
                json!({"argv":["test", format!("case_{calls}")]}),
            ),
            43 => update(None, Some(review(request, 1..2, false)), false),
            _ => report(),
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(calls, 44);
    Ok(())
}

#[test]
fn alternating_calls_without_a_plan_stop_only_after_the_last_new_result() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "one", b"Inspect these modules", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let mut calls = 0;
    let mut provider = Probe(|_: &Request| {
        calls += 1;
        assert!(calls <= 48);
        let mut batch = vec![TurnProposal {
            name: READ.name.into(),
            arguments: json!({"path":format!("module_{}", calls % 2)}),
        }];
        if calls == 24 {
            batch.push(TurnProposal {
                name: READ.name.into(),
                arguments: json!({"path":"fresh"}),
            });
        }
        response(Content::TurnTools { calls: batch })
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("repeated_work")
    );
    assert_eq!(calls, 48);
    assert!(store.resume_worker(SESSION, 3)?);
    let mut retry = Probe(|_: &Request| report());
    assert_eq!(
        worker.run_next(&mut store, &mut retry, &mut gateway, &|| 4)?,
        Outcome::Finished
    );
    Ok(())
}
