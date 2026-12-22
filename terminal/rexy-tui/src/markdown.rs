use crate::{app::clean, diff::Diff, theme::MarkdownColors};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui_core::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use std::{ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

mod table;
use table::Table;

#[derive(Default)]
pub(crate) struct Document {
    blocks: Vec<Block>,
    colors: MarkdownColors,
}

enum Block {
    Text(TextRow),
    Code(String),
    Diff(Diff),
    Table(Table),
    Rule,
}

#[derive(Default)]
struct TextRow {
    text: Runs,
    prefix: String,
    continuation: String,
}

#[derive(Clone)]
struct Run {
    span: Span<'static>,
    target: Option<Rc<str>>,
}

type Runs = Vec<Run>;

impl From<Span<'static>> for Run {
    fn from(span: Span<'static>) -> Self {
        Self { span, target: None }
    }
}

fn runs_width(runs: &[Run]) -> usize {
    runs.iter().map(|run| run.span.width()).sum()
}

pub(crate) struct FileLink {
    pub(crate) row: usize,
    pub(crate) columns: Range<u16>,
    pub(crate) target: Rc<str>,
}

#[derive(Default)]
pub(crate) struct Layout {
    pub(crate) lines: Vec<Line<'static>>,
    pub(crate) links: Vec<FileLink>,
}

impl Layout {
    fn push_runs(&mut self, runs: Runs, style: Style) {
        let mut column = 0u16;
        let mut spans = Vec::with_capacity(runs.len());
        for run in runs {
            let end = column.saturating_add(u16::try_from(run.span.width()).unwrap_or(u16::MAX));
            if let Some(target) = run.target {
                self.links.push(FileLink {
                    row: self.lines.len(),
                    columns: column..end,
                    target,
                });
            }
            column = end;
            spans.push(run.span);
        }
        self.lines.push(Line::from(spans).style(style));
    }

    /// The paragraph widget can add screen rows to unlinked text before a link.
    pub(crate) fn locate_rows(&mut self, width: u16) {
        let mut next = 0;
        let mut screen_row = 0;
        for link in &mut self.links {
            for line in &self.lines[next..link.row] {
                screen_row += if line.width() <= usize::from(width) {
                    1
                } else {
                    Paragraph::new(line.clone())
                        .wrap(Wrap { trim: false })
                        .line_count(width)
                };
            }
            next = link.row;
            link.row = screen_row;
        }
    }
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
        while matches!(renderer.document.blocks.last(), Some(Block::Text(row)) if row.text.is_empty())
        {
            renderer.document.blocks.pop();
        }
        renderer.document
    }

    pub(crate) fn lines(&self, width: usize) -> Vec<Line<'static>> {
        self.layout(width).lines
    }

    pub(crate) fn layout(&self, width: usize) -> Layout {
        let mut layout = Layout::default();
        self.append_to(&mut layout, width);
        layout.locate_rows(u16::try_from(width).unwrap_or(u16::MAX));
        layout
    }

    /// Append independent Markdown without resolving link rows until all parts are present.
    pub(crate) fn append_to(&self, layout: &mut Layout, width: usize) {
        let colors = &self.colors;
        let code = Style::new().fg(colors.code).bg(colors.code_background);
        let marker = Style::new().fg(colors.marker);
        for block in &self.blocks {
            match block {
                Block::Text(row) => row.wrap(width, marker, layout),
                Block::Code(text) => layout.lines.extend(code_lines(text, width, code)),
                Block::Diff(diff) => layout.lines.extend(diff.lines(width, *colors, true)),
                Block::Table(table) => table.render(width, colors, layout),
                Block::Rule => layout.lines.push(Line::styled(
                    "─".repeat(width.min(36)),
                    Style::new().fg(colors.muted),
                )),
            }
        }
    }
}

#[derive(Default)]
struct ParserState {
    document: Document,
    line: Runs,
    styles: Vec<Style>,
    lists: Vec<List>,
    quotes: usize,
    code: Option<String>,
    diff: bool,
    table: Option<Table>,
    links: Vec<ActiveLink>,
    item_prefix: Option<String>,
}

