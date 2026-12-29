//! The full-screen text result view.

use super::layout::{inset_row, section};
use super::menu::menu_entries;
use super::workspace::workspace_label;
use crate::app::choices::Panel;
use crate::app::{clean, App};
use ratatui_core::{
    layout::Rect,
    terminal::Frame,
    text::{Line, Text},
};
use ratatui_widgets::paragraph::{Paragraph, Wrap};

fn wrapped_height(text: &str, width: u16) -> u16 {
    u16::try_from(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .line_count(width),
    )
    .unwrap_or(u16::MAX)
}

/// Fit the decision below the conversation, leaving space for recent messages.
fn decision_height(result: &crate::app::ResultView, area: Rect) -> Option<u16> {
    let panel = result.choices.as_ref()?;
    if !matches!(panel, Panel::Answer { .. } | Panel::SendDraft { .. }) {
        return None;
    }
    let width = inset_row(area).width;
    let rows = if let Some(editor) = panel.editor() {
        wrapped_height(&format!("› {}▏", clean(&editor.text)), width).max(2)
    } else {
        panel
            .rows()
            .iter()
            .map(|(label, _)| wrapped_height(label, width.saturating_sub(2)))
            .fold(0, u16::saturating_add)
    };
    Some(
        wrapped_height(&clean(&result.text), width)
            .saturating_add(rows)
            .saturating_add(3)
            .min(area.height),
    )
}

fn answer_options(frame: &mut Frame, app: &App, panel: &Panel, selected: usize, body: Rect) {
    let mut through_selection = 0;
    let mut lines = Vec::new();
    for (index, (label, _)) in panel.rows().into_iter().enumerate() {
        let line = if index == selected {
            Line::styled(
                format!("› {label}"),
                super::style::accent(&app.ui.theme.surface),
            )
        } else {
            Line::raw(format!("  {label}"))
        };
        if index <= selected {
            through_selection += Paragraph::new(line.clone())
                .wrap(Wrap { trim: false })
                .line_count(body.width);
        }
        lines.push(line);
    }
    let offset = u16::try_from(through_selection)
        .unwrap_or_default()
        .saturating_sub(body.height);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((offset, 0)),
        body,
    );
}

pub(super) fn with_history(
    frame: &mut Frame,
    app: &App,
    result: &crate::app::ResultView,
    area: Rect,
) -> super::Viewport {
    let mut viewport = super::Viewport::default();
    let mut panel = area;
    if let Some(height) = decision_height(result, area) {
        let history = Rect {
            height: area.height.saturating_sub(height),
            ..area
        };
        if !history.is_empty() {
            viewport = super::panels_view(frame, app, history);
        }
        panel = Rect {
            y: history.bottom(),
            height,
            ..area
        };
    }
    let title = match (&result.choices, &app.phase) {
        (Some(Panel::Answer { .. }), crate::app::Phase::WaitingForAgent) => {
            "Question · Waiting for sub-agent results"
        }
        (Some(Panel::Answer { .. }), crate::app::Phase::Running) => "Question · Working",
        (Some(Panel::Answer { .. }), _) => "Question · Waiting for your answer",
        _ => result.title,
    };
    result_view(frame, app, result, panel, title);
    viewport
}

