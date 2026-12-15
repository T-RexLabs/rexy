use super::{
    bottom_pane::Editor,
    dialog,
    layout::single_line,
    menu::trim_menu_text,
    style::muted,
    transcript::{message_time, text_rows},
};
use crate::{
    app::{clean, App, Line as Message, LineKind},
    composer::Composer,
    history::{Context, Search},
    queue::Queue,
    theme::{SurfaceColors, Theme},
};
use jiff::Zoned;
use ratatui_core::{
    layout::Rect,
    style::{Modifier, Style},
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::{
    block::Block,
    borders::Borders,
    clear::Clear,
    paragraph::{Paragraph, Wrap},
};
use rexy_protocol::ContextRecord;
use unicode_width::UnicodeWidthStr;

const BACK: (&str, &str) = ("Esc", "Back");
const MOVE: (&str, &str) = ("↑↓", "Move");
const HISTORY_ACTIONS: [(&str, &str); 4] = [("Enter", "Jump"), BACK, ("Ctrl+B", "Fork"), MOVE];

fn sheet_inset(width: u16) -> u16 {
    if width >= 30 {
        2
    } else {
        1
    }
}

pub(crate) fn queue_editor_width(columns: u16) -> u16 {
    let panel = dialog::horizontal(Rect::new(0, 0, columns, 1));
    panel.width.saturating_sub(sheet_inset(panel.width) * 2 + 2)
}

pub(super) fn draw(frame: &mut Frame, app: &App, scene: Rect) -> bool {
    if let Some(search) = &app.search {
        history(frame, app, search, scene);
    } else if let Some(context) = &app.context {
        context_report(frame, app, context, scene);
    } else if let Some(queue) = &app.queue {
        if let Some(composer) = &queue.editor {
            queue_editor(frame, queue, composer, scene, &app.ui.theme);
        } else {
            queue_list(frame, queue, scene, &app.ui.theme);
        }
    } else {
        return false;
    }
    true
}

/// What a sheet shows: its body height, header, and footer hints.
#[derive(Clone, Copy)]
struct Sheet<'a> {
    rows: u16,
    title: &'a str,
    detail: &'a str,
    actions: &'a [(&'a str, &'a str)],
    /// Hints whose footer height is reserved so the sheet keeps its size.
    reserve_actions: &'a [(&'a str, &'a str)],
}

fn sheet(frame: &mut Frame, scene: Rect, content: &Sheet<'_>, surface: &SurfaceColors) -> Rect {
    let Sheet {
        rows,
        title,
        detail,
        actions,
        reserve_actions,
    } = *content;
    let mut area = dialog::horizontal(scene);
    let inset = sheet_inset(area.width);
    let width = area.width.saturating_sub(inset * 2);
    let footer_limit = if scene.height >= 10 { 2 } else { 1 };
    let hints = action_rows(actions, usize::from(width), footer_limit, surface);
    let reserved = action_rows(reserve_actions, usize::from(width), footer_limit, surface).len();
    let footer_rows = u16::try_from(hints.len().max(reserved)).unwrap_or_default();
    let padding = u16::from(scene.height >= 16);
    area.height = dialog::height(scene, rows + 3 + padding * 2 + footer_rows);
    area.y += scene.height.saturating_sub(area.height.max(16)) / 2;
    if area.is_empty() {
        return area;
    }
    if scene.width < 58 || scene.height < 11 {
        frame.render_widget(Clear, scene);
        crate::view::canvas(frame, scene, surface);
    } else {
        frame
            .buffer_mut()
            .set_style(scene, Style::new().add_modifier(Modifier::DIM));
    }
    frame.render_widget(Clear, area);
    frame.render_widget(
        Block::new()
            .borders(Borders::TOP)
            .border_style(Style::new().fg(surface.menu_border))
            .style(Style::new().bg(surface.menu_background).fg(surface.text)),
        area,
    );

    let top = area.y + 1;
    let x = area.x + inset;
    let end = area.bottom();
    let header = Rect::new(x, top, width, u16::from(top < end));
    let body_y = (top + 1 + padding).min(end);
    let footer_y = end.saturating_sub(footer_rows + padding).max(body_y);
    frame.render_widget(
        Paragraph::new(two_columns(
            title,
            detail,
            usize::from(width),
            Style::new().add_modifier(Modifier::BOLD),
            surface,
        )),
        header,
    );
    frame.render_widget(
        Paragraph::new(hints),
        Rect::new(x, footer_y, width, end - footer_y),
    );
    Rect::new(x, body_y, width, footer_y.saturating_sub(body_y + 1))
}