struct ActiveLink {
    destination: String,
    path: Option<Rc<str>>,
    start: usize,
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
                if let Some(table) = &mut self.table {
                    table.record_code(self.line.len());
                }
                let style = Style::new().fg(self.document.colors.inline_code);
                if self.links.is_empty() && crate::editor::looks_like_path(&value) {
                    self.push_target(
                        &value,
                        style.add_modifier(Modifier::UNDERLINED),
                        Some(Rc::from(value.as_ref())),
                    );
                } else {
                    self.push(&value, style);
                }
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
                self.links.push(ActiveLink {
                    destination: clean(&dest_url).replace('\n', " "),
                    path: crate::editor::link_path(&dest_url),
                    start: self.line.len(),
                });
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
                if let Some(link) = self.links.pop() {
                    let destination = link.destination;
                    let visible: String = self
                        .line
                        .get(link.start..)
                        .unwrap_or_default()
                        .iter()
                        .map(|run| run.span.content.as_ref())
                        .collect();
                    if visible.is_empty() {
                        self.push_target(
                            &destination,
                            Style::new().fg(self.document.colors.muted),
                            link.path,
                        );
                    } else if !destination.is_empty() && visible != destination {
                        self.push_target(
                            &format!(" ({destination})"),
                            Style::new().fg(self.document.colors.muted),
                            link.path,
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
                    table.finish_cell(std::mem::take(&mut self.line));
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(table) = &mut self.table {
                    table.finish_row();
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.document.blocks.push(Block::Table(table));
                }
                self.blank();
            }
            _ => {}
        }
    }

    fn push(&mut self, value: &str, style: Style) {
        let target = self.links.last().and_then(|link| link.path.clone());
        self.push_target(value, style, target);
    }

    fn push_target(&mut self, value: &str, style: Style, target: Option<Rc<str>>) {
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
        self.line.push(Run {
            span: Span::styled(value, style),
            target,
        });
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
                text: std::mem::take(&mut self.line),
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
            .is_some_and(|block| !matches!(block, Block::Text(row) if row.text.is_empty()))
        {
            self.document.blocks.push(Block::Text(TextRow::default()));
        }
    }
}

impl TextRow {
    fn wrap(&self, width: usize, marker: Style, layout: &mut Layout) {
        let linked = self.text.iter().any(|run| run.target.is_some());
        // An exceptionally long plain paragraph can exceed the widget's
        // scroll range on its own. Wrap it at grapheme boundaries here.
        let bytes = self
            .text
            .iter()
            .map(|run| run.span.content.len())
            .sum::<usize>();
        if self.prefix.is_empty() && !linked && u16::try_from(bytes).is_ok() {
            layout.push_runs(self.text.clone(), Style::new());
            return;
        }
        if self.prefix.width() + runs_width(&self.text) <= width {
            let mut runs = Vec::new();
            if !self.prefix.is_empty() {
                runs.push(Span::styled(self.prefix.clone(), marker).into());
            }
            runs.extend(self.text.iter().cloned());
            layout.push_runs(runs, Style::new());
            return;
        }
        let text: String = self
            .text
            .iter()
            .map(|run| run.span.content.as_ref())
            .collect();
        let mut start = 0;
        let mut leader = self.prefix.as_str();
        while start < text.len() {
            let prefix = trim_prefix(leader, width.saturating_sub(2));
            let room = width.saturating_sub(prefix.width()).max(2);
            let (end, next) = wrap_break(&text[start..], room);
            let mut spans = vec![Span::styled(prefix.to_owned(), marker).into()];
            spans.extend(styled_range(&self.text, start..start + end));
            layout.push_runs(spans, Style::new());
            start += next;
            leader = &self.continuation;
        }
    }
}

