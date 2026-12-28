//! Rendering tests for the screens.

use super::*;
use super::{
    layout::{COLUMN_WIDTH, INLINE_INSET},
    transcript::{message_details, text_rows, TranscriptBlock},
    workspace::workspace_label,
};
use crate::app::Line as TranscriptLine;
use crate::{
    actions::Palette,
    app::{App, LineKind, MessageMetadata, Phase},
    composer::Composer,
    models::Picker as ModelPicker,
    sessions::Picker,
    theme::SurfaceColors,
    ui::{ModelAlignment, Ui, UserAlignment},
};
use jiff::{tz::TimeZone, Timestamp, Zoned};
use ratatui_core::{backend::TestBackend, terminal::Terminal};
use ratatui_core::{layout::Rect, style::Color};
use rexy_protocol::CommandState;
use unicode_width::UnicodeWidthStr;

fn screen(app: &App, width: u16, height: u16) -> io::Result<String> {
    screen_at(app, width, height, Timestamp::now().as_millisecond())
}

fn screen_at(app: &App, width: u16, height: u16, now_ms: i64) -> io::Result<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| {
            draw_at(frame, app, now_ms);
        })
        .map_err(io::Error::other)?;
    Ok(screen_text(&terminal, width))
}

fn screen_text(terminal: &Terminal<TestBackend>, width: u16) -> String {
    terminal
        .backend()
        .buffer()
        .content
        .chunks(usize::from(width))
        .map(|line| {
            line.iter()
                .map(ratatui_core::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn startup_keeps_rexy_in_place_until_the_session_opens() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    let workspace = screen(&app, 80, 24)?;
    let rows = workspace.lines().collect::<Vec<_>>();
    assert_eq!(
        rows[5].trim_end(),
        r"                                          .  /\  ."
    );
    assert_eq!(
        rows[15].trim_end(),
        "                                 _|      |_    '------'"
    );
    assert_eq!(
        rows[17].trim_end(),
        "                               Opening workspace…"
    );
    assert!(workspace.contains("Ctrl+Q Quit"));
    assert!(!workspace.contains("Write a prompt"));

    app.info = Some(serde_json::from_value(serde_json::json!({
        "version": rexy_protocol::VERSION,
        "workspace": "/local/project",
        "model": "Offline",
        "sandbox": {"backend": "fixture"}
    }))?);
    let session = screen(&app, 80, 24)?;
    assert!(session.lines().take(17).eq(rows[..17].iter().copied()));
    assert!(session.contains("Opening session…"));

    app.phase = Phase::Ready;
    let ready = screen(&app, 80, 24)?;
    assert!(ready.contains("Write a prompt"));
    assert!(!ready.contains("~~~~"));
    Ok(())
}

#[test]
fn startup_fits_small_terminals_and_steps_aside_for_errors() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    for (width, height) in [(29, 24), (80, 12), (12, 6)] {
        let display = screen(&app, width, height)?;
        assert!(display.contains("Opening"), "{display}");
        assert!(!display.contains("~~~~"), "{display}");
    }

    app.error = Some("Cannot open this session".into());
    let display = screen(&app, 80, 24)?;
    assert!(display.contains("Cannot open this session"));
    assert!(!display.contains("~~~~"));
    Ok(())
}

#[test]
fn spinner_redraws_on_step_boundaries_only_while_work_is_visible() -> io::Result<()> {
    use std::time::Duration;

    let mut terminal = Terminal::new(TestBackend::new(76, 22)).map_err(io::Error::other)?;
    let mut delay = |app: &App, now_ms| -> io::Result<_> {
        let mut viewport = Viewport::default();
        terminal
            .draw(|frame| viewport = draw_at(frame, app, now_ms))
            .map_err(io::Error::other)?;
        Ok(viewport.redraw_after)
    };
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    assert_eq!(delay(&app, 0)?, Some(Duration::from_millis(80)));
    assert_eq!(delay(&app, 55)?, Some(Duration::from_millis(25)));
    assert!(screen_at(&app, 76, 22, 79)?.contains("⠋ Working"));
    assert!(screen_at(&app, 76, 22, 80)?.contains("⠙ Working"));

    app.show_workspace = true;
    assert_eq!(delay(&app, 80)?, None);
    app.show_workspace = false;
    app.replaying = true;
    assert_eq!(delay(&app, 80)?, None);
    app.replaying = false;
    app.phase = Phase::Paused;
    assert_eq!(delay(&app, 80)?, None);
    app.phase = Phase::Ready;
    assert_eq!(delay(&app, 80)?, None);
    Ok(())
}

#[test]
fn work_row_uses_one_timer_and_stops_animating_during_pause() -> io::Result<()> {
    use rexy_protocol::{ActivityPage, WorkStep};

    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    let mut phase = |step, now_ms, summarizing| {
        app.activity.ingest(
            ActivityPage {
                work: Some(step),
                task_stage: None,
                summarizing,
                work_started_at_ms: Some(1000),
                records: Vec::new(),
                tool_calls: Vec::new(),
            },
            0,
            0,
        );
        screen_at(&app, 76, 22, now_ms)
    };
    let waiting = phase(WorkStep::WaitingForModel, 3200, false)?;
    let summary = phase(WorkStep::Preparing, 4200, true)?;
    assert!(
        summary.contains("Summarizing conversation · 3s"),
        "{summary}"
    );
    let streaming = phase(WorkStep::WritingReply, 5320, false)?;
    let row = |display: &str, label: &str| {
        display
            .lines()
            .find(|line| line.contains(label))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let waiting_row = row(&waiting, "Waiting for model");
    let reply_row = row(&streaming, "Writing reply");
    assert!(
        waiting_row.contains("Waiting for model · 2s") && waiting_row.ends_with("Ctrl+C Pause"),
        "{waiting}"
    );
    assert!(
        reply_row.contains("Writing reply · 4s") && reply_row.ends_with("Ctrl+C Pause"),
        "{streaming}"
    );
    assert_ne!(waiting_row.chars().next(), reply_row.chars().next());

    app.phase = Phase::Paused;
    app.activity.paused_elapsed_ms = Some(4500);
    let paused = screen_at(&app, 76, 22, 20000)?;
    assert_eq!(paused, screen_at(&app, 76, 22, 30000)?);
    let paused_row = row(&paused, "Paused after 4s");
    assert!(
        paused_row.starts_with("Paused after 4s") && paused_row.ends_with("Ctrl+R Resume"),
        "{paused}"
    );
    assert!(!paused.contains("Ctrl+C Pause"), "{paused}");
    Ok(())
}

use std::io;

#[test]
fn configured_colors_reach_saved_replies_drafts_and_tool_results() -> io::Result<()> {
    use rexy_protocol::{Generation, ToolOutcome};

    let config = tempfile::NamedTempFile::new()?;
    std::fs::write(
        config.path(),
        br"return {
            theme = {
                metadata = '#879bbc',
                markdown = { heading = '#ca87f0', strong = '#fbb0a9', inline_code = '#83e4bb' },
                activity = { success = '#a9ee71', error = '#ff888a', warning = '214' },
            },
        }",
    )?;
    let ui = Ui::load(Some(config.path()), true);
    assert!(ui.error.is_none(), "{:?}", ui.error);
    let mut app = App::new(None, ui);
    app.phase = Phase::Running;
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        "# Saved heading\n\n**Bold text** and `a command`.".into(),
        MessageMetadata {
            at_ms: None,
            generation: Some(Generation {
                output_tokens: 15,
                duration_ms: Some(500),
            }),
            ..MessageMetadata::default()
        },
    ));
    app.activity
        .legacy_tool(2, "workspace.read".into(), ToolOutcome::Succeeded);
    app.activity
        .legacy_tool(3, "workspace.list".into(), ToolOutcome::Unknown);
    app.activity
        .legacy_tool(4, "workspace.search".into(), ToolOutcome::Failed);
    app.activity.toggle_turn(2);
    app.update_draft(Some("# Draft heading".into()));

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| {
            draw(frame, &app);
        })
        .map_err(io::Error::other)?;
    check_colors(
        terminal.backend().buffer(),
        &[
            ("Saved heading", Color::Rgb(202, 135, 240)),
            ("Draft heading", Color::Rgb(202, 135, 240)),
            ("Bold text", Color::Rgb(251, 176, 169)),
            ("a command", Color::Rgb(131, 228, 187)),
            ("15 output tokens", Color::Rgb(135, 155, 188)),
            ("Read workspace file", Color::Rgb(169, 238, 113)),
            ("outcome unknown", Color::Indexed(214)),
            ("failed", Color::Rgb(255, 136, 138)),
        ],
    )
}

fn check_colors(
    buffer: &ratatui_core::buffer::Buffer,
    expected: &[(&str, Color)],
) -> io::Result<()> {
    for &(label, color) in expected {
        let cells = buffer
            .content
            .windows(label.len())
            .find(|cells| {
                cells
                    .iter()
                    .flat_map(|cell| cell.symbol().chars())
                    .eq(label.chars())
            })
            .ok_or_else(|| io::Error::other(format!("Missing text: {label}")))?;
        assert!(
            cells.iter().all(|cell| cell.fg == color),
            "Unexpected color for {label}"
        );
    }
    Ok(())
}

#[test]
fn annotate_adds_lines_under_messages_a_few_per_update() -> io::Result<()> {
    let ui = Ui::from_source(
        "return { annotate = function(message)
            if message.role == 'assistant' then
                return { { { text = 'note ' .. message.sequence, role = 'success' } } }
            end
        end }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    for sequence in 1..=40 {
        app.transcript.push(crate::app::Line::message(
            sequence,
            sequence,
            LineKind::Assistant,
            format!("reply {sequence}"),
            crate::app::MessageMetadata::default(),
        ));
    }
    app.update_ui(100, 30);
    assert_eq!(app.ui.annotation(40).len(), 1);
    assert!(
        app.ui.annotation(24).is_empty(),
        "newest messages come first"
    );
    app.update_ui(100, 30);
    assert_eq!(app.ui.annotation(24).len(), 1);

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| {
            draw(frame, &app);
        })
        .map_err(io::Error::other)?;
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui_core::buffer::Cell::symbol)
        .collect();
    let reply = text
        .find("reply 40")
        .ok_or_else(|| io::Error::other("no reply"))?;
    let note = text
        .find("note 40")
        .ok_or_else(|| io::Error::other("no note"))?;
    assert!(note > reply);
    Ok(())
}

#[test]
fn surface_and_status_colors_follow_the_theme() -> io::Result<()> {
    let ui = Ui::from_source(
        "return { theme = {
            surface = { accent = '#0d0e0f', composer_background = '#0a0b0c' },
            activity = { warning = '#123456' },
        } }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    app.workspace_mode = Some(rexy_protocol::WorkspaceMode::Work);
    app.update_ui(100, 30);
    let render = |app: &App| -> io::Result<ratatui_core::buffer::Buffer> {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| {
                draw(frame, app);
            })
            .map_err(io::Error::other)?;
        Ok(terminal.backend().buffer().clone())
    };
    let find = |buffer: &ratatui_core::buffer::Buffer, label: &str| {
        buffer
            .content
            .windows(label.len())
            .position(|cells| {
                cells
                    .iter()
                    .flat_map(|cell| cell.symbol().chars())
                    .eq(label.chars())
            })
            .ok_or_else(|| io::Error::other(format!("Missing text: {label}")))
    };
    let buffer = render(&app)?;
    let work = find(&buffer, "Work")?;
    assert_eq!(buffer.content[work].fg, Color::Rgb(13, 14, 15));
    assert_eq!(buffer.content[work].bg, Color::Rgb(10, 11, 12));

    app.edits.update(vec![rexy_protocol::EditSummary {
        id: 3,
        path: "notes.md".into(),
        digest: "d".into(),
        state: rexy_protocol::EditState::Pending,
        detail: None,
    }]);
    app.edits.visible = true;
    let buffer = render(&app)?;
    let pending = find(&buffer, "Needs approval")?;
    assert_eq!(buffer.content[pending].fg, Color::Rgb(18, 52, 86));
    Ok(())
}

