//! A user message counts as pending only until a run imports it.

use harness_store::{Error, EventKind, Message, RunOutcome, Store};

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

#[test]
fn deferred_follow_up_waits_across_suspension_but_steering_does_not(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("queue.sqlite3");
    let mut store = Store::open(&path)?;
    store.open_session("session", "owner")?;
    let message = |id: &'static str, payload: &'static [u8]| Message {
        session: "session",
        actor: "owner",
        id,
        payload,
    };
    assert!(store.enqueue_owned(&message("start", b"Current task"), 1)?);
    store.activate("session", 1)?;
    let lease = store.claim_next(2, 1_000)?.ok_or("No run")?;
    assert_eq!(store.import_inbox(&lease, 3)?, 1);
    let later = message("later", b"Follow-up task");
    assert!(store.enqueue_owned_after_current(&later, 4)?);
    assert!(!store.enqueue_owned_after_current(&later, 5)?);
    assert!(matches!(
        store.enqueue_owned(&later, 5),
        Err(Error::IdempotencyConflict)
    ));
    assert!(!store.user_message_pending("session")?);
    assert!(!store.activate("session", 5)?);
    assert!(store.queued_messages("session", "owner", 32)?[0].deferred);
    assert!(store.enqueue_owned(&message("steer", b"Correction"), 6)?);
    assert!(store.user_message_pending("session")?);
    assert_eq!(store.import_inbox(&lease, 7)?, 1);
    assert!(!store.user_message_pending("session")?);
    store.finish_run(&lease, RunOutcome::Suspended, 8)?;
    drop(store);

    let mut store = Store::open(&path)?;
    assert!(store.queued_messages("session", "owner", 32)?[0].deferred);
    assert!(store.claim_next(9, 1_000)?.is_none());
    store.resume_worker("session", 10)?;
    let resumed = store.claim_next(11, 1_000)?.ok_or("No resumed run")?;
    assert_eq!(store.import_inbox(&resumed, 12)?, 0);
    store.finish_run(&resumed, RunOutcome::Succeeded, 13)?;
    assert!(!store.queued_messages("session", "owner", 32)?[0].deferred);
    let next = store.claim_next(14, 1_000)?.ok_or("No follow-up run")?;
    assert_eq!(store.import_inbox(&next, 15)?, 1);
    let rows = store
        .events("session", 0)?
        .into_iter()
        .filter(|event| event.kind == EventKind::Message)
        .collect::<Vec<_>>();
    assert_eq!(
        rows.iter()
            .map(|event| event.message_id.as_deref())
            .collect::<Vec<_>>(),
        [Some("start"), Some("steer"), Some("later")]
    );
    Ok(())
}
