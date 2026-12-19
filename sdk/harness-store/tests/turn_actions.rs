//! Turn actions use the existing lease and preserve the identity across recovery.

use harness_store::{
    ActionOutcome, ActionState, Error, EventKind, Lease, Message, Store, ToolPin, TurnActionIntent,
    TurnActionStart,
};

#[test]
fn startup_tool_pins_keep_versions_and_workspace_owners() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("pins.sqlite3"))?;
    store.open_session("existing", "owner")?;
    store.open_session("unpinned", "owner")?;
    store.open_session("foreign", "another")?;
    let original = ToolPin {
        name: "inspect",
        version: "1",
    };
    let upgrade = ToolPin {
        version: "2",
        ..original
    };
    store.pin_session_tools("existing", "owner", &[original])?;

    let invalid = ToolPin {
        name: "",
        version: "1",
    };
    assert!(matches!(
        store.pin_owned_session_tools("owner", &[upgrade, invalid]),
        Err(Error::InvalidInput(_))
    ));
    assert!(store.session_tools("unpinned")?.is_empty());

    let new_tool = ToolPin {
        name: "list",
        version: "1",
    };
    let configured = [upgrade, new_tool];
    store.pin_owned_session_tools("owner", &configured)?;
    store.pin_owned_session_tools("owner", &configured)?;
    let existing = store.session_tools("existing")?;
    assert_eq!(existing.len(), 2);
    assert_eq!(existing[0].version, "1");
    assert_eq!(existing[1].name, "list");
    let unpinned = store.session_tools("unpinned")?;
    assert_eq!(unpinned.len(), 2);
    assert_eq!(unpinned[0].version, "2");
    assert!(store.session_tools("foreign")?.is_empty());
    Ok(())
}

#[test]
fn only_the_pinned_version_can_dispatch_and_recovery_keeps_the_action_id(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("turn.sqlite3");
    let mut store = Store::open(&path)?;
    let approved = ToolPin {
        name: "inspect",
        version: "1",
    };
    let unapproved = ToolPin {
        name: "inspect",
        version: "2",
    };
    let (lease, input) = start_turn(&mut store, approved, unapproved)?;
    let invocation = TurnActionIntent {
        id: "action",
        input_sequence: input,
        actor: "owner",
        capability: approved,
        input: b"{}",
    };
    assert!(matches!(
        store.begin_turn_action(&lease, &invocation, 3),
        Err(Error::ToolUnapproved)
    ));
    store.record_model_response(&lease, input, b"{}", false, 4)?;
    assert!(matches!(
        store.begin_turn_action(
            &lease,
            &TurnActionIntent {
                capability: unapproved,
                ..invocation
            },
            5
        ),
        Err(Error::ToolUnapproved)
    ));
    assert!(matches!(
        store.begin_turn_action(
            &lease,
            &TurnActionIntent {
                actor: "other",
                ..invocation
            },
            5
        ),
        Err(Error::GoalUnavailable)
    ));
    assert!(matches!(
        store.begin_turn_action(&lease, &invocation, 5)?,
        TurnActionStart::Dispatch
    ));
    drop(store);

    let mut store = Store::open(&path)?;
    store.reconcile(11)?;
    let resumed = store.claim_next(11, 9)?.ok_or("missing successor lease")?;
    let interrupted = store.interrupted_turn_actions(&resumed, 12)?;
    assert_eq!(interrupted.len(), 1);
    assert_eq!(interrupted[0].input_sequence, input);
    assert_eq!(interrupted[0].id, "action");
    assert!(store.interrupted_actions(&resumed, 12)?.is_empty());
    assert!(matches!(
        store.record_turn_action_outcome(&lease, "action", ActionOutcome::Failed(b"stale"), 12),
        Err(Error::StaleLease)
    ));
    store.record_turn_action_outcome(
        &resumed,
        "action",
        ActionOutcome::Failed(b"interrupted"),
        12,
    )?;
    assert!(matches!(
        store.begin_turn_action(&resumed, &invocation, 13)?,
        TurnActionStart::Existing(ref action) if action.state == ActionState::Failed
    ));
    let events = store.events("workspace", 0)?;
    let actions: Vec<_> = events
        .iter()
        .filter(|event| event.action_id.as_deref() == Some("action"))
        .collect();
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0].kind, EventKind::ToolIntent);
    assert_eq!(actions[1].kind, EventKind::ToolResult);
    assert!(actions.iter().all(|event| event.goal_id.is_none()));
    Ok(())
}

fn start_turn(
    store: &mut Store,
    approved: ToolPin<'_>,
    unapproved: ToolPin<'_>,
) -> Result<(Lease, i64), Box<dyn std::error::Error>> {
    store.open_session("workspace", "owner")?;
    assert!(matches!(
        store.pin_session_tools("workspace", "other", &[approved]),
        Err(Error::GoalUnavailable)
    ));
    store.pin_session_tools("workspace", "owner", &[approved])?;
    store.pin_session_tools("workspace", "owner", &[unapproved])?;
    assert_eq!(store.session_tools("workspace")?[0].version, "1");
    store.enqueue_owned(
        &Message {
            session: "workspace",
            actor: "owner",
            id: "request",
            payload: b"read",
        },
        1,
    )?;
    store.activate("workspace", 1)?;
    let lease = store.claim_next(1, 9)?.ok_or("missing initial lease")?;
    store.import_inbox(&lease, 2)?;
    let through = store
        .events("workspace", 0)?
        .last()
        .ok_or("missing inbox event")?
        .sequence;
    let input = store.begin_model_turn(&lease, through, b"{}", 3)?;
    Ok((lease, input))
}

