//! Pending task drafts survive reopening storage but not admission or terminal fallback.

use harness_store::{Message, Store};
use serde_json::json;

#[test]
fn pending_draft_survives_reopen_and_is_retired_by_admission(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("draft.sqlite3");
    let mut store = Store::open(&path)?;
    store.open_session("workspace", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "request",
            payload: b"write two files",
        },
        1,
    )?;
    store.activate("workspace", 1)?;
    let lease = store.claim_next(1, 9)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 2)?;
    let (source, _) = store
        .latest_user_message("workspace")?
        .ok_or("missing source")?;
    let response = serde_json::to_vec(&json!({"content":{
        "finish":"task_request","source_sequence":source,"rules":[{"draft":"bad"}],
        "coverage":[{"requirement":"First"},{"requirement":"Second"}]
    }}))?;
    let input = store.begin_model_turn(&lease, source, b"{}", 3)?;
    let output = store.record_model_response(&lease, input, &response, false, 4)?;
    let rejection = serde_json::to_vec(&json!({
        "task_rules":true,"source_sequence":source,"proposal_sequence":output,
        "retrying":true,"unverified":false,"code":"invalid_task_predicate"
    }))?;
    store.record_goal_rejection(&lease, input, &rejection, true, 5)?;
    drop(store);

    let mut store = Store::open(&path)?;
    let draft = store
        .pending_task_draft("workspace", source)?
        .ok_or("missing recovered draft")?;
    assert_eq!(draft.sequence, output);
    assert_eq!(draft.response, response);
    assert_eq!(draft.rejection, rejection);
    assert!(store.pending_task_draft("workspace", source + 1)?.is_none());
    assert!(store.pending_task_draft("unrelated", source)?.is_none());

    store.reconcile(11)?;
    let lease = store.claim_next(11, 9)?.ok_or("missing successor lease")?;
    let input = store.begin_model_turn(&lease, output, b"{}", 12)?;
    let revised = serde_json::to_vec(&json!({"content":{
        "finish":"task_request","source_sequence":source,"rules":[{"draft":"repaired"}]
    }}))?;
    store.record_model_response(&lease, input, &revised, false, 13)?;
    // The host needs the previous draft while validating the proposed revision.
    assert_eq!(
        store
            .pending_task_draft("workspace", source)?
            .ok_or("missing prior draft")?
            .sequence,
        output
    );
    store.finish_model_turn(&lease, input, true, 14)?;
    assert!(store.pending_task_draft("workspace", source)?.is_none());
    Ok(())
}

#[test]
fn rejection_categories_are_durable_and_legacy_rejections_remain_counted(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("budgets.sqlite3");
    let mut store = Store::open(&path)?;
    store.open_session("workspace", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "request",
            payload: b"write notes",
        },
        1,
    )?;
    store.activate("workspace", 1)?;
    let lease = store.claim_next(1, 100)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 2)?;
    let (source, _) = store
        .latest_user_message("workspace")?
        .ok_or("missing source")?;
    let response = serde_json::to_vec(
        &json!({"content":{"finish":"task_request","source_sequence":source,"rules":[]}}),
    )?;
    let records = [
        json!({"task_rules":true,"source_sequence":source,"code":"invalid_task_predicate","rejection_class":"structural"}),
        json!({"task_rules":true,"source_sequence":source,"code":"task_review_insufficient_coverage","rejection_class":"qualification"}),
        json!({"task_rules":true,"source_sequence":source,"code":"invalid_task_rules"}),
        json!({"task_rules":true,"source_sequence":source,"code":"task_already_accepted"}),
        json!({"task_rules":false,"source_sequence":source,"code":"goal_proposals_disabled"}),
    ];
    let mut through = source;
    for (index, record) in records.iter().enumerate() {
        let now = 3 + i64::try_from(index)? * 3;
        let input = store.begin_model_turn(&lease, through, b"{}", now)?;
        let output = store.record_model_response(&lease, input, &response, false, now + 1)?;
        store.record_goal_rejection(&lease, input, &serde_json::to_vec(record)?, true, now + 2)?;
        through = output;
    }
    drop(store);
    let store = Store::open(&path)?;
    assert_eq!(store.task_rejection_counts("workspace", source)?, (1, 2));
    assert_eq!(store.task_rejection_counts("workspace", through)?, (0, 0));
    assert_eq!(store.task_rejection_counts("unrelated", source)?, (0, 0));
    Ok(())
}

