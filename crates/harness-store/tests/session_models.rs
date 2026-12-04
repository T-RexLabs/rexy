//! Session creation records a selected model atomically without changing existing sessions.

use harness_store::{Error, Store};

#[test]
fn session_creation_pins_only_the_new_sessions_selection() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sessions.db");
    let mut store = Store::open(&path)?;
    assert!(store.open_session_with_model("new", "owner", Some(("gateway", "model")))?);
    assert!(!store.open_session_with_model("new", "owner", Some(("different", "other")))?);
    assert!(matches!(
        store.open_session_with_model("new", "other-owner", Some(("different", "other"))),
        Err(Error::GoalUnavailable)
    ));
    assert!(store
        .open_session_with_model("invalid", "owner", Some(("gateway", "")))
        .is_err());
    assert_eq!(store.session_owner("invalid")?, None);
    drop(store);

    let store = Store::open(&path)?;
    assert_eq!(store.session_connection("new")?.as_deref(), Some("gateway"));
    assert_eq!(
        store.session_model("new", "gateway")?.as_deref(),
        Some("model")
    );
    assert_eq!(store.session_model("new", "different")?, None);
    Ok(())
}
