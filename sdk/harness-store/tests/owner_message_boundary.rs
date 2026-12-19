//! Owner request identity at an earlier model delivery boundary.

use harness_store::{Message, Store};

#[test]
fn later_owner_message_does_not_change_an_earlier_delivery_boundary(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    store.open_session("workspace", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "first",
            payload: b"write the first file",
        },
        1,
    )?;
    store.activate("workspace", 1)?;
    let lease = store.claim_next(1, 100)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 2)?;
    let first = store
        .latest_user_message("workspace")?
        .ok_or("missing first message")?;

    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "second",
            payload: b"write the second file",
        },
        3,
    )?;
    store.import_inbox(&lease, 4)?;
    drop(store);

    let store = Store::open(&path)?;
    assert_eq!(
        store
            .latest_user_message("workspace")?
            .ok_or("missing second message")?
            .1,
        b"write the second file"
    );
    let earlier = store.latest_user_message_through("workspace", first.0)?;
    assert!(store
        .latest_user_message_through("workspace", first.0 - 1)?
        .is_none());
    assert!(store
        .latest_user_message_through("other", first.0)?
        .is_none());
    assert_eq!(earlier, Some(first));
    Ok(())
}
