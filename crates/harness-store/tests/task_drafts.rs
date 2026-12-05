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
