//! Contract, capability, and scheduler isolation for delegated explorers.

use harness_store::{
    ClaimScope, Error, EventKind, GoalKind, GoalStatus, Lease, Message, Store, Submission, ToolPin,
    EXPLORER_CONTRACT, EXPLORER_KIND, EXPLORER_TOOLS,
};
use serde_json::Value;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn owner_turn(store: &mut Store) -> TestResult<(Lease, i64)> {
    store.open_session("parent", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "parent",
            actor: "owner",
            id: "first",
            payload: b"Explore the source tree",
        },
        1,
    )?;
    store.activate("parent", 1)?;
    let lease = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("missing parent lease")?;
    store.import_inbox(&lease, 2)?;
    let (source, _) = store
        .latest_user_message("parent")?
        .ok_or("missing owner message")?;
    let turn = store.begin_model_turn_for_owner_source(&lease, source, Some(source), b"{}", 3)?;
    Ok((lease, turn))
}

fn request(payload: &[u8]) -> Submission<'_> {
    Submission {
        actor: "owner",
        session: "explorer",
        source: "subagent.spawn",
        idempotency_key: "explore-once",
        kind: GoalKind::new(EXPLORER_KIND),
        contract: EXPLORER_CONTRACT,
        payload,
    }
}

#[test]
fn explorer_admission_pins_only_its_read_tools_and_replays() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    let (lease, turn) = owner_turn(&mut store)?;
    let root_tool = ToolPin {
        name: "root.edit",
        version: "1",
    };
    store.pin_session_tools("parent", "owner", &[root_tool])?;
    let request = request(br#"{"scope":"src"}"#);
    let admission = store.submit_turn_explorer(&lease, turn, &request, 4)?;
    drop(store);

    let mut store = Store::open(&path)?;
    assert_eq!(
        store.submit_turn_explorer(&lease, turn, &request, 5)?,
        admission
    );
    assert_eq!(
        store.explorer_request("explorer")?.as_deref(),
        Some(request.payload)
    );
    assert!(store.explorer_request("parent")?.is_none());
    store.pin_owned_session_tools("owner", &[root_tool])?;
    let pins = store.session_tools("explorer")?;
    assert!(store.goal_tools(admission.goal_id)?.is_empty());
    assert_eq!(pins.len(), EXPLORER_TOOLS.len());
    for tool in EXPLORER_TOOLS {
        assert!(pins
            .iter()
            .any(|pin| pin.name == tool.name && pin.version == tool.version));
    }
    assert!(store.claim_next_in(ClaimScope::Root, 6, 100)?.is_none());
    assert!(store.claim_next_in(ClaimScope::Advisory, 6, 100)?.is_none());
    let explorer = store
        .claim_next_in(ClaimScope::Explorer, 6, 100)?
        .ok_or("missing explorer lease")?;
    assert_eq!(explorer.session(), "explorer");
    Ok(())
}

#[test]
fn explorer_replay_cannot_change_the_selected_tool_subset() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("history.sqlite3"))?;
    let (lease, turn) = owner_turn(&mut store)?;
    let request = request(b"scope");
    let subset = &EXPLORER_TOOLS[..1];
    let admitted = store.submit_turn_explorer_with_tools(&lease, turn, &request, subset, 4)?;

    assert_eq!(
        store.submit_turn_explorer_with_tools(&lease, turn, &request, subset, 5)?,
        admitted
    );
    assert!(matches!(
        store.submit_turn_explorer(&lease, turn, &request, 6),
        Err(Error::IdempotencyConflict)
    ));
    assert!(matches!(
        store.submit_turn_explorer_with_tools(&lease, turn, &request, &[], 6),
        Err(Error::IdempotencyConflict)
    ));
    let pins = store.session_tools("explorer")?;
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].name, subset[0].name);
    assert_eq!(pins[0].version, subset[0].version);
    Ok(())
}

