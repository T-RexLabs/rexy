//! Behavior tests for the app state machine.

use super::*;
use crate::{
    actions::Palette,
    composer::Composer,
    connection::{Connection, Notice},
    queue::Queue,
    sessions::Picker,
    ui::Ui,
    view::Viewport,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rexy_protocol::{Call, ServerInfo, VERSION};
use std::{
    io,
    time::{Duration, Instant},
};

#[test]
fn tab_offers_the_arguments_a_lua_command_completes() -> io::Result<()> {
    let ui = Ui::from_source(
        "return { commands = { branch = {
            description = 'Switch branch',
            takes_arguments = true,
            run = function() end,
            complete = function(typed)
                local names = { 'main', 'feature/lua', 'feature/theme' }
                local found = {}
                for _, name in ipairs(names) do
                    if name:sub(1, #typed) == typed then
                        found[#found + 1] = { value = name, description = 'branch' }
                    end
                end
                return found
            end,
        } } }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    let tab = |app: &mut App| {
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
            &connection,
        )
    };

    app.composer = Composer::at_end("/branch ma".into());
    tab(&mut app)?;
    assert_eq!(app.composer.text, "/branch main");

    app.composer = Composer::at_end("/branch feat".into());
    tab(&mut app)?;
    let picker = app
        .references
        .as_ref()
        .ok_or_else(|| io::Error::other("no choices shown"))?;
    assert_eq!(picker.title, "Choices");
    assert_eq!(picker.entries.len(), 2);
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL)),
        &connection,
    )?;
    assert!(app.references.is_some());
    assert_eq!(app.composer.text, "/branch feat");
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &connection,
    )?;
    assert!(app.references.is_none());
    assert_eq!(app.composer.text, "/branch feat");

    tab(&mut app)?;
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
        &connection,
    )?;
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &connection,
    )?;
    assert_eq!(app.composer.text, "/branch feature/theme");
    assert!(app.references.is_none());

    app.composer = Composer::at_end("/branch zzz".into());
    tab(&mut app)?;
    assert_eq!(
        app.status.as_deref(),
        Some("/branch has no matching choices.")
    );
    Ok(())
}

#[test]
fn screen_key_maps_run_only_on_their_screen() -> io::Result<()> {
    let ui = Ui::from_source(
        "return {
            commands = { mark = { description = 'Mark', run = function()
                rexy.notify('marked')
            end } },
            keymaps = { edits = { ['Alt+m'] = 'mark' } },
        }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    let alt_m = || Input::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT));
    app.input(alt_m(), &connection)?;
    assert_eq!(app.status, None);
    app.edits.open();
    app.input(alt_m(), &connection)?;
    assert_eq!(app.status.as_deref(), Some("marked"));
    assert!(app.edits.visible);
    Ok(())
}

#[test]
fn lua_dialogs_ask_and_call_back_with_the_answer() -> io::Result<()> {
    let ui = Ui::from_source(
        "return { commands = {
            pick = { description = 'Pick', run = function()
                rexy.ui.select({ 'main', { label = 'dev', detail = 'daily' } },
                    { prompt = 'Branch' },
                    function(item) rexy.notify('picked ' .. (item and item.label or 'nothing')) end)
            end },
            name = { description = 'Name', run = function()
                rexy.ui.input({ prompt = 'Name', default = 'a' },
                    function(text) rexy.composer.set(text or 'cancelled') end)
            end },
        } }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    let press = |app: &mut App, code: KeyCode| {
        app.input(
            Input::Key(KeyEvent::new(code, KeyModifiers::NONE)),
            &connection,
        )
    };

    app.run_local("pick", "", &connection)?;
    app.apply_ui_effects(&connection)?;
    assert!(app.has_surface());
    app.composer = Composer::at_end("saved draft".into());
    app.input(Input::Paste("daily".into()), &connection)?;
    assert_eq!(app.composer.text, "saved draft");
    press(&mut app, KeyCode::Enter)?;
    assert!(app.lua_dialog.is_none());
    assert_eq!(app.status.as_deref(), Some("picked dev"));

    app.run_local("name", "", &connection)?;
    app.apply_ui_effects(&connection)?;
    press(&mut app, KeyCode::Char('b'))?;
    app.input(Input::Paste(" extra".into()), &connection)?;
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL)),
        &connection,
    )?;
    assert_eq!(app.composer.text, "saved draft");
    press(&mut app, KeyCode::Enter)?;
    assert_eq!(app.composer.text, "ab ");

    app.run_local("name", "", &connection)?;
    app.apply_ui_effects(&connection)?;
    press(&mut app, KeyCode::Esc)?;
    assert_eq!(app.composer.text, "cancelled");
    assert!(!app.has_surface());
    Ok(())
}

#[test]
fn lua_commands_read_the_transcript_and_edits() -> io::Result<()> {
    let ui = Ui::from_source(
        "return { commands = { recap = { description = 'Recap', run = function()
            local edit = rexy.edits()[1]
            rexy.notify(#rexy.messages() .. ' ' .. rexy.last_reply() .. ' ' .. edit.path .. ' ' .. edit.state)
        end } } }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    for (sequence, kind, text) in [
        (1, LineKind::User, "fix it"),
        (2, LineKind::Assistant, "first"),
        (3, LineKind::Assistant, "done"),
    ] {
        app.transcript.push(Line::message(
            sequence,
            sequence,
            kind,
            text.into(),
            MessageMetadata::default(),
        ));
    }
    app.edits.update(vec![rexy_protocol::EditSummary {
        undo_of: None,
        undo_edits: Vec::new(),
        id: 4,
        path: "src/main.rs".into(),
        digest: "d".into(),
        state: rexy_protocol::EditState::Pending,
        detail: None,
    }]);
    app.run_local("recap", "", &connection)?;
    app.apply_ui_effects(&connection)?;
    assert_eq!(app.status.as_deref(), Some("3 done src/main.rs pending"));
    Ok(())
}

#[test]
fn lua_effects_edit_the_composer_and_send_without_replacing_a_draft() -> io::Result<()> {
    let ui = Ui::from_source(
        "return { commands = {
            stamp = { description = 'Stamp', run = function()
                rexy.composer.set('Review ' .. rexy.composer.text())
                rexy.notify('Stamped')
            end },
            ask = { description = 'Ask', run = function() rexy.send('hello') end },
        } }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    app.session = Some("session".into());

    app.composer = Composer::at_end("café".into());
    assert!(app.run_local("stamp", "", &connection)?);
    app.apply_ui_effects(&connection)?;
    assert_eq!(app.composer.text, "Review café");
    assert_eq!(app.status.as_deref(), Some("Stamped"));

    app.run_local("ask", "", &connection)?;
    app.apply_ui_effects(&connection)?;
    assert_eq!(app.composer.text, "Review café");
    assert!(app
        .error
        .as_deref()
        .is_some_and(|error| error.contains("draft")));
    assert!(calls.try_recv().is_err());

    app.composer = Composer::default();
    app.run_local("ask", "", &connection)?;
    app.apply_ui_effects(&connection)?;
    assert!(matches!(
        calls.try_recv(),
        Ok(Call::Send { text, .. }) if text == "hello"
    ));
    Ok(())
}

#[test]
fn submit_hook_rewrites_or_holds_new_prompts() -> io::Result<()> {
    let ui = Ui::from_source(
        "return { on = { submit = function(text)
            if text == 'secret' then return false end
            return 'Context: ' .. text
        end } }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    app.session = Some("session".into());

    app.composer = Composer::at_end("secret".into());
    app.send(&connection)?;
    assert!(calls.try_recv().is_err());
    assert_eq!(app.composer.text, "secret");

    app.composer = Composer::at_end("hello".into());
    app.send(&connection)?;
    assert!(matches!(
        calls.try_recv(),
        Ok(Call::Send { text, .. }) if text == "Context: hello"
    ));
    assert_eq!(app.composer.text, "Context: hello");
    assert!(app.retrying_send());
    Ok(())
}

#[test]
fn empty_session_history_keeps_drafts_titles_tags_and_legacy_entries() -> io::Result<()> {
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("session-1234567890".into());
    let catalog = || {
        serde_json::from_value(serde_json::json!([
            {"session":"newest","activity_ms":10,"tags":[]},
            {"session":"named","title":"Keep","tags":[]},
            {"session":"tagged","tags":["later"]},
            {"session":"session-1234567890","tags":[]}
        ]))
    };
    app.session_catalog(catalog()?, &connection)?;
    let picker = app
        .picker
        .take()
        .ok_or_else(|| io::Error::other("no picker"))?;
    assert_eq!(picker.sessions.len(), 3);
    assert_eq!(picker.position, 0);
    app.composer = Composer::at_end("unsent".into());
    app.session_catalog(catalog()?, &connection)?;
    assert_eq!(
        app.picker.take().map(|picker| picker.sessions.len()),
        Some(4)
    );
    app.composer = Composer::default();
    app.legacy_session_catalog(
        serde_json::json!(["newest", "session-1234567890"]),
        &connection,
    )?;
    assert_eq!(app.picker.map(|picker| picker.sessions.len()), Some(2));
    Ok(())
}

#[test]
fn permissions_complete_and_change_the_current_session_only() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    app.composer = Composer::at_end("/permissions ".into());
    app.complete_arguments();
    assert_eq!(
        app.references.take().map(|options| options.entries.len()),
        Some(3)
    );
    app.composer = Composer::at_end("/permissions tr".into());
    app.complete_arguments();
    assert_eq!(app.composer.text.trim(), "/permissions trusted");
    assert!(calls.try_recv().is_err());
    app.send(&connection)?;
    assert!(matches!(calls.try_recv(), Ok(Call::SessionPermissions {
        session, profile: Some(rexy_protocol::PermissionProfile::Trusted), clear: false
    }) if session=="main"));
    Ok(())
}

#[test]
fn permissions_picker_waits_for_confirmation_and_allows_retry() -> io::Result<()> {
    use rexy_protocol::PermissionProfile::{Standard, Trusted};
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    let reply = |profile| {
        serde_json::to_value(rexy_protocol::PermissionsInfo {
            profile: Some(profile),
            ..Default::default()
        })
    };
    app.permissions("", &connection)?;
    app.permissions_reply(
        calls.try_recv().map_err(io::Error::other)?,
        reply(Standard)?,
    )?;
    app.key(KeyCode::Down.into(), &connection)?;
    app.key(KeyCode::PageDown.into(), &connection)?;
    assert!(calls.try_recv().is_err());
    app.key(KeyCode::Enter.into(), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;
    let call = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(&call, Call::SessionPermissions {
        session, profile: Some(Trusted), clear: false
    } if session=="main"));
    assert!(calls.try_recv().is_err());
    assert_eq!(app.permission_profile, Some(Standard));
    app.notice(
        Notice::Rejected(
            call,
            rexy_protocol::RemoteError {
                code: -32006,
                message: "Finish the pending command.".into(),
            },
        ),
        &connection,
    )?;
    assert_eq!(app.permission_profile, Some(Standard));
    assert_eq!(app.error.as_deref(), Some("Finish the pending command."));
    app.key(KeyCode::Enter.into(), &connection)?;
    app.key(KeyCode::Esc.into(), &connection)?;
    app.permissions_reply(calls.try_recv().map_err(io::Error::other)?, reply(Trusted)?)?;
    assert_eq!(app.permission_profile, Some(Trusted));
    assert!(app.result.is_none());
    assert!(app.error.is_none());
    Ok(())
}

