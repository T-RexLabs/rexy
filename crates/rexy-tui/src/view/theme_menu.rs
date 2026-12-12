//! Keep the session visible behind the preview, with its actual colors.

use super::{
    menu::{menu_entries, Menu},
    style::accent,
};
use crate::app::App;
use ratatui_core::{
    layout::{Constraint, Rect},
    terminal::Frame,
    text::{Line, Span},
};

pub(super) fn draw(frame: &mut Frame, app: &App, scene: Rect, rows: usize) {
    let Some(picker) = &app.theme_picker else {
        return;
    };
    let theme = &app.ui.theme;
    let surface = &theme.surface;
    // Leave the composer in view when the terminal has enough rows.
    let height = u16::try_from(rows).unwrap_or_default();
    let inset = scene.height.saturating_sub(height).min(6);
    let bounds = Rect {
        height: scene.height - inset,
        ..scene
    };
    let area = bounds.centered(Constraint::Length(48), Constraint::Length(height));
    let menu = Menu {
        area,
        dialog: true,
        border: theme.components.menu.border,
        input_rows: 0,
    };
    let width = menu.width();
    let mut lines = Vec::new();
    if menu.rows() > picker.choices.len() {
        lines.push(Line::styled("Theme", accent(surface)));
    }
    let entries = picker.choices.iter().enumerate().map(|(index, (name, _))| {
        let detail = if index == picker.current && width >= 24 {
            "Current"
        } else {
            ""
        };
        ((*name).into(), detail.into())
    });
    lines.extend(menu_entries(
        entries,
        picker.position,
        menu.rows().saturating_sub(lines.len()),
        width,
        surface,
    ));
    if menu.rows() >= lines.len() + 2 && width >= 34 {
        lines.push(Line::raw(""));
        lines.push(Line::from(vec![
            Span::styled("Text  ", surface.text),
            Span::styled("Link  ", theme.markdown.link),
            Span::styled("Code  ", theme.markdown.inline_code),
            Span::styled("+ Added  ", theme.markdown.diff.added),
            Span::styled("- Removed", theme.markdown.diff.removed),
        ]));
    }
    let hint = if width >= 36 {
        "↑↓ Preview   Enter Save   Esc Cancel"
    } else if width >= 21 {
        "↑↓  Enter Save  Esc"
    } else {
        "↑↓ Enter"
    };
    menu.paint(frame, lines, hint, surface);
}
