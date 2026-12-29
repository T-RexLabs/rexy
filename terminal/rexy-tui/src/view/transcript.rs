//! The transcript: message blocks, links, timestamps, and the empty-session greeting.

use super::activity::activity_rows;
use super::layout::{inset_row, paint_surface, single_line, REPLY_WIDTH};
use super::menu::trim_menu_text;
use super::status::elapsed_label;
use super::style::muted;
use super::Viewport;
use crate::{
    activity::{Detail, Progress},
    app::{clean, App, ConnectionMode, LineKind, MessageMetadata, Phase},
    diff::Preview,
    markdown::{Document, Layout},
    theme::SurfaceColors,
    ui::{Ui, UserAlignment},
};
use jiff::{civil::Date, tz::TimeZone, Timestamp, Zoned};
use ratatui_core::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    terminal::Frame,
    text::Line,
};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

pub(super) fn transcript_view(frame: &mut Frame, app: &App, area: Rect) -> Viewport {
    let surface = &app.ui.theme.surface;
    let mut viewport = Viewport {
        height: Some(area.height),
        ..Viewport::default()
    };
    if area.is_empty() {
        return viewport;
    }
    let height = if app.scroll == 0 && app.jump.is_none() {
        area.height
    } else {
        app.scroll_height.unwrap_or(area.height)
    };
    let available = transcript_blocks(app, Rect { height, ..area });
    let blocks: Vec<_> = if app.jump.is_some() {
        available.collect()
    } else {
        // Layout starts at the newest end. Older blocks cannot change the visible rows.
        let mut needed = app.scroll.saturating_add(usize::from(height) + 1);
        let mut tail = Vec::new();
        for (sequence, block) in available.rev() {
            needed = needed.saturating_sub(block.height() + 1);
            tail.push((sequence, block));
            if needed == 0 {
                break;
            }
        }
        tail.reverse();
        tail
    };
    if blocks.is_empty() {
        viewport.rendered_scroll = app.jump.is_none().then_some(0);
        empty_transcript(frame, app, area);
        return viewport;
    }
    viewport.transcript = Some(area);
    let total = blocks
        .iter()
        .map(|(_, block)| block.height() + 1)
        .sum::<usize>()
        .saturating_sub(1);
    let bottom = total.saturating_sub(usize::from(height));
    let mut skip = if let Some(jump) = &app.jump {
        let start = blocks
            .iter()
            .take_while(|(sequence, _)| *sequence != jump.sequence)
            .map(|(_, block)| block.height() + 1)
            .sum::<usize>();
        start.saturating_add_signed(jump.offset).min(bottom)
    } else {
        // The layout can reach the oldest block before it uses the requested offset.
        let scroll = app.scroll.min(bottom);
        viewport.rendered_scroll = Some(scroll);
        bottom - scroll
    };
    let mut remaining = area;
    for (sequence, block) in blocks {
        let height = block.height();
        if skip > height {
            skip -= height + 1;
            continue;
        }
        let shown = u16::try_from(height - skip)
            .unwrap_or(u16::MAX)
            .min(remaining.height);
        if shown != 0 {
            let selected = app
                .jump
                .as_ref()
                .is_some_and(|jump| jump.sequence == sequence);
            let visible = Rect {
                height: shown,
                ..remaining
            };
            block.register_links(&mut viewport, sequence, visible, skip);
            block.draw(frame, visible, skip, selected, surface);
        }
        let used = shown.saturating_add(1).min(remaining.height);
        remaining.y += used;
        remaining.height -= used;
        skip = 0;
        if remaining.height == 0 {
            break;
        }
    }
    viewport
}

pub(super) fn empty_transcript(frame: &mut Frame, app: &App, area: Rect) {
    let surface = &app.ui.theme.surface;
    let text = match app.phase {
        Phase::Connecting => "Opening workspace…",
        Phase::Disconnected => "Server connection closed.",
        _ if app.mode == ConnectionMode::Offline => {
            "Offline session. Type hello to try a local reply."
        }
        _ => return,
    };
    frame.render_widget(
        Paragraph::new(text)
            .style(muted(surface))
            .wrap(Wrap { trim: true }),
        inset_row(area),
    );
}