#[test]
fn script_panels_stack_and_the_status_line_uses_theme_roles() -> io::Result<()> {
    let ui = Ui::from_source(
        "return {
            theme = { activity = { success = '#a9ee71' } },
            panels = {
                a = function() return { placement = 'top', title = 'Build', lines = {
                    { 'Tests ', { text = 'passing', role = 'success' } },
                } } end,
                b = function() return { placement = 'right', title = 'Notes', lines = { 'one' } } end,
            },
            status = function() return { { text = 'lua-status', fg = '#010203' } } end,
        }",
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let mut app = App::new(None, ui);
    app.phase = Phase::Ready;
    app.update_ui(100, 30);
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| {
            draw(frame, &app);
        })
        .map_err(io::Error::other)?;
    let buffer = terminal.backend().buffer();
    let find = |label: &str| {
        buffer
            .content
            .windows(label.len())
            .position(|cells| {
                cells
                    .iter()
                    .flat_map(|cell| cell.symbol().chars())
                    .eq(label.chars())
            })
            .ok_or_else(|| io::Error::other(format!("Missing text: {label}")))
    };
    let width = usize::from(buffer.area.width);
    let (build, notes, passing, status) = (
        find("Build")?,
        find("Notes")?,
        find("passing")?,
        find("lua-status")?,
    );
    assert!(
        build / width < notes / width,
        "top panel is above the side panel"
    );
    assert!(notes % width > width / 2, "side panel is on the right");
    assert_eq!(buffer.content[passing].fg, Color::Rgb(169, 238, 113));
    assert_eq!(buffer.content[status].fg, Color::Rgb(1, 2, 3));
    Ok(())
}

#[test]
fn narrow_history_shows_a_match_near_the_end_of_a_long_line() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.transcript.push(TranscriptLine::message(
        2,
        2,
        LineKind::Assistant,
        format!("{} Återställning klar", " Earlier detail".repeat(9)),
        MessageMetadata::default(),
    ));
    let mut search = crate::history::Search::new(2, 2);
    search.insert("återställning");
    app.search = Some(search);

    let display = screen(&app, 44, 14)?;
    assert!(display.contains("Återställning"), "{display}");
    assert!(
        display.contains("Enter Jump") && display.contains("Ctrl+B Fork"),
        "{display}"
    );
    Ok(())
}

#[test]
fn history_uses_extra_rows_and_columns_on_a_large_terminal() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    for sequence in 1..=14 {
        app.transcript.push(TranscriptLine::message(
            sequence,
            sequence,
            LineKind::User,
            format!("Saved message {sequence}"),
            MessageMetadata::default(),
        ));
    }
    app.search = Some(crate::history::Search::new(14, 14));
    let compact = screen(&app, 44, 14)?;
    let compact_results = compact
        .lines()
        .filter(|row| row.contains("You   Saved message"))
        .count();
    assert!((1..14).contains(&compact_results), "{compact}");
    assert!(
        compact.contains("Enter Jump") && compact.contains("Esc Back"),
        "{compact}"
    );

    let mut terminal = Terminal::new(TestBackend::new(212, 64)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| {
            draw(frame, &app);
        })
        .map_err(io::Error::other)?;
    let buffer = terminal.backend().buffer();
    let rows: Vec<_> = buffer
        .content
        .chunks(212)
        .map(|row| {
            row.iter()
                .map(ratatui_core::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect();
    assert_eq!(
        rows.iter()
            .filter(|row| row.contains("You   Saved message"))
            .count(),
        14
    );
    let input_row = rows
        .iter()
        .position(|row| row.contains("Search messages"))
        .ok_or_else(|| io::Error::other("missing history search field"))?;
    let field = &buffer.content[212 * input_row..212 * (input_row + 1)];
    assert!(
        field
            .iter()
            .filter(|cell| cell.bg == SurfaceColors::default().field_background)
            .count()
            > 130
    );
    for row in input_row - 1..=input_row + 1 {
        assert_eq!(
            buffer.content[212 * row + 106].bg,
            SurfaceColors::default().field_background
        );
    }
    Ok(())
}

#[test]
fn history_dialog_and_search_field_stay_in_place_while_filtering() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    for sequence in 1..=13 {
        app.transcript.push(TranscriptLine::message(
            sequence,
            sequence,
            LineKind::User,
            format!("Short target {sequence}"),
            MessageMetadata::default(),
        ));
    }
    app.transcript.push(TranscriptLine::message(
        14,
        14,
        LineKind::Assistant,
        format!("Long target\n{}", "More detail\n".repeat(8)),
        MessageMetadata::default(),
    ));

    for (width, height) in [(212, 64), (44, 14)] {
        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).map_err(io::Error::other)?;
        let mut initial = None;
        for query in ["", "Short target 13", "Long target", "No matching text", ""] {
            let mut search = crate::history::Search::new(14, 14);
            search.insert(query);
            app.search = Some(search);
            terminal
                .draw(|frame| {
                    draw(frame, &app);
                })
                .map_err(io::Error::other)?;
            let cursor = terminal.get_cursor_position().map_err(io::Error::other)?;
            let bounds: Vec<_> = terminal
                .backend()
                .buffer()
                .content
                .chunks(usize::from(width))
                .enumerate()
                .filter_map(|(y, row)| {
                    (row[usize::from(width / 2)].bg == SurfaceColors::default().menu_background)
                        .then_some(y)
                })
                .collect();
            let layout = (bounds.first().copied(), bounds.last().copied(), cursor.y);
            assert!(layout.0.is_some(), "missing dialog at {width}x{height}");
            assert_eq!(
                *initial.get_or_insert(layout),
                layout,
                "{width}x{height}, query {query:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn context_dialog_shows_saved_content_and_keeps_the_composer_in_view() -> io::Result<()> {
    for summary in ["context_summary", "conversation_summary"] {
        context_dialog_shows_summary(summary)?;
    }
    Ok(())
}

fn context_dialog_shows_summary(summary: &str) -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.composer.insert("Preserve this draft");
    app.transcript.push(TranscriptLine::message(
        2,
        2,
        LineKind::User,
        "Review the change".into(),
        MessageMetadata::default(),
    ));
    app.context = Some(crate::history::Context {
        report: Some(rexy_protocol::ContextReport {
            request: 3,
            model: "Example model".into(),
            memory: 1,
            output_limit: 4096,
            input_tokens: Some(103),
            cached_input_tokens: None,
            cache_write_tokens: None,
            response_duration_ms: None,
            records: vec![
                rexy_protocol::ContextRecord {
                    sequence: 1,
                    kind: summary.into(),
                    truncated: false,
                },
                rexy_protocol::ContextRecord {
                    sequence: 2,
                    kind: "message".into(),
                    truncated: true,
                },
            ],
        }),
        position: 0,
    });
    let display = screen(&app, 100, 25)?;
    for label in [
        "Preserve this draft",
        "Model context",
        "Review the change",
        "Clipped",
        "Earlier context compacted",
        "Earlier context summary",
        "Enter Jump",
    ] {
        assert!(display.contains(label), "{display}");
    }
    Ok(())
}

#[test]
fn accepted_idle_prompt_shows_starting_without_the_queue_label() -> io::Result<()> {
    use crate::connection::{Connection, Notice};
    use rexy_protocol::Call;
    use serde_json::json;

    let (connection, _calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("fixture".into());
    app.phase = Phase::Ready;
    let send = Call::Send {
        session: "fixture".into(),
        message_id: "first".into(),
        text: "First prompt".into(),
    };
    app.notice(Notice::Reply(send, json!({"added": true})), &connection)?;

    let display = screen(&app, 90, 22)?;
    assert!(display.contains("Starting…"), "{display}");
    assert!(!display.contains("queued"), "{display}");
    Ok(())
}

#[test]
fn queued_prompt_has_feedback_before_the_history_reply() -> io::Result<()> {
    use crate::{
        app::Input,
        connection::{Connection, Notice},
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rexy_protocol::Call;
    use serde_json::json;

    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("fixture".into());
    app.phase = Phase::Running;
    app.composer = Composer::at_end("Queued follow-up".into());
    app.refresh(&connection)?;
    let earlier_history = calls.try_recv().map_err(io::Error::other)?;
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &connection,
    )?;
    let send = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(send, Call::Send { .. }));
    assert!(screen(&app, 90, 22)?.contains("Sending prompt…"));
    let snapshot = json!({
        "through": 0, "more": false, "paused": false, "events": [], "commands": [], "edits": []
    });
    app.notice(
        Notice::Reply(earlier_history, snapshot.clone()),
        &connection,
    )?;
    assert!(screen(&app, 90, 22)?.contains("Sending prompt…"));

    app.notice(Notice::Reply(send, json!({ "added": true })), &connection)?;
    assert!(screen(&app, 90, 22)?.contains("Prompt queued"));
    let history = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(history, Call::Events { .. }));
    app.notice(Notice::Reply(history, snapshot), &connection)?;
    assert!(!screen(&app, 90, 22)?.contains("Prompt queued"));

    app.phase = Phase::Stopped("tool_call_limit".into());
    assert!(screen(&app, 90, 22)?.contains("Run reached its tool-call limit"));
    Ok(())
}

#[test]
fn narrow_queue_editor_keeps_text_error_and_controls_visible() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    let text = "First line\nSecond line";
    app.queue = Some(crate::queue::Queue {
        editor: Some(Composer::at_end(text.into())),
        failure: Some("The worker has taken this prompt".into()),
        ..crate::queue::Queue::default()
    });
    let display = screen(&app, 42, 14)?;
    for label in [
        "Edit queued prompt",
        "Second line",
        "The worker has taken this prompt",
        "Enter Save",
        "Esc Back",
        "Ctrl+J New line",
    ] {
        assert!(display.contains(label), "{display}");
    }
    Ok(())
}

#[test]
fn renders_latest_reply_and_controls_on_small_terminal() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.session = Some("main".into());
    app.phase = Phase::Ready;
    for _ in 0..20 {
        app.transcript.push(TranscriptLine::message(
            0,
            0,
            LineKind::User,
            "Earlier request".into(),
            MessageMetadata::default(),
        ));
    }
    app.transcript.push(TranscriptLine::message(
        0,
        0,
        LineKind::Assistant,
        "This is the latest reply.".into(),
        MessageMetadata::default(),
    ));
    let display = screen(&app, 44, 13)?;
    assert!(display.contains("This is the latest reply."), "{display}");
    assert!(display.contains("Write a follow-up"));
    assert!(display.contains("Ctrl+P Menu"));
    Ok(())
}

#[test]
fn command_menus_keep_the_composer_and_transcript_in_view() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.transcript.push(TranscriptLine::message(
        0,
        0,
        LineKind::Assistant,
        "Reply still visible".into(),
        MessageMetadata::default(),
    ));
    app.composer.insert("/mod");
    app.slash = Some(0);
    let slash = screen(&app, 48, 22)?;
    assert!(
        slash.contains("/models") && slash.contains("Reply still visible"),
        "{slash}"
    );

    app.slash = None;
    app.palette = Some(Palette {
        query: "memory".into(),
        ..Palette::default()
    });
    let palette = screen(&app, 100, 22)?;
    assert!(palette.contains("Search memory"), "{palette}");
    assert!(
        palette.contains("Reply still visible") && palette.contains("/mod"),
        "{palette}"
    );
    assert!(!palette.contains("/models"), "{palette}");
    Ok(())
}

