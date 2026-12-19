//! Owner request identity at an earlier model delivery boundary.

use harness_store::{Error, Message, RunOutcome, Store};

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
    let (second, _) = store
        .latest_user_message("workspace")?
        .ok_or("missing second message")?;
    assert_eq!(
        store.model_delivery_owner_source("workspace", 0, first.0)?,
        Some(first.0)
    );
    assert_eq!(
        store.model_delivery_owner_source("workspace", first.0, second)?,
        Some(second)
    );
    assert_eq!(
        store.model_delivery_owner_source("workspace", 0, second)?,
        None
    );
    assert_eq!(earlier, Some(first));
    Ok(())
}

#[test]
fn refreshing_a_request_keeps_its_recorded_owner_source() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    store.open_session("workspace", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "first",
            payload: b"write a file",
        },
        1,
    )?;
    store.activate("workspace", 1)?;
    let lease = store.claim_next(1, 100)?.ok_or("missing lease")?;
    store.import_inbox(&lease, 2)?;
    let (source, _) = store
        .latest_user_message("workspace")?
        .ok_or("missing message")?;

    assert!(matches!(
        store.begin_model_turn_for_owner_source(&lease, source - 1, Some(source), b"request", 3),
        Err(Error::TurnState)
    ));
    assert!(store.latest_model_turn("workspace")?.is_none());

    let input =
        store.begin_model_turn_for_owner_source(&lease, source, Some(source), b"request", 3)?;
    drop(store);

    let mut store = Store::open(&path)?;
    let replacement = store.refresh_model_request(&lease, input, b"refreshed request", 4)?;
    let turn = store
        .latest_model_turn("workspace")?
        .ok_or("missing turn")?;
    assert_ne!(replacement, input);
    assert_eq!(turn.input_sequence, replacement);
    assert_eq!(turn.owner_source, Some(source));
    Ok(())
}

#[test]
fn selecting_a_new_model_keeps_the_unanswered_requests_owner_source(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("history.sqlite3"))?;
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
    let (source, _) = store
        .latest_user_message("workspace")?
        .ok_or("missing first message")?;
    let input =
        store.begin_model_turn_for_owner_source(&lease, source, Some(source), b"request", 3)?;
    store.finish_run(&lease, RunOutcome::Suspended, 4)?;

    let authorized = store.select_session_model("workspace", "owner", "api", "other-model")?;
    assert_eq!(authorized, Some(input));
    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "second",
            payload: b"write the second file",
        },
        5,
    )?;
    store.activate("workspace", 5)?;
    let lease = store.claim_next(5, 100)?.ok_or("missing resumed lease")?;
    store.import_inbox(&lease, 6)?;
    let (later, _) = store
        .latest_user_message("workspace")?
        .ok_or("missing second message")?;
    assert!(later > source);

    let replacement = store
        .replace_model_request(
            &lease,
            input,
            "api",
            ("other-model", None),
            b"replacement",
            7,
        )?
        .ok_or("replacement not authorized")?;
    let turn = store
        .latest_model_turn("workspace")?
        .ok_or("missing turn")?;
    assert_ne!(replacement, input);
    assert_eq!(turn.input_sequence, replacement);
    assert_eq!(turn.source_through, source);
    assert_eq!(turn.owner_source, Some(source));
    Ok(())
}
