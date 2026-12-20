//! Implementation proposals become reviewable only through exact-attempt settlement.

use harness_store::{
    ClaimScope, Error, GoalKind, Lease, Message, ParentLink, Store, Submission,
    IMPLEMENTATION_CONTRACT, IMPLEMENTATION_KIND, IMPLEMENTATION_TOOLS,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const PLAN: &[u8] = b"server-generated immutable edit plan";

fn owner_turn(store: &mut Store) -> TestResult<(Lease, i64)> {
    store.open_session("parent", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "parent",
            actor: "owner",
            id: "first",
            payload: b"Prepare an implementation patch",
        },
        1,
    )?;
    store.activate("parent", 1)?;
    let lease = store
        .claim_next_in(ClaimScope::Root, 1, 100)?
        .ok_or("missing parent lease")?;
    store.import_inbox(&lease, 2)?;
    let (source, _) = store
        .latest_user_message("parent")?
        .ok_or("missing message")?;
    let input = store.begin_model_turn_for_owner_source(&lease, source, Some(source), b"{}", 3)?;
    Ok((lease, input))
}

fn request() -> Submission<'static> {
    Submission {
        actor: "owner",
        session: "implementation",
        source: "subagent.spawn",
        idempotency_key: "implementation-once",
        kind: GoalKind::new(IMPLEMENTATION_KIND),
        contract: IMPLEMENTATION_CONTRACT,
        payload: b"immutable implementation policy",
    }
}

fn save_reply(store: &mut Store, lease: &Lease) -> TestResult {
    store.import_inbox(lease, 6)?;
    let input = store.begin_model_turn(lease, 0, b"{}", 7)?;
    let reply = br#"{"content":{"finish":"reply","text":"Patch ready"}}"#;
    store.record_model_response(lease, input, reply, false, 8)?;
    store.finish_model_turn(lease, input, false, 9)?;
    Ok(())
}

#[test]
fn implementation_requires_attributed_admission_and_exact_pins() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut store = Store::open(directory.path().join("history.sqlite3"))?;
    let (parent, input) = owner_turn(&mut store)?;
    let request = request();
    assert!(matches!(
        store.submit_turn_child(&parent, input, &request, 4),
        Err(Error::InvalidInput(
            "implementation requires delegated admission"
        ))
    ));
    let admitted = store.submit_turn_implementation(&parent, input, &request, 4)?;
    assert_eq!(
        store.submit_turn_implementation(&parent, input, &request, 5)?,
        admitted
    );
    assert!(store.goal_tools(admitted.goal_id)?.is_empty());
    let pins = store.session_tools(request.session)?;
    assert_eq!(pins.len(), IMPLEMENTATION_TOOLS.len());
    for tool in IMPLEMENTATION_TOOLS {
        assert!(pins
            .iter()
            .any(|pin| pin.name == tool.name && pin.version == tool.version));
    }
    for scope in [ClaimScope::Root, ClaimScope::Advisory, ClaimScope::Explorer] {
        assert!(store.claim_next_in(scope, 5, 100)?.is_none());
    }
    let child = store
        .claim_next_in(ClaimScope::Implementation, 5, 100)?
        .ok_or("missing lease")?;
    assert_eq!(child.session(), request.session);
    Ok(())
}

#[test]
fn settled_proposal_is_durable_and_only_visible_to_exact_parent() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    let (parent, input) = owner_turn(&mut store)?;
    let child = store
        .submit_turn_implementation(&parent, input, &request(), 4)?
        .goal_id;
    let scope = store.child_parent(child)?.ok_or("missing parent")?;
    let worker = store
        .claim_next_in(ClaimScope::Implementation, 5, 100)?
        .ok_or("missing lease")?;
    save_reply(&mut store, &worker)?;
    assert!(!store.complete_child_reply(&worker, 10)?);
    assert!(!store.complete_implementation_reply(&worker, child + 1, PLAN, 10)?);
    assert_eq!(
        store.implementation_proposal(&scope, "owner", child, 1)?,
        None
    );

    assert!(store.complete_implementation_reply(&worker, child, PLAN, 11)?);
    assert!(!store.complete_implementation_reply(&worker, child, b"replacement", 12)?);
    assert!(matches!(
        store.cancel_child(&scope, "owner", child, 13),
        Err(Error::GoalInactive)
    ));
    drop(store);

    let store = Store::open(&path)?;
    assert_eq!(
        store
            .implementation_proposal(&scope, "owner", child, 1)?
            .as_deref(),
        Some(PLAN)
    );
    assert_eq!(
        store.implementation_proposal(&scope, "other", child, 1)?,
        None
    );
    assert_eq!(
        store.implementation_proposal(&scope, "owner", child, 2)?,
        None
    );
    let stale = ParentLink {
        attempt: scope.attempt + 1,
        ..scope
    };
    assert_eq!(
        store.implementation_proposal(&stale, "owner", child, 1)?,
        None
    );
    Ok(())
}

#[test]
fn cancel_prevents_settlement_of_saved_implementation_reply() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("history.sqlite3");
    let mut store = Store::open(&path)?;
    let (parent, input) = owner_turn(&mut store)?;
    let child = store
        .submit_turn_implementation(&parent, input, &request(), 4)?
        .goal_id;
    let scope = store.child_parent(child)?.ok_or("missing parent")?;
    let worker = store
        .claim_next_in(ClaimScope::Implementation, 5, 100)?
        .ok_or("missing lease")?;
    save_reply(&mut store, &worker)?;
    let mut operator = Store::open(&path)?;
    assert!(operator.cancel_child(&scope, "owner", child, 10)?);

    assert!(!store.complete_implementation_reply(&worker, child, PLAN, 11)?);
    assert_eq!(store.finish_cancellations(&worker, 12)?, 1);
    assert_eq!(
        operator.implementation_proposal(&scope, "owner", child, 1)?,
        None
    );
    Ok(())
}
