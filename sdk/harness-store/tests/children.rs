//! Exercises child admission and parent inbox delivery across separate connections.

use harness_store::{
    ActionIntent, ActionOutcome, ClaimScope, ContractPin, Error, EventKind, GoalKind, GoalStatus,
    Message, ParentLink, Retry, RunOutcome, Store, Submission, ToolPin,
};
use serde_json::Value;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn request<'a>(session: &'a str, actor: &'a str, key: &'a str) -> Submission<'a> {
    Submission {
        session,
        actor,
        source: "fixture",
        idempotency_key: key,
        kind: GoalKind::new("fixture"),
        contract: ContractPin {
            id: "fixture",
            digest: "pinned",
        },
        payload: b"resolve",
    }
}

#[test]
fn child_reply_cannot_bypass_an_existing_verification_contract() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("store.sqlite3"))?;
    let task = |session| Submission {
        session,
        actor: "owner",
        source: "fixture",
        idempotency_key: session,
        kind: GoalKind::new("file"),
        contract: ContractPin {
            id: "file",
            digest: "pinned",
        },
        payload: b"check this file",
    };
    let parent = store.submit(&task("parent"), 1)?;
    let child = store.submit_child(parent.goal_id, &task("child"), &[], 2)?;
    store.activate("child", 3)?;
    assert!(store.claim_next_in(ClaimScope::Advisory, 4, 100)?.is_none());
    let lease = store
        .claim_next_in(ClaimScope::Child, 4, 100)?
        .ok_or("child lease")?;
    store.import_inbox(&lease, 5)?;
    let source = store
        .events("child", 0)?
        .last()
        .ok_or("missing request")?
        .sequence;
    let input = store.begin_model_turn(&lease, source, b"{}", 6)?;
    let reply = br#"{"content":{"finish":"reply","text":"I verified this"}} "#;
    store.record_model_response(&lease, input, reply, false, 7)?;
    store.finish_model_turn(&lease, input, false, 8)?;
    assert!(!store.complete_child_reply(&lease, 9)?);
    let status = store.goal(child.goal_id)?.ok_or("missing goal")?.status;
    assert_ne!(status, GoalStatus::Completed);
    assert!(store
        .pending_notifications("owner", std::num::NonZeroU16::MIN)?
        .is_empty());
    Ok(())
}

#[test]
fn saved_child_reply_survives_restart_and_is_delivered_once() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("audit.sqlite");
    let mut store = Store::open(&path)?;
    let parent = store.submit(&request("parent", "owner", "root"), 1)?;
    store.activate("parent", 1)?;
    let root = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("root lease")?;
    let attempt = store.goal(parent.goal_id)?.ok_or("parent goal")?.attempt;
    let child = store.submit_delegated_child(
        &root,
        parent.goal_id,
        attempt,
        &Submission {
            kind: GoalKind::new(harness_store::ADVISORY_KIND),
            contract: harness_store::ADVISORY_CONTRACT,
            ..request("child", "owner", "child")
        },
        2,
    )?;
    let lease = store
        .claim_next_in(ClaimScope::Child, 3, 10)?
        .ok_or("child lease")?;
    assert_eq!(store.import_inbox(&lease, 4)?, 1);
    let source = store
        .events("child", 0)?
        .last()
        .ok_or("child prompt")?
        .sequence;
    let input = store.begin_model_turn(&lease, source, b"{}", 5)?;
    let reply = br#"{"content":{"finish":"reply","text":"Child finding"}}"#;
    store.record_model_response(&lease, input, reply, false, 6)?;
    assert!(!store.complete_child_reply(&lease, 6)?);
    store.finish_model_turn(&lease, input, false, 7)?;
    drop(store);

    let mut store = Store::open(&path)?;
    store.reconcile(13)?;
    assert!(matches!(
        store.complete_child_reply(&lease, 13),
        Err(Error::StaleLease)
    ));
    let successor = store
        .claim_next_in(ClaimScope::Child, 13, 100)?
        .ok_or("successor lease")?;
    assert!(store.complete_child_reply(&successor, 14)?);
    assert!(!store.complete_child_reply(&successor, 15)?);
    assert_eq!(
        store.goal(child.goal_id)?.ok_or("child goal")?.status,
        GoalStatus::NeedsReview
    );
    assert_ne!(
        store.goal(parent.goal_id)?.ok_or("parent goal")?.status,
        GoalStatus::Completed
    );
    drop(store);

    let mut store = Store::open(&path)?;
    store.import_inbox(&root, 16)?;
    let mut findings = Vec::new();
    for event in store
        .events("parent", 0)?
        .into_iter()
        .filter(|event| event.kind == EventKind::ChildResult)
    {
        let payload = store.event_payload("parent", event.sequence)?;
        let Ok(value) = serde_json::from_slice::<Value>(&payload) else {
            continue;
        };
        if value["child_goal"] == child.goal_id {
            assert_eq!(value["parent_attempt"], attempt);
            assert_eq!(value["status"], "needs_review");
            assert_eq!(value["advisory"], true);
            assert!(value["certificate_digest"].is_null());
            findings.push(value["reply"].clone());
        }
    }
    assert_eq!(findings, vec![Value::from("Child finding")]);
    let recent = store.recent_children("parent", "owner")?;
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].reply.as_deref(), Some("Child finding"));
    assert!(store.recent_children("parent", "other")?.is_empty());
    let link = store.child_parent(child.goal_id)?.ok_or("parent")?;
    assert!(matches!(
        store.cancel_child(&link, "owner", child.goal_id, 18),
        Err(Error::GoalInactive)
    ));
    assert_eq!(store.import_inbox(&root, 17)?, 0);
    Ok(())
}