fn action_rows(
    actions: &[(&str, &str)],
    width: usize,
    limit: usize,
    surface: &SurfaceColors,
) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let mut spans = Vec::new();
    let mut used = 0;
    for &(key, label) in actions {
        let size = key.width() + 1 + label.width();
        let gap = usize::from(used > 0) * 2;
        if size > width {
            continue;
        }
        if used + gap + size > width {
            rows.push(Line::from(std::mem::take(&mut spans)));
            if rows.len() == limit {
                break;
            }
            used = 0;
        }
        if used > 0 {
            spans.push(Span::raw("  "));
            used += 2;
        }
        spans.push(Span::styled(
            key.to_owned(),
            Style::new().fg(surface.accent),
        ));
        spans.push(Span::styled(format!(" {label}"), muted(surface)));
        used += size;
    }
    if !spans.is_empty() && rows.len() < limit {
        rows.push(Line::from(spans));
    }
    rows
}

fn two_columns(
    left: &str,
    right: &str,
    width: usize,
    style: Style,
    surface: &SurfaceColors,
) -> Line<'static> {
    let right = trim_menu_text(right, width.saturating_sub(18));
    let gap = usize::from(!right.is_empty()) * 2;
    let room = width.saturating_sub(right.width() + gap);
    let left = trim_menu_text(left, room);
    let gap = width.saturating_sub(left.width() + right.width());
    Line::from(vec![
        Span::styled(left, style),
        Span::raw(" ".repeat(gap)),
        Span::styled(right, muted(surface)),
    ])
}

fn history(frame: &mut Frame, app: &App, search: &Search, scene: Rect) {
    let surface = &app.ui.theme.surface;
    let messages: Vec<_> = search.matches(&app.transcript).collect();
    let selected = messages.get(search.position).copied();
    let count = if search.query.trim().is_empty() {
        count_label(messages.len(), "message", "messages")
    } else {
        count_label(messages.len(), "match", "matches")
    };
    let actions = history_actions(selected);
    let width = dialog::horizontal(scene).width.saturating_sub(6);
    let preview_limit = (scene.height / 6).clamp(4, 12);
    // Size the list and preview from the messages available when search opened.
    let mut total = 0;
    let mut preview_rows = 0;
    for message in search.messages(&app.transcript) {
        total += 1;
        if preview_rows == 0 && needs_history_preview(message, width) {
            preview_rows = preview_limit;
        }
    }
    let input_rows = dialog::input_rows(scene);
    let list_count = total.clamp(1, dialog::list_capacity(scene));
    let rows = u16::try_from(list_count).unwrap_or_default()
        + input_rows
        + 1
        + preview_rows
        + u16::from(preview_rows > 0);
    let content = Sheet {
        rows,
        title: "Conversation history",
        detail: &count,
        actions: &actions,
        reserve_actions: &HISTORY_ACTIONS,
    };
    let body = sheet(frame, scene, &content, surface);
    let height = input_rows
        .min(body.height.saturating_sub(1).max(1))
        .min(body.height);
    dialog::Input::new(&search.query, "Search messages").paint(
        frame,
        Rect { height, ..body },
        surface,
    );
    let used = height + u16::from(body.height >= height + 4);
    let content = Rect {
        y: body.y + used,
        height: body.height - used,
        ..body
    };
    if selected.is_none() {
        let note = if search.query.trim().is_empty() {
            "No saved messages yet"
        } else {
            "No matching messages"
        };
        frame.render_widget(Paragraph::new(note).style(muted(surface)), content);
        return;
    }
    let (list, preview_area) = preview_layout(content, preview_rows);
    let window = list_window(messages.len(), search.position, list.height);
    let today = Zoned::now().date();
    let lines = window
        .map(|index| {
            let message = messages[index];
            let right = if list.width >= 46 {
                message_time(message.metadata, today).unwrap_or_default()
            } else {
                String::new()
            };
            let text = single_line(search.preview(&message.text));
            choice(
                list.width,
                index == search.position,
                message_role(message),
                &right,
                |width| search_excerpt(search, text.trim(), width, surface),
                surface,
            )
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), list);
    if let Some(message) =
        selected.filter(|line| needs_history_preview(line, width) && !preview_area.is_empty())
    {
        draw_preview(
            frame,
            preview_area,
            history_preview(
                search,
                message,
                width,
                preview_area.height,
                app.ui.theme.markdown,
                surface,
            ),
            surface,
        );
    }
}

