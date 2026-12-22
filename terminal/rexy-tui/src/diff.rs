use std::ops::Range;

use ratatui_core::{
    style::{Modifier, Style},
    text::Line,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::theme::MarkdownColors;

const PREVIEW_LIMIT: usize = 8;
const NUMBERED_WIDTH: usize = 56;
const TRUNCATED: &str = "\n… Open F3 for the full diff.";

pub(crate) struct Preview {
    pub(crate) patch: Diff,
    pub(crate) id: Option<i64>,
    partial: bool,
}

impl Preview {
    pub(crate) fn parse(text: &str, id: Option<i64>) -> Self {
        let patch = text.strip_suffix(TRUNCATED);
        Self {
            patch: Diff::parse(patch.unwrap_or(text)),
            id,
            partial: patch.is_some(),
        }
    }

    pub(crate) fn lines(&self, width: usize, colors: MarkdownColors) -> Vec<Line<'static>> {
        let mut rows = self.patch.lines(width, colors, false);
        if rows.len() > PREVIEW_LIMIT {
            rows = self.patch.excerpts(width, colors);
        } else if !self.partial {
            return rows;
        }
        let hint = if self.id.is_some() {
            "… Partial diff · Alt+D"
        } else {
            "…"
        };
        rows.push(Line::styled(hint, Style::new().fg(colors.muted)));
        rows
    }
}

pub(crate) struct Diff {
    rows: Vec<Row>,
    path: Option<String>,
    digits: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Hunk,
    Context,
    Added,
    Removed,
    Note,
}

struct Row {
    kind: Kind,
    text: String,
    old: Option<usize>,
    new: Option<usize>,
}

#[derive(Default)]
struct Hunk {
    old: Range<usize>,
    new: Range<usize>,
}

impl Hunk {
    fn parse(header: &str) -> Option<Self> {
        let mut parts = header.strip_prefix("@@ -")?.split(' ');
        let old = range(parts.next()?)?;
        let new = range(parts.next()?.strip_prefix('+')?)?;
        (parts.next()? == "@@").then_some(Self { old, new })
    }

    fn has_rows(&self) -> bool {
        !self.old.is_empty() || !self.new.is_empty()
    }

    fn take_row(&mut self, kind: Kind, text: &str) -> Row {
        let old = matches!(kind, Kind::Removed | Kind::Context)
            .then(|| self.old.next())
            .flatten();
        let new = matches!(kind, Kind::Added | Kind::Context)
            .then(|| self.new.next())
            .flatten();
        Row {
            kind,
            text: match kind {
                Kind::Added | Kind::Removed | Kind::Context => display_code(text),
                _ => display(text),
            },
            old,
            new,
        }
    }
}

fn range(text: &str) -> Option<Range<usize>> {
    let (start, count) = text.split_once(',').unwrap_or((text, "1"));
    let start: usize = start.parse().ok()?;
    let end = start.checked_add(count.parse().ok()?)?;
    Some(start..end)
}

impl Diff {
    pub(crate) fn parse(text: &str) -> Self {
        let mut hunk = Hunk::default();
        let mut path = None;
        let mut files = 0;
        let mut sample = false;
        let mut max_line = 0;
        let rows = text
            .split_terminator('\n')
            .map(|line| {
                // The server separates individual samples with a bare ellipsis.
                // A changed line can itself start with a file header marker.
                let (kind, content) = classify(line, &mut hunk, sample);
                sample = line == "…";
                if matches!(kind, Kind::File) {
                    if line.starts_with("--- ") {
                        files += 1;
                    }
                    if let Some(name) = file_path(line) {
                        if path.is_none() || line.starts_with("+++ ") {
                            path = Some(display(name));
                        }
                    }
                }
                let row = hunk.take_row(kind, content);
                max_line = max_line.max(row.old.max(row.new).unwrap_or_default());
                row
            })
            .collect();
        let digits = max_line.to_string().len();
        if files > 1 {
            path = None;
        }
        Self { rows, path, digits }
    }

    pub(crate) fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    fn number_width(&self, width: usize) -> usize {
        if width >= NUMBERED_WIDTH && self.digits * 2 + 4 < width {
            self.digits
        } else {
            0
        }
    }

