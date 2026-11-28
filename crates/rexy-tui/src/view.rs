use crate::{
    actions::{self, Palette},
    app::{clean, App, ConnectionMode, LineKind, Phase, Picker},
    composer::Composer,
    models::Picker as ModelPicker,
    ui::{Panel, Placement},
};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
    Frame,
};
use rexy_protocol::CommandState;
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const ACCENT: Color = Color::LightCyan;
const MUTED: Color = Color::Gray;
const MENU_BG: Color = Color::Rgb(32, 37, 46);
const SELECTION_BG: Color = Color::Rgb(60, 73, 88);

pub(crate) fn draw(frame: &mut Frame, app: &App) {
    let outer = frame.area();
    if outer.width < 12 || outer.height < 6 {
        frame.render_widget(Paragraph::new("Enlarge terminal"), outer);
        return;
    }
    let margin = u16::from(outer.width >= 40);
    let area = Rect::new(
        outer.x + margin,
        outer.y,
        outer.width - 2 * margin,
        outer.height,
    );
    let editor = Editor::new(&app.composer, area.width.saturating_sub(3));
    let editor_rows = editor.height(area.height);
    let status_rows = if app.error.is_some()
        || app.ui.error.is_some()
        || matches!(app.phase, Phase::Stopped(_))
    {
        2
    } else {
        1
    };
    let header_rows = u16::from(area.width >= 38) + 1;
    let [header, body, composer, status] = Layout::vertical([
        Constraint::Length(header_rows),
        Constraint::Min(1),
        Constraint::Length(editor_rows + 1),
        Constraint::Length(status_rows),
    ])
    .areas(area);
    header_view(frame, app, header);
    if app.edits.visible {
        let panel = Rect {
            height: body.height + composer.height,
            ..body
        };
        app.edits.draw(frame, &app.commands.items, panel);
    } else if app.commands.visible {
        let panel = Rect {
            height: body.height + composer.height,
            ..body
        };
        crate::command_view::draw(frame, &app.commands, panel);
    } else if app.show_workspace {
        if let Some(info) = &app.info {
            let panel = Rect {
                height: body.height + composer.height,
                ..body
            };
            workspace_view(frame, info, app.current_model.as_deref(), panel);
        }
    } else if let Some(picker) = &app.references {
        reference_view(frame, picker, body);
    } else if let Some(picker) = &app.picker {
        picker_view(frame, picker, app.session.as_deref(), body);
    } else {
        match &app.ui.panel {
            Some(panel) => panel_view(frame, app, panel, body),
            None => transcript_view(frame, app, body),
        }
    }
    if !app.show_workspace && !app.commands.visible && !app.edits.visible {
        let composer_focused = app.picker.is_none()
            && app.palette.is_none()
            && app.models.is_none()
            && app.references.is_none()
            && app.phase != Phase::Disconnected;
        editor.draw(frame, composer, editor_rows, composer_focused);
        if let Some(palette) = &app.palette {
            palette_view(frame, app, palette, body);
        } else if let Some(picker) = &app.models {
            model_view(frame, picker, body);
        } else if composer_focused {
            slash_view(frame, app, body);
        }
    }
    footer(frame, app, status);
}

fn palette_view(frame: &mut Frame, app: &App, palette: &Palette, body: Rect) {
    let entries = app.ui.entries();
    let matches: Vec<_> = palette.matches(&entries).collect();
    let area = menu_area(body, matches.len().clamp(5, 7) + 4, 66, false);
    let lines = menu_entries(
        matches
            .iter()
            .map(|entry| (format!("/{}", entry.name), entry.description.as_str())),
        palette.position,
        usize::from(area.height.saturating_sub(4)),
        usize::from(area.width.saturating_sub(2)),
    );
    search_menu(
        frame,
        area,
        "Commands",
        &palette.query,
        "Search commands",
        lines,
    );
}