fn history_actions(selected: Option<&Message>) -> Vec<(&'static str, &'static str)> {
    let mut actions = vec![BACK];
    if let Some(line) = selected {
        actions.insert(0, ("Enter", "Jump"));
        if line.kind == LineKind::Assistant {
            actions.push(("Ctrl+B", "Fork"));
        }
        actions.push(MOVE);
    }
    actions
}

fn needs_history_preview(message: &Message, width: u16) -> bool {
    message.text.contains('\n') || message.text.width() > usize::from(width.saturating_sub(18))
}

fn history_preview(
    search: &Search,
    message: &Message,
    width: u16,
    rows: u16,
    colors: crate::theme::MarkdownColors,
    surface: &SurfaceColors,
) -> Paragraph<'static> {
    let width = usize::from(width);
    let lines = if search.query.trim().is_empty() {
        if let Some(markdown) = message.markdown(colors) {
            markdown.lines(width)
        } else {
            text_rows(&message.text)
        }
    } else {
        let hit = search.preview(&message.text);
        let mut lines = vec![Line::from(search_excerpt(
            search,
            single_line(hit).trim(),
            width,
            surface,
        ))];
        if let Some((_, rest)) = message.text.split_once(hit) {
            lines.extend(
                rest.lines()
                    .skip(1)
                    .take(usize::from(rows.saturating_sub(1)))
                    .map(|line| Line::raw(clean(line))),
            );
        }
        lines
    };
    Paragraph::new(lines).wrap(Wrap { trim: false })
}

fn message_role(message: &Message) -> &'static str {
    if message.kind == LineKind::Assistant {
        "Rexy"
    } else {
        "You"
    }
}

fn search_excerpt(
    search: &Search,
    text: &str,
    width: usize,
    surface: &SurfaceColors,
) -> Vec<Span<'static>> {
    let Some(hit) = search.match_range(text) else {
        return vec![Span::raw(trim_menu_text(text, width))];
    };
    let before = &text[..hit.start];
    let left = if before.width() > width / 3 {
        let tail = dialog::tail(before, (width / 3).saturating_sub(1));
        if width >= 3 {
            format!("…{tail}")
        } else {
            String::new()
        }
    } else {
        before.into()
    };
    let matched = trim_menu_text(&text[hit.clone()], width.saturating_sub(left.width()));
    let right = trim_menu_text(
        &text[hit.end..],
        width.saturating_sub(left.width() + matched.width()),
    );
    vec![
        Span::raw(left),
        Span::styled(
            matched,
            Style::new().fg(surface.accent).add_modifier(Modifier::BOLD),
        ),
        Span::raw(right),
    ]
}