#[test]
fn deferred_qualification_is_durable_and_rejection_survives_a_work_reply(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("qualification.sqlite3");
    let mut store = Store::open(&path)?;
    store.open_session("workspace", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "request",
            payload: b"write notes",
        },
        1,
    )?;
    store.activate("workspace", 1)?;
    let lease = store.claim_next(1, 100)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 2)?;
    let (source, _) = store
        .latest_user_message("workspace")?
        .ok_or("missing source")?;
    let input = store.begin_model_turn(&lease, source, b"{}", 3)?;
    let response = serde_json::to_vec(
        &json!({"content":{"finish":"task_request","source_sequence":source,"rules":[]}}),
    )?;
    let proposal_sequence = store.record_model_response(&lease, input, &response, false, 4)?;
    let pending = harness_store::TaskQualification {
        source_sequence: source,
        proposal_sequence,
        baseline_revision: "immutable-baseline".into(),
        host_owned: false,
    };
    let wrong = harness_store::TaskQualification {
        proposal_sequence: proposal_sequence + 1,
        ..pending.clone()
    };
    assert!(store
        .start_task_qualification(&lease, input, &wrong, 5)
        .is_err());
    store.start_task_qualification(&lease, input, &pending, 5)?;
    let duplicate = store.begin_model_turn(&lease, source, b"{}", 6)?;
    store.record_model_response(&lease, duplicate, &response, false, 7)?;
    store.suppress_repeated_task_proposal(&lease, duplicate, 8)?;
    let work = store.begin_model_turn(&lease, source, b"{}", 9)?;
    store.record_model_response(
        &lease,
        work,
        br#"{"content":{"finish":"reply","text":"Work done"}}"#,
        false,
        7,
    )?;
    store.finish_model_turn(&lease, work, false, 8)?;
    drop(store);
    let mut store = Store::open(&path)?;
    assert_eq!(
        store.pending_task_qualification("workspace", source)?,
        Some(pending.clone())
    );
    let rejection = serde_json::to_vec(&json!({"task_rules":true,"source_sequence":source,
        "proposal_sequence":proposal_sequence,"code":"task_review_probe_invalid","retrying":true,"unverified":false}))?;
    store.record_deferred_goal_rejection(&lease, &rejection, true, 12)?;
    assert!(store
        .pending_task_qualification("workspace", source)?
        .is_none());
    assert_eq!(
        store.latest_task_qualification("workspace", source)?,
        Some(pending)
    );
    assert!(store
        .latest_model_turn("workspace")?
        .is_some_and(|turn| turn.followup));
    assert_eq!(
        store
            .pending_task_draft("workspace", source)?
            .ok_or("missing rejected draft")?
            .response,
        response
    );
    Ok(())
}

#[test]
fn host_plan_marker_survives_reopen_without_consuming_the_work_response(
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("host-plan.db");
    let mut store = Store::open(&path)?;
    store.open_session("workspace", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "request",
            payload: b"write notes",
        },
        1,
    )?;
    store.activate("workspace", 1)?;
    let lease = store.claim_next(1, 100)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 2)?;
    let (source, _) = store
        .latest_user_message("workspace")?
        .ok_or("missing request")?;
    let input = store.begin_model_turn(&lease, source, b"{}", 3)?;
    let output = store.record_model_response(
        &lease,
        input,
        br#"{"content":{"finish":"turn_tools","calls":[]}}"#,
        false,
        4,
    )?;
    let pending = harness_store::TaskQualification {
        source_sequence: source,
        proposal_sequence: output,
        baseline_revision: "frozen".into(),
        host_owned: true,
    };
    store.start_task_qualification(&lease, input, &pending, 5)?;
    drop(store);
    let store = Store::open(&path)?;
    assert_eq!(
        store.pending_task_qualification("workspace", source)?,
        Some(pending)
    );
    assert!(store
        .latest_model_turn("workspace")?
        .is_some_and(|turn| !turn.handled && turn.output_sequence == Some(output)));
    assert!(store.pending_task_draft("workspace", source)?.is_none());
    Ok(())
}