#[test]
fn wide_dialog_keeps_the_transcript_position_while_filtering() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        format!("{}Last reply line", "Earlier reply\n".repeat(36)),
        MessageMetadata::default(),
    ));
    let width = 212;
    let height = 31;
    let baseline = screen(&app, width, height)?;
    let before = baseline
        .lines()
        .position(|row| row.contains("Last reply line"));
    assert!(before.is_some());
    app.palette = Some(Palette::default());
    let opened = screen(&app, width, height)?;
    let border = |display: &str| {
        display
            .lines()
            .enumerate()
            .find_map(|(row, line)| line.find('╭').map(|byte| (row, line[..byte].width())))
    };
    let (top, left) = border(&opened).ok_or_else(|| io::Error::other("dialog outline missing"))?;
    assert_eq!(left, 35);
    assert!(top > 2);
    let bottom = opened
        .lines()
        .position(|row| row.contains('╰'))
        .ok_or_else(|| io::Error::other("dialog bottom edge missing"))?;
    assert!(bottom - top + 1 > 17, "{opened}");
    assert_eq!(
        opened
            .lines()
            .position(|row| row.contains("Last reply line")),
        before,
        "{opened}"
    );

    app.palette = Some(Palette {
        query: "memory".into(),
        ..Palette::default()
    });
    let filtered = screen(&app, width, height)?;
    assert_eq!(border(&filtered), Some((top, left)), "{filtered}");
    assert!(filtered.contains("Search memory"), "{filtered}");
    assert_eq!(
        filtered
            .lines()
            .position(|row| row.contains("Last reply line")),
        before,
        "{filtered}"
    );
    Ok(())
}

#[test]
fn wide_slash_menu_has_six_rows_without_covering_the_reply() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    let reply = format!("{} reply suffix\n", "word ".repeat(21)).repeat(32);
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        reply,
        MessageMetadata::default(),
    ));
    app.composer.insert("/");
    app.slash = Some(0);
    let display = screen(&app, 212, 31)?;
    let lines: Vec<_> = display.lines().collect();
    let menu_top = lines
        .iter()
        .position(|row| row.contains("──────"))
        .ok_or_else(|| io::Error::other("inline menu boundary missing"))?;
    assert!(lines[..menu_top]
        .iter()
        .any(|row| row.contains("reply suffix")));
    assert!(
        !lines[menu_top..]
            .iter()
            .any(|row| row.contains("reply suffix")),
        "{display}"
    );
    assert_eq!(
        lines[menu_top + 1..menu_top + 7]
            .iter()
            .filter(|row| row.trim_start_matches([' ', '›']).starts_with('/'))
            .count(),
        6,
        "{display}"
    );
    Ok(())
}

#[test]
fn clipped_message_padding_does_not_leave_an_empty_user_card() -> io::Result<()> {
    let mut terminal = Terminal::new(TestBackend::new(40, 1)).map_err(io::Error::other)?;
    let block = TranscriptBlock::new(
        text_rows("A user message"),
        LineKind::User,
        Rect::new(0, 0, 40, 20),
        &Ui::default(),
    );
    let skip = block.height() - 1;
    terminal
        .draw(|frame| block.draw(frame, frame.area(), skip, false, &SurfaceColors::default()))
        .map_err(io::Error::other)?;
    assert_eq!(terminal.backend().buffer()[(0, 0)].symbol(), " ");
    Ok(())
}

#[test]
fn restored_connection_offers_resume_without_the_picker() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Stopped("provider_connection_unavailable".into());
    app.current_provider = Some("Unavailable connection".into());
    assert!(screen(&app, 100, 24)?.contains("Ctrl+L"));
    app.current_provider = Some("ChatGPT · default".into());
    let restored = screen(&app, 100, 24)?;
    assert!(
        restored.contains("Ctrl+R Resume with the saved connection"),
        "{restored}"
    );
    assert!(!restored.contains("Ctrl+L"), "{restored}");
    Ok(())
}

#[test]
fn collapsed_program_issues_keep_causes_and_expansion_keeps_each_record() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    let page = serde_json::from_value(serde_json::json!({
        "tool_calls":[{"sequence":1,"turn":1,"name":"tools.execute","id":"p","label":"Run Lua program"}],
        "records":[
            {"sequence":2,"turn":1,"kind":"tool","name":"workspace.list","call_id":"p:read:0","outcome":"failed","summary":"Path unavailable"},
            {"sequence":3,"turn":1,"kind":"tool","name":"tools.execute","call_id":"p","outcome":"failed","summary":"A nested read failed"},
            {"sequence":4,"turn":1,"kind":"tool","name":"tools.execute","outcome":"failed","summary":"Invalid Lua syntax"},
            {"sequence":5,"turn":1,"kind":"tool","name":"tools.execute","outcome":"failed","summary":"Invalid Lua syntax"}
        ]
    }))?;
    app.activity.ingest(page, 0, 5);
    let summary = screen(&app, 100, 24)?;
    assert!(
        summary.contains("3 failed") && summary.contains("Path unavailable"),
        "{summary}"
    );
    assert!(
        summary.contains("Invalid Lua syntax ×2") && !summary.contains("A nested read failed"),
        "{summary}"
    );
    app.activity.toggle_turn(1);
    let expanded = screen(&app, 100, 24)?;
    assert!(expanded.contains("A nested read failed"), "{expanded}");
    assert_eq!(expanded.matches("Invalid Lua syntax").count(), 2);

    app.phase = Phase::Stopped("provider_deadline".into());
    app.suspension_detail = Some("Timed out waiting for stream data. Elapsed 60000 ms.".into());
    let stopped = screen(&app, 72, 24)?;
    assert!(
        stopped.contains("Ctrl+R Resume") && stopped.contains("waiting for stream data"),
        "{stopped}"
    );
    Ok(())
}

#[test]
fn applied_edit_replaces_review_status_without_a_new_tool_event() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    let page = serde_json::from_value(serde_json::json!({
        "tool_calls":[{"sequence":1,"turn":1,"name":"workspace.edit","id":"a","label":"Edit summary.txt"}],
        "records":[{"sequence":2,"turn":1,"kind":"tool","name":"workspace.edit","call_id":"a",
                    "outcome":"succeeded","edit_id":42,"summary":"Needs approval"}]
    }))?;
    app.activity.ingest(page, 0, 2);
    assert!(screen(&app, 80, 17)?.contains("Edit summary.txt · Needs approval"));
    app.activity.observe_edits(&[rexy_protocol::EditSummary {
        id: 42,
        path: "summary.txt".into(),
        digest: "fixture".into(),
        state: rexy_protocol::EditState::Applied,
        detail: None,
    }]);
    let display = screen(&app, 80, 17)?;
    assert!(display.contains("Edit summary.txt · Applied"), "{display}");
    assert!(!display.contains("Needs approval"));
    Ok(())
}

#[test]
fn mixed_activity_colors_the_failure_count_and_failed_row_only() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    let page = serde_json::from_value(serde_json::json!({
        "records":[
            {"sequence":1,"turn":1,"kind":"tool","name":"workspace.apply_patch","outcome":"failed","summary":"Ambiguous"},
            {"sequence":2,"turn":1,"kind":"tool","name":"workspace.replace","outcome":"succeeded","summary":"Applied"}
        ]
    }))?;
    app.activity.ingest(page, 0, 2);
    let colors = &app.ui.theme.activity;
    let turns = app.activity.turns(i64::MAX);
    let rows = activity::activity_rows(app.activity.transcript(&turns[0], false), colors);
    let style_for = |line: usize, text: &str| {
        rows[line]
            .spans
            .iter()
            .find(|span| span.content.contains(text))
            .and_then(|span| span.style.fg)
    };
    assert_eq!(style_for(0, "1 replacement"), Some(colors.summary));
    assert_eq!(style_for(0, "1 failed"), Some(colors.error));
    assert_eq!(style_for(0, "Toggle"), Some(colors.summary));
    assert_eq!(style_for(1, "Ambiguous"), Some(colors.error));
    Ok(())
}

fn app_with_failed_search_and_pending_edit() -> App {
    use rexy_protocol::{
        ActivityItem, ActivityPage, ActivityRecord, EditState, EditSummary, ToolOutcome, WorkStep,
    };

    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Running;
    app.edits.update(vec![EditSummary {
        id: 1,
        path: "sample.txt".into(),
        digest: "fixture".into(),
        state: EditState::Pending,
        detail: None,
    }]);
    let tools = [
        ("workspace.read", ToolOutcome::Succeeded),
        ("workspace.read", ToolOutcome::Succeeded),
        ("workspace.search", ToolOutcome::Failed),
    ];
    let records = tools
        .into_iter()
        .enumerate()
        .map(|(index, (name, outcome))| ActivityRecord {
            sequence: i64::try_from(index).unwrap_or_default() + 2,
            turn: 1,
            item: ActivityItem::Tool {
                name: name.into(),
                outcome,
                call_id: None,
                edit_id: None,
                summary: None,
            },
        })
        .chain([ActivityRecord {
            sequence: 5,
            turn: 1,
            item: ActivityItem::MemorySaved,
        }])
        .collect();
    app.activity.ingest(
        ActivityPage {
            work: Some(WorkStep::WaitingForModel),
            task_stage: None,
            summarizing: false,
            work_started_at_ms: None,
            records,
            tool_calls: Vec::new(),
        },
        0,
        5,
    );
    app
}

#[test]
fn activity_modes_keep_tool_failures_and_review_prompts_visible() -> io::Result<()> {
    use crate::activity::ToolVisibility;

    let mut app = app_with_failed_search_and_pending_edit();
    let display = screen(&app, 88, 22)?;
    assert!(display.contains("Waiting for model"), "{display}");
    assert!(
        display.contains("2 file reads · 1 search · 1 failed"),
        "{display}"
    );
    assert!(
        display.contains("Searched workspace files (failed)"),
        "{display}"
    );
    assert!(!display.contains("Read workspace file"), "{display}");
    assert!(display.contains("Saved 1 workspace memory"), "{display}");
    assert!(display.contains("F3 Review edit"), "{display}");

    app.activity.toggle_turn(2);
    let display = screen(&app, 88, 22)?;
    assert_eq!(
        display.matches("Read workspace file").count(),
        2,
        "{display}"
    );
    app.activity.tools = ToolVisibility::Hidden;
    app.activity.notices = false;
    let display = screen(&app, 88, 22)?;
    assert!(!display.contains("Read workspace file"), "{display}");
    assert!(!display.contains("Saved 1 workspace memory"), "{display}");
    assert!(
        display.contains("Searched workspace files (failed)"),
        "{display}"
    );
    assert!(display.contains("F3 Review edit"), "{display}");

    app.activity.position = Some(0);
    let display = screen(&app, 88, 24)?;
    assert!(display.contains("Transcript tools  Hidden"), "{display}");
    assert!(display.contains("2 file reads"), "{display}");
    assert_eq!(
        display.matches("Read workspace file").count(),
        2,
        "{display}"
    );
    app.activity.position = None;
    app.phase = Phase::Stopped("provider_transport".into());
    app.status = Some("Activity notices off.".into());
    let display = screen(&app, 88, 24)?;
    assert!(display.contains("Provider request failed"), "{display}");
    app.phase = Phase::Stopped("provider_model_unavailable".into());
    let display = screen(&app, 88, 24)?;
    assert!(
        display.contains("The provider does not offer this model. Press Ctrl+L"),
        "{display}"
    );
    Ok(())
}

#[test]
fn a_stop_or_scheduled_retry_shows_the_providers_explanation() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Stopped("provider_http_status".into());
    app.suspension_detail = Some("HTTP 400: Unsupported parameter".into());
    let display = screen(&app, 88, 24)?;
    assert!(
        display.contains("HTTP 400: Unsupported parameter"),
        "{display}"
    );
    for width in [36, 112] {
        let display = screen(&app, width, 16)?;
        let footer = display.lines().last().unwrap_or_default();
        assert!(footer.contains("HTTP 400"), "{display}");
        assert_eq!(footer.matches("Ctrl+R").count(), 1, "{display}");
    }
    app.phase = Phase::Queued;
    app.suspension_detail = Some("HTTP 503: overloaded; retrying automatically".into());
    let display = screen(&app, 88, 24)?;
    assert!(display.contains("HTTP 503: overloaded"), "{display}");
    Ok(())
}

