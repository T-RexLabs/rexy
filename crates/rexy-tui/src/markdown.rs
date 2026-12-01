use crate::{app::clean, diff::Diff, theme::MarkdownColors};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui_core::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(crate) struct Document {
    blocks: Vec<Block>,
    colors: MarkdownColors,
}

enum Block {
    Text(TextRow),
    Code(String),
    Diff(Diff),
    Table(Vec<Vec<Line<'static>>>),
    Rule,
}

#[derive(Default)]
struct TextRow {
    text: Line<'static>,
    prefix: String,
    continuation: String,
}

impl Document {
    pub(crate) fn parse(markdown: &str, colors: MarkdownColors) -> Self {
        let options =
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        let mut renderer = ParserState {
            document: Self {
                blocks: Vec::new(),
                colors,
            },
            ..ParserState::default()
        };
        for event in Parser::new_ext(markdown, options) {
            renderer.event(event);
        }
        renderer.finish_line();
        while matches!(renderer.document.blocks.last(), Some(Block::Text(row)) if row.text.spans.is_empty())
        {
            renderer.document.blocks.pop();
        }
        renderer.document
    }

    pub(crate) fn lines(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let colors = &self.colors;
        let code = Style::new().fg(colors.code).bg(colors.code_background);
        let marker = Style::new().fg(colors.marker);
        for block in &self.blocks {
            match block {
                Block::Text(row) => lines.extend(row.wrap(width, marker)),
                Block::Code(text) => lines.extend(code_lines(text, width, code)),
                Block::Diff(diff) => lines.extend(diff.lines(width, *colors, true)),
                Block::Table(rows) => lines.extend(table_lines(rows, width, colors)),
                Block::Rule => lines.push(Line::styled(
                    "─".repeat(width.min(36)),
                    Style::new().fg(colors.muted),
                )),
            }
        }
        lines
    }
}

#[derive(Default)]
struct ParserState {
    document: Document,
    line: Vec<Span<'static>>,
    styles: Vec<Style>,
    lists: Vec<List>,
    quotes: usize,
    code: Option<String>,
    diff: bool,
    table: Option<Table>,
    links: Vec<(String, usize)>,
    item_prefix: Option<String>,
}

struct List {
    next: Option<u64>,
    marker_width: usize,
}

impl List {
    fn begin_item(&mut self) -> String {
        let marker = if let Some(number) = &mut self.next {
            let marker = format!("{number}. ");
            *number = number.saturating_add(1);
            marker
        } else {
            "• ".into()
        };
        self.marker_width = marker.width();
        marker
    }
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<Line<'static>>>,
    row: Vec<Line<'static>>,
}

impl ParserState {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(value) => {
                if let Some(code) = &mut self.code {
                    if self.diff {
                        code.push_str(&value);
                    } else {
                        code.push_str(&value.replace('\t', "    "));
                    }
                } else {
                    self.push(&value, Style::new());
                }
            }
            Event::Code(value) => {
                self.push(&value, Style::new().fg(self.document.colors.inline_code));
            }
            Event::SoftBreak | Event::HardBreak => self.finish_line(),
            Event::Rule => {
                self.blank();
                self.document.blocks.push(Block::Rule);
                self.blank();
            }
            Event::TaskListMarker(done) => {
                let marker = if done { "[x] " } else { "[ ] " };
                if let (Some(item), Some(list)) = (&mut self.item_prefix, self.lists.last_mut()) {
                    item.push_str(marker);
                    list.marker_width += marker.width();
                } else {
                    self.push(marker, Style::new().fg(self.document.colors.marker));
                }
            }
            Event::Html(value) | Event::InlineHtml(value) => {
                for (index, line) in value.lines().enumerate() {
                    if index > 0 {
                        self.finish_line();
                    }
                    self.push(line, Style::new().fg(self.document.colors.muted));
                }
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        let colors = self.document.colors;
        match tag {
            Tag::Heading { .. } => {
                self.blank();
                self.styles
                    .push(Style::new().fg(colors.heading).add_modifier(Modifier::BOLD));
            }
            Tag::Emphasis => self.styles.push(
                Style::new()
                    .fg(colors.emphasis)
                    .add_modifier(Modifier::ITALIC),
            ),
            Tag::Strong => self
                .styles
                .push(Style::new().fg(colors.strong).add_modifier(Modifier::BOLD)),
            Tag::Strikethrough => self
                .styles
                .push(Style::new().add_modifier(Modifier::CROSSED_OUT)),
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.links
                    .push((clean(&dest_url).replace('\n', " "), self.line.len()));
                self.styles.push(
                    Style::new()
                        .fg(colors.link)
                        .add_modifier(Modifier::UNDERLINED),
                );
            }
            Tag::List(first) => {
                self.finish_line();
                if self.lists.is_empty() {
                    self.blank();
                }
                self.lists.push(List {
                    next: first,
                    marker_width: 2,
                });
            }
            Tag::Item => {
                self.finish_line();
                self.item_prefix = self.lists.last_mut().map(List::begin_item);
            }
            Tag::BlockQuote(_) => {
                self.blank();
                self.quotes += 1;
            }
            Tag::CodeBlock(kind) => {
                self.blank();
                if let CodeBlockKind::Fenced(info) = kind {
                    if let Some(language) = info.split_whitespace().next() {
                        self.diff = language.eq_ignore_ascii_case("diff");
                        if !self.diff {
                            self.push(language, Style::new().fg(colors.code_language));
                            self.finish_line();
                        }
                    }
                }
                self.code = Some(String::new());
            }
            Tag::Table(_) => {
                self.blank();
                self.table = Some(Table::default());
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Heading(_) => {
                self.styles.pop();
                self.blank();
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link | TagEnd::Image => {
                self.styles.pop();
                if let Some((destination, start)) = self.links.pop() {
                    let visible: String = self
                        .line
                        .get(start..)
                        .unwrap_or_default()
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect();
                    if visible.is_empty() {
                        self.push(&destination, Style::new().fg(self.document.colors.muted));
                    } else if !destination.is_empty() && visible != destination {
                        self.push(
                            &format!(" ({destination})"),
                            Style::new().fg(self.document.colors.muted),
                        );
                    }
                }
            }
            TagEnd::List(_) => {
                self.finish_line();
                self.lists.pop();
                if self.lists.is_empty() {
                    self.blank();
                }
            }
            TagEnd::Item => {
                self.finish_line();
                self.item_prefix = None;
            }
            TagEnd::BlockQuote(_) => {
                self.finish_line();
                self.quotes = self.quotes.saturating_sub(1);
                self.blank();
            }
            TagEnd::Paragraph => {
                self.finish_line();
                if self.lists.is_empty() && self.quotes == 0 {
                    self.blank();
                }
            }
            TagEnd::CodeBlock => {
                if let Some(code) = self.code.take() {
                    let block = if std::mem::take(&mut self.diff) {
                        Block::Diff(Diff::parse(&code))
                    } else {
                        Block::Code(clean(&code))
                    };
                    self.document.blocks.push(block);
                }
                self.blank();
            }
            TagEnd::TableCell => {
                if let Some(table) = &mut self.table {
                    table.row.push(Line::from(std::mem::take(&mut self.line)));
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(std::mem::take(&mut table.row));
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.document.blocks.push(Block::Table(table.rows));
                }
                self.blank();
            }
            _ => {}
        }
    }

    fn push(&mut self, value: &str, style: Style) {
        let value = clean(value);
        if value.is_empty() {
            return;
        }
        let mut base = Style::new();
        if self.quotes > 0 {
            base = base.fg(self.document.colors.quote);
        }
        let style = self
            .styles
            .iter()
            .copied()
            .fold(base, Style::patch)
            .patch(style);
        self.line.push(Span::styled(value, style));
    }

    fn finish_line(&mut self) {
        if !self.line.is_empty() {
            let mut indent = "│ ".repeat(self.quotes);
            let mut prefix = indent.clone();
            if let Some((current, parents)) = self.lists.split_last() {
                let depth = parents.iter().map(|list| list.marker_width).sum();
                indent.push_str(&" ".repeat(depth));
                prefix.clone_from(&indent);
                indent.push_str(&" ".repeat(current.marker_width));
                if let Some(marker) = &self.item_prefix.take() {
                    prefix.push_str(marker);
                } else {
                    prefix.clone_from(&indent);
                }
            }
            self.document.blocks.push(Block::Text(TextRow {
                text: Line::from(std::mem::take(&mut self.line)),
                prefix,
                continuation: indent,
            }));
        }
    }

    fn blank(&mut self) {
        self.finish_line();
        if self
            .document
            .blocks
            .last()
            .is_some_and(|block| !matches!(block, Block::Text(row) if row.text.spans.is_empty()))
        {
            self.document.blocks.push(Block::Text(TextRow::default()));
        }
    }
}

impl TextRow {
    fn wrap(&self, width: usize, marker: Style) -> Vec<Line<'static>> {
        if self.prefix.is_empty() {
            // The conversation widget wraps ordinary paragraphs.
            return vec![self.text.clone()];
        }
        if self.prefix.width() + self.text.width() <= width {
            let mut spans = vec![Span::styled(self.prefix.clone(), marker)];
            spans.extend(self.text.spans.iter().cloned());
            return vec![Line::from(spans)];
        }
        let text: String = self
            .text
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        let mut rows = Vec::new();
        let mut start = 0;
        let mut leader = self.prefix.as_str();
        while start < text.len() {
            let prefix = trim_prefix(leader, width.saturating_sub(2));
            let room = width.saturating_sub(prefix.width()).max(2);
            let (end, next) = wrap_break(&text[start..], room);
            let mut spans = vec![Span::styled(prefix.to_owned(), marker)];
            spans.extend(self.styled_range(start..start + end));
            rows.push(Line::from(spans));
            start += next;
            leader = &self.continuation;
        }
        rows
    }