#[test]
fn explorer_rejects_unrecognized_or_duplicate_pins_before_admission() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("history.sqlite3"))?;
    let (lease, turn) = owner_turn(&mut store)?;
    let request = request(b"scope");
    let read = EXPLORER_TOOLS[0];
    let wrong_version = ToolPin {
        name: read.name,
        version: "invalid",
    };
    for tools in [[read, read], [read, wrong_version]] {
        assert!(matches!(
            store.submit_turn_explorer_with_tools(&lease, turn, &request, &tools, 4),
            Err(Error::InvalidInput("explorer tool pins"))
        ));
        assert!(store.explorer_request("explorer")?.is_none());
    }
    store.submit_turn_explorer_with_tools(&lease, turn, &request, &[], 5)?;
    assert!(store.session_tools("explorer")?.is_empty());
    Ok(())
}

#[test]
fn explorer_rejects_replay_with_a_different_scope() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("history.sqlite3"))?;
    let (lease, turn) = owner_turn(&mut store)?;
    store.submit_turn_explorer(&lease, turn, &request(br#"{"scope":"src"}"#), 4)?;

    assert!(matches!(
        store.submit_turn_explorer(&lease, turn, &request(br#"{"scope":"."}"#), 5),
        Err(Error::IdempotencyConflict)
    ));
    Ok(())
}

fn save_reply(store: &mut Store, lease: &Lease) -> TestResult {
    assert_eq!(store.import_inbox(lease, 6)?, 1);
    let source = store
        .events("explorer", 0)?
        .last()
        .ok_or("explorer prompt")?
        .sequence;
    let input = store.begin_model_turn(lease, source, b"{}", 7)?;
    let reply = br#"{"content":{"finish":"reply","text":"Explorer finding"}}"#;
    store.record_model_response(lease, input, reply, false, 8)?;
    store.finish_model_turn(lease, input, false, 9)?;
    Ok(())
}

fn parent_result(store: &mut Store, lease: &Lease) -> TestResult<Value> {
    store.import_inbox(lease, 20)?;
    let results: Vec<_> = store
        .events("parent", 0)?
        .into_iter()
        .filter(|event| event.kind == EventKind::ChildResult)
        .collect();
    assert_eq!(results.len(), 1);
    let bytes = store.event_payload("parent", results[0].sequence)?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[test]
fn accepted_steering_prevents_delivery_of_an_earlier_reply() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    let (parent, turn) = owner_turn(&mut store)?;
    let explorer = store.submit_turn_explorer(&parent, turn, &request(b"scope"), 4)?;
    let worker = store
        .claim_next_in(ClaimScope::Explorer, 5, 100)?
        .ok_or("missing explorer lease")?;
    save_reply(&mut store, &worker)?;

    let instruction = "Focus on the scheduler";
    assert!(matches!(
        store.steer_turn_child(
            &parent,
            turn,
            "another-owner",
            explorer.goal_id,
            instruction,
            10
        ),
        Err(Error::GoalUnavailable)
    ));
    assert!(store.steer_turn_child(&parent, turn, "owner", explorer.goal_id, instruction, 10)?);
    drop(store);

    let mut store = Store::open(&path)?;
    assert!(!store.steer_turn_child(&parent, turn, "owner", explorer.goal_id, instruction, 11)?);
    assert!(matches!(
        store.steer_turn_child(&parent, turn, "owner", explorer.goal_id, "different", 11),
        Err(Error::IdempotencyConflict)
    ));
    assert!(!store.complete_child_reply(&worker, 12)?);
    assert_eq!(store.import_inbox(&worker, 13)?, 1);
    assert!(!store.complete_child_reply(&worker, 14)?);

    let (source, _) = store
        .latest_user_message("explorer")?
        .ok_or("missing steer")?;
    assert_eq!(
        store.event_payload("explorer", source)?,
        instruction.as_bytes()
    );
    let reply = br#"{"content":{"finish":"reply","text":"Scheduler finding"}}"#;
    let omitted = store.begin_model_turn(&worker, source, br#"{"messages":[]}"#, 15)?;
    store.record_model_response(&worker, omitted, reply, false, 16)?;
    store.finish_model_turn(&worker, omitted, false, 17)?;
    assert!(!store.complete_child_reply(&worker, 18)?);

    let projected = serde_json::to_vec(&serde_json::json!({"messages": [{
        "sequence": source,
        "kind": "message",
        "text": instruction,
        "truncated": false,
    }]}))?;
    let input = store.begin_model_turn(&worker, source, &projected, 19)?;
    store.record_model_response(&worker, input, reply, false, 20)?;
    store.finish_model_turn(&worker, input, false, 21)?;
    assert!(store.complete_child_reply(&worker, 22)?);
    assert!(!store.complete_child_reply(&worker, 23)?);
    assert_eq!(
        parent_result(&mut store, &parent)?["reply"],
        "Scheduler finding"
    );
    Ok(())
}

#[test]
fn steering_accepted_before_run_close_wakes_the_successor() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    let (parent, input) = owner_turn(&mut store)?;
    let explorer = store.submit_turn_explorer(&parent, input, &request(b"scope"), 4)?;
    let worker = store
        .claim_next_in(ClaimScope::Explorer, 5, 100)?
        .ok_or("missing explorer lease")?;
    save_reply(&mut store, &worker)?;
    assert_eq!(store.import_inbox(&worker, 10)?, 0);

    let instruction = "Inspect the scheduler after restart";
    let mut sender = Store::open(&path)?;
    assert!(sender.steer_turn_child(&parent, input, "owner", explorer.goal_id, instruction, 11)?);
    assert!(!store.complete_child_reply(&worker, 12)?);
    store.finish_run(&worker, harness_store::RunOutcome::Succeeded, 13)?;
    drop(store);

    let mut reopened = Store::open(&path)?;
    let successor = reopened
        .claim_next_in(ClaimScope::Explorer, 14, 100)?
        .ok_or("late steering lost its wakeup")?;
    assert_eq!(reopened.import_inbox(&successor, 15)?, 1);
    assert_eq!(reopened.import_inbox(&successor, 16)?, 0);
    let (_, bytes) = reopened
        .latest_user_message("explorer")?
        .ok_or("missing instruction")?;
    assert_eq!(bytes, instruction.as_bytes());
    assert!(!reopened.complete_child_reply(&successor, 17)?);
    Ok(())
}

#[test]
fn steering_budget_counts_only_new_instructions() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("history.sqlite3"))?;
    let (parent, mut input) = owner_turn(&mut store)?;
    let explorer = store.submit_turn_explorer(&parent, input, &request(b"scope"), 4)?;
    let (source, _) = store
        .latest_user_message("parent")?
        .ok_or("missing brief")?;
    let oversized = "é".repeat(513);
    for invalid in [" \t", &oversized] {
        assert!(matches!(
            store.steer_turn_child(&parent, input, "owner", explorer.goal_id, invalid, 5),
            Err(Error::InvalidInput("sub-agent steering instruction"))
        ));
    }

    for number in 1..=4 {
        let instruction = format!("Instruction {number}");
        assert!(store.steer_turn_child(
            &parent,
            input,
            "owner",
            explorer.goal_id,
            &instruction,
            6
        )?);
        assert!(!store.steer_turn_child(
            &parent,
            input,
            "owner",
            explorer.goal_id,
            &instruction,
            6
        )?);
        store.record_model_response(&parent, input, b"{}", false, 7)?;
        store.finish_model_turn(&parent, input, false, 8)?;
        input = store.begin_model_turn_for_owner_source(&parent, source, Some(source), b"{}", 9)?;
    }
    assert!(matches!(
        store.steer_turn_child(&parent, input, "owner", explorer.goal_id, "Fifth", 10),
        Err(Error::InvalidInput("sub-agent steering budget exhausted"))
    ));
    let worker = store
        .claim_next_in(ClaimScope::Explorer, 11, 100)?
        .ok_or("missing worker")?;
    assert_eq!(
        store.import_inbox(&worker, 12)?,
        5,
        "brief plus four instructions"
    );
    Ok(())
}

#[test]
fn waiting_parent_releases_its_lease_and_wakes_on_result_after_restart() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    let (parent, turn) = owner_turn(&mut store)?;
    let explorer = store.submit_turn_explorer(&parent, turn, &request(b"scope"), 4)?;
    let deadline = store.wait_for_turn_child(&parent, turn, "owner", explorer.goal_id, 5)?;
    assert_eq!(deadline, 30_005);
    assert_eq!(
        store.wait_for_turn_child(&parent, turn, "owner", explorer.goal_id, 6)?,
        deadline
    );
    store.record_model_response(&parent, turn, b"{}", false, 7)?;
    store.finish_model_turn(&parent, turn, true, 8)?;
    assert!(store.suspend_for_turn_child(&parent, turn, 9)?);
    drop(store);

    let mut store = Store::open(&path)?;
    store.reconcile(10)?;
    assert!(store.claim_next_in(ClaimScope::Root, 10, 100)?.is_none());
    let worker = store
        .claim_next_in(ClaimScope::Explorer, 10, 100)?
        .ok_or("explorer lease")?;
    assert_eq!(store.finish_cancellations(&worker, 11)?, 0);
    let link = store.child_parent(explorer.goal_id)?.ok_or("parent link")?;
    assert!(store.cancel_child(&link, "owner", explorer.goal_id, 12)?);
    assert_eq!(store.finish_cancellations(&worker, 13)?, 1);

    let parent = store
        .claim_next_in(ClaimScope::Root, 14, 100)?
        .ok_or("parent wake")?;
    let result = parent_result(&mut store, &parent)?;
    assert_eq!(result["child_goal"], explorer.goal_id);
    assert_eq!(result["status"], "cancelled");
    assert!(!store.suspend_for_turn_child(&parent, turn, 21)?);
    assert_eq!(store.import_inbox(&parent, 22)?, 0);
    Ok(())
}