pub(super) struct TranscriptBlock {
    files: Vec<crate::markdown::FileLink>,
    paragraphs: Vec<(usize, Paragraph<'static>)>,
    pub(super) rows: usize,
    pub(super) width: u16,
    pub(super) padding: usize,
    pub(super) user: Option<UserAlignment>,
    pub(super) toggle_activity: bool,
    pub(super) link: Option<(TranscriptLink, u16)>,
}

#[derive(Clone, Copy)]
pub(super) enum TranscriptLink {
    Command(i64),
    Edit(i64),
    Summary(i64),
    Task(i64),
}

impl TranscriptBlock {
    pub(super) fn new(lines: Vec<Line<'static>>, kind: LineKind, area: Rect, ui: &Ui) -> Self {
        let surface = &ui.theme.surface;
        let user = matches!(kind, LineKind::User).then_some(ui.user_alignment);
        let padding = usize::from(user.is_some() && area.height >= 12);
        let style = match kind {
            LineKind::User => Style::new().fg(surface.text),
            LineKind::Assistant | LineKind::AppliedEdit => Style::new(),
            LineKind::Tool => muted(surface),
        };
        let text_alignment = if user == Some(UserAlignment::Right) {
            Alignment::Right
        } else {
            Alignment::Left
        };
        let width = transcript_width(kind, area, ui.max_width);
        let mut paragraphs = Vec::new();
        let mut rows = 0;
        for group in paragraph_groups(lines) {
            let mut height = group.len();
            let mut paragraph = Paragraph::new(group).style(style).alignment(text_alignment);
            if kind != LineKind::AppliedEdit {
                paragraph = paragraph.wrap(Wrap { trim: false });
                height = paragraph.line_count(width);
            }
            rows += height;
            paragraphs.push((height, paragraph));
        }
        Self {
            files: Vec::new(),
            paragraphs,
            rows,
            width,
            padding,
            user,
            toggle_activity: false,
            link: None,
        }
    }

    pub(super) fn height(&self) -> usize {
        self.rows + self.padding * 2
    }

    pub(super) fn message(
        entry: &crate::app::Line,
        area: Rect,
        ui: &Ui,
        tool_count: Option<usize>,
        today: Date,
    ) -> Self {
        if let Some(expanded) = entry.command_expanded {
            return Self::command(entry, expanded, area, ui);
        }
        if let Some(preview) = &entry.edit {
            return Self::applied_edit(preview, area, ui);
        }
        let mut files = Vec::new();
        let mut lines = if let Some(markdown) = entry.markdown(ui.theme.markdown) {
            let width = usize::from(transcript_width(entry.kind, area, ui.max_width));
            let layout = markdown.layout(width);
            files = layout.links;
            layout.lines
        } else if entry.kind == LineKind::Tool {
            tool_rows(&entry.text)
        } else {
            text_rows(&entry.text)
        };
        lines.extend(
            ui.annotation(entry.sequence)
                .iter()
                .map(|line| line.render(&ui.theme)),
        );
        if let Some(details) = message_details(entry.metadata, today, tool_count, ui.theme.metadata)
        {
            if entry.kind == LineKind::Assistant && !lines.is_empty() && area.height >= 6 {
                lines.push(Line::default());
            }
            lines.push(details);
        }
        let mut block = Self::new(lines, entry.kind, area, ui);
        if let Some(id) = entry.delegated_edit {
            block.link = Some((TranscriptLink::Edit(id), area.width));
        }
        block.files = files;
        block
    }

