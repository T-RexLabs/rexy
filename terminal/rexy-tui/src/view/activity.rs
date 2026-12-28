//! The activity screen and the rows that describe tool activity.

use super::layout::{inset_row, single_line};
use super::menu::{list_hint, menu_entries, trim_menu_text, Menu};
use super::status::WorkStatus;
use super::style::{accent, activity_style, muted, phase_style};
use crate::{
    activity::Detail,
    app::App,
    theme::{ActivityColors, PanelStyle},
};
use ratatui_core::{
    layout::Rect,
    style::Modifier,
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::paragraph::Paragraph;
use unicode_width::UnicodeWidthStr;

/// Put counts before the live status. On narrow screens use the spare row above it.
fn progress(frame: &mut Frame, app: &App, work: &mut Rect, padding: u16) -> Option<Rect> {
    let goal = app.work_goal.as_ref()?;
    let surface = &app.ui.theme.surface;
    let counts = if goal.proposed {
        format!("F8 Tasks · {} proposed", goal.total)
    } else if goal.total == 0 {
        "F8 Tasks · On hold".to_owned()
    } else {
        // The goal can span many requests. Keep cumulative completions in the list.
        format!("F8 Tasks · {} open", goal.total.saturating_sub(goal.done))
    };
    let stacked = padding > 0 && work.width < 60;
    let reserve = if padding > 0 && !stacked { 38 } else { 0 };
    let limit = usize::from(work.width.saturating_sub(reserve));
    let mut line = Line::from(Span::styled(
        trim_menu_text(&counts, limit),
        accent(surface),
    ));
    for (count, label) in [
        (goal.blocked, "blocked"),
        (goal.decisions, "need input"),
        (goal.deferred, "deferred"),
        (goal.needs_review, "to review"),
    ] {
        if count > 0 {
            let item = format!(" · {count} {label}");
            if line.width() + item.width() <= limit {
                line.push_span(Span::styled(item, muted(surface)));
            }
        }
    }
    let width = u16::try_from(line.width()).ok()?;
    let y = if stacked { work.y } else { work.y + padding };
    let area = Rect::new(work.x, y, width, 1);
    frame.render_widget(line, area);
    if !stacked {
        let offset = (width + 3).min(work.width);
        work.x += offset;
        work.width -= offset;
    }
    Some(area)
}

fn running_agents(
    frame: &mut Frame,
    app: &App,
    status: &WorkStatus<'_>,
    area: Rect,
) -> Option<Rect> {
    let label = status.agents.as_deref()?;
    if area.is_empty() || (area.height < 3 && !status.label.is_empty()) {
        return None;
    }
    let y = if status.label.is_empty() {
        area.y + area.height / 2
    } else {
        area.bottom() - 1
    };
    let text = trim_menu_text(label, usize::from(area.width));
    let row = Rect::new(area.x, y, u16::try_from(text.width()).ok()?, 1);
    frame.render_widget(Line::styled(text, muted(&app.ui.theme.surface)), row);
    Some(row)
}

/// Record the clickable counts and spinner delay, and return the visible shortcut.
pub(super) fn render_activity(
    frame: &mut Frame,
    app: &App,
    status: &WorkStatus<'_>,
    area: Rect,
    viewport: &mut super::Viewport,
) -> &'static str {
    let mut area = inset_row(area);
    let padding = area.height / 2;
    if viewport.goal.is_some() && !area.is_empty() {
        viewport.progress = progress(frame, app, &mut area, padding);
    }
    viewport.agents = running_agents(frame, app, status, area);
    if status.label.is_empty() || area.is_empty() {
        return "";
    }
    let surface = &app.ui.theme.surface;
    let style = phase_style(&app.phase, &app.ui.theme.activity);
    let width = usize::from(area.width);
    // Keep the action verb visible when a long question fills the status row.
    let action = if (app.question.is_some() && width >= status.action.width() + 24)
        || status.label.width() + status.action.width() + 3 <= width
    {
        status.action
    } else {
        status.shortcut
    };
    let show_action = !action.is_empty()
        && width >= action.width() + 8
        && !(status.shortcut.starts_with("Ctrl+") && width < 22);
    let action_width = if show_action { action.width() + 3 } else { 0 };
    let timer = status
        .elapsed_ms
        .filter(|_| status.timer == PanelStyle::Instrument)
        .map(|ms| format!("{:02}:{:02}", ms / 60_000, ms / 1000 % 60))
        .filter(|clock| width >= action_width + clock.len() + 16);
    let left_width = width - action_width - timer.as_ref().map_or(0, |clock| clock.len() + 3);
    let marker = status
        .spinner
        .as_ref()
        .map(|spinner| format!("{} ", spinner.frame))
        .unwrap_or_default();
    let details = status.details();
    let details = if marker.width() + details.width() + 10 <= left_width {
        details
    } else {
        String::new()
    };
    let label = trim_menu_text(
        &status.label,
        left_width.saturating_sub(marker.width() + details.width()),
    );
    let mut row = Line::from(vec![
        Span::styled(marker, style),
        Span::styled(label, style),
        Span::styled(details, muted(surface)),
    ]);
    if let Some(clock) = timer {
        row.spans.push(Span::raw(
            " ".repeat(left_width.saturating_sub(row.width()) + 3),
        ));
        row.spans.push(Span::styled(clock, style));
    }
    if show_action {
        row.spans
            .push(Span::raw(" ".repeat(width - row.width() - action.width())));
        row.spans.push(Span::styled(action, muted(surface)));
    }
    frame.render_widget(
        Paragraph::new(row),
        Rect {
            y: area.y + padding,
            height: 1,
            ..area
        },
    );
    if app.pending_label().is_some() && !app.replaying && !app.sending_prompt() {
        let mut height = 1;
        if let Some(question) = app
            .question
            .as_ref()
            .filter(|q| !q.choices.is_empty() && app.access.is_none() && area.height > padding + 1)
        {
            let options = question.choices.join("   ·   ");
            let preview = trim_menu_text(&options, width);
            frame.render_widget(
                Line::styled(preview, muted(surface)),
                Rect::new(area.x, area.y + padding + 1, area.width, 1),
            );
            height += 1;
        }
        viewport.pending = Some(Rect {
            y: area.y + padding,
            height,
            ..area
        });
    }
    viewport.redraw_after = status.spinner.as_ref().map(|spinner| spinner.redraw_after);
    if show_action {
        status.shortcut
    } else {
        ""
    }
}