fn slash_view(frame: &mut Frame, app: &App, body: Rect) {
    let (Some(position), Some(prefix)) = (app.slash, actions::slash_prefix(&app.composer.text))
    else {
        return;
    };
    let entries = app.ui.entries();
    let matches = actions::slash_matches(prefix, &entries);
    let area = menu_area(body, matches.len().clamp(1, 5), 68, true);
    let mut lines = menu_entries(
        matches
            .iter()
            .map(|entry| (format!("/{}", entry.name), entry.description.as_str())),
        position,
        usize::from(area.height),
        usize::from(area.width.saturating_sub(2)),
    );
    if matches.is_empty() {
        lines.push(Line::styled(" No matching commands", muted()));
    }
    paint_menu(frame, area, lines);
}

fn model_view(frame: &mut Frame, picker: &ModelPicker, body: Rect) {
    let matches = picker.matches();
    let area = menu_area(body, matches.len().clamp(3, 6) + 5, 66, false);
    let width = usize::from(area.width.saturating_sub(2));
    let mut detail = vec![Line::styled(
        picker.choices.as_ref().map_or_else(
            || "Loading models…".to_owned(),
            |choices| format!("Current  {}", choices.current),
        ),
        muted(),
    )];
    let notice = if picker.saving {
        Some(("Changing model…", muted()))
    } else if let Some(error) = &picker.failure {
        Some((error.as_str(), Style::new().fg(Color::LightRed)))
    } else {
        picker
            .choices
            .as_ref()
            .and_then(|choices| choices.notice.as_deref().map(|notice| (notice, muted())))
    };
    let height = usize::from(area.height.saturating_sub(4 + u16::from(notice.is_some())));
    detail.extend(menu_entries(
        matches.iter().map(|entry| {
            let label = if entry.label == entry.id {
                ""
            } else {
                entry.label.as_str()
            };
            (entry.id.clone(), label)
        }),
        picker.position,
        height,
        width,
    ));
    if let Some((notice, style)) = notice {
        detail.push(Line::styled(clean(notice), style));
    } else if matches.is_empty() && picker.selection().is_some() {
        detail.push(Line::styled("Enter to use this model ID", muted()));
    }
    let placeholder = if picker
        .choices
        .as_ref()
        .is_some_and(|choices| choices.selectable)
    {
        "Search models or enter a model ID"
    } else {
        ""
    };
    search_menu(frame, area, "Models", &picker.query, placeholder, detail);
}

fn menu_area(body: Rect, rows: usize, columns: u16, inline: bool) -> Rect {
    let height = u16::try_from(rows).unwrap_or(u16::MAX).min(body.height);
    let width = if !inline && body.width <= columns + 10 {
        body.width
    } else {
        columns.min(body.width)
    };
    let (x, y) = if inline {
        (body.x, body.bottom().saturating_sub(height))
    } else {
        (
            body.x + (body.width - width) / 2,
            body.y + (body.height - height) / 2,
        )
    };
    Rect::new(x, y, width, height)
}

fn menu_entries<'a>(
    entries: impl Iterator<Item = (String, &'a str)>,
    position: usize,
    height: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let offset = (position + 1).saturating_sub(height);
    entries
        .enumerate()
        .skip(offset)
        .take(height)
        .map(|(index, (name, description))| {
            let name = trim_menu_text(&clean(&name), width);
            let left = Span::styled(name.clone(), Style::new().fg(Color::White));
            let available = width.saturating_sub(name.width() + 2);
            let mut row = Line::from(vec![
                left,
                Span::raw("  "),
                Span::styled(trim_menu_text(&clean(description), available), muted()),
            ]);
            if index == position {
                row = row.style(Style::new().bg(SELECTION_BG));
            }
            row
        })
        .collect()
}

