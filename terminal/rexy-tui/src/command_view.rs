use crate::{
    app::clean,
    commands::CommandPanel,
    theme::{ActivityColors, Theme},
};
use ratatui_core::{
    layout::Rect,
    style::{Color, Modifier, Style},
    terminal::Frame,
    text::Line,
};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use rexy_protocol::{CommandState, CommandSummary};

pub(crate) fn draw(
    frame: &mut Frame,
    panel: &CommandPanel,
    area: Rect,
    theme: &Theme,
) -> Option<u16> {
    let surface = &theme.surface;
    if let Some(command) = panel.selected().filter(|_| panel.reviewing()) {
        let detail = if let Some([left, _, right]) = crate::view::review_areas(area) {
            let rows = crate::view::section(frame, left, "Commands", surface);
            list(frame, panel, rows, &theme.activity);
            right
        } else {
            area
        };
        let inner = crate::view::section(frame, detail, "Review command", surface);
        Some(review(frame, panel, command, inner, theme))
    } else {
        let inner = crate::view::section(frame, area, "Commands", surface);
        list(frame, panel, inner, &theme.activity);
        None
    }
}

fn list(frame: &mut Frame, panel: &CommandPanel, area: Rect, activity: &ActivityColors) {
    if panel.items.is_empty() {
        frame.render_widget(Paragraph::new("No command requests in this session."), area);
        return;
    }
    let selected = panel
        .items
        .iter()
        .position(|entry| Some(entry.id) == panel.selected)
        .unwrap_or_default();
    let offset = (selected + 1).saturating_sub(usize::from(area.height));
    let rows: Vec<_> = panel
        .items
        .iter()
        .skip(offset)
        .take(area.height.into())
        .map(|entry| {
            let focused = Some(entry.id) == panel.selected;
            let marker = if focused { "›" } else { " " };
            let executable = entry
                .argv
                .first()
                .map_or_else(String::new, |program| clean(program));
            let label = if entry.state == CommandState::Pending
                && entry
                    .permission
                    .as_ref()
                    .is_some_and(|permission| permission.optional)
            {
                "Optional review"
            } else {
                entry.state.label()
            };
            let color = status_color(entry.state, activity);
            let style = Style::new().fg(color);
            let style = if focused {
                style.add_modifier(Modifier::REVERSED)
            } else {
                style
            };
            Line::styled(
                format!("{marker} #{}  {}  {executable}", entry.id, label),
                style,
            )
        })
        .collect();
    frame.render_widget(Paragraph::new(rows), area);
}

fn show_grants(lines: &mut Vec<Line<'static>>, panel: &CommandPanel) {
    if panel.confirming_tool() {
        if let Some(tool) = panel.tool() {
            lines.splice(0..0, [
                Line::styled(format!("Trust {} in this workspace?", clean(tool)), Style::new().add_modifier(Modifier::BOLD)),
                Line::raw("Run now and allow other arguments and subcommands in any directory in this workspace, including future Trusted sessions."),
                Line::raw("This tool and its children can use your credentials and may change remote data. The executable, read-only configuration directory and network scope below must match."),
                Line::raw(format!("Revoke with /permissions untrust {}", clean(tool))),
                Line::raw(""),
            ]);
        }
    } else {
        show_prefix(lines, panel);
        if let Some(tool) = panel.tool().filter(|_| !panel.confirming_prefix()) {
            lines.insert(
                1,
                Line::raw(format!("T reviews workspace trust for {}", clean(tool))),
            );
        }
    }
}

fn show_prefix(lines: &mut Vec<Line<'static>>, panel: &CommandPanel) {
    if let Some(prefix) = panel.prefix() {
        let pattern = clean(prefix);
        if panel.confirming_prefix() {
            lines.splice(0..0, [
                Line::styled(format!("Allow {pattern} for this session?"), Style::new().add_modifier(Modifier::BOLD)),
                Line::raw("Runs this command now. Future arguments and flags can change, including the target and any remote effects. The displayed directory, executable, configuration and network scope must match."),
                Line::raw(""),
            ]);
        } else {
            lines.insert(
                1,
                Line::raw(format!("P reviews session access for {pattern}")),
            );
        }
    }
}