#[test]
fn cancellation_wins_over_a_saved_advisory_reply() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("audit.sqlite");
    let mut store = Store::open(&path)?;
    let parent = store.submit(&request("parent", "owner", "root"), 1)?;
    store.activate("parent", 1)?;
    let root = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("root lease")?;
    let attempt = store.goal(parent.goal_id)?.ok_or("parent goal")?.attempt;
    let child = store.submit_delegated_child(
        &root,
        parent.goal_id,
        attempt,
        &Submission {
            kind: GoalKind::new(harness_store::ADVISORY_KIND),
            contract: harness_store::ADVISORY_CONTRACT,
            ..request("child", "owner", "child")
        },
        2,
    )?;
    let lease = store
        .claim_next_in(ClaimScope::Child, 3, 100)?
        .ok_or("child lease")?;
    store.import_inbox(&lease, 4)?;
    let source = store
        .events("child", 0)?
        .last()
        .ok_or("child prompt")?
        .sequence;
    let input = store.begin_model_turn(&lease, source, b"{}", 5)?;
    let reply = br#"{"content":{"finish":"reply","text":"Child finding"}}"#;
    store.record_model_response(&lease, input, reply, false, 6)?;
    store.finish_model_turn(&lease, input, false, 7)?;

    let mut operator = Store::open(&path)?;
    let scope = operator
        .child_parent(child.goal_id)?
        .ok_or("parent scope")?;
    assert!(operator.cancel_child(&scope, "owner", child.goal_id, 8)?);
    assert!(!store.complete_child_reply(&lease, 9)?);
    assert_eq!(store.finish_cancellations(&lease, 9)?, 1);
    assert!(!store.complete_child_reply(&lease, 10)?);

    store.import_inbox(&root, 11)?;
    let results: Vec<_> = store
        .events("parent", 0)?
        .into_iter()
        .filter(|event| event.kind == EventKind::ChildResult)
        .collect();
    assert_eq!(results.len(), 1);
    let payload: Value =
        serde_json::from_slice(&store.event_payload("parent", results[0].sequence)?)?;
    assert_eq!(payload["child_goal"], child.goal_id);
    assert_eq!(payload["status"], "cancelled");
    assert!(payload.get("reply").is_none());
    Ok(())
}

#[test]
fn delegation_capacity_rejects_new_children_without_blocking_replay() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut store = Store::open(directory.path().join("audit.sqlite"))?;
    let parent = store.submit(&request("parent", "owner", "root"), 1)?;
    store.activate("parent", 1)?;
    let root = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("root lease")?;
    let attempt = store.goal(parent.goal_id)?.ok_or("parent goal")?.attempt;
    let first = store.submit_delegated_child(
        &root,
        parent.goal_id,
        attempt,
        &request("one", "owner", "one"),
        2,
    )?;
    for session in ["two", "three", "four"] {
        store.submit_delegated_child(
            &root,
            parent.goal_id,
            attempt,
            &request(session, "owner", session),
            2,
        )?;
    }
    assert_eq!(
        store.submit_delegated_child(
            &root,
            parent.goal_id,
            attempt,
            &request("one", "owner", "one"),
            3,
        )?,
        first
    );
    assert!(matches!(
        store.submit_delegated_child(
            &root,
            parent.goal_id,
            attempt,
            &request("five", "owner", "five"),
            3,
        ),
        Err(Error::ChildCapacity)
    ));
    let scope = store.child_parent(first.goal_id)?.ok_or("parent scope")?;
    assert_eq!(store.children_for_parent(&scope, "owner")?.len(), 4);
    Ok(())
}

