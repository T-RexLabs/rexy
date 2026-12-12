//! Keep the session visible behind the preview, with its actual colors.

use super::{
    menu::{menu_entries, Menu},
    style::accent,
};
use crate::{
    app::App,
    theme::{Preset, Theme},
};
use ratatui_core::{
    layout::{Constraint, Rect},
    style::Style,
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
    let reserved = if scene.height >= 16 { 7 } else { 4 };
    let limit = scene
        .height
        .saturating_sub(reserved)
        .max(6)
        .min(scene.height);
    let height = u16::try_from(rows).unwrap_or(limit).min(limit);
    let inset = scene.height.saturating_sub(height).min(reserved);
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
    if menu.rows() >= 3 {
        let title = if menu.rows() <= picker.choices.len() && width >= 12 {
            format!("Theme  {}/{}", picker.position + 1, picker.choices.len())
        } else {
            "Theme".into()
        };
        lines.push(Line::styled(title, accent(surface)));
    }
    let count = menu.rows().saturating_sub(lines.len());
    let first = (picker.position + 1).saturating_sub(count);
    let visible = &picker.choices[first..];
    let entries = visible.iter().enumerate().map(|(index, (name, _))| {
        let detail = if first + index == picker.current && width >= 27 {
            "Current"
        } else {
            ""
        };
        ((*name).into(), detail.into())
    });
    let swatches = width >= 36;
    let label_width = if swatches { width - 9 } else { width };
    let labels = menu_entries(
        entries,
        picker.position - first,
        count,
        label_width,
        surface,
    );
    for (mut line, (_, preset)) in labels.into_iter().zip(visible) {
        if swatches {
            let sample = preset
                .map(Preset::theme)
                .or_else(|| app.ui.configured_theme());
            if let Some(sample) = sample {
                add_swatches(&mut line, &sample);
            }
        }
        lines.push(line);
    }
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

fn add_swatches(line: &mut Line<'_>, theme: &Theme) {
    for color in [
        theme.surface.menu_background,
        theme.surface.text,
        theme.surface.accent,
        theme.activity.working,
    ] {
        line.push_span(Span::styled("  ", Style::new().bg(color)));
    }
    line.push_span(" ");
}
