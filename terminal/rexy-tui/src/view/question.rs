//! Inline, keyboard-first question at the normal composer position.

use super::{
    bottom_pane::Editor,
    layout::{inset_row, paint_surface, single_line},
};
use crate::{app::App, theme::SurfaceColors};
use ratatui_core::{
    layout::Rect,
    style::{Modifier, Style},
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::{
    block::Block,
    paragraph::{Paragraph, Wrap},
};

type Dock = crate::app::question::Dock;

pub(super) fn height(dock: &Dock, width: u16) -> u16 {
    let entries = if dock.answer.is_some() {
        2
    } else {
        choices(dock)
            .map(|(_, label)| line_count(&wrapped(label), width.saturating_sub(5)))
            .sum()
    };
    let prompt_rows = line_count(&prompt(dock), width).min(4);
    3u16.saturating_add(prompt_rows).saturating_add(entries)
}

pub(super) fn draw(frame: &mut Frame, app: &App, dock: &Dock, area: Rect, focused: bool) {
    let surface = &app.ui.theme.surface;
    paint_surface(
        frame,
        area,
        surface.composer_background,
        surface.accent,
        false,
    );
    let inner = inset_row(area);
    if inner.is_empty() {
        return;
    }
    let show_title = inner.height >= 5;
    let show_hints = inner.height >= 3;
    if show_title {
        let title = if app.sending_prompt() {
            "Sending answer…"
        } else {
            "Rexy needs your answer"
        };
        frame.render_widget(
            Line::styled(title, Style::new().fg(surface.accent)),
            row(inner, 0),
        );
    }

    let prompt = prompt(dock).style(Style::new().fg(surface.text).add_modifier(Modifier::BOLD));
    let top = u16::from(show_title);
    let reserved = top + u16::from(show_hints);
    let entry_budget = if inner.height >= reserved + 3 { 2 } else { 1 };
    let prompt_rows = line_count(&prompt, inner.width)
        .min(4)
        .min(inner.height.saturating_sub(reserved + entry_budget).max(1));
    frame.render_widget(
        prompt,
        Rect {
            height: prompt_rows,
            ..row(inner, top)
        },
    );

    let spare = inner.height.saturating_sub(reserved + prompt_rows);
    let gap = u16::from(spare >= 3 && inner.height >= 7);
    let entries = Rect {
        height: spare - gap,
        ..row(inner, top + prompt_rows + gap)
    };
    if !entries.is_empty() {
        if let Some(answer) = &dock.answer {
            draw_answer(
                frame,
                answer,
                entries,
                surface,
                focused && !app.sending_prompt(),
            );
        } else {
            draw_choices(frame, dock, entries, surface);
        }
    }

    if show_hints {
        if app.sending_prompt() && !show_title {
            let style = Style::new().fg(surface.accent);
            frame.render_widget(
                Line::styled("Sending answer…", style),
                row(inner, inner.height - 1),
            );
        } else if !app.sending_prompt() {
            draw_hints(frame, dock, row(inner, inner.height - 1), surface);
        }
    }
}

fn prompt(dock: &Dock) -> Paragraph<'static> {
    let text = if dock.text.trim().is_empty() {
        &dock.question.prerequisite
    } else {
        &dock.text
    };
    wrapped(crate::app::clean(text))
}

fn wrapped(text: String) -> Paragraph<'static> {
    Paragraph::new(text).wrap(Wrap { trim: true })
}

fn line_count(paragraph: &Paragraph<'_>, width: u16) -> u16 {
    u16::try_from(paragraph.line_count(width.max(1)))
        .unwrap_or(u16::MAX)
        .max(1)
}

fn draw_hints(frame: &mut Frame, dock: &Dock, area: Rect, surface: &SurfaceColors) {
    let (hints, compact) = if dock.answer.is_none() {
        (
            [("↑↓", " Move"), ("Enter", " Pick"), ("Esc", " Dismiss")].as_slice(),
            "↑↓ · Enter · Esc",
        )
    } else if dock.question.choices.is_empty() {
        (
            [("Enter", " Answer"), ("Esc", " Dismiss")].as_slice(),
            "Enter · Esc",
        )
    } else {
        (
            [("Enter", " Answer"), ("Esc", " Back")].as_slice(),
            "Enter · Esc Back",
        )
    };
    let mut spans = Vec::new();
    for (index, &(key, label)) in hints.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(key, Style::new().fg(surface.accent)));
        spans.push(Span::styled(label, Style::new().fg(surface.text_muted)));
    }
    let full = Line::from(spans);
    let line = if full.width() <= usize::from(area.width) {
        full
    } else {
        Line::styled(compact, Style::new().fg(surface.accent))
    };
    frame.render_widget(line, area);
}

fn choices(dock: &Dock) -> impl Iterator<Item = (usize, String)> + '_ {
    dock.question
        .choices
        .iter()
        .map(String::as_str)
        .chain(std::iter::once("Type your own answer"))
        .map(single_line)
        .enumerate()
}

fn draw_choices(frame: &mut Frame, dock: &Dock, area: Rect, surface: &SurfaceColors) {
    let gutter = area.width.min(5);
    let width = area.width - gutter;
    let items: Vec<_> = choices(dock)
        .map(|(_, label)| {
            let paragraph = wrapped(label);
            let rows = line_count(&paragraph, width).min(area.height);
            (paragraph, rows)
        })
        .collect();
    let focused = dock.selected.unwrap_or(0);
    let mut start = focused;
    let mut used = items[focused].1;
    while start > 0 && items[start - 1].1 <= area.height - used {
        start -= 1;
        used += items[start].1;
    }

    let mut top = 0;
    for (index, (label, rows)) in items.into_iter().enumerate().skip(start) {
        let active = dock.selected == Some(index);
        let style = if active {
            Style::new()
                .fg(surface.text)
                .bg(surface.selection_background)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(surface.text)
        };
        let item = Rect {
            height: rows.min(area.height - top),
            ..row(area, top)
        };
        if active {
            frame.render_widget(Block::default().style(style), item);
        }
        let marker = if active { '›' } else { ' ' };
        frame.render_widget(
            Line::styled(format!("{marker} {}.", index + 1), style.fg(surface.accent)),
            Rect {
                width: gutter,
                ..row(item, 0)
            },
        );
        frame.render_widget(
            label.style(style),
            Rect {
                x: item.x + gutter,
                width,
                ..item
            },
        );
        top += item.height;
        if top == area.height {
            break;
        }
    }
}

fn draw_answer(
    frame: &mut Frame,
    answer: &crate::composer::Composer,
    area: Rect,
    surface: &SurfaceColors,
    focused: bool,
) {
    frame.render_widget(
        Block::default().style(Style::new().bg(surface.field_background)),
        area,
    );
    if answer.text.is_empty() {
        frame.render_widget(
            Line::styled("Type your answer…", Style::new().fg(surface.text_muted)),
            row(area, 0),
        );
    }
    let editor = Editor::new(answer, area.width);
    let offset = (editor.row + 1).saturating_sub(usize::from(area.height));
    for (line, text) in (0..area.height).zip(editor.rows.iter().skip(offset)) {
        if !text.is_empty() {
            frame.render_widget(Line::raw(text.as_str()), row(area, line));
        }
    }
    if focused {
        let column = editor.column.min(area.width.saturating_sub(1));
        let line = u16::try_from(editor.row - offset).unwrap_or(0);
        frame.set_cursor_position((area.x + column, area.y + line));
    }
}

fn row(area: Rect, offset: u16) -> Rect {
    Rect {
        y: area.y + offset,
        height: 1,
        ..area
    }
}