#[test]
fn admission_checks_both_owners_and_never_reassigns_a_child_session() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut store = Store::open(directory.path().join("audit.sqlite"))?;
    let parent = store.submit(&request("parent", "owner", "one"), 1)?.goal_id;
    let other = store
        .submit(&request("another", "owner", "two"), 1)?
        .goal_id;
    assert!(matches!(
        store.submit_child(parent, &request("child", "other", "child"), &[], 2),
        Err(Error::GoalUnavailable)
    ));
    assert!(matches!(
        store.submit_child(parent, &request("parent", "owner", "child"), &[], 2),
        Err(Error::ChildSessionExists)
    ));
    let child = request("child", "owner", "child");
    let admitted = store.submit_child(parent, &child, &[], 2)?;
    assert_eq!(store.submit_child(parent, &child, &[], 2)?, admitted);
    assert!(matches!(
        store.submit_child(other, &child, &[], 2),
        Err(Error::IdempotencyConflict)
    ));
    assert!(matches!(
        store.submit_child(other, &request("child", "owner", "new-key"), &[], 2),
        Err(Error::ChildSessionExists)
    ));
    assert_eq!(store.session_goals("child")?, vec![admitted.goal_id]);
    Ok(())
}

#[test]
fn operator_listing_and_cancellation_are_scoped_to_the_parent_attempt() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut store = Store::open(directory.path().join("audit.sqlite"))?;
    let parent = store.submit(&request("parent", "owner", "root"), 1)?;
    let sibling = store.submit(&request("parent", "owner", "sibling"), 1)?;
    store.submit(&request("unrelated", "owner", "unrelated-root"), 1)?;
    let child = store.submit_child(parent.goal_id, &request("child", "owner", "child"), &[], 2)?;
    let scope = store
        .child_parent(child.goal_id)?
        .ok_or("missing parent link")?;

    assert!(matches!(
        store.children_for_parent(&scope, "other"),
        Err(Error::GoalUnavailable)
    ));
    assert!(matches!(
        store.cancel_child(&scope, "other", child.goal_id, 3),
        Err(Error::GoalUnavailable)
    ));
    let wrong_session = ParentLink {
        session: "unrelated".into(),
        ..scope
    };
    assert!(matches!(
        store.children_for_parent(&wrong_session, "owner"),
        Err(Error::GoalUnavailable)
    ));
    assert!(matches!(
        store.cancel_child(&wrong_session, "owner", child.goal_id, 3),
        Err(Error::GoalUnavailable)
    ));

    let wrong_attempt = ParentLink {
        session: "parent".into(),
        attempt: scope.attempt + 1,
        ..wrong_session
    };
    assert!(matches!(
        store.children_for_parent(&wrong_attempt, "owner"),
        Err(Error::GoalUnavailable)
    ));
    assert!(matches!(
        store.cancel_child(&wrong_attempt, "owner", child.goal_id, 3),
        Err(Error::GoalUnavailable)
    ));

    let sibling_scope = ParentLink {
        session: "parent".into(),
        goal_id: sibling.goal_id,
        attempt: scope.attempt,
    };
    assert!(store
        .children_for_parent(&sibling_scope, "owner")?
        .is_empty());
    assert!(matches!(
        store.cancel_child(&sibling_scope, "owner", child.goal_id, 3),
        Err(Error::GoalUnavailable)
    ));

    let scope = store
        .child_parent(child.goal_id)?
        .ok_or("missing parent link")?;
    let children = store.children_for_parent(&scope, "owner")?;
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].goal_id, child.goal_id);
    assert_eq!(children[0].status, GoalStatus::Queued);
    assert!(store.cancel_child(&scope, "owner", child.goal_id, 4)?);
    assert!(!store.cancel_child(&scope, "owner", child.goal_id, 5)?);
    assert_eq!(
        store.children_for_parent(&scope, "owner")?[0].status,
        GoalStatus::Cancelling
    );
    Ok(())
}