    fn styled_range(&self, range: Range<usize>) -> impl Iterator<Item = Span<'static>> + '_ {
        self.text
            .spans
            .iter()
            .scan(0, move |offset, span| {
                if *offset >= range.end {
                    return None;
                }
                let start = range.start.saturating_sub(*offset);
                let end = range.end.saturating_sub(*offset).min(span.content.len());
                *offset += span.content.len();
                Some(
                    (start < end)
                        .then(|| Span::styled(span.content[start..end].to_owned(), span.style)),
                )
            })
            .flatten()
    }
}

fn trim_prefix(prefix: &str, limit: usize) -> &str {
    let mut remaining = prefix.width();
    for (index, grapheme) in prefix.grapheme_indices(true) {
        if remaining <= limit {
            return &prefix[index..];
        }
        remaining = remaining.saturating_sub(grapheme.width());
    }
    ""
}

fn wrap_break(text: &str, width: usize) -> (usize, usize) {
    let mut columns = 0;
    let mut whitespace = None;
    for (index, grapheme) in text.grapheme_indices(true) {
        let is_space = grapheme.chars().all(char::is_whitespace);
        if is_space && index > 0 {
            whitespace = Some(index);
        }
        columns += grapheme.width();
        if columns > width {
            if let Some(end) = whitespace {
                let next = text.len() - text[end..].trim_start().len();
                return (end, next);
            }
            let end = if index == 0 { grapheme.len() } else { index };
            return (end, end);
        }
    }
    (text.len(), text.len())
}

fn code_lines(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let room = width.saturating_sub(2).max(2);
    let mut rows = Vec::new();
    for source in text.lines() {
        let mut row = String::new();
        let mut columns = 0;
        for grapheme in source.graphemes(true) {
            let size = grapheme.width();
            if columns > 0 && columns + size > room {
                rows.push(code_row(&row, style));
                row.clear();
                columns = 0;
            }
            row.push_str(grapheme);
            columns += size;
        }
        rows.push(code_row(&row, style));
    }
    rows
}

fn code_row(text: &str, style: Style) -> Line<'static> {
    Line::from(vec![
        Span::styled("  ", style),
        Span::styled(text.to_owned(), style),
    ])
}