    /// Keep a sample of each change in patch order, even across files and
    /// wrapped lines. Separate the samples so they cannot imply adjacency.
    fn excerpts(&self, width: usize, colors: MarkdownColors) -> Vec<Line<'static>> {
        let added = self
            .rows
            .iter()
            .position(|row| matches!(row.kind, Kind::Added));
        let removed = self
            .rows
            .iter()
            .position(|row| matches!(row.kind, Kind::Removed));
        let mut changes = [added, removed];
        changes.sort_unstable();
        let mixed = added.is_some() && removed.is_some();
        let limit = if mixed {
            (PREVIEW_LIMIT - 1) / 2
        } else {
            PREVIEW_LIMIT - 1
        };
        let digits = self.number_width(width);
        let mut lines = Vec::new();
        for start in changes.into_iter().flatten() {
            if !lines.is_empty() {
                lines.push(Line::styled("…", Style::new().fg(colors.muted)));
            }
            let mut available = limit;
            let kind = self.rows[start].kind;
            if self.path.is_none() {
                let prefix = if kind == Kind::Added { "+++ " } else { "--- " };
                if let Some(header) = self.rows[..start]
                    .iter()
                    .rev()
                    .find(|row| row.kind == Kind::File && row.text.starts_with(prefix))
                {
                    lines.extend(header.lines(width, digits, colors).into_iter().take(1));
                    available -= 1;
                }
            }
            lines.extend(
                self.rows[start..]
                    .iter()
                    .take_while(|row| row.kind == kind)
                    .flat_map(|row| row.lines(width, digits, colors))
                    .take(available),
            );
        }
        lines
    }

    /// When the parent view names the file, omit the unified patch's file headers.
    pub(crate) fn lines(
        &self,
        width: usize,
        colors: MarkdownColors,
        show_file_headers: bool,
    ) -> Vec<Line<'static>> {
        if width == 0 {
            return Vec::new();
        }
        let digits = self.number_width(width);
        self.rows
            .iter()
            .filter(|row| {
                show_file_headers || self.path.is_none() || !matches!(row.kind, Kind::File)
            })
            .flat_map(|row| row.lines(width, digits, colors))
            .collect()
    }
}

fn classify<'a>(line: &'a str, hunk: &mut Hunk, sample: bool) -> (Kind, &'a str) {
    if line.starts_with("@@ ") {
        *hunk = Hunk::parse(line).unwrap_or_default();
        return (Kind::Hunk, line);
    }
    if !sample && !hunk.has_rows() && (line.starts_with("--- ") || line.starts_with("+++ ")) {
        return (Kind::File, line);
    }
    match line.as_bytes().first() {
        Some(b'+') => (Kind::Added, &line[1..]),
        Some(b'-') => (Kind::Removed, &line[1..]),
        Some(b' ') => (Kind::Context, &line[1..]),
        _ => (Kind::Note, line),
    }
}

fn file_path(line: &str) -> Option<&str> {
    let path = line.get(4..)?;
    (path != "/dev/null").then(|| {
        path.strip_prefix("a/")
            .or_else(|| path.strip_prefix("b/"))
            .unwrap_or(path)
    })
}

impl Row {
    fn lines(&self, width: usize, digits: usize, colors: MarkdownColors) -> Vec<Line<'static>> {
        let (marker, foreground, background) = match self.kind {
            Kind::Added => ('+', colors.diff.added, colors.diff.added_background),
            Kind::Removed => ('-', colors.diff.removed, colors.diff.removed_background),
            Kind::Context => ('│', colors.code, colors.code_background),
            Kind::File | Kind::Hunk | Kind::Note => (' ', colors.muted, colors.code_background),
        };
        let mut style = Style::new().fg(foreground).bg(background);
        if matches!(self.kind, Kind::Hunk) {
            style = style.add_modifier(Modifier::BOLD);
        }

        let mut prefix = if digits == 0 {
            String::new()
        } else {
            let old = self.old.map_or_else(String::new, |line| line.to_string());
            let new = self.new.map_or_else(String::new, |line| line.to_string());
            format!("{old:>digits$} {new:>digits$} ")
        };
        if width > 2 {
            prefix.push(marker);
            prefix.push(' ');
        }
        let prefix_width = prefix.width();
        let room = width - prefix_width;
        let lines = wrap(&self.text, room);
        let continuation = if prefix_width >= 2 {
            format!("{}↪ ", " ".repeat(prefix_width - 2))
        } else {
            String::new()
        };

        lines
            .into_iter()
            .enumerate()
            .map(|(index, text)| {
                let prefix = if index == 0 { &prefix } else { &continuation };
                let padding = " ".repeat(room.saturating_sub(text.width()));
                Line::styled(format!("{prefix}{text}{padding}"), style)
            })
            .collect()
    }
}

fn wrap(text: &str, width: usize) -> Vec<&str> {
    let mut rows = Vec::new();
    let mut remaining = text;
    loop {
        let mut columns = 0;
        let mut space = None;
        let mut end = 0;
        for (index, grapheme) in remaining.grapheme_indices(true) {
            columns += grapheme.width();
            if columns > width && end != 0 {
                break;
            }
            end = index + grapheme.len();
            if grapheme == " " && columns > width / 2 && columns <= width {
                space = Some(end);
            }
        }
        if end == remaining.len() {
            rows.push(remaining);
            break;
        }
        let (row, rest) = remaining.split_at(space.unwrap_or(end));
        rows.push(row);
        remaining = rest;
    }
    rows
}