fn backend_request() -> Submission<'static> {
    Submission {
        session: "backend",
        idempotency_key: "explore-backend",
        ..request(b"backend")
    }
}

#[test]
fn sibling_waits_share_a_deadline_and_resume_only_after_both_results() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    let (parent, turn) = owner_turn(&mut store)?;
    let first = store.submit_turn_explorer(&parent, turn, &request(b"frontend"), 4)?;
    let frontend = store
        .claim_next_in(ClaimScope::Explorer, 4, 100)?
        .ok_or("frontend")?;
    let second = store.submit_turn_explorer(&parent, turn, &backend_request(), 4)?;
    let deadline = store.wait_for_turn_child(&parent, turn, "owner", first.goal_id, 5)?;
    assert_eq!(deadline, 30_005);
    for id in [second.goal_id, first.goal_id, second.goal_id] {
        assert_eq!(
            store.wait_for_turn_child(&parent, turn, "owner", id, 6)?,
            deadline
        );
    }
    store.record_model_response(&parent, turn, b"{}", false, 7)?;
    store.finish_model_turn(&parent, turn, true, 8)?;

    // The second result reaches the inbox between import and suspension.
    let link = store.child_parent(second.goal_id)?.ok_or("parent link")?;
    let backend = store
        .claim_next_in(ClaimScope::Explorer, 9, 100)?
        .ok_or("backend")?;
    assert!(store.cancel_child(&link, "owner", second.goal_id, 10)?);
    assert_eq!(store.finish_cancellations(&backend, 11)?, 1);
    assert!(store.suspend_for_turn_child(&parent, turn, 12)?);
    let parent = store
        .claim_next_in(ClaimScope::Root, 13, 100)?
        .ok_or("second result")?;
    assert_eq!(
        parent_result(&mut store, &parent)?["child_goal"],
        second.goal_id
    );
    assert!(store.suspend_for_turn_child(&parent, turn, 21)?);
    drop(store);

    let mut store = Store::open(&path)?;
    store.reconcile(22)?;
    assert!(store.claim_next_in(ClaimScope::Root, 22, 100)?.is_none());
    assert!(store.cancel_child(&link, "owner", first.goal_id, 23)?);
    assert_eq!(store.finish_cancellations(&frontend, 24)?, 1);
    let parent = store
        .claim_next_in(ClaimScope::Root, 25, 100)?
        .ok_or("first result")?;
    assert_eq!(store.import_inbox(&parent, 26)?, 1);
    assert!(!store.suspend_for_turn_child(&parent, turn, 27)?);
    assert_eq!(store.import_inbox(&parent, 28)?, 0);
    Ok(())
}

