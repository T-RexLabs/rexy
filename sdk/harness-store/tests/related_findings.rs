//! Advisory delivery across a storage restart.

use harness_store::{EventKind, Message, Store};

#[test]
fn host_completion_wakes_once_and_advances_the_model_source(
) -> Result<(), Box<dyn std::error::Error>> {
    let path = tempfile::tempdir()?;
    let database = path.path().join("session.sqlite3");
    let mut store = Store::open(&database)?;
    store.open_session("main", "owner")?;
    let completion = Message {
        session: "main",
        id: "completion:1",
        actor: "owner",
        payload: b"Check settled",
    };
    assert!(store.enqueue_waking_finding(&completion, 1)?);
    drop(store);

    let mut store = Store::open(&database)?;
    assert!(!store.enqueue_waking_finding(&completion, 2)?);
    let lease = store
        .claim_next(2, 10)?
        .ok_or("Missing completion activation")?;
    assert_eq!(store.import_inbox(&lease, 3)?, 1);
    assert_eq!(store.import_inbox(&lease, 4)?, 0);
    let context = store.project_model_context("main", 0, 10, 1_000)?;
    let delivery = context
        .records
        .iter()
        .find(|record| record.delivery)
        .ok_or("Missing completion")?;
    assert_eq!(delivery.kind, "related_finding");
    assert_eq!(delivery.bytes, completion.payload);
    assert!(store.has_undelivered_context("main", 0, delivery.sequence)?);
    assert!(!store.enqueue_waking_finding(&completion, 5)?);
    assert_eq!(store.activations("main")?.len(), 1);
    Ok(())
}

#[test]
fn findings_wait_without_a_wake_and_import_once_after_restart(
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("session.sqlite3");
    let mut store = Store::open(&database)?;
    store.open_session("main", "owner")?;
    let finding = Message {
        session: "main",
        id: "finding:source",
        actor: "owner",
        payload: b"Earlier result",
    };
    assert!(store.enqueue_finding(&finding, 1)?);
    assert!(!store.enqueue_finding(&finding, 2)?);
    assert_eq!(store.reconcile(2)?, 0);
    assert!(!store.activate("main", 2)?);
    assert!(store.claim_next(2, 10)?.is_none());
    drop(store);

    let mut store = Store::open(&database)?;
    store.enqueue_owned(
        &Message {
            session: "main",
            id: "prompt",
            actor: "owner",
            payload: b"Continue",
        },
        3,
    )?;
    let lease = store.claim_next(3, 10)?;
    let lease = if let Some(lease) = lease {
        lease
    } else {
        assert!(store.activate("main", 3)?);
        store.claim_next(3, 10)?.ok_or("missing claim")?
    };
    assert_eq!(store.import_inbox(&lease, 4)?, 2);
    assert_eq!(store.import_inbox(&lease, 5)?, 0);
    let history = store.events("main", 0)?;
    assert_eq!(
        history
            .iter()
            .filter(|event| event.kind == EventKind::RelatedFinding)
            .count(),
        1
    );
    let projection = store.project_model_context("main", 0, 10, 1_000)?;
    assert!(projection
        .records
        .iter()
        .any(|record| record.kind == "related_finding" && !record.delivery));
    assert!(store
        .enqueue_finding(
            &Message {
                actor: "another",
                ..finding
            },
            6
        )
        .is_err());
    Ok(())
}