    fn command(entry: &crate::app::Line, expanded: bool, area: Rect, ui: &Ui) -> Self {
        let (title, output) = entry.text.split_once('\n').unwrap_or((&entry.text, ""));
        let long = output.lines().count() > 8 || output.chars().count() > 640;
        let mut lines = text_rows(title);
        if expanded || !long {
            lines.extend(text_rows(output));
        } else {
            let preview: String = output.chars().take(640).collect();
            lines.extend(text_rows(&preview).into_iter().take(8));
        }
        let label = if expanded {
            "Collapse output"
        } else {
            "Expand output"
        };
        if long {
            lines.push(Line::styled(
                label,
                Style::new().fg(ui.theme.surface.accent),
            ));
        }
        let mut block = Self::new(lines, entry.kind, area, ui);
        if long {
            block.link = Some((
                TranscriptLink::Command(entry.sequence),
                u16::try_from(label.len()).unwrap_or_default(),
            ));
        }
        block
    }

    pub(super) fn task(update: &rexy_protocol::TaskUpdate, area: Rect, ui: &Ui) -> Self {
        let surface = &ui.theme.surface;
        let mut lines = text_rows(&crate::task_result::transcript_text(update));
        let link = crate::task_result::DETAILS_LINK;
        lines.push(Line::styled(link, Style::new().fg(surface.accent)));
        let mut block = Self::new(lines, LineKind::Assistant, area, ui);
        let link_width = u16::try_from(link.width()).unwrap_or_default();
        block.link = Some((TranscriptLink::Task(update.source_sequence), link_width));
        block
    }

    fn progress(update: &Progress<'_>, area: Rect, ui: &Ui) -> Self {
        let width = transcript_width(LineKind::Assistant, area, ui.max_width);
        let mut layout = Layout::default();
        let append = |layout: &mut Layout, text: &str| {
            Document::parse(&clean(text), ui.theme.markdown).append_to(layout, usize::from(width));
        };
        let mut link = None;
        if !update.summaries.is_empty() {
            let label = if update.expanded {
                "▾ Reasoning summary"
            } else {
                "▸ Reasoning summary"
            };
            link = Some((
                TranscriptLink::Summary(update.sequence),
                u16::try_from(label.width()).unwrap_or_default(),
            ));
            layout.lines.push(Line::raw(label));
            if update.expanded {
                for summary in &update.summaries {
                    append(&mut layout, summary);
                }
            }
            for line in &mut layout.lines {
                line.style = muted(&ui.theme.surface).patch(line.style);
            }
        }
        if !update.commentary.is_empty() {
            append(&mut layout, update.commentary);
        }
        layout.locate_rows(width);
        let mut block = Self::new(layout.lines, LineKind::Assistant, area, ui);
        block.link = link;
        block.files = layout.links;
        block
    }

    pub(super) fn applied_edit(preview: &Preview, area: Rect, ui: &Ui) -> Self {
        let surface = &ui.theme.surface;
        let width = usize::from(transcript_width(LineKind::AppliedEdit, area, ui.max_width));
        let colors = ui.theme.markdown;
        let title = match preview.patch.path() {
            Some(path) => format!("Applied edit · {path}"),
            None => "Applied edit".into(),
        };
        let title = trim_menu_text(&title, width);
        let link_width = u16::try_from(title.width()).unwrap_or_default();
        let mut lines = vec![Line::styled(
            title,
            Style::new().fg(colors.strong).add_modifier(Modifier::BOLD),
        )];
        let mut patch = preview.lines(width, colors);
        if patch.is_empty() {
            patch.push(Line::styled("No textual changes", muted(surface)));
        }
        lines.extend(patch);

        let mut block = Self::new(lines, LineKind::AppliedEdit, area, ui);
        block.link = preview.id.map(|id| (TranscriptLink::Edit(id), link_width));
        block
    }