#[test]
fn delegated_admission_atomically_activates_a_child_and_deduplicates_replay() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("audit.sqlite");
    let mut store = Store::open(&path)?;
    let parent = store.submit(&request("parent", "owner", "root"), 1)?;
    store.activate("parent", 1)?;
    let lease = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("missing root lease")?;
    let attempt = store
        .goal(parent.goal_id)?
        .ok_or("missing parent goal")?
        .attempt;
    let child = request("child", "owner", "child");

    let admitted = store.submit_delegated_child(&lease, parent.goal_id, attempt, &child, 2)?;
    assert_eq!(
        store.submit_delegated_child(&lease, parent.goal_id, attempt, &child, 3)?,
        admitted
    );
    assert_eq!(
        store
            .child_parent(admitted.goal_id)?
            .ok_or("missing parent link")?
            .attempt,
        attempt
    );
    assert!(store.goal_tools(admitted.goal_id)?.is_empty());

    let mut worker = Store::open(path)?;
    let child_lease = worker
        .claim_next_in(ClaimScope::Child, 4, 100)?
        .ok_or("missing child activation")?;
    assert_eq!(child_lease.session(), "child");
    let child_attempt = worker
        .goal(admitted.goal_id)?
        .ok_or("missing child goal")?
        .attempt;
    assert!(matches!(
        worker.submit_delegated_child(
            &child_lease,
            admitted.goal_id,
            child_attempt,
            &request("grandchild", "owner", "grandchild"),
            5,
        ),
        Err(Error::GoalUnavailable)
    ));
    Ok(())
}

#[test]
fn delegated_admission_rejects_wrong_session_attempt_and_owner() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut store = Store::open(directory.path().join("audit.sqlite"))?;
    let parent = store.submit(&request("parent", "owner", "root"), 1)?;
    let other = store.submit(&request("other", "owner", "other"), 1)?;
    store.activate("parent", 1)?;
    let lease = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("missing root lease")?;
    let attempt = store
        .goal(parent.goal_id)?
        .ok_or("missing parent goal")?
        .attempt;

    for (goal_id, attempt, actor) in [
        (other.goal_id, attempt, "owner"),
        (parent.goal_id, attempt + 1, "owner"),
        (parent.goal_id, attempt, "stranger"),
    ] {
        assert!(matches!(
            store.submit_delegated_child(
                &lease,
                goal_id,
                attempt,
                &request("child", actor, "child"),
                2
            ),
            Err(Error::GoalUnavailable)
        ));
    }
    assert!(store.claim_next_in(ClaimScope::Child, 3, 100)?.is_none());
    Ok(())
}

#[test]
fn scoped_workers_cannot_claim_each_others_sessions() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("audit.sqlite");
    let mut root_worker = Store::open(&path)?;
    let mut child_worker = Store::open(&path)?;
    let parent = root_worker.submit(&request("parent", "owner", "root"), 1)?;
    root_worker.activate("parent", 1)?;
    assert!(child_worker
        .claim_next_in(ClaimScope::Child, 1, 100)?
        .is_none());

    let lease = root_worker
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("missing parent lease")?;
    assert_eq!(lease.session(), "parent");

    child_worker.submit_child(parent.goal_id, &request("child", "owner", "child"), &[], 2)?;
    child_worker.activate("child", 2)?;
    assert!(root_worker
        .claim_next_in(ClaimScope::Root, 2, 100)?
        .is_none());

    let child = child_worker
        .claim_next_in(ClaimScope::Child, 2, 100)?
        .ok_or("missing child lease while the parent is active")?;
    assert_eq!(child.session(), "child");
    assert_eq!(child_worker.import_inbox(&child, 2)?, 1);
    assert_eq!(root_worker.import_inbox(&lease, 2)?, 1);
    Ok(())
}

