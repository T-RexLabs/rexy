//! The first frame and the wait for the initial session.

use super::style::accent;
use crate::{
    app::{App, Phase},
    theme::SurfaceColors,
};
use ratatui_core::{
    layout::Rect,
    terminal::Frame,
    text::{Line, Text},
};

const OPENING_WORKSPACE: &str = "Opening workspace…";
const REXY: &str = r"                 .  /\  .
                 |\/  \/|
                 '------'
              .-'        '-.
            .'      o     . \
           /        \_______)
__       .'          |   __
\ '-.__.'            |__|  |
 '-.                 | /    \
    '-.____________.' / ~~~~ \
        _|      |_    '------'";

/// The workspace theme is available only after the server connects.
pub(crate) fn opening_workspace(frame: &mut Frame) {
    draw(
        frame,
        frame.area(),
        &SurfaceColors::default(),
        OPENING_WORKSPACE,
    );
}

pub(super) fn label(app: &App) -> Option<&'static str> {
    if app.phase != Phase::Connecting
        || app.session.is_some()
        || !app.transcript.is_empty()
        || !app.composer.text.is_empty()
        || app.has_surface()
        || !app.ui.panels.is_empty()
        || app.error.is_some()
        || app.ui.error.is_some()
    {
        return None;
    }

    Some(if app.info.is_some() {
        "Opening session…"
    } else {
        OPENING_WORKSPACE
    })
}

pub(super) fn draw(frame: &mut Frame, area: Rect, surface: &SurfaceColors, label: &str) {
    let mascot = Text::styled(REXY, accent(surface));
    let width = u16::try_from(mascot.width()).unwrap_or(u16::MAX);
    let height = u16::try_from(mascot.height()).unwrap_or(u16::MAX);
    let block_height = height.saturating_add(2);
    // Keep the same center when the two footer rows appear.
    let row = if area.width >= width && area.height.saturating_sub(4) >= block_height {
        let x = area.x + (area.width - width) / 2;
        let y = area.y + (area.height - block_height) / 2;
        frame.render_widget(mascot, Rect::new(x, y, width, height));
        y + height + 1
    } else {
        area.y + area.height.saturating_sub(1) / 2
    };

    let mut status = Line::raw(label);
    if status.width() > usize::from(area.width) {
        status = Line::raw("Opening…");
    }
    frame.render_widget(status.centered(), Rect::new(area.x, row, area.width, 1));
}
