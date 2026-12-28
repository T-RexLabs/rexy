//! The composer editor and its single line of feedback and shortcuts.

use super::layout::{inset_row, paint_surface, single_line};
use super::menu::trim_menu_text;
use super::style::{activity_style, muted};
use crate::{
    activity::Tone,
    app::{clean, App, ConnectionMode, Phase},
    composer::{Composer, WrapLayout},
    theme::{ComposerFrame, PanelStyle, SurfaceColors},
    ui::ModelAlignment,
};
use ratatui_core::{
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style},
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::{block::Block, borders::BorderType, paragraph::Paragraph};
use rexy_protocol::CommandState;
use std::borrow::Cow;
use unicode_width::UnicodeWidthStr;

/// Notices must not move the composer. Full-screen reviews keep their controls.
pub(super) fn row_counts(app: &App, auxiliary: bool, editor_rows: u16, height: u16) -> (u16, u16) {
    if auxiliary {
        (0, 1 + u16::from(feedback(app).is_some()))
    } else {
        (editor_rows + 1 + 2 * u16::from(height >= 18), 1)
    }
}

fn stopped_feedback<'a>(app: &'a App, reason: &str) -> Cow<'a, str> {
    let description = match reason {
        "provider_unauthorized" | "chatgpt_account_needs_attention" => {
            "Sign-in needs attention. Check Workspace details (F1)."
        }
        "provider_rate_limit" => "Provider usage limit reached. Retry when available.",
        "provider_deadline" => "The model request timed out. Press Ctrl+R to retry it.",
        "provider_output_shape" => {
            "The provider returned an invalid response. Press Ctrl+R to retry."
        }
        "provider_model_unavailable" => {
            "The provider does not offer this model. Press Ctrl+L to choose another."
        }
        "provider_endpoint_not_found" => {
            "The provider URL was not found. Check OPENAI_BASE_URL or ANTHROPIC_BASE_URL."
        }
        "provider_connection_unavailable"
            if app.current_provider.as_deref().is_some_and(|name| name != "Unavailable connection") =>
        {
            "Ctrl+R Resume with the saved connection"
        }
        "provider_connection_unavailable" => {
            "Connection unavailable. Press Ctrl+L to select a connection, then Ctrl+R."
        }
        "model_routing_unavailable" if app.suspension_detail.is_some() => {
            "Ctrl+L Select model · Ctrl+R Retry"
        }
        "model_routing_unavailable" => {
            "Automatic routing unavailable. Press Ctrl+L for a manual model, then Ctrl+R."
        }
        "provider_unavailable" => "The provider had a server error. Press Ctrl+R to retry.",
        "provider_http_status" if app.suspension_detail.is_some() => "· Ctrl+R Retry",
        "provider_http_status" => "The provider rejected the request. Press Ctrl+R to retry.",
        "provider_response_failed" | "provider_transport" => {
            "Provider request failed. Press Ctrl+R to retry."
        }
        "repeated_work" => "No new tool results. Ctrl+R Retry",
        "work_review_required" => "Work remains open. Ctrl+R Retry · /roadmap Details",
        "tool_call_limit" => "Run reached its tool-call limit. Press Ctrl+R to continue.",
        "model_call_limit" => "Run reached its model-call limit. Press Ctrl+R to continue.",
        "token_limit" => "Run reached its token limit. Press Ctrl+R to continue.",
        "provider_token_overrun" => {
            "Provider exceeded the token allowance. Ctrl+R starts a fresh model call."
        }
        "model_context_limit" => {
            "Remaining context is too large. Use a shorter prompt or a model with a larger context window."
        }
        "provider_context_overflow" => "The provider rejected the reduced context. Switch models or start a new session.",
        "model_request_budget" => "Request exceeds the run budget. Check worker.tokens.",
        "time_limit" => "An operation reached its time limit. Press Ctrl+R to continue.",
        "provider_selection_changed" => {
            "The saved request uses a different model configuration. Select a model with Ctrl+L, then retry."
        }
        _ => "Request stopped. Press Ctrl+R to retry.",
    };
    match &app.suspension_detail {
        Some(detail) if reason == "provider_deadline" => {
            Cow::Owned(format!("Ctrl+R Resume · {detail}"))
        }
        Some(detail) => Cow::Owned(format!("{detail} {description}")),
        None => Cow::Borrowed(description),
    }
}