#[test]
fn auto_classifier_output_limit_shows_manual_model_and_retry_hints() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Stopped("model_routing_unavailable".into());
    app.suspension_detail = Some("Auto classifier reached its output limit.".into());

    let display = screen(&app, 100, 24)?;
    assert!(
        display.contains("Auto classifier reached its output limit."),
        "{display}"
    );
    assert!(
        display.contains("Ctrl+L Select model · Ctrl+R Retry"),
        "{display}"
    );
    Ok(())
}

#[test]
fn auto_routing_without_detail_shows_the_general_fallback() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Stopped("model_routing_unavailable".into());

    let display = screen(&app, 100, 24)?;
    assert!(
        display.contains("Automatic routing unavailable."),
        "{display}"
    );
    Ok(())
}

#[test]
fn expanded_reasoning_renders_markdown_and_keeps_links_on_screen_rows() -> io::Result<()> {
    use ratatui_core::style::Modifier;

    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.activity.ingest_updates(
        vec![rexy_protocol::ModelUpdate {
            sequence: 1,
            summary: concat!(
                "**Committing reviewed changes**\n",
                "Reviewing prompts and cancellation before the next step.\n",
                "Reading `src/lib.rs`."
            )
            .into(),
            commentary: "Checking `src/main.rs`.".into(),
        }],
        1,
    );
    app.activity.toggle_summary(1);
    for width in [44, 96] {
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| app.viewport = draw(frame, &app))
            .map_err(io::Error::other)?;
        let display = screen_text(&terminal, width);
        assert!(!display.contains("**"), "{display}");
        let (header, _) = app.viewport.summaries[0];
        let buffer = terminal.backend().buffer();
        let first = &buffer[(header.x, header.y + 1)];
        assert_eq!(first.symbol(), "C");
        assert!(first.modifier.contains(Modifier::BOLD));
        assert_eq!(
            buffer[(header.x, header.y + 2)].fg,
            app.ui.theme.surface.muted
        );
        assert_eq!(app.viewport.files.len(), 2);
        for ((area, target), path) in app.viewport.files.iter().zip(["src/lib.rs", "src/main.rs"]) {
            assert_eq!(target.as_ref(), path);
            assert_eq!(buffer[(area.x, area.y)].symbol(), "s", "{display}");
        }
    }
    Ok(())
}

#[test]
fn progress_keeps_tool_order_and_separates_summaries_from_replies() -> io::Result<()> {
    use crate::{
        app::Input,
        connection::{Connection, Notice},
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rexy_protocol::Call;
    use serde_json::json;

    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("fixture".into());
    let saved = json!({
        "through": 9, "more": false, "paused": false, "commands": [], "edits": [],
        "events": [
            {"sequence":1,"kind":"user","message_id":"one","text":"Investigate"},
            {"sequence":9,"kind":"assistant","text":"Fixed.","at_ms":1000,"turn_elapsed_ms":2000}
        ],
        "activity":{"records":[
            {"sequence":4,"turn":1,"kind":"tool","name":"workspace.read","outcome":"succeeded"},
            {"sequence":7,"turn":1,"kind":"tool","name":"workspace.search","outcome":"succeeded"}
        ]},
        "updates":[
            {"sequence":2,"commentary":"Checking files.","summary":""},
            {"sequence":5,"commentary":"Found a mismatch.","summary":"Verified the input."},
            {"sequence":9,"commentary":"","summary":"Reviewed results."}
        ],
        "conversation":{"source_through":1,"replies":[[9,1]],"waiting":0,"previews":[]}
    });
    let replay = |app: &mut App| {
        app.notice(
            Notice::Reply(
                Call::Events {
                    session: "fixture".into(),
                    after: 0,
                },
                saved.clone(),
            ),
            &connection,
        )
    };
    app.update_draft(Some("Checking files.".into()));
    replay(&mut app)?;
    let display = screen(&app, 100, 34)?;
    let mut remaining = display.as_str();
    for label in [
        "Checking files.",
        "1 file read",
        "Found a mismatch.",
        "1 search",
        "Fixed.",
        "2 tool calls",
    ] {
        remaining = remaining
            .split_once(label)
            .ok_or_else(|| io::Error::other(format!("Missing {label} in order: {display}")))?
            .1;
    }
    assert_eq!(display.matches("Checking files.").count(), 1);
    assert!(!display.contains("Reviewed results."));
    assert!(!display.contains("Verified the input."));
    let mut terminal = Terminal::new(TestBackend::new(100, 34)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| app.viewport = draw(frame, &app))
        .map_err(io::Error::other)?;
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::ALT)),
        &connection,
    )?;
    let expanded = screen(&app, 100, 34)?;
    assert!(expanded.contains("Reviewed results."));
    assert!(!expanded.contains("Verified the input."));
    let (area, _) = app.viewport.summaries[0];
    app.click_transcript(area.x, area.y, &connection)?;
    assert!(screen(&app, 100, 34)?.contains("Verified the input."));
    let mut reopened = App::new(None, Ui::default());
    reopened.session = Some("fixture".into());
    replay(&mut reopened)?;
    assert_eq!(screen(&reopened, 100, 34)?, display);
    Ok(())
}

#[test]
fn tool_calls_group_during_work_and_replay_with_one_count() -> io::Result<()> {
    use crate::connection::{Connection, Notice};
    use rexy_protocol::Call;
    use serde_json::json;

    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("fixture".into());
    let server = json!({
        "version": rexy_protocol::VERSION, "workspace": "/fixture", "model": "Offline",
        "sandbox": {"backend": "fixture", "unavailable": null}
    });
    app.info = Some(serde_json::from_value(server.clone())?);
    let page = |app: &mut App, after, payload| {
        app.notice(
            Notice::Reply(
                Call::Events {
                    session: "fixture".into(),
                    after,
                },
                payload,
            ),
            &connection,
        )
    };
    let first = json!({
        "through": 3, "more": false, "paused": false, "commands": [], "edits": [],
        "events": [
            {"sequence": 1, "kind": "user", "message_id": "prompt", "text": "Find the marker"},
            {"sequence": 2, "kind": "started"}
        ],
        "activity": {
            "work": {"step": "tool", "name": "workspace.read", "id": "a"}, "records": [],
            "tool_calls": [{"sequence": 3, "turn": 1, "id": "a", "name": "workspace.read", "label": "Read notes.txt"}]
        }
    });
    page(&mut app, 0, first.clone())?;
    let dispatch = screen(&app, 100, 24)?;
    assert!(dispatch.contains("Read notes.txt · Result pending"));
    assert!(dispatch
        .lines()
        .any(|row| row.contains("Read notes.txt") && row.contains("Ctrl+C Pause")));

    let second = json!({
        "through": 7, "more": false, "paused": false, "commands": [], "edits": [],
        "events": [{"sequence": 5, "kind": "user", "message_id": "followup", "text": "Also search"}],
        "conversation": {"source_through": 5, "replies": [], "waiting": 0, "previews": []},
        "activity": {
            "work": {"step": "waiting_for_model"},
            "tool_calls": [{"sequence": 6, "turn": 5, "id": "b", "name": "workspace.search", "label": "Search for marker in docs"}],
            "records": [
                {"sequence": 4, "turn": 1, "kind": "tool", "name": "workspace.read", "outcome": "succeeded", "call_id": "a", "summary": "Lines 1–3"},
                {"sequence": 7, "turn": 5, "kind": "tool", "name": "workspace.search", "outcome": "failed", "call_id": "b", "summary": "Path unavailable"}
            ]
        }
    });
    page(&mut app, 3, second.clone())?;
    let live = screen(&app, 100, 24)?;
    for expected in [
        "1 file read · 1 search · 1 failed",
        "Search for marker in docs · Failed: Path unavailable",
        "Waiting for model",
    ] {
        assert!(live.contains(expected), "{live}");
    }
    assert!(!live.contains("Read notes.txt"), "{live}");

    let reply = json!({
        "through": 9, "more": false, "paused": false, "commands": [], "edits": [],
        "events": [
            {"sequence": 8, "at_ms": 1_712_329_620_000_i64, "kind": "assistant", "text": "I found the marker.", "turn_elapsed_ms": 8300, "generation": {"output_tokens": 75, "duration_ms": 2500}},
            {"sequence": 9, "kind": "ended"}
        ],
        "activity": {"work": null, "records": []},
        "conversation": {"source_through": 5, "replies": [[8, 5]], "waiting": 0, "previews": []}
    });
    page(&mut app, 7, reply.clone())?;
    let collapsed = screen(&app, 100, 24)?;
    assert!(
        collapsed.contains("1 file read · 1 search · 1 failed · Alt+T Toggle"),
        "{collapsed}"
    );
    assert!(!collapsed.contains("Path unavailable"), "{collapsed}");
    assert!(collapsed.find("Also search") < collapsed.find("1 file read"));
    let footer = collapsed
        .lines()
        .find(|line| line.contains("75 output tokens"));
    assert!(
        footer.is_some_and(|line| line.contains("8s elapsed")
            && line.contains("30.0")
            && line.contains("2 tool calls")),
        "{collapsed}"
    );

    let mut reopened = App::new(None, Ui::default());
    reopened.session = Some("fixture".into());
    reopened.info = Some(serde_json::from_value(server)?);
    page(&mut reopened, 0, first)?;
    page(&mut reopened, 3, second)?;
    page(&mut reopened, 7, reply)?;
    assert_eq!(screen(&reopened, 100, 24)?, collapsed);

    toggle_transcript_activity(&mut app, &connection)?;
    inspect_tool_output(&mut app, &connection, &calls)
}

fn toggle_transcript_activity(
    app: &mut App,
    connection: &crate::connection::Connection,
) -> io::Result<()> {
    use crate::app::Input;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    let mut terminal = Terminal::new(TestBackend::new(100, 24)).map_err(io::Error::other)?;
    let mut viewport = Viewport::default();
    terminal
        .draw(|frame| viewport = draw(frame, app))
        .map_err(io::Error::other)?;
    let (area, _) = *viewport
        .activity
        .last()
        .ok_or_else(|| io::Error::other("tool group missing"))?;
    app.viewport = viewport;
    app.input(
        Input::Key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::ALT)),
        connection,
    )?;
    assert!(screen(app, 100, 24)?.contains("Failed: Path unavailable"));
    terminal
        .draw(|frame| app.viewport = draw(frame, app))
        .map_err(io::Error::other)?;
    let (expanded, _) = *app
        .viewport
        .activity
        .last()
        .ok_or_else(|| io::Error::other("expanded group missing"))?;
    assert_eq!(area.x, expanded.x);
    let (connection, _) = crate::connection::Connection::test_requests();
    app.click_transcript(expanded.x, expanded.y, &connection)?;
    assert!(!screen(app, 100, 24)?.contains("Path unavailable"));
    Ok(())
}

fn inspect_tool_output(
    app: &mut App,
    connection: &crate::connection::Connection,
    calls: &std::sync::mpsc::Receiver<rexy_protocol::Call>,
) -> io::Result<()> {
    use crate::{app::Input, connection::Notice};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rexy_protocol::Call;

    let key = |app: &mut App, code, modifiers| {
        app.input(Input::Key(KeyEvent::new(code, modifiers)), connection)
    };
    key(app, KeyCode::Char('t'), KeyModifiers::CONTROL)?;
    key(app, KeyCode::Enter, KeyModifiers::NONE)?;
    let expanded = screen(app, 100, 24)?;
    assert!(expanded.contains("O Output"), "{expanded}");
    assert!(
        expanded.contains("Read notes.txt · Lines 1–3"),
        "{expanded}"
    );
    key(app, KeyCode::Char('o'), KeyModifiers::NONE)?;
    let request = calls.try_recv().map_err(io::Error::other)?;
    assert!(matches!(request, Call::ToolOutput { sequence: 4, .. }));
    app.notice(
        Notice::Reply(request, serde_json::json!("Recorded file text")),
        connection,
    )?;
    assert!(screen(app, 100, 24)?.contains("Recorded file text"));
    key(app, KeyCode::Esc, KeyModifiers::NONE)?;
    assert!(screen(app, 100, 24)?.contains("O Output"));
    Ok(())
}