    fn register_links(&self, viewport: &mut Viewport, sequence: i64, visible: Rect, skip: usize) {
        if self.toggle_activity {
            viewport.activity.push((inset_row(visible), sequence));
        }
        if let Some((TranscriptLink::Edit(id), _)) = self.link {
            // The shortcut still works when the header has scrolled out of view.
            viewport.last_edit = Some(id);
        }
        if let Some((kind, link)) = self.visible_link(visible, skip) {
            match kind {
                TranscriptLink::Command(sequence) => viewport.commands.push((link, sequence)),
                TranscriptLink::Edit(id) => viewport.edits.push((link, id)),
                TranscriptLink::Summary(id) => viewport.summaries.push((link, id)),
                TranscriptLink::Task(source) => viewport.tasks.push((link, source)),
            }
        }
        let content = inset_row(visible);
        for link in &self.files {
            let Some(row) = link
                .row
                .checked_sub(skip)
                .and_then(|row| u16::try_from(row).ok())
            else {
                continue;
            };
            if row < visible.height && link.columns.start < self.width {
                let width = link.columns.end.min(self.width) - link.columns.start;
                let area = Rect::new(content.x + link.columns.start, visible.y + row, width, 1);
                viewport.files.push((area, link.target.clone()));
            }
        }
    }

    pub(super) fn visible_link(
        &self,
        visible: Rect,
        skip: usize,
    ) -> Option<(TranscriptLink, Rect)> {
        let (kind, width) = self.link?;
        let row = match kind {
            TranscriptLink::Edit(_) | TranscriptLink::Summary(_) => 0,
            TranscriptLink::Task(_) | TranscriptLink::Command(_) => self.rows.checked_sub(1)?,
        };
        let offset = row.checked_sub(skip)?;
        if offset >= usize::from(visible.height) || width == 0 || self.width == 0 {
            return None;
        }
        let content = inset_row(visible);
        let link = Rect::new(
            content.x,
            content.y + u16::try_from(offset).ok()?,
            self.width.min(width),
            1,
        );
        Some((kind, link))
    }

    pub(super) fn draw(
        self,
        frame: &mut Frame,
        area: Rect,
        skip: usize,
        selected: bool,
        surface: &SurfaceColors,
    ) {
        let right = self.user == Some(UserAlignment::Right);
        let shows_content =
            skip < self.padding + self.rows && skip + usize::from(area.height) > self.padding;
        if selected && shows_content {
            paint_surface(
                frame,
                area,
                surface.composer_background,
                surface.accent,
                right,
            );
        } else if self.user.is_some() && shows_content {
            paint_surface(
                frame,
                area,
                surface.message_background,
                surface.message_border,
                right,
            );
        }
        let blank = u16::try_from(self.padding.saturating_sub(skip))
            .unwrap_or_default()
            .min(area.height);
        let offset = skip.saturating_sub(self.padding);
        let mut text = inset_row(area);
        text.width = self.width;
        text.y += blank;
        text.height = (area.height - blank)
            .min(u16::try_from(self.rows.saturating_sub(offset)).unwrap_or(u16::MAX));
        let mut skip_rows = offset;
        for (height, paragraph) in self.paragraphs {
            if text.is_empty() {
                break;
            }
            if skip_rows >= height {
                skip_rows -= height;
                continue;
            }
            let shown = text
                .height
                .min(u16::try_from(height - skip_rows).unwrap_or(u16::MAX));
            let scroll = u16::try_from(skip_rows).unwrap_or(u16::MAX);
            frame.render_widget(
                paragraph.scroll((scroll, 0)),
                Rect {
                    height: shown,
                    ..text
                },
            );
            text.y += shown;
            text.height -= shown;
            skip_rows = 0;
        }
    }
}

// Ratatui scroll offsets are u16. Split on logical line boundaries so
// wrapping stays the same and only visible groups need to be rendered.
fn paragraph_groups(mut lines: Vec<Line<'static>>) -> impl Iterator<Item = Vec<Line<'static>>> {
    let mut groups = Vec::new();
    let mut bytes = 0;
    for index in (0..lines.len()).rev() {
        let size = lines[index]
            .spans
            .iter()
            .map(|span| span.content.len())
            .sum::<usize>()
            .max(1);
        if bytes > 0 && bytes + size > usize::from(u16::MAX) {
            groups.push(lines.split_off(index + 1));
            bytes = 0;
        }
        bytes += size;
    }
    std::iter::once(lines).chain(groups.into_iter().rev())
}

pub(super) fn transcript_width(kind: LineKind, area: Rect, max_width: Option<u16>) -> u16 {
    let width = inset_row(area).width;
    if matches!(kind, LineKind::Assistant | LineKind::AppliedEdit) {
        width.min(max_width.unwrap_or(REPLY_WIDTH))
    } else {
        width
    }
}

pub(super) fn message_details(
    metadata: MessageMetadata,
    today: Date,
    tool_count: Option<usize>,
    color: Color,
) -> Option<Line<'static>> {
    let mut parts = Vec::new();
    parts.extend(message_time(metadata, today));
    if let Some(elapsed) = metadata.turn_elapsed_ms {
        parts.push(format!("{} elapsed", elapsed_label(elapsed)));
    }
    if let Some(generation) = metadata.generation {
        parts.push(format!("{} output tokens", generation.output_tokens));
        let speed = if let Some(duration) = generation.duration_ms.filter(|ms| *ms > 0) {
            let rate = f64::from(generation.output_tokens) * 1000.0 / f64::from(duration);
            format!("{rate:.1}\u{a0}tok/s")
        } else {
            "Speed unavailable".into()
        };
        parts.push(speed);
    }
    if let Some(total) = tool_count {
        let label = if total == 1 {
            "tool call"
        } else {
            "tool calls"
        };
        parts.push(format!("{total} {label}"));
    }
    (!parts.is_empty()).then(|| Line::styled(parts.join("  ·  "), Style::new().fg(color)))
}

pub(super) fn message_time(metadata: MessageMetadata, today: Date) -> Option<String> {
    let timestamp = Timestamp::from_millisecond(metadata.at_ms?).ok()?;
    let local = timestamp.to_zoned(TimeZone::system());
    let format = if local.date() == today {
        "%H:%M"
    } else {
        "%Y-%m-%d %H:%M"
    };
    Some(local.strftime(format).to_string())
}

pub(super) fn text_rows(text: &str) -> Vec<Line<'static>> {
    clean(text)
        .split('\n')
        .map(|line| Line::raw(line.to_owned()))
        .collect()
}