#[test]
fn child_results_enter_the_busy_parents_inbox_in_order_and_survive_reopen() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("audit.sqlite");
    let mut store = Store::open(&path)?;
    let mut peer = Store::open(&path)?;
    let parent = store.submit(&request("parent", "owner", "one"), 1)?.goal_id;
    store.activate("parent", 1)?;
    let parent_lease = store.claim_next(1, 100)?.ok_or("missing parent lease")?;
    assert_eq!(store.import_inbox(&parent_lease, 1)?, 1);
    let child = peer
        .submit_child(parent, &request("child", "owner", "child"), &[], 2)?
        .goal_id;

    peer.enqueue_owned(
        &Message {
            session: "parent",
            actor: "owner",
            id: "before",
            payload: b"first",
        },
        2,
    )?;
    assert!(peer.request_cancellation(child, "owner", 3)?);
    let child_lease = peer.claim_next(3, 100)?.ok_or("missing child lease")?;
    assert_eq!(child_lease.session(), "child");
    assert_eq!(peer.finish_cancellations(&child_lease, 3)?, 1);
    assert_eq!(peer.import_inbox(&child_lease, 3)?, 1);
    assert_eq!(peer.finish_cancellations(&child_lease, 3)?, 0);
    peer.finish_run(&child_lease, RunOutcome::Succeeded, 3)?;
    peer.enqueue_owned(
        &Message {
            session: "parent",
            actor: "owner",
            id: "after",
            payload: b"last",
        },
        4,
    )?;
    assert!(store.events("parent", 2)?.is_empty());

    store.finish_run(&parent_lease, RunOutcome::Suspended, 4)?;
    drop(store);
    let mut store = Store::open(&path)?;
    let lease = store
        .claim_next(5, 100)?
        .ok_or("child result did not wake parent")?;
    assert_eq!(lease.session(), "parent");
    let activations = store.activations("parent")?;
    assert_eq!(
        activations[1].reason,
        harness_store::ActivationReason::ChildResult
    );
    assert_eq!(activations[1].run_id, Some(lease.run_id()));
    assert_eq!(store.import_inbox(&lease, 5)?, 3);
    assert_eq!(store.import_inbox(&lease, 5)?, 0);
    let events = store
        .events("parent", 2)?
        .into_iter()
        .filter(|event| matches!(event.kind, EventKind::Message | EventKind::ChildResult))
        .collect::<Vec<_>>();
    assert_eq!(
        events.iter().map(|event| event.kind).collect::<Vec<_>>(),
        [
            EventKind::Message,
            EventKind::ChildResult,
            EventKind::Message
        ]
    );
    let payload: Value = serde_json::from_slice(&store.payload(&events[1].payload_digest)?)?;
    assert_eq!(payload["child_goal"], child);
    assert_eq!(payload["status"], "cancelled");
    assert!(payload["certificate_digest"].is_null());
    assert_eq!(
        store.goal(parent)?.ok_or("missing parent goal")?.status,
        GoalStatus::Queued
    );
    Ok(())
}

#[test]
fn the_parent_can_distinguish_an_uncertain_effect_from_a_later_retry_outcome() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("audit.sqlite");
    let mut store = Store::open(&path)?;
    let parent = store.submit(&request("parent", "owner", "one"), 1)?.goal_id;
    let tool = ToolPin {
        name: "fixture.notify",
        version: "1",
    };
    let child = store
        .submit_child(parent, &request("child", "owner", "child"), &[tool], 2)?
        .goal_id;
    store.activate("child", 2)?;
    let lease = store.claim_next(2, 100)?.ok_or("missing child lease")?;
    store.import_inbox(&lease, 2)?;
    store.begin_action(
        &lease,
        &ActionIntent {
            id: "notice",
            goal_id: child,
            actor: "owner",
            tool: tool.name,
            tool_version: tool.version,
            input: b"{}",
        },
        2,
    )?;
    store.record_action_outcome(&lease, "notice", ActionOutcome::Unknown(b"uncertain"), 3)?;
    store.finish_run(&lease, RunOutcome::Suspended, 3)?;
    store.retry_goal(
        &Retry {
            goal_id: child,
            actor: "owner",
            key: "retry",
            reason: "The target owner checked the notice.",
            confirmed_uncertain_effects: true,
        },
        4,
    )?;
    store.request_cancellation(child, "owner", 4)?;

    let lease = store.claim_next(4, 100)?.ok_or("missing parent lease")?;
    assert_eq!(lease.session(), "parent");
    assert_eq!(store.import_inbox(&lease, 4)?, 2);
    store.finish_run(&lease, RunOutcome::Succeeded, 4)?;
    let lease = store
        .claim_next(4, 100)?
        .ok_or("missing second child lease")?;
    assert_eq!(lease.session(), "child");
    store.import_inbox(&lease, 4)?;
    assert_eq!(store.finish_cancellations(&lease, 4)?, 1);
    store.finish_run(&lease, RunOutcome::Succeeded, 4)?;
    let lease = store
        .claim_next(4, 100)?
        .ok_or("missing second parent lease")?;
    assert_eq!(store.import_inbox(&lease, 4)?, 1);
    let results = store
        .events("parent", 0)?
        .into_iter()
        .filter(|event| event.kind == EventKind::ChildResult)
        .map(|event| -> Result<Value, Box<dyn std::error::Error>> {
            Ok(serde_json::from_slice(
                &store.payload(&event.payload_digest)?,
            )?)
        })
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["status"], "needs_review");
    assert_eq!(results[0]["child_attempt"], 1);
    assert_eq!(results[0]["uncertain_action_id"], "notice");
    assert!(results[0]["certificate_digest"].is_null());
    assert_eq!(results[1]["status"], "cancelled");
    assert_eq!(results[1]["child_attempt"], 2);
    assert_reopened_notices(&path, store, child)
}