#[test]
fn shared_wait_times_out_without_cancelling_either_explorer() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("history.sqlite3"))?;
    let (parent, turn) = owner_turn(&mut store)?;
    let explorer = store.submit_turn_explorer(&parent, turn, &request(b"scope"), 4)?;
    let sibling = store.submit_turn_explorer(&parent, turn, &backend_request(), 4)?;
    let deadline = store.wait_for_turn_child(&parent, turn, "owner", explorer.goal_id, 5)?;
    store.wait_for_turn_child(&parent, turn, "owner", sibling.goal_id, 6)?;
    store.record_model_response(&parent, turn, b"{}", false, 6)?;
    store.finish_model_turn(&parent, turn, true, 7)?;
    assert!(store.suspend_for_turn_child(&parent, turn, 8)?);

    assert!(store
        .claim_next_in(ClaimScope::Root, deadline - 1, 100)?
        .is_none());
    let parent = store
        .claim_next_in(ClaimScope::Root, deadline, 100)?
        .ok_or("timeout wake")?;
    assert_eq!(store.import_inbox(&parent, deadline)?, 0);
    assert!(!store.suspend_for_turn_child(&parent, turn, deadline)?);
    for id in [explorer.goal_id, sibling.goal_id] {
        assert_eq!(
            store.goal(id)?.ok_or("explorer goal")?.status,
            GoalStatus::Queued
        );
    }
    Ok(())
}