#[test]
fn shift_tab_cycles_modes_and_lua_can_remap_it() -> io::Result<()> {
    use rexy_protocol::WorkspaceMode;
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    app.workspace_mode = Some(WorkspaceMode::Work);
    let key = |app: &mut App, code, modifiers| {
        app.input(Input::Key(KeyEvent::new(code, modifiers)), &connection)
    };
    for (from, to) in [
        (WorkspaceMode::Work, WorkspaceMode::ReadOnly),
        (WorkspaceMode::ReadOnly, WorkspaceMode::Plan),
        (WorkspaceMode::Plan, WorkspaceMode::Work),
    ] {
        app.workspace_mode = Some(from);
        key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT)?;
        assert!(matches!(
            calls.try_recv().map_err(io::Error::other)?,
            Call::SessionMode { mode, .. } if mode == to
        ));
    }
    app.ui = Ui::from_source("return { keymaps = { ['Shift+Tab'] = false, ['Alt+m'] = 'mode' } }")
        .map_err(|error| io::Error::other(error.to_string()))?;
    app.workspace_mode = Some(WorkspaceMode::Work);
    key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT)?;
    assert!(calls.try_recv().is_err());
    key(&mut app, KeyCode::Char('m'), KeyModifiers::ALT)?;
    assert!(calls.try_recv().is_err());
    key(&mut app, KeyCode::Down, KeyModifiers::NONE)?;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE)?;
    assert!(matches!(
        calls.try_recv().map_err(io::Error::other)?,
        Call::SessionMode {
            mode: WorkspaceMode::ReadOnly,
            ..
        }
    ));
    let entries = app.ui.entries();
    assert!(entries
        .iter()
        .any(|entry| entry.name == "mode" && entry.shortcut.as_deref() == Some("Alt+m")));
    Ok(())
}

#[test]
fn verify_task_tab_offers_choices_without_changing_the_session() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    app.composer = Composer::at_end("/verify-task ".into());

    app.key(KeyCode::Tab.into(), &connection)?;
    let picker = app
        .references
        .as_ref()
        .ok_or_else(|| io::Error::other("no choices"))?;
    let choices: Vec<_> = picker
        .entries
        .iter()
        .map(|choice| choice.insertion.as_str())
        .collect();
    assert_eq!(choices, ["on", "off"]);
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn knowledge_tab_completes_init_without_creating_anything() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    app.composer = Composer::at_end("/knowledge in".into());

    app.key(KeyCode::Tab.into(), &connection)?;
    assert_eq!(app.composer.text.trim_end(), "/knowledge init");
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn delegation_mode_inspects_and_updates_only_the_current_session() -> io::Result<()> {
    use rexy_protocol::DelegationMode::{Ask, Auto, Manual, Off};
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("parent".into());
    for mode in [None, Some(Manual), Some(Ask), Some(Auto), Some(Off)] {
        let text = mode.map_or_else(
            || "/delegation".to_owned(),
            |value| format!("/delegation {}", value.name()),
        );
        app.composer = Composer::at_end(text);
        app.refresh_slash();
        app.key(KeyCode::Enter.into(), &connection)?;
        if mode.is_none() {
            assert!(calls.try_recv().is_err());
            assert!(app.result.is_some());
            app.key(KeyCode::Esc.into(), &connection)?;
            continue;
        }
        assert!(matches!(
            calls.try_recv().map_err(io::Error::other)?,
            Call::SessionDelegation { session, mode: actual } if session == "parent" && actual == mode
        ));
    }
    app.composer = Composer::at_end("/delegation unknown".into());
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn verify_task_asks_the_server_to_verify_this_session_only_when_told() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    let enter = |app: &mut App, text: &str| {
        app.composer = Composer::at_end(text.into());
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &connection,
        )
    };
    for (text, expected) in [("/verify-task on", true), ("/verify-task off", false)] {
        enter(&mut app, text)?;
        assert!(matches!(
            calls.try_recv().map_err(io::Error::other)?,
            Call::SessionVerification { enabled, .. } if enabled == expected
        ));
    }
    enter(&mut app, "/verify-task")?;
    assert!(calls.try_recv().is_err());
    assert!(app.result.is_some());
    app.key(KeyCode::Down.into(), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(matches!(
        calls.try_recv(),
        Ok(Call::SessionVerification { enabled: false, .. })
    ));
    Ok(())
}

#[test]
fn child_commands_target_the_current_session_and_selected_attempt() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("parent".into());
    let enter = |app: &mut App, text: &str| {
        app.composer = Composer::at_end(text.into());
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &connection,
        )
    };

    enter(&mut app, "/cancel-sub-agent 12 3")?;
    assert_eq!(
        app.error.as_deref(),
        Some("Use /cancel-sub-agent GOAL ATTEMPT SUB_AGENT.")
    );
    assert!(calls.try_recv().is_err());

    enter(&mut app, "/sub-agents")?;
    assert!(matches!(
        calls.try_recv(),
        Ok(Call::Children {
            goal_id: None,
            attempt: None,
            ..
        })
    ));
    enter(&mut app, "/sub-agents 12 3")?;
    let list = calls.try_recv().map_err(io::Error::other)?;
    assert!(
        matches!(&list, Call::Children { session, goal_id: Some(12), attempt: Some(3) } if session == "parent")
    );

    enter(&mut app, "/cancel-sub-agent 12 3 19")?;
    assert!(matches!(
        calls.try_recv().map_err(io::Error::other)?,
        Call::ChildCancel { session, goal_id: 12, attempt: 3, child_goal_id: 19 } if session == "parent"
    ));
    assert!(calls.try_recv().is_err());

    app.delegation_reply(
        &list,
        serde_json::json!([
            {"parent_goal": 12, "parent_attempt": 3, "goal_id": 19, "status": "queued"},
            {"parent_goal": 12, "parent_attempt": 3, "goal_id": 18, "status": "needs_review", "reply": "Two entries"},
            {"parent_goal": 12, "parent_attempt": 3, "goal_id": 17, "status": "needs_review", "proposal_attempt": 1},
            {"parent_goal": 12, "parent_attempt": 3, "goal_id": 16, "status": "needs_review", "proposal_attempt": 1, "patch_state":"applied","reply":"Ready for review."},
            {"parent_goal": 12, "parent_attempt": 3, "goal_id": 15, "status": "needs_review", "proposal_attempt": 1, "patch_state":"stale"}
        ]),
    )?;
    let result = app
        .result
        .as_ref()
        .ok_or_else(|| io::Error::other("Missing sub-agent list"))?;
    let rows = result
        .choices
        .as_ref()
        .ok_or_else(|| io::Error::other("no child picker"))?
        .rows();
    assert_eq!(rows[0].0, "Sub-agent 19");
    assert!(rows[1].0.contains("Two entries"));
    assert!(rows[2].0.contains("Patch ready"));
    assert_eq!(rows[3].0, "Sub-agent 16");
    assert_eq!(rows[3].1, "Patch applied");
    assert_eq!(rows[4].1, "Patch outdated");
    app.key(KeyCode::Down.into(), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(matches!(
        calls.try_recv(),
        Ok(Call::SubAgentThread {
            goal_id: 12,
            attempt: 3,
            child_goal_id: 18,
            ..
        })
    ));
    Ok(())
}

#[test]
fn sub_agent_thread_opens_a_result_without_switching_sessions() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("parent".into());
    app.composer = Composer::at_end("/inspect-sub-agent 12 3 19".into());
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &connection,
    )?;
    let call = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(
        &call,
        Call::SubAgentThread { session, goal_id: 12, attempt: 3, child_goal_id: 19 } if session == "parent"
    ));
    app.delegation_reply(
        &call,
        serde_json::json!({
            "status": "needs_review",
            "steering": [{"text": "Check the scheduler", "imported": true}],
            "reply": "The scheduler reopens the run."
        }),
    )?;
    let result = app
        .result
        .as_ref()
        .ok_or_else(|| io::Error::other("Missing sub-agent thread"))?;
    assert!(result
        .text
        .contains("Steering (imported)\nCheck the scheduler"));
    assert!(result
        .text
        .contains("Result\nThe scheduler reopens the run."));
    assert_eq!(app.session.as_deref(), Some("parent"));
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn sub_agent_proposal_command_only_displays_the_exact_attempt_diff() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("parent".into());
    app.composer = Composer::at_end("/inspect-sub-agent-proposal 12 3 19 1".into());
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &connection,
    )?;
    let call = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(
        &call,
        Call::SubAgentProposal {
            session, goal_id: 12, attempt: 3, child_goal_id: 19, child_attempt: 1,
        } if session == "parent"
    ));
    app.reply(
        call,
        serde_json::json!({"state":"pending","digest": "a".repeat(64), "diff": "--- a/file\n+++ b/file\n@@ -1 +1 @@\n-base\n+changed\n"}),
        &connection,
    )?;
    let result = app
        .result
        .as_ref()
        .ok_or_else(|| io::Error::other("Missing sub-agent proposal"))?;
    assert!(result
        .text
        .contains("Sub-agent 19 · Attempt 1 · Needs approval"));

    let colors = app.ui.theme.markdown.diff;
    for width in [44, 96] {
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| {
                crate::view::draw(frame, &app);
            })
            .map_err(io::Error::other)?;
        let screen = &terminal.backend().buffer().content;
        let display = screen.iter().map(Cell::symbol).collect::<String>();
        assert!(
            display.contains("A Apply") && display.contains("R Reject"),
            "{display}"
        );
        assert!(!display.contains(&"a".repeat(64)));
        for (text, fg, bg) in [
            ("base", colors.removed, colors.removed_background),
            ("changed", colors.added, colors.added_background),
        ] {
            let word = screen
                .windows(text.len())
                .find(|word| word.iter().map(Cell::symbol).collect::<String>() == text)
                .ok_or_else(|| io::Error::other(format!("Missing {text}")))?;
            assert!(
                word.iter().all(|cell| cell.fg == fg && cell.bg == bg),
                "{text}"
            );
        }
    }
    assert_eq!(app.session.as_deref(), Some("parent"));
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn proposal_keys_decide_only_the_displayed_attempt_in_its_parent() -> io::Result<()> {
    for (key, approve) in [('a', true), ('r', false)] {
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.session = Some("parent".into());
        let inspected = Call::SubAgentProposal {
            session: "parent".into(),
            goal_id: 12,
            attempt: 3,
            child_goal_id: 19,
            child_attempt: 1,
        };
        let digest = "a".repeat(64);
        let proposal =
            serde_json::json!({"state":"pending","digest": digest, "diff":"-base\n+changed\n"});
        app.delegation_reply(&inspected, proposal.clone())?;
        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.input(Input::Key(press(KeyCode::Esc)), &connection)?;
        assert!(app.result.is_none());
        assert!(calls.try_recv().is_err());

        app.delegation_reply(&inspected, proposal)?;
        let decision = press(KeyCode::Char(key));
        app.session = Some("another".into());
        app.input(Input::Key(decision), &connection)?;
        app.session = Some("parent".into());
        app.input(
            Input::Key(KeyEvent::new(decision.code, KeyModifiers::CONTROL)),
            &connection,
        )?;
        app.input(Input::Key(press(KeyCode::Enter)), &connection)?;
        assert!(calls.try_recv().is_err());
        app.input(Input::Key(decision), &connection)?;
        assert!(app.result.is_none());
        let call = calls.try_recv().map_err(io::Error::other)?;
        assert!(matches!(
            call,
            Call::SubAgentProposalDecide {
                session, goal_id:12, attempt:3, child_goal_id:19, child_attempt:1,
                digest: saved, approve: choice,
            } if session=="parent" && saved == digest && choice == approve
        ));
        let settled = if approve { "applied" } else { "rejected" };
        app.delegation_reply(
            &inspected,
            serde_json::json!({"state":settled,"digest":digest,"diff":"-base\n+changed\n"}),
        )?;
        app.input(Input::Key(decision), &connection)?;
        assert!(app.result.is_some());
        assert!(calls.try_recv().is_err());
    }
    Ok(())
}

