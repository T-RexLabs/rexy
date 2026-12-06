//! The session picker and session editor menus.

use super::dialog;
use super::layout::single_line;
use super::menu::{list_hint, menu_entries, search_menu, trim_menu_text, Menu};
use super::style::{accent, muted};
use crate::{
    app::App,
    sessions::{self, Picker},
    theme::SurfaceColors,
};
use ratatui_core::{
    style::{Modifier, Style},
    terminal::Frame,
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

pub(super) fn picker_view(frame: &mut Frame, picker: &Picker, app: &App, menu: Menu) {
    let surface = &app.ui.theme.surface;
    let matches = picker.matches();
    let width = menu.width();
    let rows = menu.rows().saturating_sub(menu.search_rows() + 1) / 2;
    let offset = (picker.position + 1).saturating_sub(rows);
    let mut lines = vec![Line::styled("F5  New session", accent(surface))];
    for (index, item) in matches.iter().enumerate().skip(offset).take(rows) {
        lines.extend(session_row(
            item,
            app.session.as_deref(),
            width,
            index == picker.position,
            surface,
        ));
    }
    if matches.is_empty() {
        let message = if picker.query.is_empty() {
            "No saved sessions"
        } else {
            "No matching sessions"
        };
        lines.push(Line::styled(message, muted(surface)));
    }
    let action = if matches.is_empty() {
        ""
    } else if width < 56 {
        "Enter Open  ^E Rename  ^T Tags"
    } else {
        "Enter Open  Ctrl+E Rename  Ctrl+T Tags"
    };
    let hint = list_hint(matches.len(), picker.position, rows, action);
    search_menu(
        frame,
        menu,
        "Sessions",
        &dialog::Input::new(&picker.query, "Search or use tag:NAME"),
        lines,
        &hint,
        surface,
    );
}

pub(super) fn session_editor_view(
    frame: &mut Frame,
    editor: &sessions::Editor,
    app: &App,
    menu: Menu,
) {
    let surface = &app.ui.theme.surface;
    let mut lines: Vec<_> = app
        .error
        .as_ref()
        .map(|error| {
            Line::styled(
                trim_menu_text(&single_line(error), menu.width()),
                Style::new().fg(app.ui.theme.activity.error),
            )
        })
        .into_iter()
        .collect();
    let (title, placeholder, hint) = if let Some(tags) = &editor.tags {
        let assigned = if tags.assigned.is_empty() {
            "No tags".to_owned()
        } else {
            tags.assigned
                .iter()
                .map(|tag| format!("#{tag}"))
                .collect::<Vec<_>>()
                .join("  ")
        };
        lines.push(Line::styled(
            trim_menu_text(&assigned, menu.width()),
            muted(surface),
        ));
        let rows = menu.rows().saturating_sub(menu.search_rows() + lines.len());
        lines.extend(menu_entries(
            tags.choices(&editor.input.text).into_iter().map(|tag| {
                let action = if tags.assigned.iter().any(|assigned| assigned == tag) {
                    "Remove"
                } else {
                    "Add"
                };
                (format!("#{tag}"), action.into())
            }),
            tags.position,
            rows,
            menu.width(),
            surface,
        ));
        (
            "Edit session tags",
            "Tag name",
            "↑↓ Select  Tab Complete  Enter Add/Remove  Esc Back",
        )
    } else {
        ("Rename session", "Session title", "Enter Save  Esc Back")
    };
    let mut input = dialog::Input::new(&editor.input.text, placeholder);
    input.cursor = editor.input.cursor;
    search_menu(frame, menu, title, &input, lines, hint, surface);
}

pub(super) fn session_row(
    item: &rexy_protocol::SessionSummary,
    current: Option<&str>,
    width: usize,
    focused: bool,
    surface: &SurfaceColors,
) -> [Line<'static>; 2] {
    let title = sessions::display_title(item);
    let active = current == Some(&item.session);
    let mut context = if active {
        vec!["Open".to_owned()]
    } else {
        Vec::new()
    };
    if let Some(time) = item.activity_ms {
        context.push(relative_activity(time));
    }
    context.extend(item.tags.iter().map(|tag| format!("#{tag}")));
    if let Some(preview) = item.preview.as_deref().filter(|preview| *preview != title) {
        context.push(trim_menu_text(&single_line(preview), 80));
    }
    let detail = if context.is_empty() {
        "Empty session".into()
    } else {
        context.join(" · ")
    };
    let title = trim_menu_text(&single_line(title), width.saturating_sub(2));
    let detail = trim_menu_text(&detail, width.saturating_sub(2));
    let marker = if focused { "› " } else { "  " };
    let row = |marker, text: String, style| {
        let padding = " ".repeat(width.saturating_sub(text.width() + 2));
        let line = Line::from(vec![
            Span::styled(marker, accent(surface)),
            Span::styled(text, style),
            Span::raw(padding),
        ]);
        if focused {
            line.style(Style::new().bg(surface.selection_background))
        } else {
            line
        }
    };
    [
        row(marker, title, Style::new().add_modifier(Modifier::BOLD)),
        row("  ", detail, muted(surface)),
    ]
}

pub(super) fn relative_activity(at_ms: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let elapsed = now
        .as_secs()
        .saturating_sub(u64::try_from(at_ms / 1000).unwrap_or_default());
    match elapsed {
        0..=59 => "Just now".into(),
        60..=3599 => format!("{}m ago", elapsed / 60),
        3600..=86399 => format!("{}h ago", elapsed / 3600),
        _ => format!("{}d ago", elapsed / 86400),
    }
}