fn trim_menu_text(text: &str, width: usize) -> String {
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

fn search_menu(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    query: &str,
    placeholder: &str,
    mut entries: Vec<Line<'static>>,
) {
    let room = usize::from(area.width.saturating_sub(4));
    let visible: String = query
        .graphemes(true)
        .rev()
        .scan(0, |width, grapheme| {
            *width += grapheme.width();
            (*width < room).then_some(grapheme)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let display = if query.is_empty() {
        Span::styled(crop(placeholder, room), muted())
    } else {
        Span::raw(visible.clone())
    };
    let mut lines = vec![
        Line::styled(title.to_owned(), accent()),
        Line::from(vec![Span::styled("› ", accent()), display]),
        Line::raw(""),
    ];
    if entries.is_empty() && title == "Commands" {
        entries.push(Line::styled("No matching commands", muted()));
    }
    lines.extend(entries);
    paint_menu(frame, area, lines);
    if area.height >= 2 && area.width >= 5 {
        let width = u16::try_from(visible.width()).unwrap_or_default();
        frame.set_cursor_position(Position::new(area.x + 3 + width, area.y + 1));
    }
}

fn paint_menu(frame: &mut Frame, area: Rect, lines: Vec<Line<'_>>) {
    frame.render_widget(Clear, area);
    frame.render_widget(Block::new().style(Style::new().bg(MENU_BG)), area);
    let body = Rect::new(
        area.x + 1,
        area.y,
        area.width.saturating_sub(2),
        area.height,
    );
    frame.render_widget(Paragraph::new(lines).style(Style::new().bg(MENU_BG)), body);
}

fn reference_view(frame: &mut Frame, picker: &crate::references::Picker, area: Rect) {
    let block = Block::bordered()
        .title(" Workspace references ")
        .border_style(muted());
    let body = block.inner(area);
    frame.render_widget(block, area);
    let height = usize::from(body.height);
    let offset = (picker.position + 1).saturating_sub(height);
    let lines: Vec<_> = picker
        .entries
        .iter()
        .enumerate()
        .skip(offset)
        .take(height)
        .map(|(index, entry)| {
            let suffix = if entry.directory { "/" } else { "" };
            let style = if index == picker.position {
                accent()
            } else {
                muted()
            };
            Line::styled(format!("{}{suffix}", clean(&entry.path)), style)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), body);
}

fn panel_view(frame: &mut Frame, app: &App, panel: &Panel, area: Rect) {
    let panel_area = match panel.placement {
        Placement::Replace => area,
        Placement::Top | Placement::Bottom if area.height >= 8 => {
            let height = u16::try_from(panel.lines.len() + 2)
                .unwrap_or_default()
                .clamp(3, area.height / 2);
            let bottom = matches!(panel.placement, Placement::Bottom);
            let rect = Rect {
                height: area.height - height,
                y: area.y + if bottom { 0 } else { height },
                ..area
            };
            transcript_view(frame, app, rect);
            Rect {
                height,
                y: if bottom { rect.bottom() } else { area.y },
                ..area
            }
        }
        Placement::Left | Placement::Right if area.width >= 36 => {
            let width = area.width / 3;
            let right = matches!(panel.placement, Placement::Right);
            let rect = Rect {
                width: area.width - width,
                x: area.x + if right { 0 } else { width },
                ..area
            };
            transcript_view(frame, app, rect);
            Rect {
                width,
                x: if right { rect.right() } else { area.x },
                ..area
            }
        }
        _ => {
            transcript_view(frame, app, area);
            return;
        }
    };
    let title = single_line(&panel.title);
    let lines: Vec<_> = panel
        .lines
        .iter()
        .map(|line| Line::raw(single_line(line)))
        .collect();
    let block = Block::bordered().title(title).border_style(muted());
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        panel_area,
    );
}

fn single_line(text: &str) -> String {
    clean(text).replace('\n', " ")
}

fn header_view(frame: &mut Frame, app: &App, area: Rect) {
    let session = app.session.as_deref().unwrap_or("Opening workspace");
    let phase = app.phase.label();
    let offline = if app.mode == ConnectionMode::Offline {
        "  Offline"
    } else {
        ""
    };
    let title = Line::from(vec![
        Span::styled("REXY", accent()),
        Span::styled(
            format!("  {session}{offline}"),
            Style::new().add_modifier(Modifier::BOLD),
        ),
    ]);
    let phase_width = u16::try_from(phase.width())
        .unwrap_or_default()
        .min(area.width / 2);
    let title_area = Rect::new(
        area.x,
        area.y,
        area.width.saturating_sub(phase_width + 2),
        1,
    );
    let phase_area = Rect::new(
        area.right().saturating_sub(phase_width),
        area.y,
        phase_width,
        1,
    );
    frame.render_widget(Paragraph::new(title), title_area);
    frame.render_widget(
        Paragraph::new(phase).style(phase_style(&app.phase)),
        phase_area,
    );
    if area.height == 2 {
        if let Some(info) = &app.info {
            let detail = crop(
                &clean(&workspace_label(&info.workspace)),
                usize::from(area.width / 2),
            );
            let model = crop(
                &clean(app.current_model.as_deref().unwrap_or(&info.model)),
                usize::from(area.width).saturating_sub(detail.width() + 5),
            );
            let context = Line::styled(format!("{detail}  /  {model}"), muted());
            frame.render_widget(
                Paragraph::new(context),
                Rect::new(area.x, area.y + 1, area.width, 1),
            );
        }
    }
}

fn transcript_view(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::new().borders(Borders::TOP).border_style(muted());
    let body = block.inner(area);
    frame.render_widget(block, area);
    if body.is_empty() {
        return;
    }
    if app.transcript.is_empty() && app.draft.is_none() {
        let (title, detail) = match app.phase {
            Phase::Connecting => ("Opening workspace", ""),
            Phase::Disconnected => ("Server connection closed", "Press Ctrl+Q to exit."),
            _ if app.mode == ConnectionMode::Offline => {
                ("Offline session", "Type hello to try a local reply.")
            }
            _ => (
                "What would you like to work on?",
                "Type a message and press Enter.",
            ),
        };
        let text = vec![
            Line::styled(title, Style::new().add_modifier(Modifier::BOLD)),
            Line::styled(detail, muted()),
        ];
        let inset = u16::from(body.width >= 36);
        let space = u16::from(body.height >= 5);
        let body = Rect::new(
            body.x + inset,
            body.y + space,
            body.width - inset,
            body.height - space,
        );
        frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), body);
        return;
    }
    let views: Vec<_> = app
        .transcript
        .iter()
        .map(|entry| (entry.kind, entry.text.as_str()))
        .chain(
            app.draft
                .as_deref()
                .map(|draft| (LineKind::Assistant, draft)),
        )
        .map(|(kind, text)| {
            let text = clean(text);
            let mut lines = match kind {
                LineKind::Tool => text
                    .split('\n')
                    .map(|line| Line::styled(line.to_owned(), muted()))
                    .collect(),
                LineKind::User | LineKind::Assistant => {
                    let heading = match kind {
                        LineKind::User => Line::styled("You", accent()),
                        _ => Line::styled("Rexy", Style::new().add_modifier(Modifier::BOLD)),
                    };
                    let mut lines = vec![heading];
                    lines.extend(text.split('\n').map(|line| Line::raw(line.to_owned())));
                    lines
                }
            };
            lines.push(Line::raw(""));
            let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
            let height = paragraph.line_count(body.width);
            (paragraph, height)
        })
        .collect();
    let total = views
        .iter()
        .map(|(_, height)| height)
        .sum::<usize>()
        .saturating_sub(1);
    let oldest = total.saturating_sub(usize::from(body.height));
    let mut skip = oldest.saturating_sub(app.scroll);
    let mut drawing = body;
    for (paragraph, height) in views {
        if skip >= height {
            skip -= height;
            continue;
        }
        let offset = u16::try_from(skip).unwrap_or(u16::MAX);
        let shown = u16::try_from(height - skip)
            .unwrap_or(u16::MAX)
            .min(drawing.height);
        frame.render_widget(
            paragraph.scroll((offset, 0)),
            Rect {
                height: shown,
                ..drawing
            },
        );
        drawing.y += shown;
        drawing.height -= shown;
        skip = 0;
        if drawing.height == 0 {
            break;
        }
    }
}