fn queue_list(frame: &mut Frame, queue: &Queue, scene: Rect, theme: &Theme) {
    let surface = &theme.surface;
    let count = queue.rows.len();
    let detail = if count == 32 {
        "32 shown".into()
    } else {
        count_label(count, "waiting", "waiting")
    };
    let mut actions = vec![BACK, ("F5", "Refresh")];
    if count > 0 {
        actions = vec![
            ("Enter", "Edit"),
            BACK,
            ("Del", "Withdraw"),
            ("F5", "Refresh"),
            MOVE,
        ];
    }
    let width = dialog::horizontal(scene).width.saturating_sub(6);
    let preview = queue
        .selected()
        .filter(|item| item.text.contains('\n') || item.text.width() > usize::from(width))
        .map(|item| Paragraph::new(text_rows(&item.text)).wrap(Wrap { trim: false }));
    let preview_rows = preview.as_ref().map_or(0, |preview| {
        preview_height(preview, width, (scene.height / 6).clamp(4, 12))
    });
    let rows = u16::try_from(count.clamp(1, dialog::list_capacity(scene))).unwrap_or_default()
        + 1
        + preview_rows
        + u16::from(preview_rows > 0);
    let content = Sheet {
        rows,
        title: "Queued prompts",
        detail: &detail,
        actions: &actions,
        reserve_actions: &[],
    };
    let body = sheet(frame, scene, &content, surface);
    let (body, feedback) = queue_feedback(frame, body, queue, theme);
    if count == 0 {
        if !feedback {
            frame.render_widget(
                Paragraph::new("No prompts waiting for delivery")
                    .style(muted(surface))
                    .wrap(Wrap { trim: true }),
                body,
            );
        }
        return;
    }
    let (list, preview_area) = preview_layout(body, preview_rows);
    let lines = list_window(count, queue.position, list.height)
        .map(|index| {
            let item = &queue.rows[index];
            choice(
                list.width,
                index == queue.position,
                "",
                "",
                |width| {
                    let label = if item.deferred {
                        format!("After current: {}", first_line(&item.text))
                    } else {
                        first_line(&item.text)
                    };
                    vec![Span::raw(trim_menu_text(&label, width))]
                },
                surface,
            )
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), list);
    if let Some(preview) = preview {
        draw_preview(frame, preview_area, preview, surface);
    }
}

fn queue_editor(frame: &mut Frame, queue: &Queue, composer: &Composer, scene: Rect, theme: &Theme) {
    let surface = &theme.surface;
    let primary = if queue.stale {
        ("F6", "Use as draft")
    } else {
        ("Enter", "Save")
    };
    let actions = [primary, BACK, ("Ctrl+J", "New line")];
    let content = Sheet {
        rows: (scene.height / 4).clamp(6, 16),
        title: "Edit queued prompt",
        detail: "",
        actions: &actions,
        reserve_actions: &[],
    };
    let body = sheet(frame, scene, &content, surface);
    let (field, _) = queue_feedback(frame, body, queue, theme);
    if field.is_empty() || field.width <= 2 {
        return;
    }
    let padding = u16::from(field.height >= 5);
    let text_area = Rect::new(
        field.x + 1,
        field.y + padding,
        field.width - 2,
        field.height - padding * 2,
    );
    let editor = Editor::new(composer, text_area.width);
    let offset = (editor.row + 1).saturating_sub(usize::from(text_area.height));
    let lines = editor
        .rows
        .iter()
        .skip(offset)
        .take(usize::from(text_area.height))
        .map(|row| Line::raw(clean(row)))
        .collect::<Vec<_>>();
    frame.render_widget(
        Block::new().style(Style::new().bg(surface.field_background)),
        field,
    );
    frame.render_widget(Paragraph::new(lines), text_area);
    if !queue.waiting {
        let x = text_area.x + editor.column.min(text_area.width - 1);
        let y = text_area.y + u16::try_from(editor.row - offset).unwrap_or_default();
        frame.set_cursor_position((x, y));
    }
}

fn queue_feedback(frame: &mut Frame, mut body: Rect, queue: &Queue, theme: &Theme) -> (Rect, bool) {
    let surface = &theme.surface;
    let feedback = if let Some(error) = &queue.failure {
        Some((error.as_str(), Style::new().fg(theme.activity.error)))
    } else if queue.waiting {
        Some(("Updating queue…", muted(surface)))
    } else {
        queue
            .status
            .map(|status| (status, Style::new().fg(theme.activity.success)))
    };
    if let Some((text, style)) = feedback.filter(|_| !body.is_empty()) {
        let note = Paragraph::new(clean(text))
            .style(style)
            .wrap(Wrap { trim: true });
        let rows = u16::try_from(note.line_count(body.width)).unwrap_or_default();
        let rows = rows.min(body.height.min(2));
        body.height -= rows;
        frame.render_widget(
            note,
            Rect {
                y: body.bottom(),
                height: rows,
                ..body
            },
        );
        return (body, true);
    }
    (body, false)
}

