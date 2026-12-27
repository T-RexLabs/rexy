use super::{enqueue, response, state, Fixture, Probe, TestResult, READ, SESSION};
use harness_runtime::{
    gateway::Gateway,
    model::{
        task_profile::TaskProfile,
        work_review::{Disposition, ReviewCheck, WorkReview},
        Content, Request, Response, TurnProposal, WorkIntent, WorkProgress,
    },
    worker::{session_roadmap, Limits, Outcome, Worker},
};
use harness_store::Store;
use serde_json::json;

fn tasks(ids: impl Iterator<Item = usize>) -> WorkIntent {
    let ids: Vec<_> = ids.collect();
    WorkIntent {
        profile: TaskProfile::Feature,
        constraints: vec!["No deployment".into()],
        steps: vec!["Build".into(), "Test".into()],
        milestones: ids
            .iter()
            .map(|&id| {
                if id < 6 {
                    "Build".into()
                } else {
                    "Test".into()
                }
            })
            .collect(),
        acceptance: ids.iter().map(|id| format!("Task {id}")).collect(),
        review: None,
    }
}

fn update(source: Option<i64>, intent: Option<WorkIntent>, read: bool) -> Response {
    response(Content::Work {
        progress: WorkProgress {
            updates: Vec::new(),
            focus: None,
            goal_change: None,
            goal_source: source,
            objective: "Deliver twelve outcomes".into(),
            next_step: String::new(),
            intent,
            findings: Vec::new(),
        },
        calls: if read {
            vec![TurnProposal {
                name: READ.name.into(),
                arguments: json!({}),
            }]
        } else {
            vec![]
        },
    })
}

fn report() -> Response {
    response(Content::Reply {
        text: "Progress report".into(),
    })
}

fn review(request: &Request, ids: impl Iterator<Item = usize>, blocked: bool) -> WorkIntent {
    let reference = request
        .messages
        .iter()
        .rev()
        .find(|msg| msg.kind == "tool_result")
        .map_or(0, |item| item.sequence);
    assert!(reference > 0);
    let mut plan = tasks(ids);
    let coverage = plan
        .acceptance
        .iter()
        .enumerate()
        .map(|(requirement, task)| {
            let waiting = blocked && task == "Task 11";
            ReviewCheck {
                requirement,
                checked: !waiting,
                note: if waiting {
                    "Awaiting access".into()
                } else {
                    "Read result".into()
                },
                status: Some(if waiting {
                    Disposition::Blocked
                } else {
                    Disposition::Done
                }),
                evidence: if waiting { vec![] } else { vec![reference] },
            }
        })
        .collect();
    plan.review = Some(Box::new(WorkReview {
        coverage,
        structure: vec![],
        source_reads: vec![],
        quality: None,
    }));
    plan
}

fn start(store: &mut Store, gateway: &mut Gateway) -> TestResult {
    enqueue(store, "plan", b"Build all twelve tasks", 1)?;
    let mut turn = 0;
    let mut provider = Probe(|request: &Request| {
        turn += 1;
        let work = state(request);
        match turn {
            1 => update(None, Some(tasks(0..12)), true),
            2 => {
                assert!(work.get("task_intent").is_none());
                assert_eq!(work["roadmap"]["tasks"][11]["outcome"], "Task 11");
                assert_eq!(work["roadmap"]["tasks"][11]["milestone"], "Test");
                update(
                    None,
                    Some(review(request, [11, 1, 0].into_iter(), true)),
                    false,
                )
            }
            3 => update(None, None, true),
            4 => {
                let rows = &work["roadmap"]["tasks"];
                assert_eq!(rows[1]["status"], "done");
                assert_eq!(rows[11]["status"], "blocked");
                assert_eq!(rows[8]["status"], "pending");
                report()
            }
            5 => {
                assert!(request
                    .messages
                    .iter()
                    .any(|m| m.kind == "work_review_required" && m.text.contains("Task 2")));
                update(None, Some(review(request, (2..11).rev(), false)), false)
            }
            _ => report(),
        }
    });
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert_eq!(
        worker.run_next(store, &mut provider, gateway, &|| 2)?,
        Outcome::Finished
    );
    assert_eq!(turn, 6);
    Ok(())
}