#[test]
fn knowledge_init_is_discoverable_and_sends_only_a_local_rpc() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    let entries = app.ui.entries();
    let entry = entries
        .iter()
        .find(|entry| entry.name == "knowledge")
        .ok_or_else(|| io::Error::other("Missing knowledge command"))?;
    assert!(!app.activate_entry(entry, &connection)?);
    assert_eq!(app.composer.text, "/knowledge init");
    assert!(calls.try_recv().is_err());

    let enter = |app: &mut App, text: &str| {
        app.composer = Composer::at_end(text.into());
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &connection,
        )
    };
    enter(&mut app, "/knowledge init other")?;
    assert_eq!(app.error.as_deref(), Some("Usage: /knowledge init"));
    assert!(calls.try_recv().is_err());

    enter(&mut app, "/knowledge init")?;
    assert!(matches!(
        calls.try_recv().map_err(io::Error::other)?,
        Call::KnowledgeInit { session } if session == "main"
    ));
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn lua_key_maps_override_built_in_keys_and_update_the_palette() -> io::Result<()> {
    let ui = Ui::from_source(
        "return { keymaps = { ['Ctrl+l'] = false, ['Ctrl+k'] = 'history', ['Ctrl+x f'] = 'history' } }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    app.session = Some("session".into());
    let key = |app: &mut App, code, modifiers| {
        app.input(Input::Key(KeyEvent::new(code, modifiers)), &connection)
    };

    key(&mut app, KeyCode::Char('l'), KeyModifiers::CONTROL)?;
    assert!(app.models.is_none());
    assert!(calls.try_recv().is_err());
    key(&mut app, KeyCode::Char('k'), KeyModifiers::CONTROL)?;
    assert!(app.search.is_some());

    app.search = None;
    key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL)?;
    assert_eq!(app.status.as_deref(), Some("Ctrl+x …"));
    key(&mut app, KeyCode::Char('f'), KeyModifiers::NONE)?;
    assert!(app.search.is_some());
    assert!(
        app.composer.text.is_empty(),
        "the sequence key is not typed"
    );

    let entries = app.ui.entries();
    let shortcut = |name: &str| {
        entries
            .iter()
            .find(|entry| entry.name == name)
            .and_then(|entry| entry.shortcut.clone())
    };
    assert_eq!(shortcut("models"), None);
    assert_eq!(shortcut("history").as_deref(), Some("Ctrl+k"));
    Ok(())
}

#[test]
fn script_errors_show_a_short_location_and_esc_dismisses_them() -> io::Result<()> {
    let ui = Ui::from_source("return { panel = function()\n error('no panel') end }")
        .map_err(|error| io::Error::other(error.to_string()))?;
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    app.update_ui(80, 24);
    // Startup and session replies reset the client error, so the script
    // error must survive them until the user dismisses it.
    app.error = None;
    assert!(
        app.ui
            .error
            .as_deref()
            .is_some_and(|error| error.contains("ui.lua:2: no panel")),
        "{:?}",
        app.ui.error
    );
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &connection,
    )?;
    app.update_ui(80, 24);
    assert!(app.error.is_none() && app.ui.error.is_none());
    assert!(app.ui.log_text().contains("no panel"));
    Ok(())
}

#[test]
fn submit_hook_also_checks_steering_and_queued_prompts() -> io::Result<()> {
    let ui = Ui::from_source(
        "return { on = { submit = function(text)
            if text:find('secret') then return false end
            return text .. '!'
        end } }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, ui);
    app.phase = Phase::Running;
    app.session = Some("session".into());

    app.composer = Composer::at_end("/steer the secret".into());
    app.send(&connection)?;
    assert!(calls.try_recv().is_err());
    assert_eq!(app.status.as_deref(), Some("ui.lua held this message."));

    app.composer = Composer::at_end("/queue-next later".into());
    app.send(&connection)?;
    assert!(matches!(
        calls.try_recv(),
        Ok(Call::SendAfter { text, .. }) if text == "later!"
    ));
    assert_eq!(app.composer.text, "/queue-next later!");
    Ok(())
}

#[test]
fn recall_prompt_keeps_drafts_and_does_not_send() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("session".into());
    app.transcript.push(Line::message(
        1,
        1,
        LineKind::User,
        "Review café".into(),
        MessageMetadata::default(),
    ));
    app.transcript.push(Line::message(
        2,
        2,
        LineKind::Assistant,
        "Reply".into(),
        MessageMetadata::default(),
    ));
    app.composer = Composer::at_end("unsent draft".into());
    assert!(!app.run_builtin("recall-prompt", "", &connection)?);
    assert_eq!(app.composer.text, "unsent draft");
    app.composer = Composer::at_end("/recall-prompt".into());
    assert!(!app.run_builtin("recall-prompt", "", &connection)?);
    assert_eq!(app.composer.text, "Review café");
    assert_eq!(app.composer.cursor, app.composer.text.len());
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn reconnect_keeps_the_session_and_draft_if_the_first_open_is_interrupted() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("original".into());
    app.composer = Composer::from_draft("my draft".into(), 2);

    for _ in 0..2 {
        app.disconnected();
        app.reconnect(&connection)?;
        assert!(matches!(calls.try_recv(), Ok(Call::Initialize { .. })));

        app.accept_server(offline_server_info("workspace".into()), &connection)?;
        assert!(matches!(
            calls.try_recv(),
            Ok(Call::Open { session, inherit_from: None, .. }) if session == "original"
        ));
    }

    app.open_reply("original".into(), None, &connection)?;
    assert_eq!(app.composer.text, "my draft");
    assert_eq!(app.composer.cursor, 2);
    Ok(())
}

fn offline_server_info(workspace: String) -> ServerInfo {
    ServerInfo {
        provider: None,
        account: None,
        version: VERSION,
        project_config: None,
        config_sources: None,
        workspace,
        model: "Offline".into(),
        commands_unavailable: None,
        sandbox: rexy_protocol::SandboxInfo {
            backend: "fixture".into(),
            output_publication: false,
            external_inputs: false,
            https_grants: false,
            unavailable: None,
            startup: rexy_protocol::SandboxStartup::Finished,
            development: None,
        },
    }
}

#[test]
fn returning_to_a_workspace_recovers_its_draft_from_disk() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let first = temp.path().join("project one");
    let second = temp.path().join("project two");
    std::fs::create_dir(&first)?;
    std::fs::create_dir(&second)?;
    let open = |path: &std::path::Path| -> io::Result<(App, Connection)> {
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(Some("main".into()), Ui::default());
        app.draft_store = Some(drafts::Store::new(Some(temp.path()), path, "local")?);
        app.accept_server(offline_server_info(path.display().to_string()), &connection)?;
        assert!(matches!(calls.try_recv(), Ok(Call::Open { session, .. }) if session == "main"));
        app.open_reply("main".into(), None, &connection)?;
        Ok((app, connection))
    };

    let (mut app, connection) = open(&first)?;
    app.composer = Composer::from_draft("Review café".into(), 7);
    app.key(
        KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
        &connection,
    )?;
    app.input(Input::Paste("switch".into()), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;
    app.input(Input::Paste(second.display().to_string()), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(matches!(&app.switch, Some(Switch::Workspace(path)) if *path == second));
    assert!(app.error.is_none());
    drop(app);

    let (other, _) = open(&second)?;
    assert!(other.composer.text.is_empty());
    let (reopened, _) = open(&first)?;
    assert_eq!(reopened.composer.text, "Review café");
    assert_eq!(reopened.composer.cursor, 7);
    Ok(())
}

#[test]
fn applied_patch_colors_changed_rows_across_the_diff_area() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};

    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    let patch = "--- a/docs/rexy.md\n+++ b/docs/rexy.md\n@@ -1 +1,2 @@\n | Key | Action |\n+| F8 | Turn off mouse controls so you can drag to select visible text and use the terminal copy shortcut. |\n";
    app.add_edit_diff(Some(patch.into()), None, 1, 1);

    for columns in [52, 96] {
        let mut terminal =
            Terminal::new(TestBackend::new(columns, 24)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| {
                crate::view::draw(frame, &app);
            })
            .map_err(io::Error::other)?;
        let buffer = terminal.backend().buffer();
        let row = |text| {
            buffer
                .content
                .chunks(usize::from(columns))
                .find(|cells| {
                    cells
                        .iter()
                        .map(Cell::symbol)
                        .collect::<String>()
                        .contains(text)
                })
                .ok_or_else(|| io::Error::other(format!("Missing row containing {text}")))
        };
        let width = crate::view::composer_width(columns, app.ui.max_width);
        let edge = usize::from(u16::midpoint(columns, width) - 1);
        let colors = app.ui.theme.markdown;
        let added = row("+ | F8 |")?;
        let continuation = row("↪ ")?;
        assert_eq!(row("| Key | Action |")?[edge].bg, colors.code_background);
        assert_eq!(added[edge].bg, colors.diff.added_background);
        assert_eq!(continuation[edge].bg, colors.diff.added_background);
        assert_eq!(
            added.iter().position(|cell| cell.symbol() == "+"),
            continuation.iter().position(|cell| cell.symbol() == "↪"),
        );
    }
    Ok(())
}

#[test]
fn mixed_edit_preview_shows_both_colors_and_marks_omissions() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};

    let long = "word ".repeat(110);
    for patch in [
        format!("@@ -1 +1 @@\n-\t\told {long}\n+\tnew {long}\n"),
        format!(
            "@@ -1,0 +1,10 @@\n{}@@ -20 +30,0 @@\n-\t\told\n",
            "+\tnew\n".repeat(10)
        ),
        format!(
            "--- a/a\n+++ b/a\n@@ -1 +1,0 @@\n-\t\told {long}\n--- a/b\n+++ b/b\n@@ -0,0 +1 @@\n+\tnew\n"
        ),
    ] {
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.add_edit_diff(Some(patch), Some(42), 1, 1);
        let colors = app.ui.theme.markdown.diff;
        for columns in [42, 96] {
            let mut terminal =
                Terminal::new(TestBackend::new(columns, 24)).map_err(io::Error::other)?;
            terminal
                .draw(|frame| {
                    crate::view::draw(frame, &app);
                })
                .map_err(io::Error::other)?;
            let buffer = terminal.backend().buffer();
            let rows = buffer.content.chunks(usize::from(columns));
            for (marker, fg, bg) in [
                ("+     new", colors.added, colors.added_background),
                ("-         old", colors.removed, colors.removed_background),
            ] {
                assert!(
                    rows.clone().any(|cells| {
                        cells
                            .iter()
                            .map(Cell::symbol)
                            .collect::<String>()
                            .contains(marker)
                            && cells.iter().any(|cell| cell.fg == fg && cell.bg == bg)
                    }),
                    "missing colored {marker} at width {columns}"
                );
            }
            assert!(rows.clone().any(|cells| cells
                .iter()
                .map(Cell::symbol)
                .collect::<String>()
                .contains("Alt+D")));
        }
    }
    Ok(())
}

