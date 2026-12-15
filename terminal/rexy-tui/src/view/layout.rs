//! Layout geometry shared by the screens: centered columns, insets, section frames, and surfaces.

use super::style::accent;
use crate::{app::clean, theme::SurfaceColors};
use ratatui_core::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    terminal::Frame,
    text::Line,
};
use ratatui_widgets::{block::Block, borders::Borders, paragraph::Paragraph};

pub(super) const INLINE_INSET: u16 = 2;

pub(super) const COLUMN_WIDTH: u16 = 176;

pub(super) const REPLY_WIDTH: u16 = 132;

pub(crate) fn centered(area: Rect, limit: u16) -> Rect {
    let gutter = if area.width >= 72 { 2 } else { 1 };
    let width = area.width.saturating_sub(gutter * 2).min(limit);
    Rect {
        x: area.x + (area.width - width) / 2,
        width,
        ..area
    }
}

pub(super) fn conversation_area(outer: Rect, max_width: Option<u16>) -> Rect {
    centered(outer, max_width.unwrap_or(COLUMN_WIDTH))
}

pub(crate) fn composer_width(columns: u16, max_width: Option<u16>) -> u16 {
    inset_row(conversation_area(Rect::new(0, 0, columns, 1), max_width)).width
}

pub(crate) fn review_areas(area: Rect) -> Option<[Rect; 3]> {
    (area.width >= 88).then(|| {
        Layout::horizontal([
            Constraint::Length(28),
            Constraint::Length(2),
            Constraint::Min(1),
        ])
        .areas(area)
    })
}

pub(crate) fn section(frame: &mut Frame, area: Rect, title: &str, surface: &SurfaceColors) -> Rect {
    let title = Block::new()
        .title(Line::styled(
            format!(" {title} "),
            accent(surface).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::TOP)
        .border_style(Style::new().fg(surface.menu_border));
    let inner = inset_row(title.inner(area));
    frame.render_widget(title, area);
    inner
}

pub(super) fn inset_row(area: Rect) -> Rect {
    Rect {
        x: area.x + INLINE_INSET.min(area.width),
        width: area.width.saturating_sub(INLINE_INSET * 2),
        ..area
    }
}

pub(super) fn paint_surface(
    frame: &mut Frame,
    area: Rect,
    background: Color,
    rail: Color,
    right: bool,
) {
    frame.render_widget(Block::new().style(Style::new().bg(background)), area);
    if !area.is_empty() {
        let x = if right { area.right() - 1 } else { area.x };
        let rail_area = Rect {
            x,
            width: 1,
            ..area
        };
        let lines = std::iter::repeat_n(
            Line::styled(if right { "▕" } else { "▏" }, Style::new().fg(rail)),
            usize::from(area.height),
        )
        .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), rail_area);
    }
}

pub(super) fn single_line(text: &str) -> String {
    clean(text).replace('\n', " ")
}