fn feedback(app: &App) -> Option<(Cow<'_, str>, Style)> {
    let surface = &app.ui.theme.surface;
    let error = app.error.as_deref().or(app.ui.error.as_deref());
    if let Some(error) = error {
        return Some((
            error.into(),
            activity_style(Tone::Error, &app.ui.theme.activity),
        ));
    }
    if let (Phase::Queued, Some(detail)) = (&app.phase, &app.suspension_detail) {
        return Some((
            detail.as_str().into(),
            activity_style(Tone::Warning, &app.ui.theme.activity),
        ));
    }
    if let Phase::Stopped(reason) = &app.phase {
        let text = stopped_feedback(app, reason);
        return Some((text, activity_style(Tone::Error, &app.ui.theme.activity)));
    }
    let edit_notice = if app.activity.notices {
        app.activity.edit_notice.as_deref()
    } else {
        None
    };
    let sandbox_status = app
        .info
        .as_ref()
        .filter(|_| !app.show_workspace)
        .and_then(|info| {
            if info.sandbox.startup == rexy_protocol::SandboxStartup::Starting {
                Some("Starting sandbox · F1 Workspace")
            } else if info.commands_unavailable.is_some() && app.phase == Phase::Ready {
                Some("Checks unavailable · F1 Workspace")
            } else if let Some(guest) = &info.sandbox.development {
                if guest.starting {
                    Some("Starting Rust sandbox · F1 Workspace")
                } else {
                    guest
                        .unavailable
                        .as_ref()
                        .map(|_| "Rust sandbox unavailable · F1 Workspace")
                }
            } else {
                None
            }
        });
    app.status
        .as_deref()
        .or(sandbox_status)
        .or(edit_notice)
        .map(|status| (status.into(), muted(surface)))
}

pub(super) fn footer(frame: &mut Frame, app: &App, area: Rect, visible_shortcut: &str) {
    let shortcuts = footer_shortcuts(app, area.width, visible_shortcut);
    let hint = app.latest_hint();
    let width = usize::from(area.width);
    let [hints, message] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    if let Some((text, style)) = feedback(app) {
        if message.is_empty() {
            draw_feedback(frame, app, hints, hint.unwrap_or(&shortcuts), &text, style);
            return;
        }
        frame.render_widget(Line::styled(feedback_text(&text, width), style), message);
    }
    let status = app
        .ui
        .status
        .as_ref()
        .filter(|status| hint.is_none() && shortcuts.width() + status.width() + 3 <= width);
    let hints_text = if let Some(latest) = hint {
        if shortcuts.width() + latest.width() + 3 <= width {
            let spaces = " ".repeat(width - shortcuts.width() - latest.width());
            format!("{shortcuts}{spaces}{latest}").into()
        } else if latest.width() <= width {
            Cow::Borrowed(latest)
        } else {
            Cow::Borrowed("Ctrl+End Latest")
        }
    } else {
        shortcuts
    };
    draw_hints(frame, app, hints, &hints_text);
    if let Some(status) = status {
        frame.render_widget(
            Paragraph::new(status.render(&app.ui.theme)).alignment(Alignment::Right),
            hints,
        );
    }
}

fn draw_feedback(frame: &mut Frame, app: &App, area: Rect, keys: &str, text: &str, style: Style) {
    let width = usize::from(area.width);
    let mut message = feedback_text(text, width);
    let retry = matches!(app.phase, Phase::Stopped(_) | Phase::Disconnected);
    let keys = if retry && message.contains("Ctrl+R") && keys.starts_with("Ctrl+R") {
        ""
    } else if keys.width() + message.width() + 3 <= width {
        keys
    } else if retry && !message.contains("Ctrl+R") && width >= 22 {
        message = feedback_text(text, width - "Ctrl+R   ".width());
        "Ctrl+R"
    } else {
        ""
    };
    let line = Line::styled(message, style);
    if keys.is_empty() {
        frame.render_widget(line, area);
    } else {
        draw_hints(frame, app, area, keys);
        frame.render_widget(line.right_aligned(), area);
    }
}