fn workspace_view(
    frame: &mut Frame,
    info: &rexy_protocol::ServerInfo,
    model: Option<&str>,
    area: Rect,
) {
    let block = Block::new()
        .title(" Workspace ")
        .borders(Borders::ALL)
        .border_style(Style::new().fg(ACCENT));
    let body = block.inner(area);
    frame.render_widget(block, area);

    let backend = clean(&info.sandbox.backend);
    let sandbox_status = if info.sandbox.unavailable.is_some() {
        "unavailable"
    } else {
        "ready"
    };
    let mut lines = vec![
        Line::styled(
            clean(&workspace_label(&info.workspace)),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Line::raw(format!("Model  {}", clean(model.unwrap_or(&info.model)))),
    ];
    if model.is_some_and(|model| model != info.model) {
        lines.push(Line::styled(
            format!("Provider default  {}", clean(&info.model)),
            muted(),
        ));
    }
    lines.extend([
        Line::raw(""),
        Line::raw(format!("Sandbox  {backend} {sandbox_status}")),
    ]);
    if let Some(reason) = &info.sandbox.unavailable {
        lines.push(Line::styled(clean(reason), muted()));
    }
    if info.sandbox.unavailable != info.commands_unavailable {
        if let Some(reason) = &info.commands_unavailable {
            lines.push(Line::raw(""));
            lines.push(Line::raw(format!("Commands  {}", clean(reason))));
        }
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), body);
}