#[test]
fn saved_context_search_is_scoped_to_the_session() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("context.sqlite3"))?;
    let approved = ToolPin {
        name: "web.fetch",
        version: "1",
    };
    let (lease, input) = start_turn(
        &mut store,
        approved,
        ToolPin {
            version: "2",
            ..approved
        },
    )?;
    store.record_model_response(&lease, input, b"{}", false, 4)?;
    store.begin_turn_action(
        &lease,
        &TurnActionIntent {
            id: "fetch",
            input_sequence: input,
            actor: "owner",
            capability: approved,
            input: br#"{"url":"https://example.com"}"#,
        },
        5,
    )?;
    store.record_turn_action_outcome(
        &lease,
        "fetch",
        ActionOutcome::Succeeded(
            br#"{"source":"web","text":"unique frobnicator reference","truncated":false}"#,
        ),
        6,
    )?;
    let found = store.search_saved_context("workspace", "frobnicator", None, 3)?;
    assert_eq!(found.matches.len(), 1);
    let sequence = found.matches[0].sequence;
    assert!(!found.partial);
    store.open_session("other", "owner")?;
    for reference in [None, Some(sequence)] {
        let foreign = store.search_saved_context("other", "frobnicator", reference, 3)?;
        assert_eq!(foreign.sources_examined, 0);
        assert!(foreign.matches.is_empty());
    }
    Ok(())
}

#[test]
fn program_reads_keep_their_parent_and_stay_out_of_model_history(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("program.sqlite3");
    let mut store = Store::open(&path)?;
    let program = ToolPin {
        name: "tools.execute",
        version: "1",
    };
    let read = ToolPin {
        name: "read",
        version: "1",
    };
    let (lease, input) = start_turn(&mut store, program, program)?;
    store.pin_session_tools("workspace", "owner", &[read])?;
    store.record_model_response(&lease, input, b"{}", false, 4)?;
    let parent = TurnActionIntent {
        id: "parent",
        input_sequence: input,
        actor: "owner",
        capability: program,
        input: b"{}",
    };
    let child = TurnActionIntent {
        id: "child",
        capability: read,
        ..parent
    };
    assert!(matches!(
        store.begin_program_read(&lease, &child, parent.id, 5),
        Err(Error::ToolUnapproved)
    ));
    store.begin_turn_action(&lease, &parent, 5)?;
    store.begin_program_read(&lease, &child, parent.id, 6)?;
    assert!(matches!(
        store.begin_turn_action(&lease, &child, 6),
        Err(Error::IdempotencyConflict)
    ));
    let nested = TurnActionIntent {
        id: "nested",
        ..child
    };
    assert!(matches!(
        store.begin_program_read(&lease, &nested, child.id, 6),
        Err(Error::ToolUnapproved)
    ));
    store.record_turn_action_outcome(&lease, child.id, ActionOutcome::Succeeded(b"raw"), 7)?;
    store.record_turn_action_outcome(
        &lease,
        parent.id,
        ActionOutcome::Succeeded(b"filtered"),
        8,
    )?;
    assert!(matches!(
        store.begin_program_read(&lease, &nested, parent.id, 9),
        Err(Error::ToolUnapproved)
    ));
    drop(store);

    let store = Store::open(&path)?;
    let saved = store.turn_action(child.id)?.ok_or("missing child")?;
    assert_eq!(saved.program_parent.as_deref(), Some(parent.id));
    assert_eq!(saved.operator_command, None);
    let (sequence, raw) = store.program_read_result(parent.id, child.id)?;
    assert_eq!(raw, b"raw");
    assert_eq!(
        store
            .tool_result_page("workspace", "session.tool_result", sequence, 0, 100)?
            .ok_or("missing read")?
            .bytes,
        raw
    );
    for records in [
        store.model_context("workspace", 2, 32, 1024)?,
        store.conversation_records("workspace", 0, 2, 32, 1024)?,
        store.unfinished_tool_progress("workspace")?,
    ] {
        assert!(records
            .iter()
            .all(|record| record.action_id.as_deref() != Some(child.id)));
        assert!(records.iter().any(|record| record.bytes == b"filtered"));
    }
    let observations = store.tool_observations("workspace", "session.tool_result")?;
    assert_eq!(observations.len(), 1);
    assert_eq!(observations[0].tool, program.name);
    Ok(())
}

#[test]
fn live_reader_waits_for_acceptance_or_suppression_before_advancing(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("turns.sqlite");
    let mut store = Store::open(&path)?;
    let pin = ToolPin {
        name: "read",
        version: "1",
    };
    let (lease, input) = start_turn(
        &mut store,
        pin,
        ToolPin {
            version: "2",
            ..pin
        },
    )?;
    let reader = Store::open_read_only(&path)?;
    let reply = br#"{"content":{"finish":"reply","text":"done"}}"#;
    let first = store.record_model_response(&lease, input, reply, false, 4)?;
    assert_eq!(reader.pending_reply("workspace")?, Some(first));
    assert!(store.reject_work_reply(&lease, input, input - 1, 5)?);
    assert_eq!(reader.pending_reply("workspace")?, None);
    assert!(reader.model_output_suppressed("workspace", first)?);

    let next = store.begin_model_turn(&lease, input - 1, b"{}", 6)?;
    let second = store.record_model_response(&lease, next, reply, false, 7)?;
    assert_eq!(reader.pending_reply("workspace")?, Some(second));
    store.finish_model_turn(&lease, next, false, 8)?;
    assert_eq!(reader.pending_reply("workspace")?, None);
    assert!(!reader.model_output_suppressed("workspace", second)?);
    Ok(())
}