fn compact(store: &mut Store) -> TestResult {
    let through = store
        .events(SESSION, 0)?
        .last()
        .ok_or("no history")?
        .sequence;
    enqueue(store, "status", b"Where are we?", 2)?;
    let lease = store.claim_next(2, 1_000)?.ok_or("no lease")?;
    let checkpoint = serde_json::to_vec(&json!({
        "selection":{"provider":"scripted","model":"fixture"},
        "through":through,"kind":"summary",
        "messages":[{"sequence":through,"kind":"context_summary","text":"Earlier work omitted","truncated":false}]
    }))?;
    store.save_context_checkpoint(&lease, &checkpoint, 2)?;
    store.suspend_worker(&lease, "projection_size_limit", 2)?;
    Ok(())
}

#[test]
fn original_plan_survives_newer_replies_and_a_summary_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let database = root.path().join("session.sqlite");
    let mut store = Store::open(&database)?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    for (id, answer) in [
        ("Plan the migration", "Support export and playlists"),
        ("Use Go instead", "Change the server language"),
    ] {
        enqueue(&mut store, id, id.as_bytes(), 1)?;
        let mut provider = Probe(|_: &Request| {
            let mut reply = response(Content::Reply {
                text: answer.into(),
            });
            reply.request_id = "p".repeat(36_000);
            reply
        });
        assert_eq!(
            worker.run_next(&mut store, &mut provider, &mut gateway, &|| 1)?,
            Outcome::Finished
        );
    }
    start(&mut store, &mut gateway)?;
    let source = session_roadmap(&store, SESSION, None)?.ok_or("missing roadmap")?["source"]
        .as_i64()
        .ok_or("missing source")?;
    compact(&mut store)?;
    drop(store);
    let mut store = Store::open(&database)?;
    assert!(store.resume_worker(SESSION, 3)?);
    let mut status = Probe(|_: &Request| report());
    assert_eq!(
        worker.run_next(&mut store, &mut status, &mut gateway, &|| 4)?,
        Outcome::Finished
    );
    enqueue(
        &mut store,
        "resume",
        format!("Continue roadmap #{source}").as_bytes(),
        5,
    )?;
    let mut provider = Probe(|request: &Request| {
        let replies: Vec<_> = request
            .messages
            .iter()
            .filter(|m| m.kind == "model_output")
            .filter_map(|m| serde_json::from_str::<serde_json::Value>(&m.text).ok())
            .filter_map(|m| m["content"]["text"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(
            replies
                .iter()
                .filter(|s| *s == "Support export and playlists")
                .count(),
            1
        );
        assert!(replies.contains(&"Change the server language".to_owned()));
        assert!(request
            .messages
            .iter()
            .any(|m| m.kind == "message" && m.text == "Use Go instead"));
        report()
    });
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 6)?,
        Outcome::Finished
    );
    Ok(())
}

#[test]
fn status_and_restart_retain_all_tasks_and_resume_only_the_requested_one() -> TestResult {
    let root = tempfile::tempdir()?;
    let database = root.path().join("session.sqlite");
    let mut store = Store::open(&database)?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    start(&mut store, &mut gateway)?;
    let before = session_roadmap(&store, SESSION, None)?.ok_or("missing roadmap")?;
    let source = before["source"].as_i64().ok_or("missing source")?;
    assert_eq!(before["tasks"][11]["status"], "blocked");
    for id in 0..11 {
        assert_eq!(before["tasks"][id]["status"], "done");
    }
    compact(&mut store)?;
    drop(store);
    let mut store = Store::open(&database)?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    assert!(store.resume_worker(SESSION, 3)?);
    let mut status = Probe(|request: &Request| {
        let work = state(request);
        assert!(request
            .messages
            .iter()
            .any(|message| message.text == "Earlier work omitted"));
        assert!(work.get("task_intent").is_none());
        assert_eq!(work["roadmap"], before);
        report()
    });
    assert_eq!(
        worker.run_next(&mut store, &mut status, &mut gateway, &|| 4)?,
        Outcome::Finished
    );
    assert_eq!(
        session_roadmap(&store, SESSION, None)?.as_ref(),
        Some(&before)
    );
    enqueue(
        &mut store,
        "continue",
        b"Access granted. Continue the roadmap.",
        5,
    )?;
    let mut turn = 0;
    let mut provider = Probe(|request: &Request| {
        turn += 1;
        match turn {
            1 => update(Some(source), Some(tasks(11..12)), true),
            2 => update(None, Some(review(request, 11..12, false)), false),
            _ => report(),
        }
    });
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 6)?,
        Outcome::Finished
    );
    let after = session_roadmap(&store, SESSION, Some(source))?.ok_or("lost goal")?;
    assert_eq!(after["attempts"].as_array().map(Vec::len), Some(2));
    assert_ne!(after["last_request"], source);
    assert_eq!(after["tasks"][11]["status"], "done");
    assert_eq!(after["tasks"][0], before["tasks"][0]);
    assert_eq!(after["constraints"], json!(["No deployment"]));
    assert_eq!(session_roadmap(&store, SESSION, Some(-1))?, None);
    Ok(())
}