#[test]
fn user_messages_use_configured_alignment_without_moving_the_composer() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.current_model = Some("fixture-model".into());
    app.composer.insert("My draft");
    app.transcript = vec![
        TranscriptLine::message(
            1,
            1,
            LineKind::User,
            "My question".into(),
            MessageMetadata::default(),
        ),
        TranscriptLine::message(
            2,
            2,
            LineKind::Tool,
            "Read the checklist".into(),
            MessageMetadata::default(),
        ),
        TranscriptLine::message(
            3,
            3,
            LineKind::Assistant,
            "My answer".into(),
            MessageMetadata::default(),
        ),
    ];
    for width in [48, 88, 160, 212] {
        let display = screen(&app, width, 23)?;
        let column = |text: &str| {
            display
                .lines()
                .rev()
                .find_map(|line| line.find(text).map(|index| line[..index].width()))
        };
        let left = centered(Rect::new(0, 0, width, 23), COLUMN_WIDTH).x + INLINE_INSET;
        assert_eq!(column("My question"), Some(usize::from(left)), "{display}");
        assert_eq!(column("My answer"), column("My question"), "{display}");
        assert_eq!(column("My draft"), column("My question"), "{display}");
        assert!(display.contains("└─  Read the checklist"));
        assert!(!display.contains("Ready  ·"));
    }
    app.ui.user_alignment = UserAlignment::Right;
    let display = screen(&app, 160, 23)?;
    let prompt = display
        .lines()
        .find(|line| line.contains("My question") && line.contains('▕'));
    let aligned = prompt.and_then(|line| line.find("My question"));
    assert!(aligned.is_some_and(|column| column > 100), "{display}");
    assert!(display
        .lines()
        .any(|line| line.trim_start().starts_with("▏ My draft")));
    Ok(())
}

#[test]
fn wide_transcript_leaves_room_for_the_composer_gap() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        "Reply text\n".repeat(35),
        MessageMetadata::default(),
    ));
    let terminal_width = 212;
    let display = screen(&app, terminal_width, 28)?;
    let rows: Vec<_> = display.lines().collect();
    let composer = rows
        .iter()
        .position(|row| row.contains('▏'))
        .ok_or_else(|| io::Error::other("composer rail missing"))?;
    let gutter = rows[composer]
        .find('▏')
        .ok_or_else(|| io::Error::other("composer gutter missing"))?;
    assert!(gutter < usize::from(terminal_width / 10), "{display}");
    assert!(rows[composer - 1].trim().is_empty(), "{display}");
    assert!(rows[composer - 2].contains("Reply text"), "{display}");
    assert!(
        rows[composer + 1].contains("▏  Write a follow-up"),
        "{display}"
    );
    Ok(())
}

#[test]
fn a_long_reply_can_scroll_past_the_terminal_row_limit() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    let reply = format!("```\n{}last visible line\n```", "x\n".repeat(66_000));
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        reply,
        MessageMetadata::default(),
    ));
    let display = screen(&app, 80, 20)?;
    assert!(display.contains("last visible line"), "{display}");
    Ok(())
}

#[test]
fn layout_width_controls_reply_and_composer_wrapping() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    let reply = format!("Reply start {}reply end", "word ".repeat(30));
    let prompt = format!("Prompt start {}prompt end", "word ".repeat(35));
    app.composer = Composer::at_end(prompt.clone());
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        reply.clone(),
        MessageMetadata::default(),
    ));

    let default = screen(&app, 220, 25)?;
    assert!(!default.contains(&reply));
    assert!(!default.contains(&prompt));
    assert!(default.contains("reply end") && default.contains("prompt end"));

    app.ui.max_width = Some(u16::MAX);
    let full = screen(&app, 220, 25)?;
    assert!(full.contains(&reply) && full.contains(&prompt));
    assert_eq!(composer_width(220, app.ui.max_width), 212);

    app.ui.max_width = Some(80);
    let capped = screen(&app, 220, 25)?;
    let composer_x = capped.lines().find_map(|row| row.find('▏'));
    assert_eq!(composer_x, Some(70));
    assert_eq!(composer_width(220, app.ui.max_width), 76);
    assert_eq!(composer_width(60, app.ui.max_width), 54);
    assert!(!capped.contains(&reply) && !capped.contains(&prompt));
    assert!(capped.contains("reply end") && capped.contains("prompt end"));
    Ok(())
}

#[test]
fn long_transcript_keeps_older_replies_available_when_scrolling() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    for sequence in 1..=100 {
        app.transcript.push(TranscriptLine::message(
            sequence,
            sequence,
            LineKind::Assistant,
            format!("Saved reply {sequence:03}"),
            MessageMetadata::default(),
        ));
    }

    let latest = screen(&app, 80, 24)?;
    assert!(latest.contains("Saved reply 100"), "{latest}");
    assert!(!latest.contains("Saved reply 050"), "{latest}");

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| app.viewport = draw(frame, &app))
        .map_err(io::Error::other)?;
    app.scroll_height = app.viewport.height;
    app.scroll_through = 100;
    app.scroll = 100;
    let previous = screen(&app, 80, 24)?;
    assert!(previous.contains("Saved reply 050"), "{previous}");
    assert!(!previous.contains("Saved reply 100"), "{previous}");

    app.phase = Phase::Running;
    app.transcript.push(TranscriptLine::message(
        101,
        101,
        LineKind::Assistant,
        "New saved reply".into(),
        MessageMetadata::default(),
    ));
    let updated = screen(&app, 80, 24)?;
    let first_visible_reply = |display: &str| {
        display.lines().enumerate().find_map(|(index, row)| {
            row.trim()
                .starts_with("Saved reply")
                .then(|| (index, row.to_owned()))
        })
    };
    assert_eq!(
        first_visible_reply(&previous),
        first_visible_reply(&updated),
        "{updated}"
    );
    assert!(updated.contains("New reply · Ctrl+End Latest"), "{updated}");
    assert!(!updated.contains("New saved reply"), "{updated}");
    Ok(())
}

#[test]
fn wrapped_table_links_match_the_selectable_terminal_cells() -> io::Result<()> {
    use crate::selection::Selection;
    use ratatui_core::layout::Position;

    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    let path = "src/long_directory/another_directory/implementation.rs";
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        format!("| Kind | Source |\n|---|---|\n| 界 | `{path}` |"),
        MessageMetadata::default(),
    ));
    for width in [44, 80] {
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).map_err(io::Error::other)?;
        let mut viewport = Viewport::default();
        let mut selection = Selection::default();
        terminal
            .draw(|frame| {
                viewport = draw(frame, &app);
                selection.draw(frame, viewport.transcript.as_slice());
            })
            .map_err(io::Error::other)?;

        assert_eq!(viewport.files.len(), if width == 44 { 2 } else { 1 });
        let mut copied = String::new();
        for (area, _) in &viewport.files {
            assert_eq!(viewport.file_at(area.x, area.y), Some(path));
            assert_eq!(viewport.file_at(area.right() - 1, area.y), Some(path));
            assert_eq!(viewport.file_at(area.x - 1, area.y), None);
            selection.down(Position::new(area.x, area.y));
            assert_eq!(
                selection.up(Position::new(area.right() - 1, area.y)),
                crate::selection::Release::Selected
            );
            copied.push_str(
                &selection
                    .text()
                    .ok_or_else(|| io::Error::other("missing selection"))?,
            );
        }
        assert_eq!(copied, path);
    }
    Ok(())
}

#[test]
fn markdown_and_generation_details_fit_the_conversation_column() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    let stamp = jiff::civil::datetime(2024, 4, 5, 16, 7, 0, 0)
        .to_zoned(TimeZone::system())
        .map_err(io::Error::other)?;
    let metadata = MessageMetadata {
        at_ms: Some(stamp.timestamp().as_millisecond()),
        generation: Some(rexy_protocol::Generation {
            output_tokens: 75,
            duration_ms: Some(2500),
        }),
        ..MessageMetadata::default()
    };
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        "# Release notes

**Ready** with `cargo build`.

- Verify the build

```rust
run();
```"
        .into(),
        metadata,
    ));
    let display = screen(&app, 52, 24)?;
    for expected in [
        "Release notes",
        "Ready with cargo build.",
        "• Verify the build",
        "    run();",
        "2024-04-05 16:07",
        "75 output tokens",
        "30.0\u{a0}tok/s",
    ] {
        assert!(display.contains(expected), "{display}");
    }
    assert!(
        !display.contains("**") && !display.contains("```"),
        "{display}"
    );
    let rows: Vec<_> = display.lines().collect();
    let details = rows
        .iter()
        .position(|row| row.contains("75 output tokens"))
        .ok_or_else(|| io::Error::other("missing reply details"))?;
    assert!(rows[details - 1].trim().is_empty(), "{display}");
    assert!(rows[details - 2].contains("run();"), "{display}");
    let today = message_details(metadata, stamp.date(), None, app.ui.theme.metadata)
        .ok_or_else(|| io::Error::other("missing metadata"))?;
    assert!(today.to_string().starts_with("16:07  ·"));
    Ok(())
}

#[test]
fn reply_token_count_stays_visible_when_speed_is_unavailable() -> io::Result<()> {
    let today = Zoned::now().date();
    for duration_ms in [None, Some(0)] {
        let details = message_details(
            MessageMetadata {
                at_ms: None,
                generation: Some(rexy_protocol::Generation {
                    output_tokens: 150,
                    duration_ms,
                }),
                ..MessageMetadata::default()
            },
            today,
            None,
            crate::theme::Theme::default().metadata,
        )
        .ok_or_else(|| io::Error::other("missing reply details"))?;
        assert_eq!(
            details.to_string(),
            "150 output tokens  ·  Speed unavailable"
        );
    }
    Ok(())
}

#[test]
fn composer_keeps_model_and_shortcuts_on_the_configured_sides() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.current_model = Some("fixture-model".into());
    let display = screen(&app, 65, 22)?;
    let context = display
        .lines()
        .find(|line| line.contains("fixture-model"))
        .ok_or_else(|| io::Error::other("missing composer model"))?;
    assert!(!display.contains("Enter send"), "{display}");
    assert!(
        context
            .find("fixture-model")
            .is_some_and(|column| column > 40),
        "{display}"
    );
    assert!(context.trim_end().ends_with("fixture-model"), "{display}");

    app.ui.model_alignment = ModelAlignment::Left;
    let display = screen(&app, 65, 22)?;
    let context = display
        .lines()
        .find(|line| line.contains("fixture-model"))
        .ok_or_else(|| io::Error::other("missing composer model"))?;
    assert!(
        context.trim_start().starts_with("▏ fixture-model"),
        "{display}"
    );
    app.ui.model_alignment = ModelAlignment::Right;
    app.phase = Phase::Running;
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        "Prior reply\n".repeat(32),
        MessageMetadata::default(),
    ));
    app.activity.legacy_tool(
        2,
        "workspace.read".into(),
        rexy_protocol::ToolOutcome::Succeeded,
    );
    for (width, height) in [(65, 22), (25, 14)] {
        let display = screen(&app, width, height)?;
        let rows: Vec<_> = display.lines().collect();
        let start = rows
            .iter()
            .position(|row| row.trim_start().starts_with('▏'))
            .ok_or_else(|| io::Error::other("missing composer surface"))?;
        assert!(start >= 4, "{display}");
        assert!(rows[start - 1].trim().is_empty(), "{display}");
        assert!(rows[start - 2].contains("Working"), "{display}");
        assert!(rows[start - 3].trim().is_empty(), "{display}");
        assert!(
            rows[start.saturating_sub(5)..start - 3]
                .iter()
                .any(|row| row.contains("Read workspace")),
            "{display}"
        );
        assert!(
            rows[start..]
                .iter()
                .any(|row| row.contains("fixture-model")),
            "{display}"
        );
        assert!(
            !rows[start..].iter().any(|row| row.contains("Working")),
            "{display}"
        );
    }
    Ok(())
}

