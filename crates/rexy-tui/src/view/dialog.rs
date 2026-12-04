use super::{centered, muted, trim_menu_text, SurfaceColors};
use ratatui_core::{
    layout::Rect,
    style::Style,
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::{block::Block, paragraph::Paragraph};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) fn horizontal(scene: Rect) -> Rect {
    let preferred = scene.width - scene.width / 3;
    centered(scene, preferred.clamp(76, 160))
}

pub(super) fn height(scene: Rect, content: u16) -> u16 {
    let available = if scene.height >= 24 {
        scene.height - scene.height / 4
    } else {
        scene
            .height
            .saturating_sub(2 * u16::from(scene.height >= 13))
    };
    content.min(available)
}

pub(super) fn list_capacity(scene: Rect) -> usize {
    usize::from((scene.height / 3).clamp(7, 24))
}

pub(super) fn input_rows(scene: Rect) -> u16 {
    if scene.height >= 17 {
        3
    } else {
        1
    }
}

pub(super) struct Input<'a> {
    value: &'a str,
    placeholder: &'a str,
    pub(super) cursor: usize,
}

impl<'a> Input<'a> {
    pub(super) fn new(value: &'a str, placeholder: &'a str) -> Self {
        Self {
            value,
            placeholder,
            cursor: value.len(),
        }
    }

    pub(super) fn paint(&self, frame: &mut Frame, area: Rect, surface: &SurfaceColors) {
        if area.is_empty() {
            return;
        }
        frame.render_widget(
            Block::new().style(Style::new().bg(surface.field_background)),
            area,
        );
        let inset = u16::from(area.width >= 12);
        let line = Rect::new(
            area.x + inset,
            area.y + area.height / 2,
            area.width - inset * 2,
            1,
        );
        let room = usize::from(line.width.saturating_sub(3));
        let before = tail(&self.value[..self.cursor], room);
        let input = if self.value.is_empty() {
            Span::styled(trim_menu_text(self.placeholder, room), muted(surface))
        } else {
            let remaining = room.saturating_sub(before.width());
            let after = self.value[self.cursor..]
                .graphemes(true)
                .scan(remaining, |columns, part| {
                    *columns = columns.checked_sub(part.width())?;
                    Some(part)
                })
                .collect::<String>();
            Span::styled(format!("{before}{after}"), Style::new().fg(surface.text))
        };
        let text = Line::from(vec![
            Span::styled("› ", Style::new().fg(surface.accent)),
            input,
        ]);
        frame.render_widget(Paragraph::new(text), line);
        if room > 0 {
            let column = u16::try_from(before.width()).unwrap_or_default();
            frame.set_cursor_position((line.x + 2 + column, line.y));
        }
    }
}

pub(super) fn tail(text: &str, width: usize) -> &str {
    let mut remaining = width;
    let mut start = text.len();
    for (index, grapheme) in text.grapheme_indices(true).rev() {
        let Some(left) = remaining.checked_sub(grapheme.width()) else {
            break;
        };
        remaining = left;
        start = index;
    }
    &text[start..]
}