#[test]
fn delegated_edit_links_fetch_the_last_visible_patch_or_the_clicked_patch() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, terminal::Terminal};
    use serde_json::json;

    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("parent".into());
    let result = |id, files| {
        json!({"sequence":id,"kind":"sub_agent_result","sub_agent_goal_id":id,
        "sub_agent_attempt":1,"parent_goal_id":1,"parent_attempt":1,
        "status":"patch_applied","edit_diff_id":id,"preview":files})
    };
    app.events(
        serde_json::from_value(json!({
            "through":3,"more":false,"paused":false,"edits":[],"commands":[],"events":[],
            "sub_agent_results":[result(2,"index.html · app.js"),result(3,"app.py")]
        }))?,
        &connection,
    )?;
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    let mut viewport = Viewport::default();
    terminal
        .draw(|frame| viewport = crate::view::draw(frame, &app))
        .map_err(io::Error::other)?;
    app.viewport = viewport;
    assert!(app.transcript[0].text.contains("index.html · app.js"));
    let (x, y) = (0..24)
        .flat_map(|y| (0..80).map(move |x| (x, y)))
        .find(|&(x, y)| app.viewport.edit_at(x, y) == Some(2))
        .ok_or_else(|| io::Error::other("Missing delegated diff link"))?;
    app.click_transcript(x, y, &connection)?;
    assert!(matches!(calls.try_recv(), Ok(Call::EditDiff { id: 2, .. })));
    app.key(KeyCode::Esc.into(), &connection)?;
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT)),
        &connection,
    )?;
    assert!(matches!(calls.try_recv(), Ok(Call::EditDiff { id: 3, .. })));
    Ok(())
}

#[test]
fn replayed_edit_links_open_their_own_read_only_patch() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};
    use serde_json::json;

    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("active".into());
    let first = "--- /dev/null\n+++ b/first.txt\n@@ -0,0 +1 @@\n+first\n";
    let second = "--- /dev/null\n+++ b/second.txt\n@@ -0,0 +1 @@\n+second\n";
    let history = json!({
        "through": 5, "more": false, "paused": false, "edits": [], "commands": [],
        "events": [
            {"sequence": 1, "kind": "user", "message_id": "edit", "text": "Update both files"},
            {"sequence": 2, "kind": "tool", "name": "workspace.edit", "outcome": "succeeded",
             "edit_diff": first, "edit_diff_id": 12},
            {"sequence": 3, "kind": "tool", "name": "workspace.edit", "outcome": "succeeded",
             "edit_diff": second, "edit_diff_id": 15},
            {"sequence": 4, "kind": "assistant", "text": "Both files updated"},
            {"sequence": 5, "kind": "ended"}
        ],
        "conversation": {"source_through": 1, "replies": [[4, 1]], "waiting": 0, "previews": []},
        "activity": {"work": null, "records": [
            {"sequence": 2, "turn": 1, "kind": "tool", "name": "workspace.edit",
             "outcome": "succeeded"},
            {"sequence": 3, "turn": 1, "kind": "tool", "name": "workspace.edit",
             "outcome": "succeeded"}
        ]}
    });
    app.events(serde_json::from_value(history)?, &connection)?;
    let mut terminal = Terminal::new(TestBackend::new(80, 30)).map_err(io::Error::other)?;
    let mut viewport = Viewport::default();
    terminal
        .draw(|frame| viewport = crate::view::draw(frame, &app))
        .map_err(io::Error::other)?;
    app.viewport = viewport;

    let first_link = (0..30)
        .flat_map(|row| (0..80).map(move |column| (column, row)))
        .find(|&(column, row)| app.viewport.edit_at(column, row) == Some(12))
        .ok_or_else(|| io::Error::other("Missing first diff link"))?;

    let row = terminal
        .backend()
        .buffer()
        .content
        .chunks(80)
        .nth(usize::from(first_link.1))
        .ok_or_else(|| io::Error::other("Missing edit header"))?;
    let header: String = row.iter().map(Cell::symbol).collect();
    assert!(header.contains("Applied edit · first.txt"), "{header}");
    let display: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(Cell::symbol)
        .collect();
    assert!(!display.contains("Open full diff"));

    app.click_transcript(first_link.0, first_link.1, &connection)?;
    let fetch = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(fetch, Call::EditDiff { id: 12, .. }));
    app.notice(Notice::Reply(fetch, json!(first)), &connection)?;
    terminal
        .draw(|frame| {
            crate::view::draw(frame, &app);
        })
        .map_err(io::Error::other)?;
    let display: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(Cell::symbol)
        .collect();
    assert!(display.contains("first.txt") && display.contains("+ first"));
    assert!(!display.contains("A Apply") && !display.contains("+ second"));
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
        &connection,
    )?;
    assert!(calls.try_recv().is_err());

    app.input(
        Input::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &connection,
    )?;
    assert!(!app.edits.visible);
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT)),
        &connection,
    )?;
    let fetch = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(fetch, Call::EditDiff { id: 15, .. }));
    Ok(())
}

#[test]
fn accepted_idle_prompt_starts_before_the_worker_claims_it() -> io::Result<()> {
    let (connection, _requests) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.send_reply(&serde_json::json!({"added": true}), &connection)?;
    assert_eq!(app.phase.label(), "Starting…");

    let page = serde_json::from_value(serde_json::json!({
        "through": 1, "more": false, "paused": false, "edits": [], "commands": [],
        "events": [{"sequence": 1, "kind": "started"}]
    }))?;
    app.events(page, &connection)?;
    assert_eq!(app.phase.label(), "Working");
    Ok(())
}

#[test]
fn duplicate_acknowledgment_does_not_start_an_idle_session() -> io::Result<()> {
    let (connection, _requests) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.send_reply(&serde_json::json!({"added": false}), &connection)?;
    assert!(app.phase == Phase::Ready);
    Ok(())
}

#[test]
fn accepted_prompt_does_not_unpause_the_session() -> io::Result<()> {
    let (connection, _requests) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.paused = true;
    app.phase = Phase::Paused;

    app.send_reply(&serde_json::json!({"added": true}), &connection)?;

    assert!(app.paused);
    assert!(app.phase == Phase::Paused);
    assert!(app.submission == Submission::Acknowledged);
    Ok(())
}

#[test]
fn a_scheduled_model_retry_stays_queued_until_the_final_timeout() -> io::Result<()> {
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    for (start, reason) in [(1, "provider_retry_scheduled"), (4, "provider_deadline")] {
        let page = serde_json::from_value(serde_json::json!({
            "through": start + 2, "more": false, "paused": false, "edits": [], "commands": [],
            "events": [
                {"sequence": start, "kind": "started"},
                {"sequence": start + 1, "kind": "suspended", "reason": reason},
                {"sequence": start + 2, "kind": "ended"}
            ]
        }))?;
        app.events(page, &connection)?;
        if start == 1 {
            assert!(app.phase == Phase::Queued);
        } else {
            assert!(matches!(&app.phase, Phase::Stopped(code) if code == reason));
        }
    }
    Ok(())
}

#[test]
fn a_held_connection_failure_preserves_the_stop_reason() -> io::Result<()> {
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    let reason = "provider_connection_unavailable";
    let page = serde_json::from_value(serde_json::json!({
        "through": 3, "more": false, "paused": true, "edits": [], "commands": [],
        "events": [
            {"sequence": 1, "kind": "started"},
            {"sequence": 2, "kind": "suspended", "reason": reason},
            {"sequence": 3, "kind": "ended"}
        ]
    }))?;
    app.events(page, &connection)?;
    assert!(matches!(&app.phase, Phase::Stopped(code) if code == reason));
    let refresh = serde_json::from_value(serde_json::json!({
        "through": 3, "more": false, "paused": true, "edits": [], "commands": [],
        "events": []
    }))?;
    app.events(refresh, &connection)?;
    assert!(matches!(&app.phase, Phase::Stopped(code) if code == reason));
    Ok(())
}

#[test]
fn older_server_retries_open_without_the_recent_parameter() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.open("saved".into(), &connection)?;
    let open = calls.try_recv().map_err(io::Error::other)?;
    app.notice(
        Notice::Rejected(
            open,
            rexy_protocol::RemoteError {
                code: -32602,
                message: "Invalid method parameters".into(),
            },
        ),
        &connection,
    )?;
    let retry = calls.try_recv().map_err(io::Error::other)?;
    let wire = serde_json::to_value(&retry)?;
    assert_eq!(wire["params"], serde_json::json!({"session":"saved"}));
    app.reply(
        retry,
        serde_json::json!({"session":"saved","created":false}),
        &connection,
    )?;
    assert!(matches!(
        calls.try_recv(),
        Ok(Call::Events { after: 0, .. })
    ));
    Ok(())
}

#[test]
fn reopened_session_draws_recent_reply_and_backfills_without_changing_live_state() -> io::Result<()>
{
    use ratatui_core::{backend::TestBackend, terminal::Terminal};
    use serde_json::json;

    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    let latest = json!({"sequence": 82, "kind": "assistant", "text": "Latest saved reply"});
    app.reply(Call::Open {session: "saved".into(), inherit_from: None, recent: true}, json!({
        "recent": {"earlier_through": 88, "page": {
            "events": [latest, {"sequence": 100, "kind": "started"}], "commands": [], "edits": [],
            "through": 104, "more": false, "paused": false
        }}
    }), &connection)?;
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    let frame = terminal
        .draw(|frame| {
            crate::view::draw(frame, &app);
        })
        .map_err(io::Error::other)?;
    let display: String = frame
        .buffer
        .content()
        .iter()
        .map(ratatui_core::buffer::Cell::symbol)
        .collect();
    assert!(display.contains("Latest saved reply"));
    assert!(matches!(calls.try_recv(), Ok(Call::Subscribe { .. })));
    assert!(matches!(
        calls.try_recv(),
        Ok(Call::Events { after: 104, .. })
    ));
    assert!(calls.try_recv().is_err());

    app.scroll_wheel(false);
    app.tick(&connection)?;
    let earlier = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(earlier, Call::Earlier { through: 88, .. }));
    app.reply(
        Call::Events {
            session: "saved".into(),
            after: 104,
        },
        json!({
            "events": [{"sequence": 105, "kind": "assistant", "text": "New live reply"}],
            "commands": [], "edits": [], "through": 105, "more": false, "paused": false
        }),
        &connection,
    )?;
    app.reply(
        earlier,
        json!({
            "earlier_through": 0, "through": 88, "records": [], "tool_calls": [], "replies": [],
            "events": [
                {"sequence": 1, "kind": "user", "message_id": "old", "text": "First prompt"},
                {"sequence": 80, "kind": "suspended", "reason": "old failure"}, latest
            ]
        }),
        &connection,
    )?;
    assert_eq!(app.cursor, 105);
    assert!(app.phase == Phase::Running);
    assert_eq!(
        app.transcript
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
        ["First prompt", "Latest saved reply", "New live reply"]
    );
    Ok(())
}