fn result_view(
    frame: &mut Frame,
    app: &App,
    result: &crate::app::ResultView,
    area: Rect,
    title: &str,
) {
    let surface = &app.ui.theme.surface;
    let mut body = section(frame, area, title, surface);
    if let Some(panel) = &result.choices {
        choice_view(frame, app, result, panel, body);
        return;
    }
    if let Some(cursor) = result.profile_cursor {
        let profiles = crate::permissions::PROFILES;
        let height = body
            .height
            .min(u16::try_from(profiles.len()).unwrap_or_default());
        let rows = menu_entries(
            profiles.into_iter().map(|(profile, description)| {
                let active = if app.permission_profile == Some(profile) {
                    " · active"
                } else {
                    ""
                };
                let detail = if body.width < 48 { "" } else { description };
                (format!("{}{active}", profile.label()), detail.to_owned())
            }),
            cursor,
            usize::from(height),
            usize::from(body.width),
            surface,
        );
        frame.render_widget(Paragraph::new(rows), Rect { height, ..body });
        let offset = body.height.min(height + 1);
        body.y += offset;
        body.height -= offset;
        if body.is_empty() {
            return;
        }
    }
    if result.title == crate::app::HISTORY_RESULTS_TITLE && !app.history_findings.is_empty() {
        let lines = menu_entries(
            app.history_findings
                .iter()
                .enumerate()
                .map(|(index, finding)| {
                    (
                        format!("{}. {}", index + 1, finding.excerpt),
                        format!(
                            "{} · {} · {}",
                            finding.workspace_path, finding.source.session, finding.kind
                        ),
                    )
                }),
            usize::from(result.scroll),
            usize::from(body.height),
            usize::from(body.width),
            surface,
        );
        frame.render_widget(Paragraph::new(lines), body);
        return;
    }
    if let Some(page) = result
        .task_edits
        .as_ref()
        .and_then(|page| page.data.as_ref())
        .filter(|page| !page.edits.is_empty())
    {
        let lines = menu_entries(
            page.edits.iter().map(|edit| {
                (
                    format!("#{} {}", edit.id, clean(&edit.path)),
                    edit.state.label().to_owned(),
                )
            }),
            usize::from(result.scroll),
            usize::from(body.height),
            usize::from(body.width),
            surface,
        );
        frame.render_widget(Paragraph::new(lines), body);
        return;
    }
    if !result.shares.is_empty() {
        let lines = menu_entries(
            result.shares.iter().map(|share| {
                (
                    share.session.clone(),
                    workspace_label(&share.workspace).into_owned(),
                )
            }),
            usize::from(result.scroll),
            usize::from(body.height),
            usize::from(body.width),
            surface,
        );
        frame.render_widget(Paragraph::new(lines), body);
        return;
    }
    result_text(frame, app, result, body);
}

fn result_text(frame: &mut Frame, app: &App, result: &crate::app::ResultView, body: Rect) {
    let mut content = Text::from(clean(&result.text));
    if let Some(proposal) = &result.proposal {
        content.push_line("");
        content.extend(
            proposal
                .diff
                .lines(body.width.into(), app.ui.theme.markdown, true),
        );
    }
    let text = Paragraph::new(content).wrap(Wrap { trim: false });
    let limit = text
        .line_count(body.width)
        .saturating_sub(usize::from(body.height));
    frame.render_widget(
        text.scroll((
            result.scroll.min(u16::try_from(limit).unwrap_or(u16::MAX)),
            0,
        )),
        body,
    );
}

fn choice_view(
    frame: &mut Frame,
    app: &App,
    result: &crate::app::ResultView,
    panel: &crate::app::choices::Panel,
    mut body: Rect,
) {
    let surface = &app.ui.theme.surface;
    if body.is_empty() {
        return;
    }
    let prompt = Paragraph::new(clean(&result.text)).wrap(Wrap { trim: false });
    if !result.text.is_empty() {
        let height = u16::try_from(prompt.line_count(body.width))
            .unwrap_or_default()
            .min(body.height.saturating_sub(2));
        frame.render_widget(prompt, Rect { height, ..body });
        let offset = body.height.min(height + 1);
        body.y += offset;
        body.height -= offset;
    }
    if let Some(editor) = panel.editor() {
        let (before, after) = editor.text.split_at(editor.cursor);
        let input = format!("› {}▏{}", clean(before), clean(after));
        let field = Paragraph::new(input).wrap(Wrap { trim: false });
        let lines = Paragraph::new(format!("› {}▏", clean(before)))
            .wrap(Wrap { trim: false })
            .line_count(body.width);
        let scroll = u16::try_from(lines)
            .unwrap_or_default()
            .saturating_sub(body.height);
        frame.render_widget(field.scroll((scroll, 0)), body);
    } else if matches!(panel, Panel::Answer { .. }) {
        answer_options(frame, app, panel, usize::from(result.scroll), body);
    } else {
        let entries = panel.rows();
        let rows = menu_entries(
            entries.into_iter(),
            usize::from(result.scroll),
            usize::from(body.height),
            usize::from(body.width),
            surface,
        );
        frame.render_widget(Paragraph::new(rows), body);
    }
}