#[test]
fn conversation_groups_saved_replies_and_distinguishes_pending_prompts() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Running;
    app.transcript = [
        (2, 2, LineKind::User, "First question"),
        (4, 4, LineKind::User, "Pending question"),
        (5, 2, LineKind::Assistant, "First answer"),
    ]
    .into_iter()
    .map(|(sequence, anchor, kind, text)| {
        TranscriptLine::message(
            sequence,
            anchor,
            kind,
            text.into(),
            MessageMetadata::default(),
        )
    })
    .collect();
    app.conversation = Some(rexy_protocol::Conversation {
        source_through: 2,
        replies: vec![(5, 2)],
        waiting: 1,
        previews: vec!["Pending question".into()],
    });

    for width in [48, 80, 160] {
        let display = screen(&app, width, 20)?;
        let first = display.find("First question");
        let answer = display.find("First answer");
        let waiting = display.find("Queued (1)");
        assert!(
            first.is_some() && first < answer && answer < waiting,
            "{display}"
        );
        assert_eq!(display.matches("Pending question").count(), 1);
    }
    Ok(())
}

#[test]
fn narrow_session_picker_shows_a_full_title_without_mixing_transcript() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.session = Some("active".into());
    app.composer.insert("Private unsent draft");
    app.picker = Some(Picker {
        sessions: vec![rexy_protocol::SessionSummary {
            session: "active".into(),
            title: Some("Review release notes with the team".into()),
            fallback_title: None,
            preview: Some("First prompt preview".into()),
            activity_ms: None,
            tags: Vec::new(),
        }],
        ..Picker::default()
    });
    let narrow = screen(&app, 48, 20)?;
    assert!(
        narrow.contains("Review release notes with the team"),
        "{narrow}"
    );
    assert!(narrow.contains("Open · First prompt preview"), "{narrow}");
    assert!(narrow.contains("F5  New session"));
    assert!(!narrow.contains("Private unsent draft"));
    app.picker = None;
    assert!(screen(&app, 48, 20)?.contains("Private unsent draft"));
    Ok(())
}

#[test]
fn model_picker_separates_keyboard_focus_from_the_active_model() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    let mut picker = ModelPicker::default();
    picker.load(rexy_protocol::ModelChoices {
        current: "first-id".into(),
        current_connection: "first-connection".into(),
        current_effort: None,
        models: vec![
            rexy_protocol::ConnectionModel {
                id: "first-id".into(),
                reasoning_efforts: Vec::new(),
                connection: "first-connection".into(),
                provider: "ChatGPT".into(),
                label: "First model".into(),
            },
            rexy_protocol::ConnectionModel {
                id: "second-id".into(),
                reasoning_efforts: Vec::new(),
                connection: "second-connection".into(),
                provider: "OpenAI API".into(),
                label: "Second model".into(),
            },
        ],
        selectable: true,
        notice: None,
    });
    picker.position = 1;
    app.models = Some(picker);
    for width in [48, 80, 160] {
        let display = screen(&app, width, 20)?;
        assert!(display
            .lines()
            .any(|line| line.contains("First model") && line.contains("Current")));
        assert!(display.contains("› Second model"), "{display}");
        assert!(!display.contains("first-id"));
    }
    Ok(())
}

#[test]
fn renders_the_draft_and_pause_control_on_a_narrow_terminal() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Running;
    app.update_draft(Some("Draft arrives now.".into()));
    let display = screen(&app, 24, 8)?;
    assert!(display.contains("Draft arrives now."), "{display}");
    assert!(display.contains("Working"), "{display}");
    assert!(display.contains("Ctrl+C Pause"), "{display}");
    Ok(())
}

#[test]
fn picker_shows_selected_session_and_quit_restores_composer() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.session = Some("main".into());
    app.picker = Some(Picker {
        sessions: vec![rexy_protocol::SessionSummary {
            session: "main".into(),
            tags: vec!["review".into()],
            title: Some("Review the changes".into()),
            fallback_title: None,
            preview: None,
            activity_ms: None,
        }],
        position: 0,
        ..Picker::default()
    });
    let display = screen(&app, 64, 16)?;
    assert!(display.contains("New session"));
    assert!(display.contains("Review the changes") && display.contains("Open"));
    assert!(display.contains("Esc Back"));
    Ok(())
}

#[test]
fn delegation_review_names_the_tasks_and_both_choices() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.access = Some(rexy_protocol::AccessRequest {
        id: "batch".into(),
        operation: "Two tasks".into(),
        assignments: vec!["Check parser".into(), "Review API".into()],
        path: "fixture".into(),
        revision: None,
        expected_text: None,
        replacement: None,
    });
    let display = screen(&app, 70, 18)?;
    assert!(
        display.contains("Use sub-agents?") && display.contains("Enter Review"),
        "{display}"
    );
    app.access_review = Some(("batch".into(), 0));
    let display = screen(&app, 70, 18)?;
    for item in [
        "Check parser",
        "Review API",
        "A Use sub-agents",
        "D Continue alone",
    ] {
        assert!(display.contains(item), "{display}");
    }
    assert!(!display.contains("outside access"));
    Ok(())
}

#[test]
fn edit_review_shows_the_diff_and_waits_to_allow_apply() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.edits.update(vec![rexy_protocol::EditSummary {
        id: 5,
        path: "sample.txt".into(),
        digest: "a".repeat(64),
        state: rexy_protocol::EditState::Pending,
        detail: None,
    }]);
    let display = screen(&app, 64, 16)?;
    assert!(
        display
            .lines()
            .any(|line| line.contains("Edit staged") && line.contains("Enter Review")),
        "{display}"
    );
    assert_eq!(display.matches("F3").count(), 1, "{display}");
    app.edits.open();
    app.edits.key(crossterm::event::KeyCode::Enter);
    assert!(!screen(&app, 44, 15)?.contains("A Apply"));
    app.edits.save_diff(
        5,
        Some("--- a/sample.txt\n+++ b/sample.txt\n@@ -1 +1 @@\n-old\n+new\n".into()),
    );
    let display = screen(&app, 44, 15)?;
    assert!(
        display.contains("- old") && display.contains("+ new") && display.contains("A Apply"),
        "{display}"
    );
    Ok(())
}

#[test]
fn waiting_command_approvals_are_visible_when_the_worker_is_idle() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    let pending = |id| rexy_protocol::CommandSummary {
        id,
        argv: vec!["dotnet".into(), "--list-sdks".into()],
        directory: ".".into(),
        policy: "Host v1 · workspace write · network on".into(),
        edit_id: None,
        snapshot: "a".repeat(64),
        state: CommandState::Pending,
        permission: None,
    };
    app.commands.update(vec![pending(1), pending(2)]);
    let display = screen(&app, 100, 24)?;
    assert!(
        display.contains("Waiting for 2 command approvals"),
        "{display}"
    );
    assert!(display.contains("Enter Review"), "{display}");
    assert_eq!(display.matches("F2").count(), 1, "{display}");

    app.commands.update(vec![pending(2)]);
    let display = screen(&app, 100, 24)?;
    assert!(
        display.contains("Waiting for command approval"),
        "{display}"
    );

    assert!(display.contains("#2 dotnet"), "{display}");

    let mut settled = pending(2);
    settled.state = CommandState::Succeeded;
    app.commands.update(vec![settled]);
    let display = screen(&app, 100, 24)?;
    assert!(
        !display.contains("Waiting for command approval"),
        "{display}"
    );
    Ok(())
}

#[test]
fn command_review_shows_separate_arguments_and_decision_controls() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.commands.open();
    app.commands.update(vec![rexy_protocol::CommandSummary {
        id: 17,
        argv: vec!["printf".into(), "two words".into()],
        directory: ".".into(),
        policy: "Bubblewrap · network off".into(),
        edit_id: None,
        snapshot: "a".repeat(64),
        state: CommandState::Pending,
        permission: None,
    }]);
    app.commands.key(crossterm::event::KeyCode::Enter);
    let display = screen(&app, 44, 15)?;
    assert!(display.contains("#17  Needs approval"), "{display}");
    assert!(display.contains("1  \"two words\""));
    assert!(display.contains("A Approve") && display.contains("R Reject"));
    Ok(())
}

#[test]
fn host_command_review_explains_why_it_asks() -> io::Result<()> {
    let mut app = App::new(None, crate::ui::Ui::default());
    app.commands.open();
    app.commands.update(vec![rexy_protocol::CommandSummary {
        id: 4,
        argv: vec!["touch".into(), "build.log".into()],
        directory: ".".into(),
        policy: "Host v1 · workspace write · network on".into(),
        edit_id: None,
        snapshot: "host".repeat(16),
        state: CommandState::Pending,
        permission: Some(rexy_protocol::CommandPermission {
            config_session_allowed: false,
            session_prefix: None,
            workspace_tool: None,
            session_allowed: true,
            optional: false,
            reason: "no allow rule covers touch build.log".into(),
            suggested_rules: vec!["touch *".into()],
        }),
    }]);
    app.commands.key(crossterm::event::KeyCode::Enter);
    let display = screen(&app, 100, 24)?;
    assert!(
        display.contains("no allow rule covers touch build.log"),
        "{display}"
    );
    assert!(display.contains("  touch *"), "{display}");
    assert!(display.contains("W Always allow"), "{display}");
    assert!(!display.contains("Snapshot SHA-256"), "{display}");
    Ok(())
}

#[test]
fn composer_keeps_one_footer_row_during_command_review() -> io::Result<()> {
    let ui = Ui::from_source("return {theme={preset='flight-deck'}}")
        .map_err(|error| io::Error::other(error.to_string()))?;
    let mut app = App::new(None, ui);
    app.workspace_mode = Some(rexy_protocol::WorkspaceMode::Work);
    app.phase = Phase::Ready;
    app.commands.update(
        (1..=3)
            .map(|id| rexy_protocol::CommandSummary {
                id,
                argv: vec!["cargo".into(), "test".into()],
                directory: ".".into(),
                policy: "Host v1 · workspace write · network off".into(),
                edit_id: None,
                snapshot: "a".repeat(64),
                state: CommandState::Pending,
                permission: None,
            })
            .collect(),
    );
    for width in [36, 112] {
        app.status = None;
        let before = screen(&app, width, 24)?;
        app.status = Some("Model changed to Auto.".into());
        let after = screen(&app, width, 24)?;
        assert!(
            after
                .lines()
                .nth_back(1)
                .is_some_and(|row| row.contains('└')),
            "{after}"
        );
        assert!(
            after
                .lines()
                .last()
                .is_some_and(|row| row.contains("Model changed to Auto.")),
            "{after}"
        );
        assert!(
            before.lines().take(23).eq(after.lines().take(23)),
            "{after}"
        );
        assert_eq!(after.matches("Enter").count(), 1, "{after}");
    }
    Ok(())
}

#[test]
fn command_review_pages_up_immediately_after_repeated_page_down() -> io::Result<()> {
    use crossterm::event::KeyCode;

    let mut app = App::new(None, crate::ui::Ui::default());
    app.commands.open();
    app.commands.update(vec![rexy_protocol::CommandSummary {
        id: 17,
        argv: (0..64).map(|index| format!("argument-{index}")).collect(),
        directory: ".".into(),
        policy: "Bubblewrap · network off".into(),
        edit_id: None,
        snapshot: "a".repeat(64),
        state: CommandState::Pending,
        permission: None,
    }]);
    app.commands.key(KeyCode::Enter);

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    let mut render = |app: &mut App| -> io::Result<bool> {
        let mut viewport = Viewport::default();
        terminal
            .draw(|frame| viewport = draw_at(frame, app, 0))
            .map_err(io::Error::other)?;
        app.update_viewport(viewport);
        Ok(terminal.backend().buffer().content.chunks(80).any(|row| {
            row.iter()
                .map(ratatui_core::buffer::Cell::symbol)
                .collect::<String>()
                .contains("Snapshot SHA-256")
        }))
    };

    assert!(!render(&mut app)?, "review should start above the snapshot");
    for _ in 0..32 {
        app.commands.key(KeyCode::PageDown);
        render(&mut app)?;
    }
    assert!(render(&mut app)?, "review should be at the bottom");

    app.commands.key(KeyCode::PageUp);
    assert!(
        !render(&mut app)?,
        "the first Page Up should leave the bottom",
    );
    Ok(())
}