fn styled_range(runs: &[Run], range: Range<usize>) -> impl Iterator<Item = Run> + '_ {
    runs.iter()
        .scan(0, move |offset, run| {
            let span = &run.span;
            if *offset >= range.end {
                return None;
            }
            let start = range.start.saturating_sub(*offset);
            let end = range.end.saturating_sub(*offset).min(span.content.len());
            *offset += span.content.len();
            Some((start < end).then(|| Run {
                span: Span::styled(span.content[start..end].to_owned(), span.style),
                target: run.target.clone(),
            }))
        })
        .flatten()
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
    fn local_links_keep_their_target_through_wrapping_and_table_layout() {
        let doc = parse(
            "preceding text that wraps on several rows

> 界 [long **label**](sub/a%20b.rs)

| File | Code |
| --- | --- |
| [label](docs/) | `src/main.rs` |

[external](https://example.com)",
        );
        for width in [14, 80] {
            let layout = doc.layout(width);
            let mut found = std::collections::BTreeSet::new();
            for link in &layout.links {
                assert!(link.columns.start < link.columns.end);
                assert!(usize::from(link.columns.end) <= width);
                found.insert(link.target.as_ref());
            }
            assert_eq!(found, ["docs/", "src/main.rs", "sub/a b.rs"].into());
            let first = &layout.links[0];
            let intro_rows = Paragraph::new(layout.lines[0].clone())
                .wrap(Wrap { trim: false })
                .line_count(u16::try_from(width).unwrap_or_default());
            assert_eq!(first.row, intro_rows + 1);
            assert_eq!(first.columns.start, 5);
        }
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
    fn compact_tables_stack_only_when_columns_are_unreadable() {
        let document = parse(
            "| Check | Outcome |
| --- | --- |
| Cargo build | Passed |",
        );
        let wide: Vec<_> = document.lines(60).iter().map(ToString::to_string).collect();
        assert_eq!(
            wide,
            [
                "Check          Outcome",
                "──────────────────────",
                "Cargo build    Passed"
            ]
        );
        let narrow: Vec<_> = document.lines(16).iter().map(ToString::to_string).collect();
        assert_eq!(narrow, ["Check  Cargo build", "Outcome  Passed"]);
    }

    #[test]
    fn long_tool_tables_keep_one_header_and_wrap_each_column() {
        let document = parse(
            "| Tool | What it does |
|---|---|
| `workspace_git`, `workspace_search_history`, `workspace_read_history` | Inspect Git history, diffs, and prior workspace findings. |
| `tools_execute` | Runs read-only queries across workspace data for filtering, counting, or paginated reads. |",
        );
        for width in [60, 90, 132] {
            let lines = document.lines(width);
            assert!(lines.iter().all(|line| line.width() <= width));
            let rows: Vec<_> = lines.iter().map(ToString::to_string).collect();
            assert_eq!(rows[0], format!("{:28}What it does", "Tool"));
            assert_eq!(rows[1], "─".repeat(width.min(117)));
            assert!(rows[2].is_empty());
            assert!(rows[3].starts_with(&format!("{:28}Inspect Git", "workspace_git")));
            assert!(rows[4].starts_with("workspace_search_history"));
            assert!(rows[5].starts_with("workspace_read_history"));
            assert!(rows[6].is_empty());
            assert!(rows[7].starts_with(&format!("{:28}Runs read-only", "tools_execute")));
            assert!(rows.last().is_some_and(|row| row.ends_with("reads.")));
        }
    }

    #[test]
    fn wrapped_cells_keep_styles_and_align_past_empty_cells() {
        let document = parse(
            "| Name | Details | State |
|---|---|---|
| 界 | **one two three four five** | ready |
| | `a,b`, then `c` | done |",
        );
        let lines = document.lines(29);
        assert!(lines.iter().all(|line| line.width() <= 29));
        assert_eq!(lines[3].to_string(), "界      one two         ready");
        assert_eq!(lines[4].to_string(), "        three four");
        assert_eq!(lines[5].to_string(), "        five");
        assert_eq!(lines[7].to_string(), "        a,b, then c     done");
        assert!(lines[4]
            .spans
            .iter()
            .any(|span| span.content == "three four"
                && span.style.add_modifier.contains(Modifier::BOLD)));
        assert!(lines[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(lines[1].style.fg, Some(MarkdownColors::default().muted));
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
        assert!(rows[2].to_string().contains("+     new"));
    }
}
