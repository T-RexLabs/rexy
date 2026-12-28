//! Mouse selection of text from Rexy's rendered transcript.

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

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Release {
    Click,
    Selected,
    Ignore,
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
    pub(crate) fn active(&self) -> bool {
        self.press.is_some() || self.range.is_some()
    }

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
    pub(crate) fn up(&mut self, point: Position) -> Release {
        if self.press.is_none() {
            return Release::Ignore;
        }
        self.drag(point);
        self.press = None;
        if !self.dragged {
            self.range = None;
            Release::Click
        } else if self.selected_region().is_some() {
            Release::Selected
        } else {
            Release::Ignore
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui_core::{backend::TestBackend, terminal::Terminal};
    use std::io;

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
        assert_eq!(selection.up(Position::new(2, 0)), Release::Selected);
        assert_eq!(selection.up(Position::new(2, 0)), Release::Ignore);
        render(&mut terminal, &mut selection).map_err(io::Error::other)?;
        assert_eq!(selection.text().as_deref(), Some("界\nxy"));
        Ok(())
    }

    #[test]
    fn a_drag_outside_the_transcript_does_not_copy_or_click() {
        let mut selection = Selection::default();
        selection.down(Position::new(1, 0));
        assert_eq!(selection.up(Position::new(3, 0)), Release::Ignore);
        assert!(selection.text().is_none());
    }

    #[test]
    fn drag_back_to_start_is_not_a_click() {
        let mut selection = Selection::default();
        let point = Position::new(0, 0);
        selection.down(point);
        selection.drag(Position::new(1, 0));
        assert_eq!(selection.up(point), Release::Ignore);
        selection.down(point);
        assert_eq!(selection.up(point), Release::Click);
    }
}