fn feedback_text(text: &str, width: usize) -> String {
    let line = clean(text.lines().next().unwrap_or_default());
    if line.width() > width {
        if let Some(status) = line.strip_suffix(" · F1 Workspace") {
            return format!("{} · F1", trim_menu_text(status, width.saturating_sub(5)));
        }
        return trim_menu_text(&line, width);
    }
    line
}

fn draw_hints(frame: &mut Frame, app: &App, area: Rect, text: &str) {
    let surface = &app.ui.theme.surface;
    let line = if app.ui.theme.components.footer == PanelStyle::Instrument {
        instrument_hints(text, surface, usize::from(area.width))
    } else {
        Line::raw(text)
    };
    frame.render_widget(Paragraph::new(line).style(muted(surface)), area);
}

fn footer_shortcuts(app: &App, width: u16, visible_shortcut: &str) -> Cow<'static, str> {
    let review_command = visible_shortcut != "F2" && app.commands.pending() != 0;
    let review_edit = visible_shortcut != "F3" && app.edits.pending();
    let shortcuts = if app.phase == Phase::Disconnected {
        if app.mode == ConnectionMode::Attached {
            "Ctrl+R Reconnect  Ctrl+Q Quit"
        } else {
            "Ctrl+R Restart server  Ctrl+Q Quit"
        }
    } else if app.inline.is_some() {
        ""
    } else if app.edits.visible {
        app.edits.shortcuts()
    } else if app.commands.visible {
        command_shortcuts(app, width)
    } else if app.show_workspace {
        "↑↓ Scroll  Esc Back"
    } else if let Some(result) = &app.result {
        return result_shortcuts(app, result, width);
    } else if app.slash.is_some() {
        "↑↓ Move  Tab Fill"
    } else if app.phase == Phase::Connecting {
        "Ctrl+Q Quit"
    } else if app.jump.is_some() {
        if width >= 59 {
            "Alt+↑/↓ Turns  PgUp/PgDn Scroll  Esc Latest"
        } else {
            "PgUp/PgDn Scroll  Esc Latest"
        }
    } else if app.access_review.is_some() {
        ""
    } else if review_command && review_edit {
        "F2 Review command  F3 Review edit"
    } else if review_command {
        "F2 Review command"
    } else if review_edit {
        "F3 Review edit"
    } else if width < 22 && app.phase.can_pause() {
        "Ctrl+C Pause"
    } else if width < 22 && app.phase == Phase::Paused {
        "Ctrl+R Resume"
    } else if matches!(app.phase, Phase::Running | Phase::Pausing | Phase::Paused) {
        "Ctrl+P Actions"
    } else if matches!(app.phase, Phase::Stopped(_)) {
        "Ctrl+R Resume  Ctrl+P Actions"
    } else if width < 58 {
        "Ctrl+P Menu  Ctrl+S Sessions  Ctrl+L Model"
    } else {
        "Ctrl+P Actions  Ctrl+S Sessions  Ctrl+L Model"
    };
    Cow::Borrowed(shortcuts)
}

fn instrument_hints<'a>(mut text: &'a str, surface: &SurfaceColors, width: usize) -> Line<'a> {
    let key_style = Style::new().fg(surface.text).add_modifier(Modifier::BOLD);
    let mut line = Line::default();
    while !text.is_empty() {
        let group = text.trim_start();
        let gap = &text[..text.len() - group.len()];
        let hint = group.split("  ").next().unwrap_or_default();
        if line.width() + gap.width() + hint.width() > width {
            if line.spans.is_empty() {
                line.push_span(trim_menu_text(hint, width));
            }
            break;
        }
        let (key, action) = hint.split_at(hint.find(' ').unwrap_or(hint.len()));
        line.push_span(gap);
        line.push_span(Span::styled(key, key_style));
        line.push_span(action);
        text = &group[hint.len()..];
    }
    line
}

