//! A user message counts as pending only until a run imports it.

use harness_store::{Message, Store};

#[test]
fn a_user_message_is_pending_until_a_run_imports_it() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("pending.sqlite3"))?;
    store.open_session("session", "owner")?;
    assert!(!store.user_message_pending("session")?);

    store.enqueue(
        &Message {
            session: "session",
            actor: "owner",
            id: "followup",
            payload: b"Also update the README.",
        },
        1,
    )?;
    assert!(store.user_message_pending("session")?);

    store.activate("session", 2)?;
    let lease = store.claim_next(2, 60_000)?.ok_or("Missing activation")?;
    store.import_inbox(&lease, 3)?;
    assert!(!store.user_message_pending("session")?);
    Ok(())
}