fn workspace_label(path: &str) -> Cow<'_, str> {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return Cow::Owned(format!(r"\\{share}"));
    }
    if let Some(drive_path) = path.strip_prefix(r"\\?\") {
        if matches!(drive_path.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic())
        {
            return Cow::Borrowed(drive_path);
        }
    }
    Cow::Borrowed(path)
}

fn picker_view(frame: &mut Frame, picker: &Picker, current: Option<&str>, area: Rect) {
    let block = Block::new()
        .title(" Sessions ")
        .borders(Borders::ALL)
        .border_style(Style::new().fg(ACCENT));
    let body = block.inner(area);
    frame.render_widget(block, area);
    let offset = (picker.position + 1).saturating_sub(usize::from(body.height));
    let items = std::iter::once(("New session", &[][..])).chain(
        picker
            .sessions
            .iter()
            .map(|item| (item.session.as_str(), item.tags.as_slice())),
    );
    let lines: Vec<_> = items
        .enumerate()
        .skip(offset)
        .take(body.height.into())
        .map(|(index, (name, tags))| {
            let selected = index == picker.position;
            let indicator = if selected { "› " } else { "  " };
            let current = if index > 0 && current == Some(name) {
                "  (open)"
            } else {
                ""
            };
            let style = if selected {
                accent().add_modifier(Modifier::REVERSED)
            } else {
                Style::new()
            };
            let mut label = format!("{indicator}{name}{current}");
            for tag in tags {
                label.push_str(" #");
                label.push_str(tag);
            }
            Line::styled(label, style)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), body);
}