pub(super) fn command_shortcuts(app: &App, width: u16) -> &'static str {
    if app.commands.items.is_empty() {
        return "Esc Back";
    }
    if !app.commands.reviewing() {
        return "↑↓ Move   Enter Review   Esc Back";
    }
    let state = app.commands.selected().map(|command| command.state);
    let saves_rule = app.commands.selected().is_some_and(|command| {
        command
            .permission
            .as_ref()
            .is_some_and(|permission| !permission.suggested_rules.is_empty())
    });
    let session = app
        .commands
        .selected()
        .and_then(|command| command.permission.as_ref())
        .is_some_and(|p| p.session_allowed || p.config_session_allowed);
    match state {
        Some(CommandState::Pending)
            if app
                .workspace_mode
                .is_some_and(|mode| mode != rexy_protocol::WorkspaceMode::Work) =>
        {
            "R Reject   Esc Back · Approve in Work mode"
        }
        Some(CommandState::Pending) if app.commands.confirming_prefix() => {
            "Enter Approve prefix for session  Esc Back"
        }
        Some(CommandState::Pending) if app.commands.confirming_tool() => {
            "Enter Trust in workspace  Esc Back"
        }
        Some(CommandState::Pending) if app.commands.tool().is_some() => {
            match (app.commands.prefix().is_some(), width >= 70) {
                (true, true) => {
                    "A Once  S Exact  P Prefix  T Trust tool  R Reject  X Withdraw  Esc Back"
                }
                (false, true) => "A Once  S Exact  T Trust tool  R Reject  X Withdraw  Esc Back",
                (true, false) => "A Once S Exact P Prefix T Trust R No X Withdraw",
                (false, false) => "A Once S Exact T Trust R No X Withdraw",
            }
        }
        Some(CommandState::Pending) if app.commands.prefix().is_some() && width >= 62 => {
            "A Once  S Exact  P Prefix  R Reject  X Withdraw  Esc Back"
        }
        Some(CommandState::Pending) if app.commands.prefix().is_some() => {
            "A Once  S Exact  P Prefix  R No  X Withdraw"
        }
        Some(CommandState::Pending) if session && saves_rule && width >= 66 => {
            "A Approve  S Session  W Always allow  R Reject  X Withdraw  Esc Back"
        }
        Some(CommandState::Pending) if session && saves_rule => {
            "A Once  S Session  W Always  R No  X Withdraw"
        }
        Some(CommandState::Pending) if session => {
            "A Approve  S Session  R Reject  X Withdraw  Esc Back"
        }
        Some(CommandState::Pending) if saves_rule && width >= 72 => {
            "A Approve   W Always allow   R Reject   ↑↓ Scroll   Esc Back"
        }
        Some(CommandState::Pending) if saves_rule => "A Approve  W Always  R Reject  Esc Back",
        Some(CommandState::Pending) if width >= 52 => {
            "A Approve   R Reject   X Withdraw   Esc Back"
        }
        Some(CommandState::Pending) => "A Approve  R Reject  ↑↓  Esc Back",
        Some(CommandState::Approved | CommandState::Running) => "X Cancel   ↑↓ Scroll   Esc Back",
        _ => "↑↓ Scroll   Esc Back",
    }
}

pub(super) struct Editor {
    pub(super) rows: Vec<String>,
    pub(super) row: usize,
    pub(super) column: u16,
}

impl Editor {
    pub(super) fn new(composer: &Composer, width: u16) -> Self {
        let layout = WrapLayout::new(composer, width);
        Self {
            rows: layout
                .rows
                .into_iter()
                .map(|row| composer.text[row].to_owned())
                .collect(),
            row: layout.row,
            column: u16::try_from(layout.column).unwrap_or(width).min(width),
        }
    }

    pub(super) fn height(&self, terminal_height: u16) -> u16 {
        let limit = (terminal_height / 4).clamp(1, 5);
        u16::try_from(self.rows.len())
            .unwrap_or(u16::MAX)
            .min(limit)
    }