fn context_report(frame: &mut Frame, app: &App, context: &Context, scene: Rect) {
    let surface = &app.ui.theme.surface;
    let Some(report) = &context.report else {
        let layout = Sheet {
            rows: 2,
            title: "Model context",
            detail: "",
            actions: &[BACK],
            reserve_actions: &[],
        };
        let body = sheet(frame, scene, &layout, surface);
        frame.render_widget(
            Paragraph::new("No model request saved yet")
                .style(muted(surface))
                .wrap(Wrap { trim: true }),
            body,
        );
        return;
    };
    let selected = context
        .selected()
        .and_then(|record| app.context_message(record));
    let mut actions = vec![BACK, MOVE];
    if selected.is_some() {
        actions.insert(0, ("Enter", "Jump"));
    }
    let limit = dialog::list_capacity(scene).max(10);
    let rows = u16::try_from(report.records.len().clamp(2, limit)).unwrap_or_default() + 5;
    let request = format!("Request #{}", report.request);
    let layout = Sheet {
        rows,
        title: "Model context",
        detail: &request,
        actions: &actions,
        reserve_actions: &[],
    };
    let body = sheet(frame, scene, &layout, surface);
    if body.height < 2 || body.width == 0 {
        return;
    }
    let model = two_columns(
        &single_line(&report.model),
        "",
        usize::from(body.width),
        Style::new().add_modifier(Modifier::BOLD),
        surface,
    );
    frame.render_widget(Paragraph::new(model), Rect { height: 1, ..body });
    let stats = context_stats(&context_facts(report), usize::from(body.width));
    let stats_rows = u16::try_from(stats.len())
        .unwrap_or_default()
        .min(body.height.saturating_sub(2).min(3));
    frame.render_widget(
        Paragraph::new(stats).style(muted(surface)),
        Rect {
            y: body.y + 1,
            height: stats_rows,
            ..body
        },
    );
    let gap = u16::from(body.height > stats_rows + 4);
    let used = 1 + stats_rows + gap;
    let mut list = Rect {
        y: body.y + used,
        height: body.height.saturating_sub(used),
        ..body
    };
    if list.height >= 3 {
        let label = count_label(report.records.len(), "included record", "included records");
        frame.render_widget(
            Paragraph::new(label).style(muted(surface)),
            Rect { height: 1, ..list },
        );
        list.y += 1;
        list.height -= 1;
    }
    let count = report.records.len();
    let lines = list_window(count, context.position, list.height)
        .map(|index| {
            context_record(
                app,
                &report.records[count - 1 - index],
                list.width,
                index == context.position,
            )
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), list);
}

fn context_facts(report: &rexy_protocol::ContextReport) -> Vec<String> {
    let mut facts = vec![
        format!("{} max output tokens", report.output_limit),
        count_label(report.memory, "memory entry", "memory entries"),
    ];
    if let Some(tokens) = report.input_tokens {
        facts.insert(0, format!("{tokens} input tokens"));
    }
    if let Some(tokens) = report.cached_input_tokens {
        facts.push(format!("{tokens} cache read"));
    }
    if let Some(tokens) = report.cache_write_tokens {
        facts.push(format!("{tokens} cache written"));
    }
    if let Some(millis) = report.response_duration_ms {
        facts.push(format!("{millis} ms provider"));
    }
    if report.records.iter().any(|record| is_summary(&record.kind)) {
        facts.push("Earlier context compacted".into());
    }
    facts
}

/// Excerpt compaction saves `context_summary`; model-written compaction saves `conversation_summary`.
fn is_summary(kind: &str) -> bool {
    matches!(kind, "context_summary" | "conversation_summary")
}

fn context_stats(values: &[String], width: usize) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let mut row = String::new();
    for value in values {
        if !row.is_empty() && row.width() + 4 + value.width() > width {
            rows.push(Line::raw(std::mem::take(&mut row)));
        }
        if !row.is_empty() {
            row.push_str("  · ");
        }
        row.push_str(&trim_menu_text(value, width));
    }
    if !row.is_empty() {
        rows.push(Line::raw(row));
    }
    rows
}