fn table_lines(
    rows: &[Vec<Line<'static>>],
    width: usize,
    colors: &MarkdownColors,
) -> Vec<Line<'static>> {
    let Some(header) = rows.first() else {
        return Vec::new();
    };
    let mut widths = vec![0; header.len()];
    let header_style = Style::new()
        .fg(colors.table_header)
        .add_modifier(Modifier::BOLD);
    let separator = Style::new().fg(colors.muted);
    for row in rows {
        for (cell, size) in row.iter().zip(&mut widths) {
            *size = (*size).max(cell.width());
        }
    }
    if widths.iter().sum::<usize>() + widths.len().saturating_sub(1) * 3 > width {
        return stacked_table(header, &rows[1..], header_style);
    }
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if index == 1 {
            lines.push(Line::styled(
                widths
                    .iter()
                    .map(|size| "─".repeat(*size))
                    .collect::<Vec<_>>()
                    .join("─┼─"),
                separator,
            ));
        }
        let mut cells = Vec::new();
        for (column, (cell, size)) in row.iter().zip(&widths).enumerate() {
            if column > 0 {
                cells.push(Span::styled(" │ ", separator));
            }
            cells.extend(cell.spans.clone());
            if column + 1 < widths.len() {
                cells.push(Span::raw(" ".repeat(size.saturating_sub(cell.width()))));
            }
        }
        let style = if index == 0 {
            header_style
        } else {
            Style::new()
        };
        lines.push(Line::from(cells).style(style));
    }
    lines
}