    pub(super) fn draw(
        &self,
        frame: &mut Frame,
        app: &App,
        area: Rect,
        height: u16,
        focused: bool,
    ) {
        let surface = &app.ui.theme.surface;
        if area.is_empty() {
            return;
        }
        let padding = u16::from(area.height > height + 1);
        let edge = if focused {
            surface.accent
        } else {
            surface.menu_border
        };
        let shape = app.ui.theme.components.composer.frame;
        let instrument = shape != ComposerFrame::Rail && padding != 0 && area.width >= 24;
        if instrument {
            let block = Block::bordered()
                .border_type(if shape == ComposerFrame::Heavy {
                    BorderType::Thick
                } else {
                    BorderType::Plain
                })
                .style(Style::new().bg(surface.composer_background))
                .border_style(Style::new().fg(edge));
            frame.render_widget(block, area);
        } else {
            let rail = if focused {
                surface.accent
            } else {
                surface.text_muted
            };
            paint_surface(frame, area, surface.composer_background, rail, false);
        }
        let inner = inset_row(area);
        let [input, context] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(Rect {
                y: inner.y + padding,
                height: inner.height.saturating_sub(padding * 2),
                ..inner
            });
        let offset = (self.row + 1).saturating_sub(usize::from(input.height));
        let lines: Vec<_> = if focused && app.composer.text.is_empty() {
            let placeholder = if app.question.is_some() {
                "Type a reply or press Enter to review"
            } else if app.transcript.is_empty() {
                "Write a prompt"
            } else {
                "Write a follow-up"
            };
            vec![Line::styled(
                format!(" {placeholder}"),
                Style::new().fg(surface.text_muted),
            )]
        } else {
            self.rows
                .iter()
                .skip(offset)
                .take(input.height.into())
                .map(|row| Line::raw(row.as_str()))
                .collect()
        };
        frame.render_widget(
            Paragraph::new(lines).style(Style::new().fg(surface.text)),
            input,
        );
        if !context.is_empty() {
            let border = instrument.then_some(area);
            composer_context(frame, app, context, focused, border);
        }
        if focused && !input.is_empty() {
            frame.set_cursor_position((
                (input.x + self.column).min(input.right() - 1),
                (input.y + u16::try_from(self.row.saturating_sub(offset)).unwrap_or_default())
                    .min(input.bottom() - 1),
            ));
        }
    }
}

fn composer_context(frame: &mut Frame, app: &App, area: Rect, focused: bool, border: Option<Rect>) {
    let surface = &app.ui.theme.surface;
    let width = usize::from(area.width);
    let model = app.current_model.as_deref().or_else(|| {
        app.info.as_ref().map(|info| {
            info.model
                .split_once(" (ChatGPT: ")
                .map_or(info.model.as_str(), |(model, _)| model)
        })
    });
    let waiting = app.conversation.as_ref().map_or(0, |view| view.waiting);
    let action = if focused && waiting > 0 && width >= 58 {
        "Ctrl+G Queue"
    } else if focused
        && !app.replaying
        && app.slash.is_none()
        && (!app.empty_composer() || app.pending_label().is_none())
        && width >= 42
        && (app.phase.can_pause() || app.phase == Phase::Pausing)
    {
        "Enter Steer"
    } else {
        ""
    };
    let mode = app
        .workspace_mode
        .map_or("", rexy_protocol::WorkspaceMode::label);
    let label = match (app.workspace_mode, app.permission_profile) {
        (Some(rexy_protocol::WorkspaceMode::Work), Some(profile)) if width >= 48 => {
            format!("{mode} · {}", profile.label())
        }
        _ => mode.to_owned(),
    };
    let mode = label.as_str();
    let mode = if app.ui.theme.components.composer.frame == ComposerFrame::Rail {
        Cow::Borrowed(mode)
    } else {
        Cow::Owned(mode.to_uppercase())
    };
    let reserved = action.width()
        + 2 * usize::from(!action.is_empty())
        + mode.width()
        + 2 * usize::from(!mode.is_empty());
    let provider = app
        .provider_label()
        .and_then(|label| label.split(" · ").next());
    let room = if border.is_some() {
        width.saturating_sub(2)
    } else {
        width.saturating_sub(reserved)
    };
    let identity = model_label(model, provider, room, surface);
    let mut context = Line::styled(mode.as_ref(), Style::new().fg(surface.accent));
    if !action.is_empty() {
        if !mode.is_empty() {
            context.spans.push(Span::raw("  "));
        }
        context
            .spans
            .push(Span::styled(action, Style::new().fg(surface.text_muted)));
    }

    if let Some(border) = border {
        let model_left = app.ui.model_alignment == ModelAlignment::Left;
        border_label(frame, area, border.top(), context, !model_left);
        border_label(frame, area, border.bottom() - 1, identity, model_left);
        return;
    }
    let (mut left, right) = match app.ui.model_alignment {
        ModelAlignment::Left => (identity, context),
        ModelAlignment::Right => (context, identity),
    };
    let padding = width.saturating_sub(left.width() + right.width());
    left.spans.push(Span::raw(" ".repeat(padding)));
    left.spans.extend(right.spans);
    frame.render_widget(Paragraph::new(left), area);
}

