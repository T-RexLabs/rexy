//! Exercises child admission and parent inbox delivery across separate connections.

use harness_store::{
    ActionIntent, ActionOutcome, ContractPin, Error, EventKind, GoalKind, GoalStatus, Message,
    Retry, RunOutcome, Store, Submission, ToolPin,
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
