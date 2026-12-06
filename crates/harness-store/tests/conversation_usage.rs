//! Aggregate measured responses without treating missing usage as a measurement.

use harness_store::{Message, ModelEventKind, Store};

#[test]
fn session_usage_counts_saved_responses_and_marks_missing_measurements(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let mut store = Store::open(root.path().join("usage.sqlite3"))?;
    store.open_session("main", "owner")?;
    store.open_session("other", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "main",
            actor: "owner",
            id: "first",
            payload: b"Question",
        },
        1,
    )?;
    store.activate("main", 1)?;
    let lease = store.claim_next(2, 1_000)?.ok_or("Missing lease")?;
    store.import_inbox(&lease, 3)?;
    for payload in [
        br#"{"usage":{"input_tokens":12,"output_tokens":3,"cached_input_tokens":4,"cache_write_tokens":8}}"#.as_slice(),
        br#"{"usage":{"input_tokens":7,"output_tokens":0,"cached_input_tokens":0,"cache_write_tokens":0}}"#,
        br#"{"usage":{"input_tokens":0,"output_tokens":4}}"#,
        br#"{"usage":{"input_tokens":"999","output_tokens":-1}}"#,
        b"not JSON",
    ] {
        store.append_model_event(&lease, ModelEventKind::Output, payload, 4)?;
    }
    let usage = store.conversation_usage("main")?;
    assert_eq!(
        (
            usage.responses,
            usage.input_tokens,
            usage.input_measurements,
            usage.output_tokens,
            usage.output_measurements
        ),
        (5, 19, 2, 7, 2)
    );
    assert_eq!(
        (
            usage.cached_input_tokens,
            usage.cached_input_measurements,
            usage.cache_write_tokens,
            usage.cache_write_measurements
        ),
        (4, 2, 8, 2)
    );
    for checkpoint in [
        br#"{"kind":"clearing"}"#.as_slice(),
        br#"{"kind":"summary","summary_response":{"usage":{"input_tokens":55,"output_tokens":4}}}"#,
        br#"{"kind":"excerpt","fallback":"summary_insufficient_reduction","summary_response":{"usage":{"input_tokens":13,"output_tokens":2}}}"#,
        br#"{"kind":"excerpt","fallback":"provider_http_status"}"#,
        b"not JSON",
    ] {
        store.save_context_checkpoint(&lease, checkpoint, 5)?;
    }
    let usage = store.conversation_usage("main")?;
    assert_eq!(
        (
            usage.responses,
            usage.input_tokens,
            usage.input_measurements,
            usage.output_tokens,
            usage.output_measurements
        ),
        (7, 87, 4, 13, 4)
    );
    assert_eq!(store.conversation_usage("other")?.responses, 0);
    Ok(())
}
