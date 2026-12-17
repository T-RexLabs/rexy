use super::*;
use harness_store::{Lease, Message, Store};

fn history() -> Result<(Store, Lease), crate::Failure> {
    let mut store = Store::open(":memory:")?;
    store.open_session("main", crate::app::ACTOR)?;
    store.enqueue_owned(
        &Message {
            session: "main",
            actor: crate::app::ACTOR,
            id: "prior",
            payload: b"Publish the release.",
        },
        1,
    )?;
    store.activate("main", 1)?;
    let lease = store.claim_next(2, 1000)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 3)?;
    let source = store.event_cursor("main")?;
    let prior = store.begin_model_turn(&lease, source, b"{}", 4)?;
    store.record_model_response(&lease, prior, b"{}", false, 5)?;
    store.finish_model_turn(&lease, prior, false, 6)?;
    Ok((store, lease))
}

fn deliver(store: &mut Store, lease: &Lease, id: &str, text: &str) -> Result<i64, crate::Failure> {
    store.enqueue_owned(
        &Message {
            session: "main",
            actor: crate::app::ACTOR,
            id,
            payload: text.as_bytes(),
        },
        3,
    )?;
    store.import_inbox(lease, 4)?;
    Ok(store.event_cursor("main")?)
}

fn focused_test() -> Result<Arguments, &'static str> {
    Arguments::parse(&json!({"argv":["cargo", "test", "--lib", "focused"], "preview":false}))
}

#[test]
fn review_retains_original_scope_after_tool_traffic() -> Result<(), crate::Failure> {
    let (mut store, lease) = history()?;
    let original = "Fix the bug and run focused tests.";
    deliver(&mut store, &lease, "current", original)?;
    let steer = "I will run the final host gate.";
    let latest = deliver(&mut store, &lease, "steer", steer)?;
    let traffic: Vec<_> = (1..=12)
        .map(|offset| model::Message {
            sequence: latest + offset,
            kind: "tool_result".into(),
            text: "source excerpt".into(),
            goal_id: None,
            truncated: false,
            action_id: None,
            action_state: None,
        })
        .collect();
    let input = review_input(&store, "main", latest + 13, &traffic, &focused_test()?)
        .ok_or("missing input")?;
    assert_eq!(input["request"], original);
    assert_eq!(input["steering"], json!([steer]));
    assert_eq!(input["context"].as_array().map(Vec::len), Some(10));
    assert!(!input.to_string().contains("Publish the release"));
    Ok(())
}

#[test]
fn oversized_instruction_cannot_be_reviewed_partially() -> Result<(), crate::Failure> {
    let (mut store, lease) = history()?;
    let text = format!("{}Do not run tests.", "x".repeat(4096));
    let latest = deliver(&mut store, &lease, "current", &text)?;
    assert!(review_input(&store, "main", latest + 1, &[], &focused_test()?).is_none());
    Ok(())
}

#[test]
fn missing_current_request_does_not_restore_settled_authority() -> Result<(), crate::Failure> {
    let (store, _lease) = history()?;
    let latest = store.event_cursor("main")?;
    assert!(review_input(&store, "main", latest + 1, &[], &focused_test()?).is_none());
    Ok(())
}

#[test]
fn newer_restriction_requires_a_fresh_turn() -> Result<(), crate::Failure> {
    let (mut store, lease) = history()?;
    let source = deliver(&mut store, &lease, "current", "Run focused tests.")?;
    deliver(&mut store, &lease, "stop", "Stop testing.")?;
    assert!(review_input(&store, "main", source, &[], &focused_test()?).is_none());
    Ok(())
}

#[test]
fn too_many_instructions_require_human_review() -> Result<(), crate::Failure> {
    let (mut store, lease) = history()?;
    for index in 0..9 {
        deliver(&mut store, &lease, &index.to_string(), "Limit the change.")?;
    }
    let latest = store.event_cursor("main")?;
    assert!(review_input(&store, "main", latest + 1, &[], &focused_test()?).is_none());
    Ok(())
}

#[test]
fn review_preserves_explicit_test_restriction() -> Result<(), crate::Failure> {
    let (mut store, lease) = history()?;
    deliver(&mut store, &lease, "current", "Fix the regression.")?;
    let restriction = "Do not run any tests or rewrite other files.";
    let latest = deliver(&mut store, &lease, "steer", restriction)?;
    let input =
        review_input(&store, "main", latest + 1, &[], &focused_test()?).ok_or("missing input")?;
    assert_eq!(input["steering"], json!([restriction]));
    assert_eq!(input["network"], false);
    Ok(())
}

#[test]
fn active_task_keeps_owner_limits_only_until_cancellation() -> Result<(), crate::Failure> {
    use harness_store::{ContractPin, GoalKind, Submission};
    let (mut store, lease) = history()?;
    deliver(&mut store, &lease, "work", "Run tests locally.")?;
    let source = deliver(&mut store, &lease, "limit", "Only the focused tests.")?;
    let turn = store.begin_model_turn(&lease, source, b"{}", 7)?;
    store.record_model_response(&lease, turn, b"{}", false, 8)?;
    store.finish_model_turn(&lease, turn, false, 9)?;
    let task = store.submit_with_brief(
        &lease,
        &Submission {
            actor: crate::app::ACTOR,
            session: "main",
            source: "rexy-task",
            idempotency_key: &format!("task:main:{source}"),
            kind: GoalKind::new("workspace-task"),
            contract: ContractPin {
                id: "workspace-task",
                digest: "fixture",
            },
            payload: b"{}",
        },
        b"{}",
        10,
    )?;
    let review =
        |store: &Store| review_input(store, "main", source + 10, &[], &focused_test().ok()?);
    assert!(review(&store).is_none());
    store.import_inbox(&lease, 11)?;
    let input = review(&store).ok_or("missing task instruction")?;
    assert_eq!(input["request"], "Run tests locally.");
    assert_eq!(input["steering"], json!(["Only the focused tests."]));
    assert!(!input.to_string().contains("Publish the release"));
    store.request_cancellation(task.goal_id, crate::app::ACTOR, 12)?;
    assert!(review(&store).is_none());
    Ok(())
}