fn stacked_table(
    header: &[Line<'static>],
    rows: &[Vec<Line<'static>>],
    header_style: Style,
) -> Vec<Line<'static>> {
    if rows.is_empty() {
        return header.to_vec();
    }
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            lines.push(Line::default());
        }
        for (label, cell) in header.iter().zip(row) {
            let mut spans: Vec<_> = label
                .spans
                .iter()
                .cloned()
                .map(|span| Span::styled(span.content, header_style.patch(span.style)))
                .collect();
            spans.push(Span::raw("  "));
            spans.extend(cell.spans.clone());
            lines.push(Line::from(spans));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(markdown: &str) -> Document {
        Document::parse(markdown, MarkdownColors::default())
    }

    #[test]
    fn inline_code_and_links_use_distinct_styles() {
        let colors = MarkdownColors::default();
        let document = parse("Run `cargo build`. See [the guide](guide.md).");
        let lines = document.lines(80);
        let spans = &lines[0].spans;
        assert!(
            spans
                .iter()
                .any(|span| span.content == "cargo build"
                    && span.style.fg == Some(colors.inline_code))
        );
        assert!(spans.iter().any(|span| span.content == "the guide"
            && span.style.fg == Some(colors.link)
            && span.style.add_modifier.contains(Modifier::UNDERLINED)));
        assert!(spans
            .iter()
            .any(|span| span.content == "Run " && span.style == Style::new()));
    }

    #[test]
    fn wrapped_lists_and_quotes_keep_their_prefix() {
        let document = parse(
            "9. **Run the checked** build\n   - Verify the fixture output\n10. Continue the build\n\n> Evaluate the rendered report",
        );
        let rendered: Vec<_> = document.lines(20).iter().map(ToString::to_string).collect();
        assert_eq!(
            rendered,
            [
                "9. Run the checked",
                "   build",
                "   • Verify the",
                "     fixture output",
                "10. Continue the",
                "    build",
                "",
                "│ Evaluate the",
                "│ rendered report"
            ]
        );

        let styled = parse("- **Run the checked** build").lines(12);
        assert!(styled[1]
            .spans
            .iter()
            .any(|span| span.content == "checked"
                && span.style.add_modifier.contains(Modifier::BOLD)));
    }

    #[test]
    fn tables_stack_when_columns_do_not_fit() {
        let document = parse(
            "| Check | Outcome |
| --- | --- |
| Cargo build | Passed |",
        );
        let wide: Vec<_> = document.lines(60).iter().map(ToString::to_string).collect();
        assert_eq!(
            wide,
            [
                "Check       │ Outcome",
                "────────────┼────────",
                "Cargo build │ Passed"
            ]
        );
        let narrow: Vec<_> = document.lines(16).iter().map(ToString::to_string).collect();
        assert_eq!(narrow, ["Check  Cargo build", "Outcome  Passed"]);
    }

    #[test]
    fn incomplete_fences_preserve_code_and_wrap_long_lines() {
        let document = parse(
            r#"```rust
    let fixture = "例";"#,
        );
        let rows = document.lines(14);
        assert_eq!(rows[0].to_string(), "rust");
        assert!(rows[1].to_string().starts_with("      let"));
        assert!(rows[1..].iter().all(|line| line.width() <= 14));
        let code: String = rows[1..]
            .iter()
            .map(|line| line.to_string()[2..].to_owned())
            .collect();
        assert_eq!(code, r#"    let fixture = "例";"#);
    }

    #[test]
    fn diff_fences_share_patch_styles() {
        let document = parse("``` diff\n@@ -1 +1 @@\n-old\n+\tnew\n```");
        let rows = document.lines(40);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[1].style.bg,
            Some(document.colors.diff.removed_background)
        );
        assert_eq!(
            rows[2].style.bg,
            Some(document.colors.diff.added_background)
        );
        assert!(rows[2].to_string().contains("+ \\tnew"));
    }
}