#[test]
fn sub_agent_result_appears_in_transcript_order_without_changing_session() -> io::Result<()> {
    use serde_json::json;

    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("parent".into());
    let page = serde_json::from_value(json!({
        "through": 4, "more": false, "paused": false, "commands": [], "edits": [],
        "events": [{"sequence": 3, "kind": "assistant", "text": "Parent reply"}],
        "sub_agent_results": [
            {"sequence": 2, "kind": "sub_agent_result", "sub_agent_goal_id": 9,
             "sub_agent_attempt": 1, "parent_goal_id": 4, "parent_attempt": 2,
             "status": "needs_review", "preview": "Found the relevant file"},
            {"sequence": 4, "kind": "sub_agent_result", "sub_agent_goal_id": 10,
             "sub_agent_attempt": 1, "parent_goal_id": 4, "parent_attempt": 2,
             "status": "cancelled"}
        ]
    }))?;
    app.events(page, &connection)?;

    let lines: Vec<_> = app
        .transcript
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(
        lines,
        [
            "Sub-agent #9 · attempt 1 · Needs review\nFound the relevant file",
            "Parent reply",
            "Sub-agent #10 · attempt 1 · Cancelled",
        ]
    );
    assert_eq!(app.session.as_deref(), Some("parent"));
    assert_eq!(app.cursor, 4);
    Ok(())
}

#[test]
fn latest_transcript_shows_reply_after_applied_edit() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, terminal::Terminal};

    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("active".into());
    app.phase = Phase::Running;

    let edits = serde_json::from_value(serde_json::json!({
        "through": 3, "more": true, "paused": false, "edits": [], "commands": [],
        "events": [
            {"sequence": 1, "kind": "user", "message_id": "edit", "text": "Update notes"},
            {"sequence": 3, "kind": "tool", "name": "workspace.replace", "outcome": "succeeded",
             "edit_diff": format!("{}+Last changed line", "+Changed line\n".repeat(30))}
        ],
        "activity": {"work": null, "records": [
            {"sequence": 3, "turn": 1, "kind": "tool", "name": "workspace.replace",
             "outcome": "succeeded"}
        ]}
    }))?;
    app.events(edits, &connection)?;
    let next_page = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(next_page, Call::Events { after: 3, .. }));

    let reply = serde_json::json!({
        "through": 5, "more": false, "paused": false, "edits": [], "commands": [],
        "events": [
            {"sequence": 4, "kind": "assistant", "text": "Notes are ready"},
            {"sequence": 5, "kind": "ended"}
        ],
        "conversation": {"source_through": 1, "replies": [[4, 1]], "waiting": 0, "previews": []}
    });
    app.notice(Notice::Reply(next_page, reply), &connection)?;

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    let frame = terminal
        .draw(|frame| {
            crate::view::draw(frame, &app);
        })
        .map_err(io::Error::other)?;
    let display: String = frame
        .buffer
        .content()
        .iter()
        .map(ratatui_core::buffer::Cell::symbol)
        .collect();
    let diff = display.find("Changed line");
    let reply = display.find("Notes are ready");
    assert!(
        matches!(diff.zip(reply), Some((diff, reply)) if diff < reply),
        "{display}"
    );
    assert!(!display.contains("Partial diff"));
    assert!(!display.contains("Open full diff"));
    assert!(!display.contains("Last changed line"));
    Ok(())
}

#[test]
fn task_verdict_follows_a_long_reply_and_retains_prior_attempts() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, terminal::Terminal};

    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("active".into());
    app.phase = Phase::Ready;

    let update = |sequence, attempt, state, observed, matched| {
        serde_json::json!({
            "sequence": sequence, "at_ms": 0, "kind": "task",
            "update": {
                "goal_id": 3, "source_sequence": 2, "attempt": attempt, "state": state,
                "source_revision": "snapshot", "observation_digest": "observation",
                "contract_digest": "contract", "diagnostic": null,
                "conditions": [{"condition":"Save requested text", "source_sequence":2,
                    "expected":"Approved", "observed": observed, "matched": matched}]
            }
        })
    };
    let reply = format!(
        "{}End of the change summary.",
        "Workspace change.\n\n".repeat(30)
    );
    let page = serde_json::from_value(serde_json::json!({
        "through": 8, "more": false, "paused": false, "events": [], "edits": [], "commands": [],
        "events": [{"sequence": 7, "kind": "assistant", "text": reply}],
        "task_events": [
            update(6, 1, "failed", "Pending", false),
            update(8, 2, "verified", "Approved", true)
        ]
    }))?;
    app.events(page, &connection)?;
    assert_eq!(app.task_updates_at(i64::MAX).count(), 1);
    assert_eq!(
        app.task_updates_at(7).next().map(|(sequence, _)| sequence),
        Some(6)
    );

    let mut terminal = Terminal::new(TestBackend::new(96, 25)).map_err(io::Error::other)?;
    let frame = terminal
        .draw(|frame| {
            crate::view::draw(frame, &app);
        })
        .map_err(io::Error::other)?;
    let display = frame
        .buffer
        .content()
        .iter()
        .map(ratatui_core::buffer::Cell::symbol)
        .collect::<String>();
    let reply_end = display
        .find("End of the change summary.")
        .ok_or_else(|| io::Error::other("missing reply end"))?;
    let verdict = display
        .find("Task #2 · Verified · 1 check passed")
        .ok_or_else(|| io::Error::other("verdict missing from the latest view"))?;
    assert!(reply_end < verdict);
    app.composer = Composer::at_end("/task-result 2".into());
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &connection,
    )?;
    let detail = &app
        .result
        .as_ref()
        .ok_or_else(|| io::Error::other("missing task detail"))?
        .text;
    assert!(detail.contains("Failed · attempt 1"));
    assert!(detail.contains("Observed Pending"));
    assert!(detail.contains("Verified · attempt 2"));
    Ok(())
}

#[test]
fn operator_output_is_visible_and_long_results_toggle_inline() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};
    use serde_json::json;

    let (connection, _requests) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("active".into());
    let result = |sequence, output| {
        json!({"sequence":sequence, "kind":"tool",
        "name":"workspace.command", "outcome":"succeeded",
        "operator_command":{"command":"git status", "output":output}})
    };
    let page = json!({"through":2,"more":false,"paused":false,"edits":[],"commands":[],
        "events":[result(1,"working tree clean"),result(2,"one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nlast file")]});
    app.events(serde_json::from_value(page)?, &connection)?;
    let mut terminal = Terminal::new(TestBackend::new(80, 45)).map_err(io::Error::other)?;
    for (expanded, label) in [
        (false, "Expand output"),
        (true, "Collapse output"),
        (false, "Expand output"),
    ] {
        let frame = terminal
            .draw(|frame| app.viewport = crate::view::draw(frame, &app))
            .map_err(io::Error::other)?;
        let rows: Vec<String> = frame
            .buffer
            .content()
            .chunks(80)
            .map(|row| row.iter().map(Cell::symbol).collect())
            .collect();
        assert!(rows.iter().any(|row| row.contains("!git status")));
        assert!(rows.iter().any(|row| row.contains("working tree clean")));
        assert_eq!(rows.iter().any(|row| row.contains("last file")), expanded);
        let (row, column) = rows
            .iter()
            .enumerate()
            .find_map(|(row, text)| text.find(label).map(|column| (row, column)))
            .ok_or_else(|| io::Error::other("missing inline toggle"))?;
        app.click_transcript(
            u16::try_from(column).map_err(io::Error::other)?,
            u16::try_from(row).map_err(io::Error::other)?,
            &connection,
        )?;
    }
    Ok(())
}

#[test]
fn rejected_task_explains_the_stop_and_opens_details_from_the_transcript() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};
    use serde_json::json;

    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("active".into());
    app.phase = Phase::Running;
    let update = |sequence, state, diagnostic| {
        json!({"sequence":sequence, "kind":"task", "update":{
            "source_sequence":78, "state":state, "conditions":[], "diagnostic":diagnostic
        }})
    };
    let retry = json!({
        "through":114, "more":false, "paused":false, "edits":[], "commands":[],
        "events":[{"sequence":78,"kind":"user","message_id":"try","text":"Try again"}],
        "activity":{"records":[
            {"sequence":107,"turn":78,"kind":"tool","name":"session.tool_result",
             "outcome":"failed","summary":"saved tool result unavailable"}
        ]},
        "task_events":[update(114, "repairing", "task_rule_missing_stdout")]
    });
    app.events(serde_json::from_value(retry)?, &connection)?;
    let (_, retry) = app
        .task_updates_at(114)
        .next()
        .ok_or_else(|| io::Error::other("missing retry update"))?;
    assert!(crate::task_result::transcript_text(retry).contains("Retrying task checks"));

    let stop = json!({
        "through":118, "more":false, "paused":false, "edits":[], "commands":[],
        "events":[{"sequence":118,"kind":"ended"}],
        "task_events":[update(117, "failed", "task_rule_missing_stdout")]
    });
    app.events(serde_json::from_value(stop)?, &connection)?;
    assert_eq!(app.task_updates_at(i64::MAX).count(), 1);
    assert!(app.activity.turns(i64::MAX)[0].reply.is_none());

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    let mut viewport = Viewport::default();
    let frame = terminal
        .draw(|frame| viewport = crate::view::draw(frame, &app))
        .map_err(io::Error::other)?;
    let display: String = frame.buffer.content().iter().map(Cell::symbol).collect();
    assert!(display.contains("Stopped before verification"));
    assert!(display.contains("missing its expected output"));
    assert!(display.contains("Task details · Ctrl+P"));
    assert!(display.contains("saved result lookup"));
    assert!(!display.contains("saved tool result unavailable"));

    app.viewport = viewport;
    let link = (0..24)
        .flat_map(|row| (0..80).map(move |column| (column, row)))
        .find(|&(column, row)| app.viewport.task_at(column, row) == Some(78))
        .ok_or_else(|| io::Error::other("Missing task details link"))?;
    app.click_transcript(link.0, link.1, &connection)?;
    let details = app
        .result
        .as_ref()
        .ok_or_else(|| io::Error::other("Missing task details"))?;
    assert_eq!(details.title, "Task details");
    assert!(details.text.contains("Task #78"));
    assert!(details.text.contains("task rule missing stdout"));
    Ok(())
}

#[test]
fn rename_command_preserves_the_session_and_picker_tag_edits_apply_on_reply() -> io::Result<()> {
    let (connection, requests) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("active".into());
    app.phase = Phase::Ready;
    app.composer = Composer::at_end("/rename Release notes".into());
    let key = |app: &mut App, code, modifiers| {
        app.input(Input::Key(KeyEvent::new(code, modifiers)), &connection)
    };
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE)?;
    let rename = requests.try_recv().map_err(io::Error::other)?;
    assert!(
        matches!(&rename, Call::SessionRename { session, title } if session == "active" && title == "Release notes")
    );
    app.notice(
        Notice::Reply(rename, serde_json::json!({"title": "Release notes"})),
        &connection,
    )?;
    assert_eq!(app.title.as_deref(), Some("Release notes"));
    assert_eq!(app.session.as_deref(), Some("active"));
    assert!(app.session_editor.is_none());

    app.picker = Some(Picker {
        sessions: serde_json::from_value(serde_json::json!([
            {"session": "active", "title": "Release notes", "tags": []},
            {"session": "another", "tags": ["release"]}
        ]))?,
        ..Picker::default()
    });
    key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL)?;
    app.input(Input::Paste("rel".into()), &connection)?;
    for enabled in [true, false] {
        key(&mut app, KeyCode::Tab, KeyModifiers::NONE)?;
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE)?;
        let tag_edit = requests.try_recv().map_err(io::Error::other)?;
        assert!(
            matches!(&tag_edit, Call::SessionTag { session, tag, enabled: proposed }
            if session == "active" && tag == "release" && *proposed == enabled)
        );
        app.notice(
            Notice::Reply(tag_edit, serde_json::json!({"changed": true})),
            &connection,
        )?;
        let picker = app
            .picker
            .as_ref()
            .ok_or_else(|| io::Error::other("picker closed"))?;
        assert_eq!(picker.sessions[0].tags.contains(&"release".into()), enabled);
    }
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE)?;
    assert!(app.picker.is_some());
    assert!(app.session_editor.is_none());
    Ok(())
}