#[test]
fn workspace_details_explain_a_rejected_sign_in() -> io::Result<()> {
    for (provider, expected) in [
        ("OpenAI", "OpenAI rejected the API key (401)"),
        ("ChatGPT", "rexy login"),
    ] {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Stopped("provider_unauthorized".into());
        app.info = Some(rexy_protocol::ServerInfo {
            version: rexy_protocol::VERSION,
            project_config: None,
            config_sources: None,
            workspace: "/local/project".into(),
            model: "gpt".into(),
            account: None,
            provider: Some(provider.into()),
            commands_unavailable: None,
            sandbox: rexy_protocol::SandboxInfo {
                backend: "Fixture".into(),
                output_publication: false,
                external_inputs: false,
                https_grants: false,
                unavailable: None,
                startup: rexy_protocol::SandboxStartup::Finished,
                development: None,
            },
        });
        app.show_workspace = true;
        let display = screen(&app, 100, 20)?;
        assert!(display.contains(expected), "{display}");
    }
    Ok(())
}

#[test]
fn workspace_view_wraps_sandbox_reason_on_a_narrow_terminal() -> io::Result<()> {
    let reason = "Bubblewrap cannot create an isolated user namespace.".to_owned();
    let mut app = App::new(None, crate::ui::Ui::default());
    app.phase = Phase::Ready;
    app.info = Some(rexy_protocol::ServerInfo {
        version: rexy_protocol::VERSION,
        project_config: None,
        config_sources: None,
        workspace: "/local/project".into(),
        model: "Offline".into(),
        account: None,
        provider: None,
        commands_unavailable: Some(reason.clone()),
        sandbox: rexy_protocol::SandboxInfo {
            backend: "Bubblewrap".into(),
            output_publication: false,
            external_inputs: false,
            https_grants: false,
            unavailable: Some(reason),
            startup: rexy_protocol::SandboxStartup::Finished,
            development: None,
        },
    });
    assert!(screen(&app, 44, 13)?.contains("Checks unavailable · F1 Workspace"));
    app.show_workspace = true;
    app.context_window_tokens = Some(272_000);
    let display = screen(&app, 44, 16)?;
    assert!(
        display.contains("Context window  272000 tokens"),
        "{display}"
    );
    assert!(
        display.contains("Sandbox  Bubblewrap unavailable"),
        "{display}"
    );
    assert!(
        display.contains("isolated") && display.contains("namespace."),
        "{display}"
    );
    assert!(display.contains("Esc Back"));
    Ok(())
}

#[test]
fn workspace_diagnostics_scroll_in_a_short_terminal() -> io::Result<()> {
    use crate::{app::Input, connection::Connection};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    let (connection, _) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.info = Some(rexy_protocol::ServerInfo {
        version: rexy_protocol::VERSION,
        project_config: Some(true),
        config_sources: None,
        workspace: "/local/project".into(),
        model: "Offline".into(),
        account: None,
        provider: None,
        commands_unavailable: Some("Command runtime missing.".into()),
        sandbox: rexy_protocol::SandboxInfo {
            backend: "Bubblewrap".into(),
            output_publication: false,
            external_inputs: false,
            https_grants: false,
            unavailable: Some("Cannot create a user namespace.".into()),
            startup: rexy_protocol::SandboxStartup::Finished,
            development: None,
        },
    });
    let key = |app: &mut App, code| {
        app.input(
            Input::Key(KeyEvent::new(code, KeyModifiers::NONE)),
            &connection,
        )
    };

    let mut terminal = Terminal::new(TestBackend::new(70, 9)).map_err(io::Error::other)?;
    let mut render = |app: &mut App| -> io::Result<String> {
        terminal
            .draw(|frame| {
                let viewport = draw_at(frame, app, 0);
                app.update_viewport(viewport);
            })
            .map_err(io::Error::other)?;
        Ok(screen_text(&terminal, 70))
    };

    key(&mut app, KeyCode::F(1))?;
    let top = render(&mut app)?;
    assert!(top.contains("Workspace details"), "{top}");
    assert!(top.contains("↑↓ Scroll"), "{top}");
    assert!(!top.contains("Command runtime missing."), "{top}");

    key(&mut app, KeyCode::PageDown)?;
    let bottom = render(&mut app)?;
    assert!(bottom.contains("Command runtime missing."), "{bottom}");
    key(&mut app, KeyCode::Down)?;
    assert_eq!(render(&mut app)?, bottom);
    key(&mut app, KeyCode::PageUp)?;
    assert_eq!(render(&mut app)?, top);

    key(&mut app, KeyCode::PageDown)?;
    render(&mut app)?;
    key(&mut app, KeyCode::Esc)?;
    key(&mut app, KeyCode::F(1))?;
    assert_eq!(render(&mut app)?, top);
    Ok(())
}

#[test]
fn workspace_diagnostics_show_reported_configuration_sources() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.show_workspace = true;
    let mut info: rexy_protocol::ServerInfo = serde_json::from_value(serde_json::json!({
        "version": rexy_protocol::VERSION,
        "workspace": "/local/project",
        "model": "Fixture",
        "project_config": true,
        "sandbox": { "backend": "Fixture" }
    }))?;
    assert!(info.config_sources.is_none());
    info.config_sources = Some(rexy_protocol::ConfigSources {
        user: rexy_protocol::UserConfigSource::DefaultFile,
        project: true,
        saved_provider: true,
        startup_model: Some(rexy_protocol::StartupModelSource::CommandLine),
    });
    app.info = Some(info);

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| {
            draw(frame, &app);
        })
        .map_err(io::Error::other)?;
    let display = screen_text(&terminal, 80);
    assert!(
        display.contains("Project settings  loaded .rexy/config.lua"),
        "{display}"
    );
    assert!(
        display.contains("User Lua  loaded default init.lua"),
        "{display}"
    );
    assert!(
        display.contains("Provider setup  loaded saved choice"),
        "{display}"
    );
    assert!(
        display.contains("Startup model source  --model"),
        "{display}"
    );
    Ok(())
}

#[test]
fn windows_workspace_labels_hide_the_internal_path_prefix() {
    assert_eq!(workspace_label(r"\\?\C:\source"), r"C:\source");
    assert_eq!(workspace_label(r"\\?\UNC\server\share"), r"\\server\share");
    assert_eq!(workspace_label("/source"), "/source");
}

#[test]
fn layout_preserves_a_wide_grapheme_and_cursor() {
    let composer = Composer::from_draft("a界b".into(), "a界".len());
    let editor = Editor::new(&composer, 3);
    assert_eq!(editor.rows, ["a界", "b"]);
    assert_eq!((editor.row, editor.column), (1, 0));
}

#[test]
fn reload_recolors_cached_and_streaming_replies_only_on_success() -> io::Result<()> {
    use crate::{app::Input, connection::Connection};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let config = tempfile::NamedTempFile::new()?;
    std::fs::write(
        config.path(),
        "return {theme={markdown={heading='#123456'}}}",
    )?;
    let mut app = App::new(None, Ui::load(Some(config.path()), true));
    app.phase = Phase::Running;
    app.transcript.push(TranscriptLine::message(
        1,
        1,
        LineKind::Assistant,
        "# Saved".into(),
        MessageMetadata::default(),
    ));
    app.update_draft(Some("# Draft".into()));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    let mut check = |app: &App, color| {
        terminal
            .draw(|frame| {
                draw(frame, app);
            })
            .map_err(io::Error::other)?;
        check_colors(
            terminal.backend().buffer(),
            &[("Saved", color), ("Draft", color)],
        )
    };
    let (connection, calls) = Connection::test_requests();
    let reload = |app: &mut App, source| -> io::Result<()> {
        std::fs::write(config.path(), source)?;
        app.input(Input::Paste("/reload-ui".into()), &connection)?;
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &connection,
        )?;
        Ok(())
    };
    check(&app, Color::Rgb(18, 52, 86))?;
    reload(&mut app, "return {theme={preset='flight-deck'}}")?;
    check(&app, Color::Rgb(242, 237, 225))?;
    reload(&mut app, "return {theme={preset='unknown'}}")?;
    assert!(app.error.is_some());
    check(&app, Color::Rgb(242, 237, 225))?;
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn flight_deck_styles_startup_and_work_and_compacts_the_frame() -> io::Result<()> {
    let ui = Ui::from_source("return {theme={preset='flight-deck', components={activity={spinner='line', interval_ms=120}}}}")
        .map_err(|error| io::Error::other(error.to_string()))?;
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| opening_workspace(frame, &ui.theme.surface))
        .map_err(io::Error::other)?;
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(0, 0)].bg, Color::Rgb(15, 20, 23));
    check_colors(
        buffer,
        &[
            ("______", Color::Rgb(255, 146, 83)),
            ("Opening workspace", Color::Rgb(242, 237, 225)),
        ],
    )?;
    let mut app = App::new(None, ui);
    app.workspace_mode = Some(rexy_protocol::WorkspaceMode::Work);
    app.phase = Phase::Running;
    app.activity.started_at_ms = Some(0);
    let work = screen_at(&app, 80, 24, 61_000)?;
    assert!(
        work.contains("REXY  /  ") && work.contains("┌─ WORK"),
        "{work}"
    );
    assert!(work.contains("01:01") && !work.contains("1m 1s"), "{work}");
    assert!(screen_at(&app, 80, 24, 119)?.contains("| Working"));
    assert!(screen_at(&app, 80, 24, 120)?.contains("/ Working"));
    let compact = screen_at(&app, 32, 12, 120)?;
    assert!(
        compact.contains("WORK") && !compact.contains("┌"),
        "{compact}"
    );
    app.phase = Phase::Ready;
    let compact = screen(&app, 32, 12)?;
    assert!(
        compact.contains("Ctrl+P Menu") && !compact.contains("Ctrl+S"),
        "{compact}"
    );
    Ok(())
}

#[test]
fn theme_picker_keeps_the_selection_and_draft_visible_while_scrolling() -> io::Result<()> {
    use crate::{app::Input, connection::Connection, theme::Preset};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    let key = |code| Input::Key(KeyEvent::new(code, KeyModifiers::NONE));
    app.input(Input::Paste("/theme".into()), &connection)?;
    app.input(key(KeyCode::Enter), &connection)?;
    app.composer = Composer::at_end("Unsent draft".into());
    for &(name, preset) in Preset::ALL {
        let compact = screen(&app, 32, 12)?;
        assert!(
            compact.contains(&format!("› {name}")) && compact.contains("Unsent draft"),
            "{compact}"
        );
        assert_eq!(app.ui.theme.preset, preset);
        let full = screen(&app, 88, 23)?;
        assert!(
            full.contains("Mission Control") && full.contains("Expedition"),
            "{full}"
        );
        assert!(
            full.contains("+ Added") && full.contains("Esc Cancel"),
            "{full}"
        );
        app.input(key(KeyCode::Down), &connection)?;
    }
    assert_eq!(app.ui.theme.preset, Preset::Default);
    app.input(key(KeyCode::Up), &connection)?;
    app.input(key(KeyCode::Esc), &connection)?;
    assert_eq!(app.ui.theme.preset, Preset::Default);
    assert_eq!(app.composer.text, "Unsent draft");
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn preset_frames_and_activity_indicators_work_at_two_widths() -> io::Result<()> {
    use crate::theme::Preset;
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Running;
    app.workspace_mode = Some(rexy_protocol::WorkspaceMode::Work);
    app.activity.started_at_ms = Some(0);
    for (preset, frame, indicator) in [
        (Preset::MissionControl, "┌─ WORK", "█·· Working"),
        (Preset::Phosphor, "▏ Work", "| Working"),
        (Preset::Blueprint, "┼─────────┼", "| Working"),
        (Preset::Carbon, "▏ Work", "⠋ Working"),
        (Preset::Nostromo, "┏━ WORK", "█·· Working"),
        (Preset::Expedition, "▏ Work", "⠋ Working"),
    ] {
        app.ui.apply_theme(Some(preset));
        let wide = screen_at(&app, 88, 24, 0)?;
        assert!(
            wide.contains(frame) && wide.contains(indicator),
            "{preset:?}\n{wide}"
        );
        let narrow = screen_at(&app, 32, 12, 0)?;
        assert!(
            narrow.contains("Ctrl+C") && !narrow.contains('┏'),
            "{preset:?}\n{narrow}"
        );
    }
    app.ui.apply_theme(Some(Preset::MissionControl));
    assert!(screen_at(&app, 88, 24, 140)?.contains("·█· Working"));
    Ok(())
}

#[test]
fn unfinished_work_explains_the_stop_and_shows_how_to_inspect_it() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Stopped("work_review_required".into());
    let display = screen(&app, 92, 24)?;
    assert!(
        display.contains("Work remains open")
            && display.contains("Ctrl+R")
            && display.contains("/roadmap"),
        "{display}"
    );
    Ok(())
}