#[test]
fn explicit_resume_selects_an_older_goal_before_any_model_update() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    start(&mut store, &mut gateway)?;
    let first = session_roadmap(&store, SESSION, None)?.ok_or("missing first goal")?;
    enqueue(&mut store, "another", b"Build a different feature", 3)?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut turn = 0;
    let mut provider = Probe(|request: &Request| {
        turn += 1;
        match turn {
            1 => update(None, Some(tasks(20..22)), true),
            2 => update(None, Some(review(request, 20..22, false)), false),
            _ => report(),
        }
    });
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 4)?,
        Outcome::Finished
    );
    let unrelated = session_roadmap(&store, SESSION, None)?.ok_or("missing second goal")?;
    assert_ne!(unrelated["source"], first["source"]);
    assert_eq!(unrelated["tasks"][0]["outcome"], "Task 20");

    let message = format!("Continue roadmap #{}", first["source"]);
    enqueue(&mut store, "resume", message.as_bytes(), 5)?;
    let mut step = 0;
    let mut resume = Probe(|request: &Request| {
        step += 1;
        match step {
            1 => {
                assert_eq!(state(request)["roadmap"], first);
                // Even a conflicting model choice cannot override the owner.
                update(unrelated["source"].as_i64(), Some(tasks(11..12)), true)
            }
            2 => update(None, Some(review(request, 11..12, false)), false),
            _ => report(),
        }
    });
    assert_eq!(
        worker.run_next(&mut store, &mut resume, &mut gateway, &|| 6)?,
        Outcome::Finished
    );
    let last = session_roadmap(&store, SESSION, None)?.ok_or("missing selected goal")?;
    assert_eq!(last["source"], first["source"]);
    assert_eq!(last["tasks"][11]["status"], "done");
    assert_eq!(
        session_roadmap(&store, SESSION, unrelated["source"].as_i64())?,
        Some(unrelated)
    );
    Ok(())
}