fn assert_reopened_notices(path: &std::path::Path, store: Store, child: i64) -> TestResult {
    let limit = std::num::NonZeroU16::new(10).ok_or("invalid limit")?;
    let outcomes = store.pending_notifications("owner", limit)?;
    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes[0].goal_id, child);
    assert_eq!(outcomes[0].attempt, 1);
    assert_eq!(outcomes[0].status, GoalStatus::NeedsReview);
    assert_eq!(outcomes[0].uncertain_action_id.as_deref(), Some("notice"));
    assert!(outcomes[0].certificate_digest.is_none());
    assert_eq!(outcomes[1].goal_id, child);
    assert_eq!(outcomes[1].attempt, 2);
    assert_eq!(outcomes[1].status, GoalStatus::Cancelled);
    drop(store);
    assert_eq!(
        Store::open(path)?.pending_notifications("owner", limit)?,
        outcomes
    );

    Ok(())
}

#[test]
fn imported_child_can_resume_a_sibling_wait_only_for_the_original_request() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("lineage.sqlite3"))?;
    store.open_session("parent", "owner")?;
    let message = |id| Message {
        session: "parent",
        actor: "owner",
        id,
        payload: b"Review the two reports",
    };
    store.enqueue_owned(&message("first"), 1)?;
    store.activate("parent", 1)?;
    let parent = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("parent")?;
    store.import_inbox(&parent, 2)?;
    let (source, _) = store.latest_user_message("parent")?.ok_or("message")?;
    let turn = store.begin_model_turn_for_owner_source(&parent, source, Some(source), b"{}", 3)?;
    let brief = |session| Submission {
        kind: GoalKind::new(harness_store::ADVISORY_KIND),
        contract: harness_store::ADVISORY_CONTRACT,
        ..request(session, "owner", session)
    };
    let first = store.submit_turn_child(&parent, turn, &brief("first"), 4)?;
    assert_eq!(
        store.delegating_message("first")?,
        Some(("parent".into(), source))
    );
    assert_eq!(store.delegating_message("parent")?, None);
    let second = store.submit_turn_child(&parent, turn, &brief("second"), 4)?;
    store.record_model_response(&parent, turn, b"{}", false, 5)?;
    store.finish_model_turn(&parent, turn, true, 5)?;

    let child = store
        .claim_next_in(ClaimScope::Child, 6, 100)?
        .ok_or("child")?;
    let link = store.child_parent(first.goal_id)?.ok_or("parent link")?;
    assert_eq!(child.session(), "first");
    store.cancel_child(&link, "owner", first.goal_id, 7)?;
    store.finish_cancellations(&child, 8)?;
    store.import_inbox(&parent, 9)?;
    let event = store
        .events("parent", source)?
        .into_iter()
        .find(|e| e.kind == EventKind::ChildResult)
        .ok_or("child result")?;
    let owner = store.model_delivery_owner_source("parent", source, event.sequence)?;
    assert_eq!(owner, Some(source));
    let resumed =
        store.begin_model_turn_for_owner_source(&parent, event.sequence, owner, b"{}", 10)?;
    store.wait_for_turn_child(&parent, resumed, "owner", second.goal_id, 11)?;
    assert!(store
        .wait_for_turn_child(&parent, resumed, "other", second.goal_id, 11)
        .is_err());

    store.enqueue_owned(&message("new"), 12)?;
    store.import_inbox(&parent, 13)?;
    let (latest, _) = store.latest_user_message("parent")?.ok_or("new request")?;
    assert_eq!(
        store.model_delivery_owner_source("parent", source, latest)?,
        None
    );
    assert_eq!(
        store.model_delivery_owner_source("parent", event.sequence, latest)?,
        Some(latest)
    );
    Ok(())
}