#[test]
fn replacing_a_palette_command_keeps_the_original_draft_and_cursor() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    app.composer = Composer::from_draft("original draft".into(), 4);

    for (command, expected) in [("revert-edit", "/revert-edit "), ("switch", "/switch ")] {
        app.open_command_palette();
        app.input(Input::Paste(command.into()), &connection)?;
        app.key(KeyCode::Enter.into(), &connection)?;
        assert_eq!(app.composer.text, expected);
    }

    app.key(KeyCode::Esc.into(), &connection)?;
    assert_eq!(app.composer.text, "original draft");
    assert_eq!(app.composer.cursor, 4);
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn recent_switch_completion_inserts_a_path_without_switching_until_submit() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let temp = tempfile::tempdir()?;
    let older = temp.path().join("project with spaces");
    let newer = temp.path().join("another project");
    std::fs::create_dir(&older)?;
    std::fs::create_dir(&newer)?;
    let store = crate::recent_workspaces::Store::new(Some(temp.path()))?;
    store.remember(&older.to_string_lossy())?;
    store.remember(&newer.to_string_lossy())?;

    let mut app = App::new(None, Ui::default());
    app.recent_workspaces = Some(store);
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    app.composer = Composer::at_end("/switch ".into());
    app.key(KeyCode::Tab.into(), &connection)?;
    assert!(
        app.references.is_some(),
        "expected a recent workspace picker"
    );
    app.key(KeyCode::Down.into(), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;

    assert_eq!(app.composer.text, format!("/switch {}", older.display()));
    assert!(app.switch.is_none());
    assert!(calls.try_recv().is_err());
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(matches!(app.switch, Some(Switch::Workspace(path)) if path == older));
    Ok(())
}

#[test]
fn recent_switch_completion_does_not_offer_local_paths_when_attached() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let temp = tempfile::tempdir()?;
    let store = crate::recent_workspaces::Store::new(Some(temp.path()))?;
    store.remember(&temp.path().to_string_lossy())?;

    let mut app = App::new(None, Ui::default());
    app.mode = ConnectionMode::Attached;
    app.recent_workspaces = Some(store);
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    app.composer = Composer::at_end("/switch ".into());
    app.key(KeyCode::Tab.into(), &connection)?;

    assert!(app.references.is_none());
    assert_eq!(app.composer.text, "/switch ");
    assert!(app
        .status
        .as_deref()
        .is_some_and(|text| text.contains("/attach")));
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn help_opens_searchable_commands_without_sending_a_request() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    app.composer = Composer::at_end("/help".into());
    app.key(KeyCode::Enter.into(), &connection)?;

    app.input(Input::Paste("undo".into()), &connection)?;
    let palette = app
        .palette
        .as_ref()
        .ok_or_else(|| io::Error::other("no command help"))?;
    let entries = app.command_entries(palette.priority);
    assert_eq!(
        palette
            .matches(&entries)
            .first()
            .map(|entry| entry.name.as_str()),
        Some("revert-edit")
    );
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn new_session_from_the_palette_inherits_model_and_preserves_the_previous_draft() -> io::Result<()>
{
    let (connection, requests) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.open_reply("saved".into(), None, &connection)?;
    assert!(matches!(requests.try_recv(), Ok(Call::Events { .. })));
    assert!(matches!(requests.try_recv(), Ok(Call::Subscribe { .. })));

    app.composer = Composer::at_end("Unsent in saved session".into());
    app.current_model = Some("gateway-model".into());
    app.current_provider = Some("OpenAI API · gateway".into());
    app.palette = Some(Palette::default());
    app.input(Input::Paste("new session".into()), &connection)?;
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &connection,
    )?;
    let Ok(Call::Open {
        session,
        inherit_from,
        recent,
    }) = requests.try_recv()
    else {
        return Err(io::Error::other("New session did not request an open"));
    };
    assert_ne!(session, "saved");
    assert_eq!(inherit_from.as_deref(), Some("saved"));
    app.reply(
        Call::Open { session, inherit_from, recent },
        serde_json::json!({"created":true,"model":"gateway-model","model_provider":"OpenAI API · gateway"}),
        &connection,
    )?;
    assert_eq!(app.current_model.as_deref(), Some("gateway-model"));
    assert_eq!(
        app.current_provider.as_deref(),
        Some("OpenAI API · gateway")
    );
    assert!(app.composer.text.is_empty());
    app.open_reply("saved".into(), None, &connection)?;
    assert_eq!(app.composer.text, "Unsent in saved session");
    Ok(())
}

#[test]
fn deferred_prompt_command_preserves_unrelated_drafts_and_sends_the_selected_intent(
) -> io::Result<()> {
    let (connection, requests) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.open_reply("saved-session".into(), None, &connection)?;
    assert!(matches!(requests.try_recv(), Ok(Call::Events { .. })));
    assert!(matches!(requests.try_recv(), Ok(Call::Subscribe { .. })));
    app.composer = Composer::at_end("Unrelated draft".into());
    assert!(!app.run_builtin("queue-next", "Follow-up", &connection)?);
    assert_eq!(app.composer.text, "Unrelated draft");
    assert!(requests.try_recv().is_err());
    app.composer = Composer::at_end("/queue-next Follow-up".into());
    app.send(&connection)?;
    assert!(matches!(requests.try_recv(), Ok(Call::SendAfter { text, .. }) if text == "Follow-up"));
    assert_eq!(app.composer.text, "/queue-next Follow-up");
    Ok(())
}

#[test]
fn line_break_shortcuts_edit_without_submitting_until_enter() -> io::Result<()> {
    let (connection, requests) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.open_reply("saved-session".into(), None, &connection)?;
    assert!(matches!(requests.try_recv(), Ok(Call::Events { .. })));
    assert!(matches!(requests.try_recv(), Ok(Call::Subscribe { .. })));
    app.input(Input::Paste("First line".into()), &connection)?;
    for key in [
        KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
    ] {
        app.input(Input::Key(key), &connection)?;
        app.input(Input::Paste("Next line".into()), &connection)?;
        assert!(requests.try_recv().is_err());
    }
    let expected = "First line\nNext line\nNext line\nNext line";
    assert_eq!(app.composer.text, expected);
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &connection,
    )?;
    assert!(matches!(requests.try_recv(), Ok(Call::Send { text, .. }) if text == expected));
    Ok(())
}

#[test]
fn enter_sends_to_the_open_session_during_history_restore() -> io::Result<()> {
    let (connection, requests) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.input(
        Input::Paste("Prompt before session opens".into()),
        &connection,
    )?;
    app.input(Input::Key(enter), &connection)?;
    assert!(app.composer.text.is_empty());
    assert!(requests.try_recv().is_err());

    app.open_reply("saved-session".into(), None, &connection)?;
    assert!(app.replaying);
    assert!(matches!(
        requests.try_recv(),
        Ok(Call::Events { session, after: 0 }) if session == "saved-session"
    ));
    assert!(matches!(requests.try_recv(), Ok(Call::Subscribe { .. })));
    app.input(
        Input::Paste("Prompt while history loads".into()),
        &connection,
    )?;
    app.input(Input::Key(enter), &connection)?;
    app.input(Input::Key(enter), &connection)?;
    assert!(matches!(
        requests.try_recv(),
        Ok(Call::Send { session, text, .. })
            if session == "saved-session" && text == "Prompt while history loads"
    ));
    assert!(requests.try_recv().is_err());
    Ok(())
}

#[test]
fn list_shortcuts_take_priority_over_composer_shortcuts() {
    let next = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
    let previous = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
    let mut app = App::new(None, Ui::default());
    assert_eq!(app.list_navigation_key(next), next);
    assert_eq!(app.list_navigation_key(previous), previous);

    app.palette = Some(Palette::default());
    assert_eq!(
        app.list_navigation_key(previous),
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)
    );
    app.palette = None;
    app.picker = Some(Picker::default());
    assert_eq!(
        app.list_navigation_key(next),
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
    );
    app.picker = None;
    app.slash = Some(0);
    assert_eq!(
        app.list_navigation_key(previous),
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)
    );
}

#[test]
fn turn_navigation_keeps_its_history_boundary_until_returning_live() {
    let mut app = App::new(None, Ui::default());
    app.cursor = 12;
    app.transcript = [
        (2, LineKind::User),
        (5, LineKind::Assistant),
        (9, LineKind::User),
    ]
    .into_iter()
    .map(|(sequence, kind)| {
        Line::message(
            sequence,
            sequence,
            kind,
            "Fixture".into(),
            MessageMetadata::default(),
        )
    })
    .collect();
    app.navigate_turn(false);
    assert_eq!(app.jump.as_ref().map(|jump| jump.sequence), Some(9));
    app.navigate_turn(false);
    assert_eq!(app.jump.as_ref().map(|jump| jump.sequence), Some(2));

    app.cursor = 14;
    app.transcript.push(Line::message(
        14,
        14,
        LineKind::User,
        "Later".into(),
        MessageMetadata::default(),
    ));
    app.navigate_turn(true);
    assert_eq!(app.jump.as_ref().map(|jump| jump.sequence), Some(9));
    assert_eq!(app.scroll_through, 12);
    app.navigate_turn(true);
    assert!(app.jump.is_none());
    assert_eq!(app.scroll, 0);
    app.navigate_turn(false);
    assert_eq!(app.jump.as_ref().map(|jump| jump.sequence), Some(14));
}

#[test]
fn page_down_moves_immediately_after_repeated_page_up_at_the_start() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};

    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("daily".into());
    for sequence in 1..=16 {
        app.transcript.push(Line::message(
            sequence,
            sequence,
            LineKind::Assistant,
            format!("Saved reply {sequence:02}"),
            MessageMetadata::default(),
        ));
    }
    app.cursor = 16;
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    let draw = |app: &mut App, terminal: &mut Terminal<TestBackend>| -> io::Result<String> {
        let mut viewport = Viewport::default();
        let frame = terminal
            .draw(|frame| viewport = crate::view::draw(frame, app))
            .map_err(io::Error::other)?;
        app.update_viewport(viewport);
        Ok(frame.buffer.content().iter().map(Cell::symbol).collect())
    };
    draw(&mut app, &mut terminal)?;
    let page_up = Input::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    app.input(page_up, &connection)?;
    for _ in 0..20 {
        app.input(
            Input::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
            &connection,
        )?;
        draw(&mut app, &mut terminal)?;
    }
    assert!(draw(&mut app, &mut terminal)?.contains("Saved reply 01"));
    app.input(
        Input::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
        &connection,
    )?;
    assert!(!draw(&mut app, &mut terminal)?.contains("Saved reply 01"));
    Ok(())
}

