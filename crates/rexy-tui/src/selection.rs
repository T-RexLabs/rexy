//! Mouse selection of text from Rexy's rendered transcript.

use std::io::{self, Write};

use ratatui_core::{
    layout::{Position, Rect},
    style::Modifier,
    terminal::Frame,
};
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(crate) struct Selection {
    regions: Vec<Region>,
    press: Option<Position>,
    range: Option<Range>,
    dragged: bool,
}

struct Region {
    area: Rect,
    rows: Vec<Vec<Glyph>>,
}

struct Glyph {
    column: u16,
    width: u16,
    text: String,
}

struct Range {
    area: Rect,
    anchor: Position,
    end: Position,
}

impl Range {
    fn columns(&self, row: u16) -> Option<(u16, u16)> {
        let (a, b) = (self.anchor, self.end);
        let (start, end) = if (a.y, a.x) <= (b.y, b.x) {
            (a, b)
        } else {
            (b, a)
        };
        (start.y..=end.y).contains(&row).then(|| {
            (
                if row == start.y {
                    start.x
                } else {
                    self.area.left()
                },
                if row == end.y {
                    end.x + 1
                } else {
                    self.area.right()
                },
            )
        })
    }
}

impl Selection {
    pub(crate) fn draw(&mut self, frame: &mut Frame<'_>, areas: &[Rect]) {
        let previous = self.text();
        let buffer = frame.buffer_mut();
        self.regions = areas
            .iter()
            .copied()
            .filter(|area| !area.is_empty())
            .map(|area| {
                let rows = (area.top()..area.bottom())
                    .map(|y| {
                        let mut row = Vec::new();
                        let mut x = area.left();
                        while x < area.right() {
                            let text = buffer[(x, y)].symbol();
                            let remaining = area.right() - x;
                            let width = u16::try_from(text.width().max(1))
                                .unwrap_or(remaining)
                                .min(remaining);
                            row.push(Glyph {
                                column: x,
                                width,
                                text: text.to_owned(),
                            });
                            x += width;
                        }
                        row
                    })
                    .collect();
                Region { area, rows }
            })
            .collect();
        if self
            .range
            .as_ref()
            .is_some_and(|range| !self.regions.iter().any(|region| region.area == range.area))
            || previous != self.text()
        {
            // Never copy or highlight different text after the viewport moves.
            self.range = None;
        }
        if let Some((range, region)) = self.selected_region() {
            for (row, glyph, _) in region.selected(range) {
                for x in glyph.column..glyph.column + glyph.width {
                    let cell = &mut buffer[(x, row)];
                    cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
                }
            }
        }
    }

    pub(crate) fn down(&mut self, point: Position) {
        self.press = Some(point);
        self.dragged = false;
        self.range = self
            .regions
            .iter()
            .find(|region| region.area.contains(point))
            .map(|region| Range {
                area: region.area,
                anchor: point,
                end: point,
            });
    }

    pub(crate) fn drag(&mut self, point: Position) {
        if let Some(press) = self.press {
            self.dragged |= press != point;
            if let Some(range) = &mut self.range {
                range.end = Position::new(
                    point.x.clamp(range.area.left(), range.area.right() - 1),
                    point.y.clamp(range.area.top(), range.area.bottom() - 1),
                );
            }
        }
    }

    /// A release is a click only if the pointer never left its starting cell.
    pub(crate) fn up(&mut self, point: Position) -> bool {
        self.drag(point);
        let click = self.press.take().is_some() && !self.dragged;
        if click {
            self.range = None;
        }
        click
    }

    pub(crate) fn clear(&mut self) {
        self.press = None;
        self.range = None;
        self.dragged = false;
    }

    fn selected_region(&self) -> Option<(&Range, &Region)> {
        let range = self
            .range
            .as_ref()
            .filter(|range| range.anchor != range.end)?;
        let region = self
            .regions
            .iter()
            .find(|region| region.area == range.area)?;
        Some((range, region))
    }

    pub(crate) fn text(&self) -> Option<String> {
        let (range, region) = self.selected_region()?;
        let mut lines = Vec::new();
        let mut last = None;
        for (row, glyph, reaches_edge) in region.selected(range) {
            if last != Some(row) {
                lines.push((String::new(), reaches_edge));
                last = Some(row);
            }
            if let Some((line, _)) = lines.last_mut() {
                line.push_str(&glyph.text);
            }
        }
        let text = lines
            .iter()
            .map(|(line, reaches_edge)| {
                if *reaches_edge {
                    line.trim_end_matches(' ')
                } else {
                    line.as_str()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        (!text.is_empty()).then_some(text)
    }
}

impl Region {
    fn selected<'a>(&'a self, range: &'a Range) -> impl Iterator<Item = (u16, &'a Glyph, bool)> {
        (self.area.top()..self.area.bottom())
            .zip(&self.rows)
            .flat_map(move |(row, glyphs)| {
                let columns = range.columns(row);
                glyphs.iter().filter_map(move |glyph| {
                    let (start, end) = columns?;
                    (glyph.column < end && glyph.column + glyph.width > start).then_some((
                        row,
                        glyph,
                        end == self.area.right(),
                    ))
                })
            })
    }
}

/// OSC 52 writes to a supporting terminal's clipboard, including over SSH.
pub(crate) fn copy(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
    out.flush()
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        encoded.push(char::from(DIGITS[usize::from(a >> 2)]));
        encoded.push(char::from(DIGITS[usize::from((a & 3) << 4 | b >> 4)]));
        encoded.push(if chunk.len() > 1 {
            char::from(DIGITS[usize::from((b & 15) << 2 | c >> 6)])
        } else {
            '='
        });
        encoded.push(if chunk.len() > 2 {
            char::from(DIGITS[usize::from(c & 63)])
        } else {
            '='
        });
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui_core::{backend::TestBackend, terminal::Terminal};

    #[test]
    fn reverse_drag_copies_visible_rows_and_wide_glyphs() -> io::Result<()> {
        let mut terminal = Terminal::new(TestBackend::new(6, 2)).map_err(io::Error::other)?;
        let mut selection = Selection::default();
        let render = |terminal: &mut Terminal<TestBackend>, selection: &mut Selection| {
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    frame.buffer_mut().set_string(
                        0,
                        0,
                        "a界",
                        ratatui_core::style::Style::default(),
                    );
                    frame.buffer_mut().set_string(
                        0,
                        1,
                        "xyz",
                        ratatui_core::style::Style::default(),
                    );
                    selection.draw(frame, &[area]);
                })
                .map(|_| ())
        };
        render(&mut terminal, &mut selection).map_err(io::Error::other)?;
        selection.down(Position::new(1, 1));
        assert!(!selection.up(Position::new(2, 0)));
        render(&mut terminal, &mut selection).map_err(io::Error::other)?;
        assert_eq!(selection.text().as_deref(), Some("界\nxy"));
        Ok(())
    }

    #[test]
    fn drag_back_to_start_is_not_a_click() {
        let mut selection = Selection::default();
        let point = Position::new(0, 0);
        selection.down(point);
        selection.drag(Position::new(1, 0));
        assert!(!selection.up(point));
        selection.down(point);
        assert!(selection.up(point));
    }

    #[test]
    fn clipboard_payload_encoding() {
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64("界".as_bytes()), "55WM");
    }
}