#[test]
fn an_observation_alone_cannot_close_a_task_or_loop_forever() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    enqueue(&mut store, "pending", b"Complete both tasks", 1)?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut turn = 0;
    let mut provider = Probe(|request: &Request| {
        turn += 1;
        match turn {
            1 => update(None, Some(tasks(0..2)), true),
            2 => {
                let mut plan = review(request, 0..2, false);
                if let Some(review) = plan.review.as_mut() {
                    review.coverage[0].status = None;
                    review.coverage[0].evidence.push(1);
                    review.coverage[1].status = Some(Disposition::NeedsDecision);
                    review.coverage[1].note = "Select the public name".into();
                }
                update(None, Some(plan), false)
            }
            _ => report(),
        }
    });
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("work_review_required")
    );
    assert_eq!(turn, 4);
    let goal = session_roadmap(&store, SESSION, None)?.ok_or("missing goal")?;
    assert_eq!(goal["tasks"][0]["status"], "pending");
    assert_eq!(goal["tasks"][0]["needs_review"], true);
    assert_eq!(
        goal["tasks"][0]["evidence"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(goal["tasks"][1]["status"], "needs_decision");
    Ok(())
}

#[test]
fn compact_view_prioritizes_late_pending_work_and_keeps_the_full_inspector() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    enqueue(&mut store, "large", b"Work through the backlog", 1)?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut turn = 0;
    let mut provider = Probe(|request: &Request| {
        turn += 1;
        match turn {
            1 => update(None, Some(tasks(0..201)), true),
            2 => {
                let mut plan = review(request, 0..200, false);
                if let Some(review) = plan.review.as_mut() {
                    for item in &mut review.coverage {
                        item.note = "The saved result confirms the agreed outcome. ".repeat(3);
                    }
                }
                update(None, Some(plan), false)
            }
            3 => {
                let goal = &state(request)["roadmap"];
                assert_eq!(goal["total_tasks"], 201);
                assert!(goal["omitted_tasks"].as_u64().unwrap_or_default() > 0);
                assert_eq!(goal["tasks"][0]["id"], 200);
                report()
            }
            4 => {
                assert!(request
                    .messages
                    .iter()
                    .any(|m| m.kind == "work_review_required" && m.text.contains("Task 200")));
                report()
            }
            _ => report(),
        }
    });
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("work_review_required")
    );
    let goal = session_roadmap(&store, SESSION, None)?.ok_or("missing goal")?;
    assert_eq!(goal["tasks"].as_array().map(Vec::len), Some(201));
    assert_eq!(goal["tasks"][199]["status"], "done");
    assert_eq!(goal["tasks"][200]["status"], "pending");
    Ok(())
}

mod continuation;
mod conversation;

#[test]
fn distinct_reads_keep_context_and_unfinished_work_still_requires_review() -> TestResult {
    struct Files;
    impl super::TurnTool for Files {
        fn capability(&self) -> super::Capability<'_> {
            READ
        }
        fn description(&self) -> &'static str {
            "Inspect a source file"
        }
        fn argument_schema(&self) -> serde_json::Value {
            json!({"type":"object"})
        }
        fn validate(&self, _: &serde_json::Value) -> Result<(), &'static str> {
            Ok(())
        }
        fn execute(
            &mut self,
            _: &super::TurnContext<'_>,
            args: &serde_json::Value,
        ) -> super::ToolOutcome {
            let path = &args["path"];
            super::ToolOutcome::Succeeded(json!({"path":path,"text":format!("source of {path}")}))
        }
    }

    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "one", b"Build both features", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Files)?;
    let mut calls = 0;
    let mut provider = Probe(|request: &Request| {
        calls += 1;
        assert!(calls <= 44);
        match calls {
            1 => update(None, Some(tasks(0..2)), true),
            2 => update(None, Some(review(request, 0..1, false)), false),
            3..=42 => response(Content::TurnTools {
                calls: vec![TurnProposal {
                    name: READ.name.into(),
                    arguments: json!({"path": format!("module_{calls}.rs")}),
                }],
            }),
            43 => {
                let work = state(request);
                let visible = request
                    .messages
                    .iter()
                    .filter(|m| m.kind == "tool_result" && m.text.contains("module_"))
                    .count();
                assert_eq!(work["roadmap"]["tasks"][1]["status"], "pending");
                assert_eq!(visible, 40);
                assert_eq!(work["continuation"]["task"], 1);
                report()
            }
            _ => report(),
        }
    });
    let worker = Worker::new(Limits {
        model_calls: 48,
        ..Limits::default()
    })?
    .with_continuous_context();
    let outcome = worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?;
    assert_eq!(outcome, Outcome::Suspended("work_review_required"));
    assert_eq!(calls, 44);
    Ok(())
}

fn changes(updates: serde_json::Value, read: bool) -> Response {
    let mut response = update(None, None, read);
    if let Content::Work { progress, .. } = &mut response.content {
        progress.updates = serde_json::from_value(updates).unwrap_or_default();
    }
    response
}

