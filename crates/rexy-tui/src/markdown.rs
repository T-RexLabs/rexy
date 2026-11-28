use crate::app::clean;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const CODE: Style = Style::new()
    .fg(Color::Rgb(211, 224, 238))
    .bg(Color::Rgb(28, 34, 43));
const MUTED: Style = Style::new().fg(Color::Gray);
const HEADING: Style = Style::new()
    .fg(Color::LightCyan)
    .add_modifier(Modifier::BOLD);

#[derive(Default)]
pub(crate) struct Document(Vec<Block>);

enum Block {
    Text(Line<'static>),
    Code(String),
    Table(Vec<Vec<Line<'static>>>),
    Rule,
}

impl Document {
    pub(crate) fn parse(markdown: &str) -> Self {
        let options =
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        let mut renderer = ParserState::default();
        for event in Parser::new_ext(markdown, options) {
            renderer.event(event);
        }
        renderer.finish_line();
        while matches!(renderer.document.0.last(), Some(Block::Text(line)) if line.spans.is_empty())
        {
            renderer.document.0.pop();
        }
        renderer.document
    }

    pub(crate) fn lines(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        for block in &self.0 {
            match block {
                Block::Text(line) => lines.push(line.clone()),
                Block::Code(text) => lines.extend(code_lines(text, width)),
                Block::Table(rows) => lines.extend(table_lines(rows, width)),
                Block::Rule => lines.push(Line::styled("─".repeat(width.min(36)), MUTED)),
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
    lists: Vec<Option<u64>>,
    quotes: usize,
    code: Option<String>,
    table: Option<Table>,
    links: Vec<(String, usize)>,
    item_prefix: Option<String>,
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
                    code.push_str(&value.replace('\t', "    "));
                } else {
                    self.push(&value, Style::new());
                }
            }
            Event::Code(value) => self.push(&value, CODE),
            Event::SoftBreak | Event::HardBreak => self.finish_line(),
            Event::Rule => {
                self.blank();
                self.document.0.push(Block::Rule);
                self.blank();
            }
            Event::TaskListMarker(done) => {
                self.push(if done { "[x] " } else { "[ ] " }, MUTED);
            }
            Event::Html(value) | Event::InlineHtml(value) => {
                for (index, line) in value.lines().enumerate() {
                    if index > 0 {
                        self.finish_line();
                    }
                    self.push(line, MUTED);
                }
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { .. } => {
                self.blank();
                self.styles.push(HEADING);
            }
            Tag::Emphasis => self
                .styles
                .push(Style::new().add_modifier(Modifier::ITALIC)),
            Tag::Strong => self.styles.push(Style::new().add_modifier(Modifier::BOLD)),
            Tag::Strikethrough => self
                .styles
                .push(Style::new().add_modifier(Modifier::CROSSED_OUT)),
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.links
                    .push((clean(&dest_url).replace('\n', " "), self.line.len()));
                self.styles.push(
                    Style::new()
                        .fg(Color::LightCyan)
                        .add_modifier(Modifier::UNDERLINED),
                );
            }
            Tag::List(first) => {
                self.finish_line();
                if self.lists.is_empty() {
                    self.blank();
                }
                self.lists.push(first);
            }
            Tag::Item => {
                self.finish_line();
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let marker = format!("{number}. ");
                        *number = number.saturating_add(1);
                        marker
                    }
                    _ => "• ".into(),
                };
                self.item_prefix = Some(marker);
            }
            Tag::BlockQuote(_) => {
                self.blank();
                self.quotes += 1;
            }
            Tag::CodeBlock(kind) => {
                self.blank();
                if let CodeBlockKind::Fenced(info) = kind {
                    if let Some(language) = info.split_whitespace().next() {
                        self.push(language, MUTED);
                        self.finish_line();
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
                        self.push(&destination, MUTED);
                    } else if !destination.is_empty() && visible != destination {
                        self.push(&format!(" ({destination})"), MUTED);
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
                    self.document.0.push(Block::Code(clean(&code)));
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
                    self.document.0.push(Block::Table(table.rows));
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
        if self.line.is_empty() && self.table.is_none() {
            if self.quotes > 0 {
                self.line
                    .push(Span::styled("│ ".repeat(self.quotes), MUTED));
            }
            if !self.lists.is_empty() {
                let indent = "  ".repeat(self.lists.len().saturating_sub(1));
                let marker = self.item_prefix.take().unwrap_or_else(|| "  ".into());
                self.line
                    .push(Span::styled(format!("{indent}{marker}"), MUTED));
            }
        }
        let style = self
            .styles
            .iter()
            .copied()
            .fold(Style::new(), Style::patch)
            .patch(style);
        self.line.push(Span::styled(value, style));
    }

    fn finish_line(&mut self) {
        if !self.line.is_empty() {
            self.document
                .0
                .push(Block::Text(Line::from(std::mem::take(&mut self.line))));
        }
    }

    fn blank(&mut self) {
        self.finish_line();
        if self
            .document
            .0
            .last()
            .is_some_and(|block| !matches!(block, Block::Text(line) if line.spans.is_empty()))
        {
            self.document.0.push(Block::Text(Line::default()));
        }
    }
}

fn code_lines(text: &str, width: usize) -> Vec<Line<'static>> {
    let room = width.saturating_sub(2).max(2);
    let mut rows = Vec::new();
    for source in text.lines() {
        let mut row = String::new();
        let mut columns = 0;
        for grapheme in source.graphemes(true) {
            let size = grapheme.width();
            if columns > 0 && columns + size > room {
                rows.push(code_row(&row));
                row.clear();
                columns = 0;
            }
            row.push_str(grapheme);
            columns += size;
        }
        rows.push(code_row(&row));
    }
    rows
}

fn code_row(text: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled("  ", CODE),
        Span::styled(text.to_owned(), CODE),
    ])
}

fn table_lines(rows: &[Vec<Line<'static>>], width: usize) -> Vec<Line<'static>> {
    let Some(header) = rows.first() else {
        return Vec::new();
    };
    let mut widths = vec![0; header.len()];
    for row in rows {
        for (cell, size) in row.iter().zip(&mut widths) {
            *size = (*size).max(cell.width());
        }
    }
    if widths.iter().sum::<usize>() + widths.len().saturating_sub(1) * 3 > width {
        return stacked_table(header, &rows[1..]);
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
                MUTED,
            ));
        }
        let mut cells = Vec::new();
        for (column, (cell, size)) in row.iter().zip(&widths).enumerate() {
            if column > 0 {
                cells.push(Span::styled(" │ ", MUTED));
            }
            cells.extend(cell.spans.clone());
            if column + 1 < widths.len() {
                cells.push(Span::raw(" ".repeat(size.saturating_sub(cell.width()))));
            }
        }
        let style = if index == 0 { HEADING } else { Style::new() };
        lines.push(Line::from(cells).style(style));
    }
    lines
}

fn stacked_table(header: &[Line<'static>], rows: &[Vec<Line<'static>>]) -> Vec<Line<'static>> {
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
                .map(|span| Span::styled(span.content, span.style.patch(HEADING)))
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

    #[test]
    fn tables_stack_when_columns_do_not_fit() {
        let document = Document::parse(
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
        let document = Document::parse(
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
}
