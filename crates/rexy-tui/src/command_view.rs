use crate::{app::clean, commands::CommandPanel};
use ratatui_core::{
    layout::Rect,
    style::{Color, Modifier, Style},
    terminal::Frame,
    text::Line,
};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use rexy_protocol::{CommandState, CommandSummary};

pub(crate) fn draw(frame: &mut Frame, panel: &CommandPanel, area: Rect) -> Option<u16> {
    if let Some(command) = panel.selected().filter(|_| panel.reviewing()) {
        let detail = if let Some([left, _, right]) = crate::view::review_areas(area) {
            let rows = crate::view::section(frame, left, "Commands");
            list(frame, panel, rows);
            right
        } else {
            area
        };
        let inner = crate::view::section(frame, detail, "Review command");
        Some(review(frame, panel, command, inner))
    } else {
        let inner = crate::view::section(frame, area, "Commands");
        list(frame, panel, inner);
        None
    }
}

fn list(frame: &mut Frame, panel: &CommandPanel, area: Rect) {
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
            let color = status_color(entry.state);
            let style = Style::new().fg(color);
            let style = if focused {
                style.add_modifier(Modifier::REVERSED)
            } else {
                style
            };
            Line::styled(
                format!(
                    "{marker} #{}  {}  {executable}",
                    entry.id,
                    entry.state.label()
                ),
                style,
            )
        })
        .collect();
    frame.render_widget(Paragraph::new(rows), area);
}

fn review(frame: &mut Frame, panel: &CommandPanel, command: &CommandSummary, area: Rect) -> u16 {
    let mut lines = vec![
        Line::styled(
            format!("#{}  {}", command.id, command.state.label()),
            Style::new()
                .fg(status_color(command.state))
                .add_modifier(Modifier::BOLD),
        ),
        Line::raw(format!("Directory  {}", clean(&command.directory))),
        Line::raw(clean(&command.policy)),
        Line::raw(""),
        Line::styled(
            "Arguments (JSON)",
            Style::new().add_modifier(Modifier::BOLD),
        ),
    ];
    if let Some(edit) = command.edit_id {
        lines.insert(2, Line::raw(format!("Staged edit #{edit} (F3)")));
    }
    for (index, argument) in command.argv.iter().enumerate() {
        let displayed = serde_json::to_string(argument).unwrap_or_default();
        lines.push(Line::raw(format!("{index}  {displayed}")));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "Snapshot SHA-256",
        Style::new().fg(Color::Gray),
    ));
    lines.push(Line::styled(
        clean(&command.snapshot),
        Style::new().fg(Color::Gray),
    ));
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

fn status_color(state: CommandState) -> Color {
    match state {
        CommandState::Pending | CommandState::Stale => Color::Yellow,
        CommandState::Running | CommandState::Approved => Color::LightCyan,
        CommandState::Succeeded => Color::LightGreen,
        CommandState::Failed | CommandState::Interrupted => Color::LightRed,
        CommandState::Rejected | CommandState::Cancelled => Color::Gray,
    }
}