#[test]
fn copied_session_info_reports_pending_command_reviews() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.session = Some("main".into());
    app.info = Some(ServerInfo {
        provider: None,
        account: None,
        version: VERSION,
        project_config: None,
        config_sources: None,
        workspace: "workspace".into(),
        model: "fixture".into(),
        commands_unavailable: None,
        sandbox: rexy_protocol::SandboxInfo {
            backend: "fixture".into(),
            output_publication: false,
            external_inputs: false,
            https_grants: false,
            unavailable: None,
            startup: rexy_protocol::SandboxStartup::Finished,
            development: None,
        },
    });
    let mut command = rexy_protocol::CommandSummary {
        id: 1,
        argv: vec!["mise".into(), "--version".into()],
        directory: ".".into(),
        policy: "Host v1 · workspace write · network on".into(),
        edit_id: None,
        snapshot: "a".repeat(64),
        state: rexy_protocol::CommandState::Pending,
        permission: None,
    };
    app.context_window_tokens = Some(272_000);
    app.commands.update(vec![command.clone()]);
    app.suspended_children = 1;
    for priority in [
        crate::actions::Priority::Pending,
        crate::actions::Priority::Commands,
    ] {
        let entries = app.command_entries(priority);
        assert_eq!(entries[0].name, "commands");
        assert_eq!(entries[1].name, "sub-agents");
    }
    app.suspended_children = 0;
    let summary = app
        .session_info()
        .ok_or_else(|| io::Error::other("missing summary"))?;
    assert!(
        summary.contains("Context window: 272000 tokens"),
        "{summary}"
    );
    assert!(
        summary.contains("Status: Waiting for command approval\n"),
        "{summary}"
    );

    command.permission = Some(rexy_protocol::CommandPermission {
        optional: true,
        config_session_allowed: false,
        session_prefix: None,
        workspace_tool: None,
        session_allowed: false,
        reason: "Earlier request".into(),
        suggested_rules: Vec::new(),
    });
    app.commands.update(vec![command.clone()]);
    assert_eq!(
        app.command_approval_status().as_deref(),
        Some("Ready · 1 optional command review")
    );

    app.phase = Phase::Running;
    let summary = app
        .session_info()
        .ok_or_else(|| io::Error::other("missing summary"))?;
    assert!(
        summary.contains("Status: Working · Command review pending\n"),
        "{summary}"
    );

    command.state = rexy_protocol::CommandState::Rejected;
    app.commands.update(vec![command]);
    app.phase = Phase::Ready;
    let summary = app
        .session_info()
        .ok_or_else(|| io::Error::other("missing summary"))?;
    assert!(summary.contains("Status: Ready\n"), "{summary}");
    Ok(())
}

#[test]
fn streaming_reply_remains_scrollable_without_following_new_text() -> io::Result<()> {
    use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};

    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    app.session = Some("streaming".into());
    app.info = Some(ServerInfo {
        provider: None,
        account: None,
        version: VERSION,
        project_config: None,
        config_sources: None,
        workspace: "workspace".into(),
        model: "fixture".into(),
        commands_unavailable: None,
        sandbox: rexy_protocol::SandboxInfo {
            backend: "fixture".into(),
            output_publication: false,
            external_inputs: false,
            https_grants: false,
            unavailable: None,
            startup: rexy_protocol::SandboxStartup::Finished,
            development: None,
        },
    });
    app.cursor = 2;
    let mut draft = String::new();
    for line in 1..=40 {
        writeln!(draft, "Streaming line {line:02}\n").map_err(io::Error::other)?;
    }
    app.update_draft(Some(draft.clone()));
    reveal_paced_draft(&mut app);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    let draw = |app: &mut App, terminal: &mut Terminal<TestBackend>| -> io::Result<String> {
        let mut viewport = Viewport::default();
        let frame = terminal
            .draw(|frame| viewport = crate::view::draw(frame, app))
            .map_err(io::Error::other)?;
        app.update_viewport(viewport);
        Ok(frame.buffer.content().iter().map(Cell::symbol).collect())
    };
    let latest = draw(&mut app, &mut terminal)?;
    assert!(latest.contains("Streaming line 40"));
    app.scroll_wheel(false);
    let earlier = draw(&mut app, &mut terminal)?;
    assert!(earlier.contains("Streaming line 35"), "{earlier}");
    assert!(!earlier.contains("Streaming line 40"), "{earlier}");
    assert!(app.scroll > 0);

    app.update_draft(Some(format!("{draft}New streamed text.")));
    reveal_paced_draft(&mut app);
    let updated = draw(&mut app, &mut terminal)?;
    assert!(updated.contains("Streaming line 35"), "{updated}");
    assert!(!updated.contains("New streamed text."));
    app.input(
        Input::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
        &connection,
    )?;
    let previous = draw(&mut app, &mut terminal)?;
    assert!(!previous.contains("Streaming line 35"), "{previous}");
    app.input(
        Input::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
        &connection,
    )?;
    assert!(draw(&mut app, &mut terminal)?.contains("Streaming line 35"));
    app.scroll_wheel(true);
    assert!(draw(&mut app, &mut terminal)?.contains("New streamed text."));
    app.scroll_wheel(false);
    draw(&mut app, &mut terminal)?;

    app.update_draft(None);
    app.cursor = 3;
    app.transcript.push(Line::message(
        3,
        3,
        LineKind::Assistant,
        format!("{draft}Final reply."),
        MessageMetadata::default(),
    ));
    app.phase = Phase::Ready;
    let finished = draw(&mut app, &mut terminal)?;
    assert!(!finished.contains("Final reply."));
    assert!(
        finished.contains("New reply · Ctrl+End Latest"),
        "{finished}"
    );
    app.input(
        Input::Key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL)),
        &connection,
    )?;
    assert!(draw(&mut app, &mut terminal)?.contains("Final reply."));
    assert!(app.scroll_draft.is_none());
    Ok(())
}

#[test]
fn queue_arrows_move_between_wrapped_rows_at_normal_and_narrow_widths() -> io::Result<()> {
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("daily".into());
    app.phase = Phase::Ready;
    let text = "0123456789".repeat(17) + "END";
    for columns in [42, 80] {
        app.update_ui(columns, 24);
        app.queue = Some(Queue {
            editor: Some(Composer::at_end(text.clone())),
            ..Queue::default()
        });
        let cursor = |app: &App| {
            app.queue
                .as_ref()
                .and_then(|queue| queue.editor.as_ref())
                .map(|editor| editor.cursor)
        };
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
            &connection,
        )?;
        assert_eq!(
            cursor(&app),
            Some(text.len() - usize::from(app.queue_editor_width))
        );
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            &connection,
        )?;
        assert_eq!(cursor(&app), Some(text.len()));
    }
    Ok(())
}

#[test]
fn paste_does_not_change_the_draft_behind_access_review() -> io::Result<()> {
    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.composer = Composer::at_end("Saved draft".into());
    app.access_review = Some(("access-review".into(), 0));
    app.input(Input::Paste("unrelated clipboard".into()), &connection)?;
    assert_eq!(app.composer.text, "Saved draft");
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &connection,
    )?;
    app.input(Input::Paste(" plus more".into()), &connection)?;
    assert_eq!(app.composer.text, "Saved draft plus more");
    Ok(())
}

#[test]
fn using_a_stale_queue_edit_preserves_the_previous_draft_for_undo() {
    let mut app = App::new(None, Ui::default());
    app.composer = Composer::at_end("Existing draft".into());
    app.queue = Some(Queue {
        editor: Some(Composer::at_end("Revised follow-up".into())),
        stale: true,
        ..Queue::default()
    });
    app.use_queue_draft();
    assert_eq!(app.composer.text, "Revised follow-up");
    app.composer.undo();
    assert_eq!(app.composer.text, "Existing draft");
}
/// Lets the pacer commit everything it holds, as the event loop would.
fn reveal_paced_draft(app: &mut App) {
    let mut now = Instant::now();
    while let Some(wait) = app.pace_due(now) {
        now += wait.max(Duration::from_millis(1));
        app.pace_draft(now);
    }
}

fn following_app() -> (App, Connection, std::sync::mpsc::Receiver<Call>) {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("active".into());
    app.phase = Phase::Ready;
    app.following.subscribed();
    app.following.polled(Instant::now());
    (app, connection, calls)
}

#[test]
fn server_progress_fetches_events_without_waiting_for_the_poll() -> io::Result<()> {
    let (mut app, connection, calls) = following_app();

    app.tick(&connection)?;
    assert!(
        calls.try_recv().is_err(),
        "the fallback poll is not due yet"
    );

    app.notice(Notice::Progress("active".into()), &connection)?;
    assert!(matches!(
        calls.try_recv().map_err(io::Error::other)?,
        Call::Events { after: 0, .. }
    ));
    Ok(())
}

#[test]
fn progress_for_another_session_is_ignored() -> io::Result<()> {
    let (mut app, connection, calls) = following_app();

    app.notice(Notice::Progress("elsewhere".into()), &connection)?;

    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn progress_during_a_read_triggers_one_more_read_when_it_returns() -> io::Result<()> {
    let (mut app, connection, calls) = following_app();
    app.notice(Notice::Progress("active".into()), &connection)?;
    let first = calls.try_recv().map_err(io::Error::other)?;

    app.notice(Notice::Progress("active".into()), &connection)?;
    app.notice(Notice::Progress("active".into()), &connection)?;
    assert!(calls.try_recv().is_err(), "one read at a time");

    let page = serde_json::json!({
        "through": 0, "more": false, "paused": false, "events": [], "edits": [], "commands": []
    });
    app.notice(Notice::Reply(first, page), &connection)?;
    assert!(matches!(
        calls.try_recv().map_err(io::Error::other)?,
        Call::Events { .. }
    ));
    assert!(
        calls.try_recv().is_err(),
        "the missed progress needs only one read"
    );
    Ok(())
}

#[test]
fn a_server_that_cannot_push_keeps_the_timer_poll() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("active".into());
    app.phase = Phase::Ready;
    app.following.subscribed();
    app.following.polled(Instant::now());
    app.notice(
        Notice::Rejected(
            Call::Subscribe {
                session: "active".into(),
            },
            rexy_protocol::RemoteError {
                code: -32601,
                message: "Unknown method".into(),
            },
        ),
        &connection,
    )?;

    app.tick(&connection)?;

    assert!(matches!(calls.try_recv(), Ok(Call::Events { .. })));
    assert_eq!(app.error, None, "an unsupported push is not an error");
    Ok(())
}

#[test]
fn a_large_draft_chunk_appears_in_steps_and_the_reply_replaces_it_whole() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    let mut text = String::new();
    for line in 0..40 {
        writeln!(text, "streamed line {line}").map_err(io::Error::other)?;
    }

    app.update_draft(Some(text.clone()));
    let first = app.draft.as_ref().map_or(0, |draft| draft.text.len());
    let mut now = Instant::now();
    let mut steps = 1;
    while let Some(wait) = app.pace_due(now) {
        now += wait.max(Duration::from_millis(1));
        steps += usize::from(app.pace_draft(now));
    }

    assert!(
        first > 0 && first < text.len(),
        "first step shows {first} bytes"
    );
    assert!(steps > 3, "{steps} steps");
    assert_eq!(
        app.draft.as_ref().map(|draft| draft.text.as_str()),
        Some(text.as_str())
    );
    app.update_draft(None);
    assert!(app.draft.is_none());
    assert_eq!(app.pace_due(now), None);
    Ok(())
}