#[test]
fn task_counts_share_the_suggestion_row_without_covering_the_review_key() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.improvement_suggestion = Some(1);
    app.work_goal = Some(rexy_protocol::WorkGoal {
        objective: "Try Rexy as an opt-in planning backend".into(),
        next: None,
        total: 18,
        done: 14,
        blocked: 3,
        decisions: 0,
        deferred: 0,
        needs_review: 0,
        proposed: false,
    });
    let display = screen(&app, 100, 24)?;
    let row = display
        .lines()
        .find(|line| line.contains("Improvement suggested"))
        .ok_or_else(|| io::Error::other("missing suggestion"))?;
    assert!(
        row.trim_start()
            .starts_with("F8 Tasks · 4 open · 3 blocked"),
        "{display}"
    );
    assert!(row.trim_end().ends_with("F6 Review"), "{display}");
    Ok(())
}

#[test]
fn work_goal_counts_follow_the_activity_and_open_without_a_prompt() -> io::Result<()> {
    use crate::connection::{Connection, Notice};
    use rexy_protocol::Call;
    use serde_json::json;
    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("fixture".into());
    app.phase = Phase::Ready;
    app.composer = Composer::at_end("Keep this draft".into());
    let page = json!({
        "through":0,"more":false,"paused":false,"events":[],"commands":[],"edits":[],
        "work_goal":{"objective":"Daily development", "next":"Recover drafts", "total":12,
            "done":7,"blocked":1,"deferred":2,"needs_review":2,"decisions":0,"proposed":false}
    });
    app.notice(
        Notice::Reply(
            Call::Events {
                session: "fixture".into(),
                after: 0,
            },
            page,
        ),
        &connection,
    )?;
    app.title = Some("Terminal improvements".into());
    let display = screen(&app, 110, 24)?;
    let mut header = display.lines();
    assert!(header
        .next()
        .unwrap_or_default()
        .contains("Terminal improvements"));
    let goal = header.next().unwrap_or_default();
    assert!(goal.contains("Daily development") && goal.contains("Recover drafts"));
    assert!(!display.contains("7/12 done"), "{display}");
    let counts = "F8 Tasks · 5 open · 1 blocked · 2 deferred · 2 to review";
    assert!(
        display
            .lines()
            .rev()
            .take(7)
            .any(|line| line.contains(counts)),
        "{display}"
    );
    assert!(screen(&app, 32, 18)?.contains("F8 Tasks · 5 open"));
    assert!(!screen(&app, 32, 10)?.contains("F8 Tasks"));
    app.phase = Phase::Running;
    app.current_provider = Some("ChatGPT".into());
    app.activity.ingest(
        rexy_protocol::ActivityPage {
            work: Some(rexy_protocol::WorkStep::WaitingForModel),
            work_started_at_ms: Some(1000),
            task_stage: None,
            summarizing: false,
            records: Vec::new(),
            tool_calls: Vec::new(),
        },
        0,
        0,
    );
    let display = screen_at(&app, 110, 24, 3500)?;
    let row = display
        .lines()
        .find(|line| line.contains(counts))
        .unwrap_or_default();
    assert!(
        row.contains("Waiting for ChatGPT · 2s") && row.contains("Ctrl+C Pause"),
        "{display}"
    );
    let small = screen_at(&app, 32, 18, 3500)?;
    assert!(
        small.contains("F8 Tasks · 5 open") && small.contains("Ctrl+C"),
        "{small}"
    );
    let mut terminal = Terminal::new(TestBackend::new(110, 24)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| app.viewport = draw(frame, &app))
        .map_err(io::Error::other)?;
    let area = app
        .viewport
        .progress
        .ok_or_else(|| io::Error::other("no progress"))?;
    assert_eq!(usize::from(area.width), counts.width());
    assert!(area.y > 16);
    app.click_transcript(area.x, area.y, &connection)?;
    assert!(
        matches!(calls.try_recv(),Ok(Call::SessionRoadmap{session,source:None}) if session=="fixture")
    );
    assert_eq!(app.composer.text, "Keep this draft");
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn f8_opens_unfinished_tasks_first_while_work_continues() -> io::Result<()> {
    use crate::app::Input;
    use crate::connection::{Connection, Notice};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rexy_protocol::Call;
    use serde_json::json;

    let (connection, calls) = Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("fixture".into());
    app.phase = Phase::Running;
    app.composer = Composer::at_end("Keep this draft".into());
    let key = |code| Input::Key(KeyEvent::new(code, KeyModifiers::NONE));
    app.input(key(KeyCode::F(8)), &connection)?;
    let request = calls.try_recv().map_err(io::Error::other)?;
    assert!(
        matches!(&request, Call::SessionRoadmap { session, source: None } if session == "fixture")
    );
    let reply = json!({"roadmap":{
        "source":98, "objective":"Try the server", "priority":[0,1],
        "tasks":[
            {"id":0,"status":"done","outcome":"Build pilot","note":"Saved","evidence":[12]},
            {"id":1,"status":"blocked","outcome":"Test login"},
            {"id":2,"status":"in_progress","outcome":"Trace protocol"},
            {"id":3,"status":"pending","outcome":"Check tools"},
            {"id":4,"scope":"deferred","outcome":"Publish"}
        ]
    }});
    app.notice(Notice::Reply(request, reply), &connection)?;
    let display = screen(&app, 100, 24)?;
    let mut rows = display.lines();
    for label in [
        "Reported done 1/4",
        "Trace protocol",
        "Test login",
        "Check tools",
        "Build pilot",
        "#12",
        "Publish",
    ] {
        assert!(rows.any(|row| row.contains(label)), "{display}");
    }
    app.input(key(KeyCode::Esc), &connection)?;
    assert!(app.result.is_none());
    assert_eq!(app.composer.text, "Keep this draft");
    assert!(calls.try_recv().is_err());
    Ok(())
}

#[test]
fn pending_input_and_suspended_children_stay_visible_after_a_reply() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.question = Some(rexy_protocol::Question {
        sequence: 10,
        text: "Which storage?".into(),
        choices: vec![],
        blocking: true,
    });
    let display = screen(&app, 80, 17)?;
    assert!(
        display.contains("Waiting for your answer · Which storage?"),
        "{display}"
    );
    assert!(display.contains("Enter Answer"), "{display}");
    app.phase = Phase::Running;
    app.question = Some(rexy_protocol::Question {
        sequence: 11,
        text: "Which format should I use for the paid-orders export? I’ll prepare summary.txt while you decide.".into(),
        choices: vec!["CSV".into(), "JSON".into()],
        blocking: false,
    });
    for width in [64, 80, 110] {
        let display = screen(&app, width, 17)?;
        assert!(display.contains("Enter Answer"), "{display}");
    }
    app.composer = crate::composer::Composer::at_end("Unsaved work".into());
    let display = screen(&app, 80, 17)?;
    assert!(display.contains("Ctrl+P Answer"), "{display}");
    app.composer = crate::composer::Composer::default();
    app.phase = Phase::Ready;
    app.question = None;
    app.suspended_children = 1;
    let display = screen(&app, 64, 16)?;
    assert!(display.contains("1 sub-agent suspended"), "{display}");
    assert!(display.contains("Enter Review"), "{display}");
    Ok(())
}

#[test]
fn answer_options_wrap_distinct_suffixes_at_split_pane_width() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    let prefix = "Use the current production export format with the approved settings for";
    app.question = Some(rexy_protocol::Question {
        sequence: 17,
        text: "Which format?".into(),
        choices: vec![format!("{prefix} CSV"), format!("{prefix} JSON")],
        blocking: true,
    });
    let (connection, _calls) = crate::connection::Connection::test_requests();
    app.input(
        crate::app::Input::Key(crossterm::event::KeyCode::Enter.into()),
        &connection,
    )?;
    let display = screen(&app, 64, 16)?;
    for label in ["1. Use", "CSV", "2. Use", "JSON", "3. Write another answer"] {
        assert!(display.contains(label), "{display}");
    }
    Ok(())
}

#[test]
fn blocking_reply_is_visible_once_in_the_question_and_remains_in_history() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    let prompt = "Which format should I send?";
    app.transcript.push(TranscriptLine::message(
        19,
        19,
        LineKind::Assistant,
        prompt.into(),
        MessageMetadata::default(),
    ));
    app.question = Some(rexy_protocol::Question {
        sequence: 17,
        text: prompt.into(),
        choices: vec![],
        blocking: true,
    });
    let (connection, _calls) = crate::connection::Connection::test_requests();
    app.input(
        crate::app::Input::Key(crossterm::event::KeyCode::Enter.into()),
        &connection,
    )?;
    let display = screen(&app, 80, 20)?;
    assert_eq!(display.matches(prompt).count(), 1, "{display}");
    assert_eq!(app.transcript[0].text, prompt);
    Ok(())
}

#[test]
fn live_assignment_keeps_the_composer_and_parent_status_visible() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.session = Some("parent".into());
    app.phase = Phase::Running;
    app.composer = Composer::at_end("Keep this draft".into());
    app.child_reviews = serde_json::from_value(serde_json::json!([
        {"parent_goal":1, "parent_attempt":1, "child_goal":2, "running":true,"assignment":"Build the frontend"}
    ]))?;
    for (width, height) in [(110, 35), (64, 16)] {
        let display = screen(&app, width, height)?;
        for item in [
            "Sub-agent #2 working",
            "Build the frontend",
            "Keep this draft",
        ] {
            assert!(display.contains(item), "{display}");
        }
        assert!(!display.contains("Start once"));
    }
    app.child_reviews[0].running = false;
    assert!(!screen(&app, 110, 35)?.contains("Sub-agent #2 working"));
    Ok(())
}

#[test]
fn live_delegation_shows_scope_before_any_key() -> io::Result<()> {
    let (connection, calls) = crate::connection::Connection::test_requests();
    let mut app = App::new(None, Ui::default());
    app.session = Some("parent".into());
    app.phase = Phase::Running;
    app.notice(crate::connection::Notice::Reply(
        rexy_protocol::Call::Events {session:"parent".into(),after:0},
        serde_json::json!({
            "through":1, "more":false,"paused":false,"commands":[],"edits":[],
            "events":[{"kind":"user","text":"Build both in parallel","sequence":1,"message_id":"u"}],
            "access":{"id":"proposal","operation":"1 proposed · uses model quota",
            "path":"fixture","assignments":["Private patch — Build frontend\nstatic/app.js"]}
        })), &connection)?;
    for (width, height) in [(110, 35), (64, 16), (36, 16)] {
        let display = screen(&app, width, height)?;
        for item in ["static/app.js", "Start once", "Continue alone", "Esc"] {
            assert!(display.contains(item), "{display}");
        }
        assert!(!display.contains("Write a follow-up"), "{display}");
    }
    assert!(calls.try_recv().is_err());
    Ok(())
}