fn footer(frame: &mut Frame, app: &App, area: Rect) {
    let mut row = area.y;
    let failure = app
        .error
        .as_deref()
        .or(match &app.phase {
            Phase::Stopped(reason) => Some(reason.as_str()),
            _ => None,
        })
        .or(app.ui.error.as_deref());
    if let Some(error) = failure {
        let first = error.lines().next().unwrap_or_default();
        frame.render_widget(
            Paragraph::new(clean(first)).style(Style::new().fg(Color::LightRed)),
            Rect::new(area.x, row, area.width, 1),
        );
        row += 1;
    }
    let short = area.width < 67;
    let shortcuts = if app.edits.visible {
        app.edits.shortcuts()
    } else if app.commands.visible {
        command_shortcuts(app, area.width)
    } else if app.show_workspace {
        "Esc Back   Ctrl+Q Quit"
    } else if app.models.is_some() || app.palette.is_some() || app.references.is_some() {
        "↑↓ Move  Enter Select  Esc Back"
    } else if app.slash.is_some() {
        "↑↓ Move  Enter Run  Tab Fill  Esc Close"
    } else if app.picker.is_some() {
        "↑↓ Move   Enter Open   Esc Back"
    } else if app.phase == Phase::Disconnected {
        match app.mode {
            ConnectionMode::Attached if area.width >= 29 => "Ctrl+R Reconnect  Ctrl+Q Quit",
            ConnectionMode::Attached => "Ctrl+R Reconnect",
            ConnectionMode::Offline | ConnectionMode::Stdio => "Ctrl+Q Quit",
        }
    } else if app.commands.pending() != 0 && app.edits.pending() {
        "F2 Review command  F3 Review edit"
    } else if app.commands.pending() != 0 {
        "F2 Review command   Ctrl+Q Quit"
    } else if app.edits.pending() {
        "F3 Review edit   Ctrl+Q Quit"
    } else if matches!(app.phase, Phase::Paused | Phase::Stopped(_)) {
        if short {
            "Ctrl+R Resume  Ctrl+S Sessions  Ctrl+Q Quit"
        } else {
            "Enter Queue message   Ctrl+R Resume   Ctrl+S Sessions   Ctrl+Q Quit"
        }
    } else if matches!(app.phase, Phase::Queued | Phase::Running | Phase::Pausing) {
        match area.width {
            0..=24 => "Ctrl+C Pause",
            25..=41 => "Ctrl+C Pause  Ctrl+Q Quit",
            42..=66 => "Ctrl+C Pause  Ctrl+S Sessions  Ctrl+Q Quit",
            _ => "Enter Send   Ctrl+C Pause   Ctrl+S Sessions   Ctrl+Q Quit",
        }
    } else if area.width < 42 {
        "/ Commands  Ctrl+P Menu"
    } else if short {
        "/ Commands  Ctrl+P Menu  Ctrl+Q Quit"
    } else {
        "Enter Send   / Commands   Ctrl+P Menu   Ctrl+S Sessions   Ctrl+Q Quit"
    };
    if row < area.bottom() {
        frame.render_widget(
            Paragraph::new(shortcuts).style(muted()),
            Rect::new(area.x, row, area.width, 1),
        );
    }
}

fn command_shortcuts(app: &App, width: u16) -> &'static str {
    if !app.commands.reviewing {
        return "↑↓ Move   Enter Review   Esc Back";
    }
    let state = app.commands.selected().map(|command| command.state);
    match state {
        Some(CommandState::Pending) if width >= 52 => "A Approve   R Reject   ↑↓ Scroll   Esc Back",
        Some(CommandState::Pending) => "A Approve  R Reject  ↑↓  Esc Back",
        Some(CommandState::Approved | CommandState::Running) => "X Cancel   ↑↓ Scroll   Esc Back",
        _ => "↑↓ Scroll   Esc Back",
    }
}

struct Editor {
    rows: Vec<String>,
    row: usize,
    column: u16,
}

impl Editor {
    fn new(composer: &Composer, width: u16) -> Self {
        let max = usize::from(width.max(1));
        let mut rows = vec![String::new()];
        let mut column = 0;
        let mut cursor = None;
        for (position, grapheme) in composer.text.grapheme_indices(true) {
            let size = grapheme.width();
            if grapheme != "\n" && column != 0 && column + size > max {
                rows.push(String::new());
                column = 0;
            }
            if position == composer.cursor {
                cursor = Some((rows.len() - 1, column));
            }
            if grapheme == "\n" {
                rows.push(String::new());
                column = 0;
            } else if let Some(row) = rows.last_mut() {
                row.push_str(grapheme);
                column += size;
            }
        }
        if cursor.is_none() && column >= max {
            rows.push(String::new());
            column = 0;
        }
        let (row, column) = cursor.unwrap_or((rows.len() - 1, column));
        Self {
            rows,
            row,
            column: u16::try_from(column.min(max)).unwrap_or(width),
        }
    }