fn context_record(app: &App, record: &ContextRecord, width: u16, focused: bool) -> Line<'static> {
    let surface = &app.ui.theme.surface;
    let (label, text) = if is_summary(&record.kind) {
        ("", "Earlier context summary".into())
    } else if record.kind == "work_state" {
        ("", "Working notes and prerequisites".into())
    } else if record.kind == "context_overflow_retry" {
        ("", "Retried with reduced context".into())
    } else if record.kind == "model_deadline_retry" {
        ("", "Reduced context after model timeout".into())
    } else if let Some(message) = app.context_message(record) {
        (message_role(message), first_line(&message.text))
    } else {
        ("", record.kind.replace('_', " "))
    };
    let detail = match (width >= 38 && record.sequence > 0, record.truncated) {
        (true, true) => format!("#{} · Clipped", record.sequence),
        (true, false) => format!("#{}", record.sequence),
        (false, true) => "Clipped".into(),
        (false, false) => String::new(),
    };
    choice(
        width,
        focused,
        label,
        &detail,
        |width| vec![Span::raw(trim_menu_text(&text, width))],
        surface,
    )
}

fn count_label(n: usize, singular: &str, plural: &str) -> String {
    let noun = if n == 1 { singular } else { plural };
    format!("{n} {noun}")
}

fn first_line(text: &str) -> String {
    single_line(
        text.lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default()
            .trim(),
    )
}

fn preview_height(preview: &Paragraph<'_>, width: u16, limit: u16) -> u16 {
    u16::try_from(preview.line_count(width))
        .unwrap_or(u16::MAX)
        .min(limit)
}

fn preview_layout(area: Rect, rows: u16) -> (Rect, Rect) {
    if rows == 0 || area.height < 4 {
        return (area, Rect::default());
    }
    let height = rows.min(area.height / 2);
    let list = Rect {
        height: area.height - height - 1,
        ..area
    };
    let preview = Rect {
        y: list.bottom() + 1,
        height,
        ..area
    };
    (list, preview)
}

fn draw_preview(frame: &mut Frame, area: Rect, preview: Paragraph<'_>, surface: &SurfaceColors) {
    if area.width <= 2 || area.height == 0 {
        return;
    }
    let text = Rect::new(area.x + 1, area.y, area.width - 2, area.height);
    frame.render_widget(
        Block::new().style(Style::new().bg(surface.field_background)),
        area,
    );
    frame.render_widget(preview, text);
}

fn list_window(total: usize, position: usize, rows: u16) -> std::ops::Range<usize> {
    let rows = usize::from(rows);
    let start = position
        .saturating_sub(rows / 2)
        .min(total.saturating_sub(rows));
    start..(start + rows).min(total)
}

fn choice(
    width: u16,
    focused: bool,
    label: &str,
    detail: &str,
    content: impl FnOnce(usize) -> Vec<Span<'static>>,
    surface: &SurfaceColors,
) -> Line<'static> {
    let width = usize::from(width);
    let marker = if focused { "› " } else { "  " };
    let label = if label.is_empty() || width < 20 {
        String::new()
    } else {
        format!("{label:4}  ")
    };
    let detail = trim_menu_text(detail, width.saturating_sub(22));
    let available = width.saturating_sub(marker.width() + label.width() + detail.width() + 2);
    let text = content(available);
    let used = text.iter().map(Span::width).sum::<usize>();
    let gap = width.saturating_sub(marker.width() + label.width() + used + detail.width());
    let mut spans = vec![
        Span::styled(marker, Style::new().fg(surface.accent)),
        Span::styled(label, muted(surface)),
    ];
    spans.extend(text);
    spans.push(Span::raw(" ".repeat(gap)));
    spans.push(Span::styled(detail, muted(surface)));
    let style = if focused {
        Style::new().bg(surface.selection_background)
    } else {
        Style::new()
    };
    Line::from(spans).style(style)
}