#[test]
fn explorer_reply_survives_restart_and_is_delivered_once() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    let (parent, turn) = owner_turn(&mut store)?;
    let admission = store.submit_turn_explorer(&parent, turn, &request(b"scope"), 4)?;
    let explorer = store
        .claim_next_in(ClaimScope::Explorer, 5, 10)?
        .ok_or("explorer lease")?;
    save_reply(&mut store, &explorer)?;
    drop(store);

    let mut store = Store::open(&path)?;
    store.reconcile(15)?;
    assert!(matches!(
        store.complete_child_reply(&explorer, 15),
        Err(Error::StaleLease)
    ));
    let successor = store
        .claim_next_in(ClaimScope::Explorer, 15, 100)?
        .ok_or("successor lease")?;
    assert!(store.complete_child_reply(&successor, 16)?);
    assert!(!store.complete_child_reply(&successor, 17)?);
    assert_eq!(
        store
            .goal(admission.goal_id)?
            .ok_or("explorer goal")?
            .status,
        GoalStatus::NeedsReview
    );
    let link = store
        .child_parent(admission.goal_id)?
        .ok_or("parent scope")?;
    assert!(matches!(
        store.cancel_child(&link, "owner", admission.goal_id, 18),
        Err(Error::GoalInactive)
    ));
    assert!(matches!(
        store.cancel_turn_child(&parent, turn, "owner", admission.goal_id, 18),
        Err(Error::GoalInactive)
    ));
    drop(store);

    let mut store = Store::open(&path)?;
    let result = parent_result(&mut store, &parent)?;
    assert_eq!(result["child_goal"], admission.goal_id);
    assert_eq!(result["parent_attempt"], 1);
    assert_eq!(result["status"], "needs_review");
    assert_eq!(result["reply"], "Explorer finding");
    assert_eq!(store.import_inbox(&parent, 21)?, 0);
    Ok(())
}

#[test]
fn cancellation_wins_over_a_saved_explorer_reply() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    let (parent, turn) = owner_turn(&mut store)?;
    let admission = store.submit_turn_explorer(&parent, turn, &request(b"scope"), 4)?;
    let explorer = store
        .claim_next_in(ClaimScope::Explorer, 5, 100)?
        .ok_or("explorer lease")?;
    save_reply(&mut store, &explorer)?;

    let mut controller = Store::open(&path)?;
    assert!(controller.cancel_turn_child(&parent, turn, "owner", admission.goal_id, 10)?);
    assert!(!controller.cancel_turn_child(&parent, turn, "owner", admission.goal_id, 11)?);
    assert!(!store.complete_child_reply(&explorer, 11)?);
    assert_eq!(store.finish_cancellations(&explorer, 12)?, 1);
    assert!(!store.complete_child_reply(&explorer, 13)?);

    let result = parent_result(&mut store, &parent)?;
    assert_eq!(result["child_goal"], admission.goal_id);
    assert_eq!(result["status"], "cancelled");
    assert!(result.get("reply").is_none());
    assert_eq!(store.import_inbox(&parent, 21)?, 0);
    Ok(())
}