    fn height(&self, terminal_height: u16) -> u16 {
        let limit = (terminal_height / 4).clamp(1, 5);
        u16::try_from(self.rows.len())
            .unwrap_or(u16::MAX)
            .min(limit)
    }

    fn draw(&self, frame: &mut Frame, area: Rect, height: u16, focused: bool) {
        let block = Block::new()
            .title(" Message ")
            .borders(Borders::TOP)
            .border_style(if focused { accent() } else { muted() });
        let body = block.inner(area);
        frame.render_widget(block, area);
        if body.is_empty() {
            return;
        }
        let offset = (self.row + 1).saturating_sub(usize::from(height));
        let lines: Vec<_> = self
            .rows
            .iter()
            .skip(offset)
            .take(height.into())
            .map(|row| Line::from(vec![Span::styled("›  ", accent()), Span::raw(row.as_str())]))
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        if focused {
            frame.set_cursor_position((
                (body.x + 3 + self.column).min(body.right() - 1),
                (body.y + u16::try_from(self.row - offset).unwrap_or_default())
                    .min(body.bottom() - 1),
            ));
        }
    }
}

fn accent() -> Style {
    Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
}

fn muted() -> Style {
    Style::new().fg(MUTED)
}

fn phase_style(phase: &Phase) -> Style {
    match phase {
        Phase::Disconnected | Phase::Stopped(_) => Style::new().fg(Color::LightRed),
        Phase::Paused | Phase::Pausing => Style::new().fg(Color::Yellow),
        Phase::Running | Phase::Queued => accent(),
        _ => muted(),
    }
}

