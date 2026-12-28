//! The inline command palette menu.

use super::dialog;
use super::layout::single_line;
use super::menu::{
    list_hint, menu_entries, search_menu, Menu, INLINE_MENU_CHROME, INLINE_MENU_WIDTH,
};
use super::style::{accent, muted};
use crate::{
    actions::{self, Palette},
    app::App,
    theme::SurfaceColors,
};
use ratatui_core::{layout::Rect, terminal::Frame, text::Line};

pub(super) fn palette_view(frame: &mut Frame, app: &App, palette: &Palette, menu: Menu) {
    let surface = &app.ui.theme.surface;
    let entries = app.command_entries(palette.priority);
    let matches = palette.matches(&entries);
    let show_description = menu.rows() > menu.search_rows() + 1;
    let rows = menu
        .rows()
        .saturating_sub(menu.search_rows() + usize::from(show_description));
    let mut lines = menu_entries(
        matches.iter().map(|entry| {
            let shortcut = entry
                .shortcut
                .clone()
                .unwrap_or_else(|| format!("/{}", entry.name));
            (entry.title.clone(), shortcut)
        }),
        palette.position,
        rows,
        menu.width(),
        surface,
    );
    let selected = matches.get(palette.position).copied();
    if let Some(entry) = selected {
        if show_description {
            lines.push(Line::styled(
                single_line(&entry.description),
                muted(surface),
            ));
        }
    } else {
        lines.push(Line::styled("No matching actions", muted(surface)));
    }
    let hint = list_hint(matches.len(), palette.position, rows, action_hint(selected));
    search_menu(
        frame,
        menu,
        if matches!(palette.priority, actions::Priority::Pending) {
            "Needs attention"
        } else {
            "Actions"
        },
        &dialog::Input::new(&palette.query, "Search actions"),
        lines,
        &hint,
        surface,
    );
}

pub(super) struct Suggestions {
    pub(super) title: Option<&'static str>,
    pub(super) rows: Vec<(String, String)>,
    pub(super) position: usize,
    pub(super) action: &'static str,
}

impl Suggestions {
    pub(super) fn from_app(app: &App) -> Option<Self> {
        if let Some(picker) = &app.references {
            return Some(Self {
                title: Some(picker.title),
                rows: picker
                    .entries
                    .iter()
                    .map(|entry| (entry.label.clone(), entry.detail.clone()))
                    .collect(),
                position: picker.position,
                action: "Enter Insert",
            });
        }
        let position = app.slash?;
        let prefix = actions::slash_prefix(&app.composer.text)?;
        let entries = app.slash_entries(prefix);
        let matches = actions::slash_matches(prefix, &entries);
        Some(Self {
            title: None,
            rows: matches
                .iter()
                .map(|entry| (format!("/{}", entry.name), entry.description.clone()))
                .collect(),
            position,
            action: action_hint(matches.get(position).copied()),
        })
    }

    pub(super) fn visible_height(&self, spare: u16) -> u16 {
        let rows = self.height().min(spare.saturating_sub(1));
        if rows > INLINE_MENU_CHROME {
            rows
        } else {
            0
        }
    }

    pub(super) fn height(&self) -> u16 {
        let rows = u16::try_from(self.rows.len().clamp(1, 6)).unwrap_or(6);
        rows + INLINE_MENU_CHROME + u16::from(self.title.is_some())
    }

    pub(super) fn draw(self, frame: &mut Frame, area: Rect, surface: &SurfaceColors) {
        let area = Rect {
            width: area.width.min(INLINE_MENU_WIDTH),
            ..area
        };
        let menu = Menu {
            area,
            dialog: false,
            border: crate::theme::Border::Minimal,
            input_rows: 0,
        };
        let rows = menu
            .rows()
            .saturating_sub(usize::from(self.title.is_some()));
        let total = self.rows.len();
        let mut lines: Vec<_> = self
            .title
            .into_iter()
            .map(|title| Line::styled(title, accent(surface)))
            .collect();
        lines.extend(menu_entries(
            self.rows.into_iter(),
            self.position,
            rows,
            menu.width(),
            surface,
        ));
        if lines.is_empty() && rows > 0 {
            lines.push(Line::styled("No matching commands", muted(surface)));
        }
        let hint = list_hint(total, self.position, rows, self.action);
        menu.paint(frame, lines, &hint, surface);
    }
}

pub(super) fn action_hint(entry: Option<&actions::Entry>) -> &'static str {
    match entry {
        Some(entry)
            if matches!(
                entry.name.as_str(),
                ":review"
                    | ":answer"
                    | "commands"
                    | "edits"
                    | "sub-agents"
                    | "inspect-sub-agent"
                    | "inspect-sub-agent-proposal"
                    | "cancel-sub-agent"
                    | "models"
                    | "sessions"
                    | "queue"
                    | "help"
                    | "roadmap"
                    | "mode"
                    | "delegation"
                    | "verify-task"
                    | "verify-file"
            ) =>
        {
            "Enter Open"
        }
        Some(entry) if entry.takes_arguments => "Enter Add arguments",
        Some(_) => "Enter Run",
        None => "",
    }
}