#[test]
fn waits_and_cancellation_reject_another_owner_source_in_the_same_session() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("history.sqlite3"))?;
    let (parent, first_turn) = owner_turn(&mut store)?;
    let first = store.submit_turn_explorer(&parent, first_turn, &request(b"scope"), 4)?;
    store.record_model_response(&parent, first_turn, b"{}", false, 5)?;
    store.finish_model_turn(&parent, first_turn, false, 6)?;

    store.enqueue_owned(
        &Message {
            session: "parent",
            actor: "owner",
            id: "second",
            payload: b"A different question",
        },
        7,
    )?;
    store.import_inbox(&parent, 8)?;
    let (source, _) = store
        .latest_user_message("parent")?
        .ok_or("second message")?;
    let second_turn =
        store.begin_model_turn_for_owner_source(&parent, source, Some(source), b"{}", 9)?;
    let second_request = Submission {
        session: "other-explorer",
        idempotency_key: "explore-again",
        ..request(b"scope")
    };
    let second = store.submit_turn_explorer(&parent, second_turn, &second_request, 10)?;

    assert!(matches!(
        store.wait_for_turn_child(&parent, second_turn, "owner", first.goal_id, 11),
        Err(Error::GoalUnavailable)
    ));
    assert!(matches!(
        store.wait_for_turn_child(&parent, second_turn, "someone-else", second.goal_id, 11),
        Err(Error::GoalUnavailable)
    ));

    assert!(matches!(
        store.cancel_turn_child(&parent, second_turn, "owner", first.goal_id, 11),
        Err(Error::GoalUnavailable)
    ));
    assert!(matches!(
        store.cancel_turn_child(&parent, second_turn, "someone-else", second.goal_id, 12),
        Err(Error::GoalUnavailable)
    ));
    assert!(matches!(
        store.cancel_turn_child(&parent, second_turn, "owner", second.goal_id, 102),
        Err(Error::StaleLease)
    ));
    assert!(store.cancel_turn_child(&parent, second_turn, "owner", second.goal_id, 13)?);
    assert_eq!(
        store.goal(first.goal_id)?.ok_or("first goal")?.status,
        GoalStatus::Queued
    );
    Ok(())
}

#[test]
fn an_imported_owner_message_interrupts_the_parent_wait() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("history.sqlite3"))?;
    let (parent, turn) = owner_turn(&mut store)?;
    let explorer = store.submit_turn_explorer(&parent, turn, &request(b"scope"), 4)?;
    let sibling = store.submit_turn_explorer(&parent, turn, &backend_request(), 4)?;
    store.wait_for_turn_child(&parent, turn, "owner", explorer.goal_id, 5)?;
    store.wait_for_turn_child(&parent, turn, "owner", sibling.goal_id, 6)?;
    store.record_model_response(&parent, turn, b"{}", false, 6)?;
    store.finish_model_turn(&parent, turn, true, 7)?;
    assert!(store.suspend_for_turn_child(&parent, turn, 8)?);

    store.enqueue_owned(
        &Message {
            session: "parent",
            actor: "owner",
            id: "redirect",
            payload: b"Change the priority",
        },
        9,
    )?;
    store.activate("parent", 10)?;
    let parent = store
        .claim_next_in(ClaimScope::Root, 11, 100)?
        .ok_or("owner wake")?;
    assert_eq!(store.import_inbox(&parent, 12)?, 1);
    assert!(!store.suspend_for_turn_child(&parent, turn, 13)?);
    for id in [explorer.goal_id, sibling.goal_id] {
        assert_eq!(
            store.goal(id)?.ok_or("explorer goal")?.status,
            GoalStatus::Queued
        );
    }
    Ok(())
}