fn crop(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut display = String::from("…");
    let mut available = width.saturating_sub(1);
    let mut start = text.len();
    for (position, grapheme) in text.grapheme_indices(true).rev() {
        let Some(remaining) = available.checked_sub(grapheme.width()) else {
            break;
        };
        available = remaining;
        start = position;
    }
    display.push_str(&text[start..]);
    display
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Line as TranscriptLine;
    use ratatui::{backend::TestBackend, Terminal};

    fn screen(app: &App, width: u16, height: u16) -> io::Result<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height))?;
        terminal.draw(|frame| draw(frame, app))?;
        let buffer = terminal.backend().buffer();
        Ok(buffer
            .content
            .chunks(usize::from(width))
            .map(|line| {
                line.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    use std::io;

    #[test]
    fn renders_latest_reply_and_controls_on_small_terminal() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.session = Some("main".into());
        app.phase = Phase::Ready;
        for _ in 0..20 {
            app.transcript.push(TranscriptLine {
                kind: LineKind::User,
                text: "Earlier request".into(),
            });
        }
        app.transcript.push(TranscriptLine {
            kind: LineKind::Assistant,
            text: "This is the latest reply.".into(),
        });
        let display = screen(&app, 44, 13)?;
        assert!(display.contains("This is the latest reply."), "{display}");
        assert!(display.contains("Message"));
        assert!(display.contains("Ctrl+Q Quit"));
        Ok(())
    }

    #[test]
    fn command_menus_keep_the_composer_and_transcript_in_view() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.transcript.push(TranscriptLine {
            kind: LineKind::Assistant,
            text: "Reply still visible".into(),
        });
        app.composer.insert("/mod");
        app.slash = Some(0);
        let slash = screen(&app, 48, 22)?;
        assert!(
            slash.contains("/models") && slash.contains("Reply still visible"),
            "{slash}"
        );

        app.slash = None;
        app.palette = Some(Palette {
            query: "memory".into(),
            position: 0,
        });
        let palette = screen(&app, 48, 22)?;
        assert!(
            palette.contains("/memory  Search workspace memory"),
            "{palette}"
        );
        assert!(
            palette.contains("Reply still visible") && palette.contains("›  /mod"),
            "{palette}"
        );
        assert!(!palette.contains("/models"), "{palette}");
        Ok(())
    }

    #[test]
    fn renders_the_draft_and_pause_control_on_a_narrow_terminal() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Running;
        app.draft = Some("Draft arrives now.".into());
        let display = screen(&app, 24, 8)?;
        assert!(display.contains("Draft arrives now."), "{display}");
        assert!(display.contains("Working"), "{display}");
        assert!(display.contains("Ctrl+C Pause"), "{display}");
        Ok(())
    }

    #[test]
    fn picker_shows_selected_session_and_quit_restores_composer() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.session = Some("main".into());
        app.picker = Some(Picker {
            sessions: vec![rexy_protocol::SessionSummary {
                session: "main".into(),
                tags: vec!["review".into()],
            }],
            position: 1,
        });
        let display = screen(&app, 64, 16)?;
        assert!(display.contains("New session"));
        assert!(display.contains("main  (open)"));
        assert!(display.contains("Esc Back"));
        Ok(())
    }

    #[test]
    fn edit_review_shows_the_diff_and_waits_to_allow_apply() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.edits.update(vec![rexy_protocol::EditSummary {
            id: 5,
            path: "sample.txt".into(),
            digest: "a".repeat(64),
            state: rexy_protocol::EditState::Pending,
            detail: None,
        }]);
        app.edits.open();
        app.edits.key(crossterm::event::KeyCode::Enter);
        assert!(!screen(&app, 44, 15)?.contains("A Apply"));
        app.edits.save_diff(
            5,
            Some("--- a/sample.txt\n+++ b/sample.txt\n@@ -1 +1 @@\n-old\n+new\n".into()),
        );
        let display = screen(&app, 44, 15)?;
        assert!(
            display.contains("-old") && display.contains("+new") && display.contains("A Apply"),
            "{display}"
        );
        Ok(())
    }

    #[test]
    fn command_review_shows_separate_arguments_and_decision_controls() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.commands.open();
        app.commands.update(vec![rexy_protocol::CommandSummary {
            id: 17,
            argv: vec!["printf".into(), "two words".into()],
            directory: ".".into(),
            policy: "Bubblewrap · network off".into(),
            edit_id: None,
            snapshot: "a".repeat(64),
            state: CommandState::Pending,
        }]);
        app.commands.key(crossterm::event::KeyCode::Enter);
        let display = screen(&app, 44, 15)?;
        assert!(display.contains("#17  Needs approval"), "{display}");
        assert!(display.contains("1  \"two words\""));
        assert!(display.contains("A Approve") && display.contains("R Reject"));
        Ok(())
    }

    #[test]
    fn workspace_view_wraps_sandbox_reason_on_a_narrow_terminal() -> io::Result<()> {
        let reason = "Bubblewrap cannot create an isolated user namespace.".to_owned();
        let mut app = App::new(None, crate::ui::Ui::default());
        app.show_workspace = true;
        app.info = Some(rexy_protocol::ServerInfo {
            version: rexy_protocol::VERSION,
            workspace: "/local/project".into(),
            model: "Offline".into(),
            commands_unavailable: Some(reason.clone()),
            sandbox: rexy_protocol::SandboxInfo {
                backend: "Bubblewrap".into(),
                unavailable: Some(reason),
            },
        });
        let display = screen(&app, 44, 13)?;
        assert!(
            display.contains("Sandbox  Bubblewrap unavailable"),
            "{display}"
        );
        assert!(display.contains("user namespace."));
        assert!(display.contains("Esc Back"));
        Ok(())
    }

    #[test]
    fn windows_workspace_labels_hide_the_internal_path_prefix() {
        assert_eq!(workspace_label(r"\\?\C:\source"), r"C:\source");
        assert_eq!(workspace_label(r"\\?\UNC\server\share"), r"\\server\share");
        assert_eq!(workspace_label("/source"), "/source");
    }

    #[test]
    fn layout_preserves_a_wide_grapheme_and_cursor() {
        let composer = Composer {
            text: "a界b".into(),
            cursor: "a界".len(),
        };
        let editor = Editor::new(&composer, 3);
        assert_eq!(editor.rows, ["a界", "b"]);
        assert_eq!((editor.row, editor.column), (1, 0));
    }
}
