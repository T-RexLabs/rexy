use super::{
    enqueue, report, review, session_roadmap, state, tasks, update, Fixture, Gateway, Limits,
    Outcome, Probe, Request, Response, Store, TestResult, Worker, READ, SESSION,
};
use harness_runtime::{
    model::{work_review::GoalChange, Content},
    worker::RoadmapTracker,
};
use serde_json::{json, Value};

struct Conversation {
    db: Store,
    gateway: Gateway<'static>,
    time: i64,
    _root: tempfile::TempDir,
}

impl Conversation {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let mut db = Store::open(root.path().join("session.sqlite"))?;
        db.open_session(SESSION, "owner")?;
        db.pin_session_tools(SESSION, "owner", &[READ])?;
        let mut gateway = Gateway::new();
        gateway.set_host_status(json!({"workspace_mode":"work"}));
        gateway.register_turn_tool(Fixture(READ))?;
        Ok(Self {
            db,
            gateway,
            time: 0,
            _root: root,
        })
    }

    fn send(
        &mut self,
        message: &str,
        mut answer: impl FnMut(usize, &Request) -> Response,
    ) -> TestResult {
        self.time += 2;
        enqueue(
            &mut self.db,
            &self.time.to_string(),
            message.as_bytes(),
            self.time,
        )?;
        let mut step = 0;
        let mut provider = Probe(|request: &Request| {
            step += 1;
            assert!(step <= 6, "unexpected turn for {message}");
            answer(step, request)
        });
        let result = Worker::new(Limits::default())?
            .with_continuous_context()
            .run_next(&mut self.db, &mut provider, &mut self.gateway, &|| {
                self.time + 1
            })?;
        assert_eq!(result, Outcome::Finished, "{message}");
        Ok(())
    }

    fn propose(&mut self, title: &str) -> TestResult {
        self.send(&format!("Plan {title}"), |step, _| {
            assert!(step <= 2);
            if step == 2 {
                return report();
            }
            let mut answer = update(None, Some(tasks(0..3)), false);
            if let Content::Work { progress, .. } = &mut answer.content {
                progress.objective = title.into();
                progress.goal_change = Some(Box::new(GoalChange {
                    proposed: true,
                    ..GoalChange::default()
                }));
            }
            answer
        })
    }

    fn current(&self) -> Result<Value, Box<dyn std::error::Error>> {
        session_roadmap(&self.db, SESSION, None)?.ok_or_else(|| "missing goal".into())
    }
}

#[test]
fn proposed_work_waits_for_a_conversational_go_ahead_and_survives_questions() -> TestResult {
    let mut chat = Conversation::new()?;
    chat.gateway
        .set_host_status(json!({"workspace_mode":"plan"}));
    chat.propose("Daily development")?;
    let plan = chat.current()?;
    assert_eq!(plan["proposed"], true);
    for question in ["Where are we?", "Pause.", "What about startup performance?"] {
        chat.send(question, |step, request| {
            assert_eq!(step, 1);
            assert_eq!(state(request)["roadmap"], plan);
            assert_eq!(state(request)["goal_proposals_available"], false);
            assert_eq!(state(request)["host"]["workspace_mode"], "plan");
            report()
        })?;
    }
    chat.gateway
        .set_host_status(json!({"workspace_mode":"work"}));
    chat.send("Let's make it happen.", |step, request| match step {
        2 => {
            assert!(request
                .messages
                .iter()
                .any(|m| m.kind == "work_review_required"));
            update(None, Some(tasks(0..3)), true)
        }
        3 => update(None, Some(review(request, 0..3, false)), false),
        _ => report(),
    })?;
    let goal = chat.current()?;
    assert_eq!(goal["source"], plan["source"]);
    assert_ne!(goal["proposed"], true);
    assert_eq!(goal["tasks"][2]["status"], "done");
    Ok(())
}

#[test]
fn a_named_switch_restores_the_original_goal_and_keeps_other_work_separate() -> TestResult {
    let mut chat = Conversation::new()?;
    chat.propose("Startup")?;
    let original = chat.current()?;
    chat.propose("Draft recovery")?;
    let other = chat.current()?;
    chat.send("Go back to startup.", |step, request| {
        let work = state(request);
        assert_eq!(work["roadmap"]["source"], original["source"]);
        assert_eq!(work["other_goals"][0]["objective"], "Draft recovery");
        match step {
            1 => update(None, Some(tasks(0..3)), true),
            2 => update(None, Some(review(request, 0..3, false)), false),
            _ => report(),
        }
    })?;
    assert_eq!(chat.current()?["source"], original["source"]);
    assert_eq!(
        session_roadmap(&chat.db, SESSION, other["source"].as_i64())?,
        Some(other)
    );
    Ok(())
}

#[test]
fn a_text_reply_keeps_the_selected_goal_across_replay() -> TestResult {
    let mut chat = Conversation::new()?;
    chat.propose("Startup")?;
    chat.send("Continue", |step, request| match step {
        1 => update(None, Some(tasks(0..3)), true),
        2 => update(None, Some(review(request, 0..3, false)), false),
        _ => report(),
    })?;
    let original = chat.current()?;
    chat.propose("Draft recovery")?;
    let mut tracker = RoadmapTracker::default();
    assert!(tracker
        .summary(&chat.db, SESSION)?
        .is_some_and(|s| s.objective == "Draft recovery"));
    chat.send("Go back to startup.", |step, _| {
        assert_eq!(step, 1);
        report()
    })?;
    assert_eq!(chat.current()?, original);
    assert!(tracker
        .summary(&chat.db, SESSION)?
        .is_some_and(|s| s.objective == "Startup"));
    chat.send("Where are we?", |_, request| {
        assert_eq!(state(request)["roadmap"], original);
        report()
    })?;
    Ok(())
}