#[test]
fn pasting_files_creates_one_undoable_reference_edit() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    for name in ["one.rs", "two words.md", ".env"] {
        std::fs::write(root.join(name), "private contents")?;
    }
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.info = Some(serde_json::from_value(serde_json::json!({
        "version": VERSION, "workspace": root, "model": "offline", "sandbox":{"backend":"fixture"}
    }))?);
    let absolute = root.join("two words.md").display().to_string();
    for paste in [
        format!("one.rs '{absolute}'"),
        format!("one.rs {}", absolute.replace(' ', "\\ ")),
        "one.rs\ntwo words.md".into(),
    ] {
        app.composer = Composer::at_end("Compare ".into());
        app.input(Input::Paste(paste), &connection)?;
        assert_eq!(app.composer.text, "Compare @one.rs @\"two words.md\" ");
        app.composer.undo();
        assert_eq!(app.composer.text, "Compare ");
    }
    for text in [
        "read one.rs",
        "one.rs # comment",
        "missing.rs",
        ".env",
        "../one.rs",
        "one.rs\nother text",
    ] {
        app.composer = Composer::default();
        app.input(Input::Paste(text.into()), &connection)?;
        assert_eq!(app.composer.text, text);
    }
    app.composer = Composer::at_end("!cat ".into());
    app.input(Input::Paste(absolute.clone()), &connection)?;
    assert_eq!(app.composer.text, format!("!cat {absolute}"));
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn image_paste_retries_the_snapshot_after_restart_and_supports_removal() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let path = root.join("first image.png");
    image::RgbImage::new(4, 3)
        .save(&path)
        .map_err(io::Error::other)?;
    let open = || -> io::Result<App> {
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.session = Some("session".into());
        app.info = Some(serde_json::from_value(serde_json::json!({
            "version": VERSION, "workspace": root, "model": "fixture", "sandbox":{"backend":"fixture"}
        }))?);
        app.draft_store = Some(drafts::Store::new(Some(&root), &root, "stdio")?);
        app.recover_draft("session");
        Ok(app)
    };
    let (connection, calls) = Connection::test_requests();
    let mut app = open()?;
    app.input(Input::Paste(path.display().to_string()), &connection)?;
    assert_eq!(app.composer.text, "[Image #1] ");
    app.input(Input::Paste("Review this.".into()), &connection)?;
    std::fs::remove_file(path)?;
    let lock_path = std::fs::read_dir(root.join("drafts"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "lock"))
        .ok_or_else(|| io::Error::other("missing draft lock"))?;
    let lock = std::fs::OpenOptions::new().write(true).open(lock_path)?;
    lock.try_lock().map_err(io::Error::from)?;
    app.send(&connection)?;
    assert!(app
        .error
        .as_deref()
        .is_some_and(|error| error.contains("save draft")));
    assert!(
        calls.try_recv().is_err(),
        "sent without saving the retry ID"
    );
    lock.unlock()?;
    app.send(&connection)?;
    assert!(app.error.is_none(), "{:?}", app.error);
    let first = calls.try_recv().map_err(io::Error::other)?;
    let Call::SendImages {
        images,
        message_id,
        text,
        ..
    } = &first
    else {
        return Err(io::Error::other("missing image message"));
    };
    assert_eq!(text, "[Image #1] Review this.");
    assert_eq!(images.len(), 1);
    assert!(images[0].starts_with("data:image/png;base64,"));
    assert!(!message_id.is_empty());
    drop(app);
    let mut reopened = open()?;
    assert!(reopened.retrying_send(), "{:?}", reopened.error);
    reopened.send(&connection)?;
    let retry = calls.try_recv().map_err(io::Error::other)?;
    assert_eq!(serde_json::to_value(first)?, serde_json::to_value(retry)?);

    let mut app = open()?;
    app.composer.home();
    app.composer.right();
    app.composer.backspace();
    assert_eq!(app.composer.text, " Review this.");
    assert!(app.composer.images.is_empty());
    app.composer.undo();
    assert_eq!(app.composer.images.len(), 1);
    app.composer.backspace();
    app.persist_draft();
    assert!(open()?.composer.images.is_empty());
    assert_eq!(std::fs::read_dir(root.join("drafts"))?.count(), 2);
    Ok(())
}

#[test]
fn mixed_file_pastes_number_images_in_order_and_reject_invalid_images() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let workspace = root.join("project");
    std::fs::create_dir(&workspace)?;
    std::fs::write(workspace.join("notes.md"), "fixture")?;
    image::RgbImage::new(4, 3)
        .save(root.join("outside.png"))
        .map_err(io::Error::other)?;
    image::RgbImage::new(3, 2)
        .save(workspace.join("one.jpg"))
        .map_err(io::Error::other)?;
    let paths = format!("one.jpg notes.md '{}'", root.join("outside.png").display());
    let paste = crate::paste::files(&workspace, &paths)
        .ok_or_else(|| io::Error::other("expected file paste"))??;
    let mut composer = Composer::at_end("Å ".into());
    composer.paste(paste).map_err(io::Error::other)?;
    assert_eq!(composer.text, "Å [Image #1] @notes.md [Image #2] ");
    assert!(composer.images[0].url.starts_with("data:image/jpeg;"));
    assert!(composer.images[1].url.starts_with("data:image/png;"));
    composer.home();
    composer.right();
    composer.right();
    composer.delete();
    assert_eq!(composer.text, "Å  @notes.md [Image #1] ");
    assert!(composer.images[0].url.starts_with("data:image/png;"));
    composer.undo();
    assert_eq!(composer.images.len(), 2);
    std::fs::write(workspace.join("broken.png"), "plain text")?;
    assert!(matches!(
        crate::paste::files(&workspace, "notes.md broken.png"),
        Some(Err(_))
    ));
    assert!(crate::paste::files(&workspace, "explain one.jpg").is_none());
    Ok(())
}

#[test]
fn slash_suggests_frequent_actions_and_finds_the_full_catalog_by_prefix() {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    let entries = app.slash_entries("");
    assert_eq!(entries.len(), 6);
    assert!(!entries.iter().any(|entry| entry.name == "reload-ui"));
    app.phase = Phase::Running;
    assert_eq!(app.slash_entries("").len(), 8);
    let entries = app.slash_entries("reload");
    assert_eq!(
        crate::actions::slash_matches("reload", &entries)[0].name,
        "reload-ui"
    );
}

#[test]
fn pending_decisions_are_discoverable_and_opening_never_grants_access() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    app.session = Some("parent".into());
    app.access = Some(rexy_protocol::AccessRequest {
        id: "proposal".into(),
        operation: "Delegate".into(),
        assignments: vec!["Review".into()],
        path: "fixture".into(),
        revision: None,
        expected_text: None,
        replacement: None,
    });
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(app.access_review.is_some());
    app.key(KeyCode::Esc.into(), &connection)?;
    app.question = Some(rexy_protocol::Question {
        sequence: 17,
        text: "Which storage?".into(),
        choices: vec!["SQLite".into()],
        blocking: false,
    });
    app.key(KeyCode::Enter.into(), &connection)?;
    let palette = app
        .palette
        .as_ref()
        .ok_or_else(|| io::Error::other("missing decisions"))?;
    let entries = app.command_entries(palette.priority);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].title, "Review sub-agent request");
    app.key(KeyCode::Esc.into(), &connection)?;
    app.composer = Composer::from_draft("Draft text".into(), 5);
    app.open_command_palette();
    app.input(Input::Paste("approve".into()), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(app.access_review.is_some());
    app.key(KeyCode::Esc.into(), &connection)?;
    app.access = None;
    app.open_command_palette();
    app.key(KeyCode::Enter.into(), &connection)?;
    app.key(KeyCode::Down.into(), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;
    app.input(Input::Paste("JSON".into()), &connection)?;
    assert!(calls.try_recv().is_err());
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(
        matches!(calls.try_recv(),Ok(Call::Answer {question:17, session, text}) if session=="parent" && text=="JSON")
    );
    assert_eq!(app.composer.text, "Draft text");
    assert_eq!(app.composer.cursor, 5);
    Ok(())
}

#[test]
fn queue_after_current_prepares_the_draft_without_submitting_it() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    app.session = Some("parent".into());
    app.composer = Composer::at_end("Review the tests".into());
    app.open_command_palette();
    app.input(Input::Paste("queue-next".into()), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;
    assert_eq!(app.composer.text, "/queue-next Review the tests");
    assert!(calls.try_recv().is_err());
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(matches!(calls.try_recv(),Ok(Call::SendAfter{text,..}) if text=="Review the tests"));
    Ok(())
}

fn export_question() -> rexy_protocol::Question {
    rexy_protocol::Question {
        sequence: 17,
        text: "Which format?".into(),
        choices: vec!["CSV".into(), "JSON".into()],
        blocking: true,
    }
}

#[test]
fn blocking_question_focuses_once_after_the_run_ends() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("parent".into());
    app.phase = Phase::Running;
    app.update_question(Some(export_question()));
    assert!(app.result.is_none());
    app.phase = Phase::Ready;
    app.update_question(Some(export_question()));
    assert!(app.result.is_some());
    app.key(KeyCode::Esc.into(), &connection)?;
    app.update_question(Some(export_question()));
    assert!(app.result.is_none());
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(calls.try_recv().is_err());
    app.key(KeyCode::Char('2').into(), &connection)?;
    assert!(
        matches!(calls.try_recv(), Ok(Call::Answer { question:17, session, text }) if session=="parent" && text=="JSON")
    );
    app.update_question(Some(export_question()));
    assert!(app.result.is_none());
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn answer_draft_survives_back_and_later_only_for_the_same_question() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("parent".into());
    app.phase = Phase::Ready;
    app.update_question(Some(export_question()));
    app.input(Input::Paste("Use JSON.".into()), &connection)?;
    for key in [
        KeyCode::Left,
        KeyCode::Esc,
        KeyCode::Esc,
        KeyCode::Enter,
        KeyCode::Char('3'),
    ] {
        app.key(key.into(), &connection)?;
    }
    let editor = app
        .choice_editor()
        .ok_or_else(|| io::Error::other("missing draft"))?;
    assert_eq!(editor.text, "Use JSON.");
    assert_eq!(editor.cursor, 8);
    app.update_question(Some(rexy_protocol::Question {
        sequence: 18,
        choices: Vec::new(),
        ..export_question()
    }));
    assert!(app
        .choice_editor()
        .is_some_and(|editor| editor.text.is_empty()));
    app.key(KeyCode::Char('2').into(), &connection)?;
    assert!(calls.try_recv().is_err());
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(matches!(calls.try_recv(), Ok(Call::Answer {question:18, text, ..}) if text=="2"));
    Ok(())
}

#[test]
fn a_question_during_typing_keeps_focus_and_requires_an_explicit_destination() -> io::Result<()> {
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("parent".into());
    app.phase = Phase::Ready;
    app.composer = Composer::at_end("Draft".into());
    app.update_question(Some(export_question()));
    app.key(KeyCode::Char('2').into(), &connection)?;
    assert_eq!(app.composer.text, "Draft2");
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(calls.try_recv().is_err());
    app.key(KeyCode::Esc.into(), &connection)?;
    assert_eq!(app.composer.text, "Draft2");
    app.key(KeyCode::Enter.into(), &connection)?;
    app.key(KeyCode::Enter.into(), &connection)?;
    assert!(matches!(calls.try_recv(),Ok(Call::Answer {question:17, text,..}) if text=="Draft2"));
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn scheduled_child_wait_does_not_turn_into_a_failure() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    for (sequence, kind) in [(1, "suspended"), (2, "ended")] {
        let event = serde_json::from_value(serde_json::json!({
            "sequence":sequence, "kind":kind, "reason":"subagent_wait"
        }))?;
        app.append_event(event, sequence, false);
    }
    assert!(app.phase == Phase::WaitingForAgent);
    app.update_question(Some(rexy_protocol::Question {
        blocking: false,
        ..export_question()
    }));
    assert_eq!(
        app.pending_label().as_deref(),
        Some("Waiting for sub-agent results · 1 question")
    );
    Ok(())
}
