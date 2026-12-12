//! Shared inline menu geometry and the search menu.

use super::dialog;
use super::dialog::DIALOG_CHROME;
use super::layout::single_line;
use super::style::{accent, muted};
use crate::theme::{Border, SurfaceColors};
use ratatui_core::{
    layout::Rect,
    style::{Modifier, Style},
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::{
    block::Block,
    borders::{BorderType, Borders},
    clear::Clear,
    paragraph::Paragraph,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) const INLINE_MENU_WIDTH: u16 = 92;

pub(super) const MENU_PADDING: u16 = 2;

pub(super) const INLINE_MENU_CHROME: u16 = 2;

pub(super) fn list_hint(total: usize, position: usize, rows: usize, action: &str) -> String {
    let keys = if action.is_empty() {
        "Esc Back".into()
    } else {
        format!("{action}  Esc Back")
    };
    if total > rows {
        format!("↑↓  {keys}  ·  {}/{total}", position + 1)
    } else if total > 1 {
        format!("↑↓  {keys}")
    } else {
        keys
    }
}

pub(super) fn menu_entries(
    entries: impl Iterator<Item = (String, String)>,
    position: usize,
    height: usize,
    width: usize,
    surface: &SurfaceColors,
) -> Vec<Line<'static>> {
    let offset = if position == usize::MAX {
        0
    } else {
        (position + 1).saturating_sub(height)
    };
    entries
        .enumerate()
        .skip(offset)
        .take(height)
        .map(|(index, (name, description))| {
            let description = trim_menu_text(&single_line(&description), width / 2);
            let gap = usize::from(!description.is_empty()) * 2;
            let name_room = width.saturating_sub(3 + gap + description.width());
            let name = trim_menu_text(&single_line(&name), name_room);
            let space = name_room.saturating_sub(name.width()) + gap;
            let focused = index == position;
            let marker = if focused { "› " } else { "  " };
            let mut row = Line::from(vec![
                Span::styled(marker, accent(surface)),
                Span::raw(name),
                Span::raw(" ".repeat(space)),
                Span::styled(description, muted(surface)),
                Span::raw(" "),
            ]);
            if focused {
                row = row.style(
                    Style::new()
                        .bg(surface.selection_background)
                        .add_modifier(Modifier::BOLD),
                );
            }
            row
        })
        .collect()
}

pub(super) fn trim_menu_text(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut remaining = width - 1;
    let mut clipped: String = text
        .graphemes(true)
        .take_while(|grapheme| {
            let columns = grapheme.width();
            if columns > remaining {
                return false;
            }
            remaining -= columns;
            true
        })
        .collect();
    clipped.push('…');
    clipped
}

pub(super) fn search_menu(
    frame: &mut Frame,
    menu: Menu,
    title: &str,
    input: &dialog::Input<'_>,
    entries: Vec<Line<'static>>,
    hint: &str,
    surface: &SurfaceColors,
) {
    let mut lines = vec![Line::styled(
        title.to_owned(),
        accent(surface).add_modifier(Modifier::BOLD),
    )];
    lines.resize(menu.search_rows(), Line::default());
    lines.extend(entries);
    menu.paint(frame, lines, hint, surface);
    let body = menu.body();
    let height = menu.input_rows.min(body.height.saturating_sub(1));
    input.paint(
        frame,
        Rect {
            y: body.y + 1,
            height,
            ..body
        },
        surface,
    );
}

#[derive(Clone, Copy)]
pub(super) struct Menu {
    pub(super) area: Rect,
    pub(super) dialog: bool,
    pub(super) border: Border,
    pub(super) input_rows: u16,
}

impl Menu {
    pub(super) fn outlined(self) -> bool {
        self.dialog && self.area.height >= 6
    }

    pub(super) fn rows(self) -> usize {
        let chrome = if self.outlined() {
            DIALOG_CHROME
        } else {
            INLINE_MENU_CHROME
        };
        usize::from(self.area.height.saturating_sub(chrome))
    }

    pub(super) fn search_rows(self) -> usize {
        let rows = 1 + usize::from(self.input_rows);
        rows + usize::from(self.rows() >= rows + 4)
    }

    pub(super) fn width(self) -> usize {
        usize::from(self.area.width.saturating_sub(MENU_PADDING * 2))
    }

    pub(super) fn body(self) -> Rect {
        Rect::new(
            self.area.x + MENU_PADDING.min(self.area.width),
            self.area.y + 1,
            self.area.width.saturating_sub(MENU_PADDING * 2),
            u16::try_from(self.rows()).unwrap_or_default(),
        )
    }

    pub(super) fn paint(
        self,
        frame: &mut Frame,
        lines: Vec<Line<'_>>,
        hint: &str,
        surface: &SurfaceColors,
    ) {
        let area = self.area;
        if area.is_empty() {
            return;
        }
        let borders = if self.outlined() && self.border != Border::Minimal {
            Borders::ALL
        } else {
            Borders::TOP
        };
        let body = self.body();
        frame.render_widget(Clear, area);
        frame.render_widget(
            Block::new()
                .borders(borders)
                .border_type(match self.border {
                    Border::Rounded => BorderType::Rounded,
                    Border::Heavy => BorderType::Thick,
                    Border::Square | Border::Minimal => BorderType::Plain,
                })
                .border_style(Style::new().fg(surface.menu_border))
                .style(Style::new().bg(surface.menu_background)),
            area,
        );
        if !body.is_empty() {
            frame.render_widget(
                Paragraph::new(lines)
                    .style(Style::new().fg(surface.text).bg(surface.menu_background)),
                body,
            );
        }
        if area.height > 1 {
            frame.render_widget(
                Paragraph::new(hint).style(muted(surface).bg(surface.menu_background)),
                Rect::new(body.x, body.bottom(), body.width, 1),
            );
        }
    }
}