#[test]
fn a_scope_revision_carries_the_owners_words_and_preserves_task_ids() -> TestResult {
    let mut chat = Conversation::new()?;
    chat.propose("Startup")?;
    let source = chat.current()?["source"].as_i64();
    let mut tracker = RoadmapTracker::default();
    assert!(tracker
        .summary(&chat.db, SESSION)?
        .is_some_and(|s| s.proposed));
    let message = "Add task 3 and do it first. Leave task 0 for later and drop task 1.";
    chat.send(message, |step, request| match step {
        1 => {
            let mut answer = update(None, Some(tasks(3..4)), true);
            if let Content::Work { progress, .. } = &mut answer.content {
                progress.goal_change = Some(Box::new(GoalChange {
                    instruction: message.into(),
                    first: vec![3],
                    defer: vec![0],
                    remove: vec![1],
                    ..GoalChange::default()
                }));
            }
            answer
        }
        2 => {
            let goal = &state(request)["roadmap"];
            assert_eq!(goal["priority"], json!([3]));
            assert_eq!(goal["tasks"][0]["scope"], "deferred");
            assert_eq!(goal["tasks"][1]["scope"], "removed");
            assert_eq!(goal["tasks"][3]["id"], 3);
            update(None, Some(review(request, 2..4, false)), false)
        }
        _ => report(),
    })?;
    let summary = tracker.summary(&chat.db, SESSION)?.ok_or("no summary")?;
    assert_eq!((summary.done, summary.total, summary.deferred), (2, 2, 1));
    let restore = "Bring task 0 back.";
    chat.send(restore, |step, request| match step {
        1 => {
            let mut answer = update(source, None, true);
            if let Content::Work { progress, .. } = &mut answer.content {
                progress.goal_change = Some(Box::new(GoalChange {
                    instruction: restore.into(),
                    restore: vec![0],
                    ..GoalChange::default()
                }));
            }
            answer
        }
        2 => update(None, Some(review(request, 0..1, false)), false),
        _ => report(),
    })?;
    let after = chat.current()?;
    assert_eq!(after["tasks"][0]["status"], "done");
    assert_eq!(after["tasks"][1]["scope"], "removed");
    assert!(tracker.summary(&chat.db, "another-session")?.is_none());
    assert!(tracker
        .summary(&chat.db, SESSION)?
        .is_some_and(|s| s.done == 3));
    Ok(())
}

#[test]
fn continue_cannot_silently_discard_work() -> TestResult {
    let mut chat = Conversation::new()?;
    chat.propose("Startup")?;
    chat.send("Continue.", |step, request| match step {
        1 => {
            let mut answer = update(None, None, true);
            if let Content::Work { progress, .. } = &mut answer.content {
                progress.goal_change = Some(Box::new(GoalChange {
                    instruction: "Continue.".into(),
                    remove: vec![0, 1, 2],
                    ..GoalChange::default()
                }));
            }
            answer
        }
        3 => {
            assert!(request
                .messages
                .iter()
                .any(|m| m.kind == "work_review_required"));
            update(None, Some(review(request, 0..3, false)), false)
        }
        _ => report(),
    })?;
    assert_eq!(chat.current()?["tasks"][0]["status"], "done");
    Ok(())
}

#[test]
fn revising_a_proposal_preserves_the_discussion_until_approval() -> TestResult {
    let mut chat = Conversation::new()?;
    chat.propose("Startup")?;
    let message = "Plan only. Postpone the last task.";
    chat.send(message, |step, _| {
        assert!(step <= 2);
        if step == 2 {
            return report();
        }
        let mut answer = update(None, None, false);
        if let Content::Work { progress, .. } = &mut answer.content {
            progress.goal_change = Some(Box::new(GoalChange {
                instruction: message.into(),
                defer: vec![2],
                proposed: true,
                ..GoalChange::default()
            }));
        }
        answer
    })?;
    let plan = chat.current()?;
    assert_eq!(plan["proposed"], true);
    assert_eq!(plan["tasks"][2]["scope"], "deferred");
    Ok(())
}

#[test]
fn restoring_blocked_work_reopens_it_before_the_reply() -> TestResult {
    let mut chat = Conversation::new()?;
    super::start(&mut chat.db, &mut chat.gateway)?;
    chat.time = 2;
    for (message, restore) in [("Defer the last task.", false), ("Bring it back.", true)] {
        chat.send(message, |step, request| match step {
            1 => {
                let mut answer = update(None, None, restore);
                if let Content::Work { progress, .. } = &mut answer.content {
                    let mut change = GoalChange {
                        instruction: message.into(),
                        ..GoalChange::default()
                    };
                    if restore {
                        change.restore.push(11);
                    } else {
                        change.defer.push(11);
                    }
                    progress.goal_change = Some(Box::new(change));
                }
                answer
            }
            2 if restore => {
                assert_eq!(state(request)["roadmap"]["tasks"][11]["status"], "pending");
                update(None, Some(review(request, 11..12, false)), false)
            }
            _ => report(),
        })?;
    }
    assert_eq!(chat.current()?["tasks"][11]["status"], "done");
    Ok(())
}