#[test]
fn task_changes_share_one_state_across_review_compaction_and_restart() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.sqlite");
    let mut store = Store::open(&path)?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "plan", b"Build all three tasks", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut turn = 0;
    let mut provider = Probe(|request: &Request| {
        turn += 1;
        let reference = request
            .messages
            .iter()
            .find(|m| m.kind == "tool_result")
            .map(|m| m.sequence);
        let work = state(request);
        let rows = &work["roadmap"]["tasks"];
        match turn {
            1 => update(None, Some(tasks(0..3)), true),
            2 => changes(
                json!([
                    {"id":2,"status":"in_progress","note":"Testing the restart","evidence":[0]},
                    {"id":0,"status":"done","note":"Observed","evidence":[reference]},
                ]),
                true,
            ),
            3 => {
                assert_eq!(rows[0]["status"], "done");
                assert_eq!(rows[1]["status"], "pending");
                assert_eq!(rows[2]["status"], "in_progress");
                assert_eq!(rows[2]["needs_review"], true);
                assert!(rows[2].get("evidence").is_none());
                assert_eq!(work["continuation"]["task"], 2);
                assert!(work["task_intent"].get("review").is_none());
                changes(
                    json!([{"id":2,"status":"done","note":"Missing evidence"}]),
                    false,
                )
            }
            4 => {
                assert_eq!(rows[2]["needs_review"], true);
                assert_eq!(rows[2]["status"], "pending");
                report()
            }
            5 => {
                assert!(request
                    .messages
                    .iter()
                    .any(|m| m.kind == "work_review_required"
                        && m.text.contains("missing successful tool_result")));
                changes(
                    json!([{"id":2,"status":"done","note":"Passed","evidence":[reference]}]),
                    false,
                )
            }
            6 => changes(
                json!([{"id":1,"status":"blocked","note":"Access required"}]),
                false,
            ),
            _ => {
                assert_eq!(turn, 7);
                report()
            }
        }
    });
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Finished
    );
    let goal = session_roadmap(&store, SESSION, None)?.ok_or("missing goal")?;
    assert_eq!(goal["tasks"][2]["note"], "Passed");
    assert_eq!(goal["tasks"][0]["note"], "Observed");
    compact(&mut store)?;
    drop(store);
    let mut reopened = Store::open(&path)?;
    assert_eq!(
        session_roadmap(&reopened, SESSION, None)?.as_ref(),
        Some(&goal)
    );
    let mut tracker = harness_runtime::worker::RoadmapTracker::default();
    let summary = tracker.summary(&reopened, SESSION)?.ok_or("no summary")?;
    assert_eq!((summary.total, summary.done, summary.blocked), (3, 2, 1));
    reopened.resume_worker(SESSION, 3)?;
    let mut inspect = Probe(|request: &Request| {
        assert_eq!(state(request)["roadmap"], goal);
        report()
    });
    assert_eq!(
        worker.run_next(&mut reopened, &mut inspect, &mut gateway, &|| 4)?,
        Outcome::Finished
    );
    Ok(())
}

#[test]
fn ambiguous_task_batches_cannot_partly_close_the_roadmap() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("session.sqlite"))?;
    store.open_session(SESSION, "owner")?;
    store.pin_session_tools(SESSION, "owner", &[READ])?;
    enqueue(&mut store, "plan", b"Build two tasks", 1)?;
    let mut gateway = Gateway::new();
    gateway.set_host_status(json!({"workspace_mode":"work"}));
    gateway.register_turn_tool(Fixture(READ))?;
    let worker = Worker::new(Limits::default())?.with_continuous_context();
    let mut turn = 0;
    let mut provider = Probe(|request: &Request| {
        turn += 1;
        if turn == 1 {
            return update(None, Some(tasks(0..2)), true);
        }
        if turn > 2 {
            let goal = &state(request)["roadmap"];
            assert!(goal["update_error"].is_string());
            assert_eq!(goal["tasks"][0]["status"], "pending");
            assert_eq!(goal["tasks"][1]["status"], "pending");
        }
        if turn > 3 {
            return report();
        }
        let reference = request
            .messages
            .iter()
            .find(|m| m.kind == "tool_result")
            .map(|m| m.sequence);
        let other = if turn == 2 { 0 } else { 99 };
        changes(
            json!([
                {"id":0,"status":"done","note":"Saved","evidence":[reference]},
                {"id":other,"status":"blocked","note":"Not available"}
            ]),
            true,
        )
    });
    assert_eq!(
        worker.run_next(&mut store, &mut provider, &mut gateway, &|| 2)?,
        Outcome::Suspended("work_review_required")
    );
    assert_eq!(turn, 5);
    Ok(())
}