pub(super) fn tool_rows(text: &str) -> Vec<Line<'static>> {
    let indented = clean(text).replace('\n', "\n    ");
    text_rows(&format!("└─  {indented}"))
}

pub(super) enum TranscriptEntry<'a> {
    Message(&'a crate::app::Line),
    Task(&'a rexy_protocol::TaskUpdate),
    Activity(Vec<Detail>, bool),
    Progress(Progress<'a>),
}

fn add_activity<'a>(
    app: &'a App,
    through: i64,
    messages: &mut Vec<(i64, i64, TranscriptEntry<'a>)>,
) -> std::collections::BTreeMap<i64, usize> {
    let turns = app.activity.turns(through);
    for update in app.activity.progress(through) {
        let next = turns.partition_point(|turn| turn.id < update.sequence);
        let anchor = update
            .anchor
            .or_else(|| turns.get(next).map(|turn| turn.anchor))
            .unwrap_or(update.sequence);
        messages.push((anchor, update.sequence, TranscriptEntry::Progress(update)));
    }
    let mut tool_counts = std::collections::BTreeMap::new();
    let mut incomplete = std::collections::BTreeSet::new();
    for turn in &turns {
        let partial = app.partial_activity(turn.id);
        if let Some(reply) = turn.reply.filter(|_| turn.tool_count() > 0) {
            if partial {
                incomplete.insert(reply);
            }
            *tool_counts.entry(reply).or_insert(0) += turn.tool_count();
        }
        let lines = app.activity.transcript(turn, partial);
        if !lines.is_empty() {
            messages.push((
                turn.anchor,
                turn.id,
                TranscriptEntry::Activity(lines, app.activity.can_toggle(turn)),
            ));
        }
    }
    tool_counts.retain(|reply, _| !incomplete.contains(reply));
    tool_counts
}

pub(super) fn transcript_blocks(
    app: &App,
    area: Rect,
) -> impl DoubleEndedIterator<Item = (i64, TranscriptBlock)> + '_ {
    let boundary = app.conversation.as_ref().map(|view| view.source_through);
    let following = app.scroll == 0 && app.jump.is_none();
    let through = if following {
        i64::MAX
    } else {
        app.scroll_through
    };
    let width = usize::from(transcript_width(
        LineKind::Assistant,
        area,
        app.ui.max_width,
    ));
    let today = Zoned::now().date();
    // A blocking reply may repeat an earlier ask_user prompt. Hide only
    // the latest identical reply while the inline question is visible.
    let inline_question = app.result.as_ref().and_then(|view| {
        let crate::app::choices::Panel::Answer { sequence, .. } = view.choices.as_ref()? else {
            return None;
        };
        let last = app.transcript.last()?;
        (last.sequence >= *sequence
            && matches!(last.kind, LineKind::Assistant)
            && last.text == view.text)
            .then_some(last.sequence)
    });
    let mut messages: Vec<_> = app
        .transcript
        .iter()
        .filter(|entry| {
            entry.sequence <= through
                && inline_question != Some(entry.sequence)
                && (!matches!(entry.kind, LineKind::User)
                    || boundary.is_none_or(|limit| entry.sequence <= limit))
        })
        .map(|entry| {
            (
                entry.anchor,
                entry.sequence,
                TranscriptEntry::Message(entry),
            )
        })
        .collect();
    messages.extend(
        app.task_updates_at(through)
            .map(|(sequence, update)| (sequence, sequence, TranscriptEntry::Task(update))),
    );
    let tool_counts = add_activity(app, through, &mut messages);
    // A final answer can include a summary at the same sequence.
    messages.sort_by_key(|(anchor, sequence, item)| {
        (
            *anchor,
            (*sequence).max(*anchor),
            !matches!(item, TranscriptEntry::Progress(_)),
        )
    });
    let blocks = messages.into_iter().map(move |(_, sequence, item)| {
        let block = match item {
            TranscriptEntry::Message(entry) => {
                let tool_count = tool_counts.get(&sequence).copied();
                TranscriptBlock::message(entry, area, &app.ui, tool_count, today)
            }
            TranscriptEntry::Progress(update) => TranscriptBlock::progress(&update, area, &app.ui),
            TranscriptEntry::Task(update) => TranscriptBlock::task(update, area, &app.ui),
            TranscriptEntry::Activity(details, toggle) => {
                let lines = activity_rows(details, &app.ui.theme.activity);
                let mut block = TranscriptBlock::new(lines, LineKind::Tool, area, &app.ui);
                block.toggle_activity = toggle;
                block
            }
        };
        (sequence, block)
    });
    let draft = app.displayed_draft().into_iter().map(move |draft| {
        let layout = draft.markdown.layout(width);
        let mut block = TranscriptBlock::new(layout.lines, LineKind::Assistant, area, &app.ui);
        block.files = layout.links;
        (i64::MAX, block)
    });
    let queued = app
        .conversation
        .iter()
        .filter(move |view| following && view.waiting > 0)
        .map(move |view| {
            let mut preview = vec![Line::raw(format!("Queued ({})", view.waiting))];
            preview.extend(
                view.previews
                    .iter()
                    .map(|text| Line::raw(single_line(text))),
            );
            (
                i64::MAX,
                TranscriptBlock::new(preview, LineKind::Tool, area, &app.ui),
            )
        });
    blocks
        .chain(draft)
        .chain(stopped_children(app, area, following))
        .chain(queued)
}

fn stopped_children(
    app: &App,
    area: Rect,
    following: bool,
) -> impl DoubleEndedIterator<Item = (i64, TranscriptBlock)> + '_ {
    app.child_reviews.iter().filter_map(move |child| {
        let reason = child.suspension.as_deref()?;
        if !following || !app.child_stop_in_history() {
            return None;
        }
        let text = format!(
            "Sub-agent #{} stopped · {}",
            child.child_goal,
            clean(reason).replace('_', " ")
        );
        Some((
            i64::MAX,
            TranscriptBlock::new(vec![Line::raw(text)], LineKind::Tool, area, &app.ui),
        ))
    })
}
