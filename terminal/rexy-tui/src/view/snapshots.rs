//! Whole-screen snapshots: each test renders one key state and compares the full buffer text.

use super::draw_at;
use crate::{
    actions::Palette,
    app::{App, Line, LineKind, MessageMetadata, Phase},
    ui::Ui,
};
use crossterm::event::KeyCode;
use ratatui_core::{backend::TestBackend, terminal::Terminal};
use std::io;

const NOW_MS: i64 = 1_700_000_000_000;

fn render(app: &App, width: u16, height: u16) -> io::Result<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).map_err(io::Error::other)?;
    terminal
        .draw(|frame| {
            draw_at(frame, app, NOW_MS);
        })
        .map_err(io::Error::other)?;
    let rows = terminal
        .backend()
        .buffer()
        .content
        .chunks(usize::from(width))
        .map(|row| {
            row.iter()
                .map(ratatui_core::buffer::Cell::symbol)
                .collect::<String>()
        })
        .map(|row| row.trim_end().to_owned())
        .collect::<Vec<_>>();
    Ok(rows.join("\n"))
}

/// Compares the rendered rows with the expected rows, ignoring trailing spaces.
fn assert_screen(actual: &str, expected: &str) {
    let expected = expected
        .trim_start_matches('\n')
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(actual, expected, "rendered screen:\n{actual}");
}

fn user_message(app: &mut App, text: &str) {
    app.transcript.push(Line::message(
        0,
        0,
        LineKind::User,
        text.into(),
        MessageMetadata::default(),
    ));
}

#[test]
fn empty_session() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    assert_screen(
        &render(&app, 72, 16)?,
        r"
    Untitled session












  ▏  Write a prompt
  ▏
    Ctrl+P Commands  Ctrl+S Sessions  Ctrl+L Model
",
    );
    Ok(())
}

#[test]
fn streamed_reply_mid_draft() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.session = Some("main".into());
    app.phase = Phase::Running;
    user_message(&mut app, "Explain the retry rules");
    app.update_draft(Some(
        "Retries are limited.\nEach attempt waits longer than the last.\nThe third failure".into(),
    ));
    assert_screen(
        &render(&app, 72, 16)?,
        r"
    Untitled session

  ▏ Explain the retry rules

    Retries are limited.






    ⠋ Working                                           Ctrl+C Pause

  ▏  Write a follow-up
  ▏ Enter queue
    Ctrl+P Commands
",
    );
    Ok(())
}

#[test]
fn stopped_with_a_provider_detail() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.session = Some("main".into());
    user_message(&mut app, "Summarize the diff");
    app.phase = Phase::Stopped("provider_http_status".into());
    app.suspension_detail = Some("HTTP 400: Unsupported parameter".into());
    assert_screen(
        &render(&app, 72, 16)?,
        r"
    Untitled session

  ▏ Summarize the diff








    Stopped

  ▏  Write a follow-up
  ▏
    HTTP 400: Unsupported parameter · Ctrl+R Retry
",
    );
    Ok(())
}

#[test]
fn edit_review_dialog() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.edits.update(vec![rexy_protocol::EditSummary {
        undo_of: None,
        undo_edits: Vec::new(),
        id: 5,
        path: "sample.txt".into(),
        digest: "a".repeat(64),
        state: rexy_protocol::EditState::Pending,
        detail: None,
    }]);
    app.edits.open();
    app.edits.key(KeyCode::Enter);
    app.edits.save_diff(
        5,
        Some("--- a/sample.txt\n+++ b/sample.txt\n@@ -1 +1 @@\n-old\n+new\n".into()),
    );
    assert_screen(
        &render(&app, 72, 16)?,
        r"
    Untitled session

   Review edit ───────────────────────────────────────────────────────
    #5  Needs approval
    sample.txt
          @@ -1 +1 @@
    1   - old
      1 + new







    A Apply  R Reject  ↑↓ Scroll  Esc Back
",
    );
    Ok(())
}

#[test]
fn command_palette() -> io::Result<()> {
    let mut app = App::new(None, Ui::default());
    app.phase = Phase::Ready;
    app.palette = Some(Palette {
        query: "mod".into(),
        ..Palette::default()
    });
    assert_screen(
        &render(&app, 72, 20)?,
        r"
    Untitled session


  ╭──────────────────────────────────────────────────────────────────╮
  │ Commands                                                         │
  │                                                                  │
  │  › mod                                                           │
  │                                                                  │
  │                                                                  │
  │ › Switch model                                           Ctrl+L  │
  │   Switch mode                                         Shift+Tab  │
  │   Inspect model context                                /context  │
  │ Change the model for this session                                │
  │                                                                  │
  │                                                                  │
  │                                                                  │
  │                                                                  │
  │ ↑↓  Enter Run  Esc Back                                          │
  ╰──────────────────────────────────────────────────────────────────╯
    Ctrl+P Commands  Ctrl+S Sessions  Ctrl+L Model
",
    );
    Ok(())
}