pub(super) fn activity_view(frame: &mut Frame, app: &App, position: usize, menu: Menu) {
    let surface = &app.ui.theme.surface;
    let turns = app.activity.turns(i64::MAX);
    let expanded = turns
        .get(position)
        .filter(|turn| app.activity.is_expanded(turn.id));
    let details = expanded.map_or_else(Vec::new, crate::activity::Turn::details);
    let rows = turns.len().max(1);
    let width = menu.width();
    let available = menu.rows().saturating_sub(2);
    let rows = rows.min(
        available
            .saturating_sub(details.len().min(available / 3))
            .max(1),
    );
    let mut lines = vec![
        Line::styled("Activity", accent(surface)),
        Line::styled(
            format!("Transcript tools  {}", app.activity.tools.label()),
            muted(surface),
        ),
    ];
    if turns.is_empty() {
        lines.push(Line::styled("No activity yet", muted(surface)));
    } else {
        lines.extend(menu_entries(
            turns.iter().map(|turn| (turn.title(), String::new())),
            position,
            rows,
            width,
            surface,
        ));
        let detail_rows = available.saturating_sub(rows);
        let remaining = details.len().saturating_sub(app.activity.detail_offset);
        let show_range =
            detail_rows > 1 && (remaining > detail_rows || app.activity.detail_offset > 0);
        let shown = (detail_rows - usize::from(show_range)).min(remaining);
        lines.extend(
            details
                .iter()
                .skip(app.activity.detail_offset)
                .take(shown)
                .enumerate()
                .map(|(index, detail)| {
                    let selected = index == 0;
                    let marker = if selected { "▸" } else { " " };
                    let text = trim_menu_text(&single_line(&detail.text), width.saturating_sub(4));
                    let style = activity_style(detail.tone, &app.ui.theme.activity);
                    let style = if selected {
                        style.add_modifier(Modifier::BOLD)
                    } else {
                        style
                    };
                    Line::styled(format!("  {marker} {text}"), style)
                }),
        );
        if show_range {
            let hint = format!(
                "Details {}–{} of {}   PgUp/PgDn",
                app.activity.detail_offset + 1,
                app.activity.detail_offset + shown,
                details.len(),
            );
            lines.push(Line::styled(hint, muted(surface)));
        }
    }
    let action = if turns.is_empty() {
        ""
    } else if details
        .get(app.activity.detail_offset)
        .is_some_and(|detail| detail.output.is_some())
    {
        "Enter Collapse  O Output"
    } else if expanded.is_some() {
        "Enter Collapse"
    } else {
        "Enter Expand"
    };
    let hint = list_hint(turns.len(), position, rows, action);
    menu.paint(frame, lines, &hint, surface);
}

pub(super) fn activity_rows(details: Vec<Detail>, colors: &ActivityColors) -> Vec<Line<'static>> {
    details
        .into_iter()
        .enumerate()
        .map(|(index, detail)| {
            let prefix = if index == 0 { "└─  " } else { "    " };
            let mut spans = vec![
                Span::raw(prefix),
                Span::styled(
                    single_line(&detail.text),
                    activity_style(detail.tone, colors),
                ),
            ];
            for (text, tone) in detail.suffix {
                spans.push(Span::styled(" · ", activity_style(detail.tone, colors)));
                spans.push(Span::styled(text, activity_style(tone, colors)));
            }
            Line::from(spans)
        })
        .collect()
}