fn display_code(text: &str) -> String {
    // Measure from the start of the source, before adding gutters or wrapping.
    const TAB_WIDTH: usize = 4;
    let mut output = String::new();
    let mut rest = text;
    while let Some((segment, tail)) = rest.split_once('\t') {
        let start = output.len();
        push_display(&mut output, segment);
        let spaces = TAB_WIDTH - output[start..].width() % TAB_WIDTH;
        output.extend(std::iter::repeat_n(' ', spaces));
        rest = tail;
    }
    push_display(&mut output, rest);
    output
}

fn display(text: &str) -> String {
    let mut output = String::new();
    push_display(&mut output, text);
    output
}

fn push_display(output: &mut String, text: &str) {
    for ch in text.chars() {
        if ch.is_control()
            || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            output.extend(ch.escape_default());
        } else {
            output.push(ch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_each_hunk_and_header_like_changes_keep_their_kind() {
        let colors = MarkdownColors::default();
        let patch = Diff::parse(
            "--- a/sample\n+++ b/sample\n@@ -98,2 +100,3 @@\n--- old\n+++ new\n \tkeep\n+\n@@ -200 +203 @@\n-old\n+new\n",
        );
        assert_eq!(patch.path(), Some("sample"));
        let rows = patch.lines(64, colors, false);
        let text: Vec<_> = rows
            .iter()
            .map(|row| row.spans[0].content.trim_end())
            .collect();
        assert_eq!(
            text,
            [
                "          @@ -98,2 +100,3 @@",
                " 98     - -- old",
                "    100 + ++ new",
                " 99 101 │     keep",
                "    102 +",
                "          @@ -200 +203 @@",
                "200     - old",
                "    203 + new",
            ]
        );
        assert_eq!(rows[1].style.bg, Some(colors.diff.removed_background));
        assert_eq!(rows[2].style.bg, Some(colors.diff.added_background));
    }

    #[test]
    fn code_tabs_align_from_the_source_column_in_previews_and_full_diffs() {
        let preview = Preview::parse(
            "@@ -1,2 +1,2 @@\n \tcontext\n-\t\told\n+\t表\tnew\\t\x1b\n",
            Some(1),
        );
        let colors = MarkdownColors::default();
        for rows in [
            preview.lines(44, colors),
            preview.patch.lines(80, colors, true),
        ] {
            assert!(rows[1].to_string().contains("│     context"));
            assert!(rows[2].to_string().contains("-         old"));
            assert!(rows[3].to_string().contains("+     表  new\\t\\u{1b}"));
        }
    }

    #[test]
    fn clipped_samples_preserve_header_like_changes_and_one_sided_edits() {
        let colors = MarkdownColors::default();
        let preview = Preview::parse(
            &format!("--- a/path\n+++ b/path\n…\n--- old\n…\n+++ new{TRUNCATED}"),
            Some(3),
        );
        assert_eq!(preview.patch.path(), Some("path"));
        let lines = preview.lines(60, colors);
        assert!(lines
            .iter()
            .any(|row| row.style.fg == Some(colors.diff.removed)));
        assert!(lines
            .iter()
            .any(|row| row.style.fg == Some(colors.diff.added)));
        for (marker, present, absent) in [
            (
                '+',
                colors.diff.added_background,
                colors.diff.removed_background,
            ),
            (
                '-',
                colors.diff.removed_background,
                colors.diff.added_background,
            ),
        ] {
            let text = format!("{marker}only\n").repeat(20);
            let preview = Preview::parse(&text, None);
            let lines = preview.lines(38, colors);
            assert!(lines.len() <= PREVIEW_LIMIT);
            assert!(lines.iter().any(|row| row.style.bg == Some(present)));
            assert!(!lines.iter().any(|row| row.style.bg == Some(absent)));
            assert!(lines.last().is_some_and(|line| line.to_string() == "…"));
        }
    }

    #[test]
    fn creation_deletion_and_truncation_keep_the_path_and_visible_text() {
        let colors = MarkdownColors::default();
        let create = "--- /dev/null\n+++ b/new\n@@ -0,0 +1 @@\n+旧い表 e\u{301}\n\\ No newline at end of file\n";
        let patch = Diff::parse(create);
        assert_eq!(patch.path(), Some("new"));
        let rows = patch.lines(12, colors, false);
        assert!(rows.iter().all(|row| row.width() == 12));
        let text: String = rows.iter().map(ToString::to_string).collect();
        assert!(text.contains("+ 旧い表 e\u{301}"));
        assert!(text.contains("\\ No") && text.contains("↪ "));

        let delete = "--- a/old\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\x1b\r";
        let preview = Preview::parse(&format!("{delete}{TRUNCATED}"), Some(7));
        assert!(preview.partial);
        assert_eq!(preview.patch.path(), Some("old"));
        let text: String = preview
            .patch
            .lines(40, colors, false)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(text.contains("- old\\u{1b}\\r"));
        assert!(!text.contains("Open F3"));
    }
}