fn border_label(frame: &mut Frame, area: Rect, row: u16, mut label: Line<'_>, left: bool) {
    if label.width() == 0 {
        return;
    }
    label.spans.insert(0, Span::raw(" "));
    label.spans.push(Span::raw(" "));
    let alignment = if left {
        Alignment::Left
    } else {
        Alignment::Right
    };
    frame.render_widget(label.alignment(alignment), Rect { y: row, ..area });
}

pub(super) fn model_label(
    model: Option<&str>,
    provider: Option<&str>,
    width: usize,
    surface: &SurfaceColors,
) -> Line<'static> {
    let Some(model) = model.filter(|model| !model.is_empty() && width >= 5) else {
        return Line::default();
    };
    let model = trim_menu_text(&single_line(model), width);
    let provider = provider.map(single_line).filter(|name| {
        !name.is_empty() && name != &model && model.width() + 2 + name.width() <= width
    });
    let mut label = Line::styled(
        model,
        Style::new().fg(surface.text).add_modifier(Modifier::BOLD),
    );
    if let Some(provider) = provider {
        label.spans.push(Span::styled(
            format!("  {provider}"),
            Style::new().fg(surface.text_muted),
        ));
    }
    label
}

fn result_shortcuts(app: &App, result: &crate::app::ResultView, width: u16) -> Cow<'static, str> {
    if let Some(panel) = &result.choices {
        return Cow::Borrowed(panel.hints(usize::from(result.scroll)));
    }
    if result.profile_cursor.is_some() {
        return Cow::Borrowed(
            if app.commands.items.iter().any(|row| !row.state.settled()) {
                "F2 Commands  ↑↓ Move  Enter Apply  Esc Back"
            } else if width < 54 {
                "↑↓ Move  Enter Apply  Esc Back"
            } else {
                "↑↓ Move  Enter Apply  PgUp/PgDn Scroll  Esc Back"
            },
        );
    }
    let mut actions = result.improvement_actions.hints().collect::<Vec<_>>();
    if result.proposal.as_ref().is_some_and(|p| p.pending) {
        actions.extend(["A Apply", "R Reject"]);
    }
    if let Some(suggestion) = &result.suggestion {
        if suggestion.can_draft {
            actions.insert(0, "Enter Draft");
        }
        actions.extend(["D Dismiss", "R Refresh"]);
    }
    let hints = if !actions.is_empty() {
        actions.extend(["↑↓ Scroll", "Esc Back"]);
        return Cow::Owned(actions.join("  "));
    } else if result.title == crate::app::HISTORY_RESULTS_TITLE && !app.history_findings.is_empty()
    {
        "↑↓ Move  Enter Open  F5 Send to this session  Esc Back"
    } else if let Some(page) = &result.task_edits {
        let Some(data) = page.data.as_ref().filter(|data| !data.edits.is_empty()) else {
            return Cow::Borrowed("Esc Back");
        };
        let mut hints = vec!["↑↓ Move", "Enter Diff"];
        if data
            .edits
            .get(usize::from(result.scroll))
            .is_some_and(|edit| edit.state == rexy_protocol::EditState::Applied)
        {
            hints.push("R Prepare reverse");
        }
        if data.before.is_some() {
            hints.push("N Older");
        }
        hints.push("Esc Back");
        return Cow::Owned(hints.join("  "));
    } else if result.task_source.is_some() {
        if width < 60 {
            "E Edits  S Agents  C Commands  Esc Back"
        } else {
            "E Task edits  S Sub-agents  C Commands  ↑↓ Scroll  Esc Back"
        }
    } else if result.shares.is_empty() {
        "↑↓ Scroll  Esc Back"
    } else {
        "↑↓ Move  Enter Open  Esc Back"
    };
    Cow::Borrowed(hints)
}
