//! Lay out Markdown tables within the conversation width.
use super::{runs_width, styled_range, wrap_break, Layout, MarkdownColors, Run, Runs, TextRow};
use ratatui_core::{
    style::{Modifier, Style},
    text::{Line, Span},
};

const GAP: usize = 4;
// Keep space for a few words of prose. A list of identifiers needs more
// room because there may be no word boundary before the end of each name.
const MIN_COLUMN: usize = 12;
const MIN_CODE_COLUMN: usize = 2 * MIN_COLUMN;

#[derive(Default)]
pub(super) struct Table {
    rows: Vec<Vec<Cell>>,
    row: Vec<Cell>,
    code_indices: Vec<usize>,
}

struct Cell {
    runs: Runs,
    code_list: bool,
}

impl Table {
    pub(super) fn record_code(&mut self, index: usize) {
        self.code_indices.push(index);
    }

    pub(super) fn finish_cell(&mut self, runs: Runs) {
        // Only split a complete list of inline code spans. Commas in prose
        // and in the code itself remain part of the text.
        let code_list = self.code_indices.len() > 1
            && self
                .code_indices
                .iter()
                .copied()
                .eq((0..runs.len()).step_by(2))
            && runs.len() % 2 == 1
            && runs
                .iter()
                .skip(1)
                .step_by(2)
                .all(|run| run.span.content.trim() == ",");
        self.code_indices.clear();
        self.row.push(Cell { runs, code_list });
    }

    pub(super) fn finish_row(&mut self) {
        self.rows.push(std::mem::take(&mut self.row));
    }

    pub(super) fn render(&self, width: usize, colors: &MarkdownColors, layout: &mut Layout) {
        let Some(header) = self.rows.first() else {
            return;
        };
        let header_style = Style::new()
            .fg(colors.table_header)
            .add_modifier(Modifier::BOLD);
        let Some(widths) = self.column_widths(header.len(), width) else {
            stacked_table(header, &self.rows[1..], header_style, width, layout);
            return;
        };
        let multiline = self.rows.iter().any(|row| {
            row.iter()
                .zip(&widths)
                .any(|(cell, size)| cell.code_list || runs_width(&cell.runs) > *size)
        });
        let rule_width = widths.iter().sum::<usize>() + GAP * widths.len().saturating_sub(1);
        render_row(header, &widths, header_style, layout);
        if self.rows.len() > 1 {
            layout.lines.push(Line::styled(
                "─".repeat(rule_width),
                Style::new().fg(colors.muted),
            ));
        }
        for row in &self.rows[1..] {
            if multiline {
                layout.lines.push(Line::default());
            }
            render_row(row, &widths, Style::new(), layout);
        }
    }

    fn column_widths(&self, count: usize, width: usize) -> Option<Vec<usize>> {
        let available = width.checked_sub(GAP * count.saturating_sub(1))?;
        let mut natural = vec![0; count];
        let mut widths = vec![0; count];
        for row in &self.rows {
            for (i, cell) in row.iter().enumerate() {
                let size = cell.width();
                natural[i] = natural[i].max(size);
                let minimum = if cell.code_list {
                    MIN_CODE_COLUMN
                } else {
                    MIN_COLUMN
                };
                widths[i] = widths[i].max(size.min(minimum));
            }
        }

        // Share spare space equally. Short columns return their unused share
        // to the longer columns before those columns wrap.
        let mut spare = available.checked_sub(widths.iter().sum())?;
        let mut columns: Vec<_> = (0..count).collect();
        columns.sort_unstable_by_key(|&i| natural[i] - widths[i]);
        for (used, i) in columns.into_iter().enumerate() {
            let extra = (natural[i] - widths[i]).min(spare / (count - used));
            widths[i] += extra;
            spare -= extra;
        }
        Some(widths)
    }
}

impl Cell {
    fn width(&self) -> usize {
        if self.code_list {
            self.runs
                .iter()
                .step_by(2)
                .map(|run| run.span.width())
                .max()
                .unwrap_or_default()
        } else {
            runs_width(&self.runs)
        }
    }

    fn lines(&self, width: usize) -> Vec<Runs> {
        let mut lines = Vec::new();
        if self.code_list {
            for run in self.runs.iter().step_by(2) {
                wrap_cell(std::slice::from_ref(run), width, &mut lines);
            }
        } else {
            wrap_cell(&self.runs, width, &mut lines);
        }
        lines
    }
}

fn wrap_cell(runs: &[Run], width: usize, lines: &mut Vec<Runs>) {
    if runs_width(runs) <= width {
        lines.push(runs.to_vec());
        return;
    }
    let text: String = runs.iter().map(|run| run.span.content.as_ref()).collect();
    let mut start = 0;
    while start < text.len() {
        let (end, next) = wrap_break(&text[start..], width);
        lines.push(styled_range(runs, start..start + end).collect());
        start += next;
    }
}

fn render_row(row: &[Cell], widths: &[usize], style: Style, layout: &mut Layout) {
    let mut columns: Vec<_> = row
        .iter()
        .zip(widths)
        .map(|(cell, &width)| cell.lines(width).into_iter())
        .collect();
    let height = columns
        .iter()
        .map(ExactSizeIterator::len)
        .max()
        .unwrap_or_default();
    for _ in 0..height {
        let mut runs = Vec::new();
        let mut padding = 0;
        for (column, width) in columns.iter_mut().zip(widths) {
            let line = column.next().unwrap_or_default();
            if line.is_empty() {
                padding += width;
            } else {
                if padding > 0 {
                    runs.push(Span::raw(" ".repeat(padding)).into());
                }
                padding = width.saturating_sub(runs_width(&line));
                runs.extend(line);
            }
            padding += GAP;
        }
        layout.push_runs(runs, style);
    }
}

fn stacked_table(
    header: &[Cell],
    rows: &[Vec<Cell>],
    header_style: Style,
    width: usize,
    layout: &mut Layout,
) {
    if rows.is_empty() {
        for cell in header {
            TextRow {
                text: cell.runs.clone(),
                ..TextRow::default()
            }
            .wrap(width, Style::new(), layout);
        }
        return;
    }
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            layout.lines.push(Line::default());
        }
        for (label, cell) in header.iter().zip(row) {
            let mut text = label.runs.clone();
            for run in &mut text {
                run.span.style = header_style.patch(run.span.style);
            }
            text.push(Span::raw("  ").into());
            text.extend(cell.runs.iter().cloned());
            TextRow {
                text,
                ..TextRow::default()
            }
            .wrap(width, Style::new(), layout);
        }
    }
}