fn review(
    frame: &mut Frame,
    panel: &CommandPanel,
    command: &CommandSummary,
    area: Rect,
    theme: &Theme,
) -> u16 {
    let policy = if command
        .permission
        .as_ref()
        .is_some_and(|p| p.config_session_allowed)
    {
        command.policy.trim_end_matches(" · once")
    } else {
        &command.policy
    };
    let mut lines = vec![
        Line::styled(
            format!("#{}  {}", command.id, command.state.label()),
            Style::new()
                .fg(status_color(command.state, &theme.activity))
                .add_modifier(Modifier::BOLD),
        ),
        Line::raw(format!("Directory  {}", clean(&command.directory))),
        Line::raw(clean(policy)),
        Line::raw(""),
        Line::styled(
            "Arguments (JSON)",
            Style::new().add_modifier(Modifier::BOLD),
        ),
    ];
    show_grants(&mut lines, panel);
    if let Some(edit) = command.edit_id {
        lines.insert(2, Line::raw(format!("Staged edit #{edit} (F3)")));
    }
    for (index, argument) in command.argv.iter().enumerate() {
        let displayed = serde_json::to_string(argument).unwrap_or_default();
        lines.push(Line::raw(format!("{index}  {displayed}")));
    }
    if let Some(permission) = &command.permission {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Why Rexy asks",
            Style::new().add_modifier(Modifier::BOLD),
        ));
        lines.push(Line::raw(clean(&permission.reason)));
        if permission.config_session_allowed {
            lines.push(Line::raw("A approves once. S also remembers the exact arguments, directory, executable, configuration and network scope for this session."));
        } else if permission.session_allowed {
            lines.push(Line::raw("S approves once and remembers this exact command and directory offline for this session."));
        }
        if !permission.suggested_rules.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                "W saves these allow rules for this workspace",
                Style::new().add_modifier(Modifier::BOLD),
            ));
            lines.extend(
                permission
                    .suggested_rules
                    .iter()
                    .map(|rule| Line::raw(format!("  {}", clean(rule)))),
            );
        }
    }
    // Host commands run in the live workspace, so they have no snapshot to show.
    if !command.policy.starts_with("Host ") {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Snapshot SHA-256",
            Style::new().fg(theme.surface.muted),
        ));
        lines.push(Line::styled(
            clean(&command.snapshot),
            Style::new().fg(theme.surface.muted),
        ));
    }
    if let Some(output) = &panel.output {
        lines.push(Line::raw(""));
        lines.push(Line::raw(clean(&output.detail)));
        if let Some(code) = output.exit_code {
            lines.push(Line::raw(format!("Exit code  {code}")));
        }
        append_output(&mut lines, "Output", &output.stdout);
        append_output(&mut lines, "Errors", &output.stderr);
    }
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let max_scroll = paragraph
        .line_count(area.width)
        .saturating_sub(area.height.into());
    let scroll = panel
        .scroll
        .min(u16::try_from(max_scroll).unwrap_or(u16::MAX));
    frame.render_widget(paragraph.scroll((scroll, 0)), area);
    scroll
}

fn append_output(lines: &mut Vec<Line<'static>>, heading: &'static str, text: &str) {
    if !text.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            heading,
            Style::new().add_modifier(Modifier::BOLD),
        ));
        lines.extend(clean(text).lines().map(|line| Line::raw(line.to_owned())));
    }
}

fn status_color(state: CommandState, activity: &ActivityColors) -> Color {
    match state {
        CommandState::Pending | CommandState::Stale => activity.warning,
        CommandState::Running | CommandState::Approved => activity.working,
        CommandState::Succeeded => activity.success,
        CommandState::Failed | CommandState::Interrupted => activity.error,
        CommandState::Rejected | CommandState::Cancelled => activity.notice,
    }
}
