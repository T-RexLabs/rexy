use crate::images::{Attachment, Paste, MARKER_LEN};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rexy_protocol::MAX_MESSAGE_BYTES;
use std::{
    collections::VecDeque,
    ops::Range,
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(crate) struct Composer {
    pub(crate) text: String,
    pub(crate) cursor: usize,
    pub(crate) images: Vec<Attachment>,
    undo: VecDeque<(String, usize, Vec<Attachment>)>,
    preferred_column: Option<usize>,
    last_typing: Option<Instant>,
}

impl Composer {
    pub(crate) fn at_end(text: String) -> Self {
        let cursor = text.len();
        Self::from_draft(text, cursor)
    }

    pub(crate) fn from_draft(text: String, cursor: usize) -> Self {
        Self {
            text,
            cursor,
            ..Self::default()
        }
    }

    pub(crate) fn paste(&mut self, mut paste: Paste) -> Result<(), &'static str> {
        let total = self
            .images
            .iter()
            .chain(&paste.images)
            .map(|a| a.url.len())
            .sum::<usize>();
        if total > rexy_protocol::MAX_IMAGE_BYTES
            || self.images.len() + paste.images.len() > rexy_protocol::MAX_IMAGES
        {
            return Err("Too many images or too much image data. Send fewer images.");
        }
        let start = self.cursor;
        if !self.insert(&paste.text) {
            return Err("Message limit is 4 KiB");
        }
        for image in &mut paste.images {
            image.start += start;
        }
        self.images.extend(paste.images);
        self.images.sort_by_key(|image| image.start);
        self.number_images();
        Ok(())
    }

    fn number_images(&mut self) {
        for (index, image) in self.images.iter().enumerate() {
            self.text
                .replace_range(image.start..image.end(), &format!("[Image #{}]", index + 1));
        }
    }

    pub(crate) fn insert(&mut self, text: &str) -> bool {
        self.replace(self.cursor..self.cursor, text)
    }

    pub(crate) fn type_text(&mut self, text: &str) -> bool {
        let now = Instant::now();
        let merge = self
            .last_typing
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(500));
        let inserted = self.edit(self.cursor..self.cursor, text, merge);
        if inserted {
            self.last_typing = Some(now);
        }
        inserted
    }

    pub(crate) fn replace(&mut self, range: Range<usize>, text: &str) -> bool {
        self.edit(range, text, false)
    }

    fn edit(&mut self, mut range: Range<usize>, text: &str, merge: bool) -> bool {
        // A deletion touching part of a placeholder removes the whole attachment.
        for image in &self.images {
            if range.start < image.end() && range.end > image.start {
                range.start = range.start.min(image.start);
                range.end = range.end.max(image.end());
            }
        }
        if self.text.len() - range.len() + text.len() > MAX_MESSAGE_BYTES {
            return false;
        }
        let end = range.start + text.len();
        if self.text[range.clone()] != *text {
            if !merge {
                if self.undo.len() == 64 {
                    self.undo.pop_front();
                }
                self.undo
                    .push_back((self.text.clone(), self.cursor, self.images.clone()));
            }
            self.images.retain_mut(|image| {
                if image.start >= range.end {
                    image.start = image.start - range.len() + text.len();
                    true
                } else {
                    image.end() <= range.start
                }
            });
            self.text.replace_range(range, text);
            self.number_images();
        }
        self.cursor = end;
        self.preferred_column = None;
        self.last_typing = None;
        true
    }

    pub(crate) fn undo(&mut self) {
        self.last_typing = None;
        if let Some((text, cursor, images)) = self.undo.pop_back() {
            self.images = images;
            self.text = text;
            self.cursor = cursor;
            self.preferred_column = None;
        }
    }

    pub(crate) fn left(&mut self) {
        self.cursor = self.previous();
        self.preferred_column = None;
        self.last_typing = None;
    }

    pub(crate) fn right(&mut self) {
        self.cursor = self.next();
        self.preferred_column = None;
        self.last_typing = None;
    }

    pub(crate) fn backspace(&mut self) {
        self.replace(self.previous()..self.cursor, "");
    }

    pub(crate) fn erase_word(&mut self) {
        let start = previous_word(&self.text[..self.cursor]);
        self.replace(start..self.cursor, "");
    }

    pub(crate) fn delete(&mut self) {
        self.replace(self.cursor..self.next(), "");
    }

    pub(crate) fn home(&mut self) {
        self.cursor = self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |position| position + 1);
        self.preferred_column = None;
        self.last_typing = None;
    }

    pub(crate) fn end(&mut self) {
        self.cursor += self.text[self.cursor..]
            .find('\n')
            .unwrap_or(self.text.len() - self.cursor);
        self.preferred_column = None;
        self.last_typing = None;
    }

    pub(crate) fn move_wrapped(&mut self, width: u16, down: bool) {
        self.last_typing = None;
        let layout = WrapLayout::new(self, width);
        let target = if down {
            Some(layout.row + 1)
        } else {
            layout.row.checked_sub(1)
        };
        let Some(target) = target.filter(|target| *target < layout.rows.len()) else {
            return;
        };
        let column = *self.preferred_column.get_or_insert(layout.column);
        let row = layout.rows[target].clone();
        let continues = layout
            .rows
            .get(target + 1)
            .is_some_and(|next| next.start == row.end);
        let mut used = 0;
        let mut cursor = row.start;
        for (offset, grapheme) in self.text[row.clone()].grapheme_indices(true) {
            let end = row.start + offset + grapheme.len();
            used += grapheme.width();
            if used > column || (continues && end == row.end) {
                break;
            }
            cursor = end;
        }
        self.cursor = self
            .images
            .iter()
            .find(|image| image.start < cursor && image.end() > cursor)
            .map_or(cursor, |image| image.start);
    }

    fn previous(&self) -> usize {
        if self.images.iter().any(|a| a.end() == self.cursor) {
            return self.cursor - MARKER_LEN;
        }
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(position, _)| position)
    }

    fn next(&self) -> usize {
        if self.images.iter().any(|a| a.start == self.cursor) {
            return self.cursor + MARKER_LEN;
        }
        self.text[self.cursor..]
            .graphemes(true)
            .next()
            .map_or(self.cursor, |grapheme| self.cursor + grapheme.len())
    }
}

pub(crate) struct WrapLayout {
    pub(crate) rows: Vec<Range<usize>>,
    pub(crate) row: usize,
    pub(crate) column: usize,
}

impl WrapLayout {
    pub(crate) fn new(composer: &Composer, width: u16) -> Self {
        let width = usize::from(width.max(1));
        let mut rows = Vec::new();
        let mut start = 0;
        let mut column = 0;
        let mut cursor = None;
        for (position, grapheme) in composer.text.grapheme_indices(true) {
            let size = grapheme.width();
            if grapheme != "\n" && column > 0 && column + size > width {
                rows.push(start..position);
                start = position;
                column = 0;
            }
            if cursor.is_none() && composer.cursor < position + grapheme.len() {
                cursor = Some((rows.len(), column));
            }
            if grapheme == "\n" {
                rows.push(start..position);
                start = position + 1;
                column = 0;
            } else {
                column += size;
            }
        }
        let end = composer.text.len();
        rows.push(start..end);
        if column >= width {
            rows.push(end..end);
            column = 0;
        }
        let (row, column) = cursor.unwrap_or((rows.len() - 1, column));
        Self { rows, row, column }
    }
}

/// Ctrl+J sends LF in a raw terminal; plain Enter sends CR.
pub(crate) fn is_line_break(key: KeyEvent) -> bool {
    (key.code == KeyCode::Char('j') && key.modifiers == KeyModifiers::CONTROL)
        || (key.code == KeyCode::Enter
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && key
                .modifiers
                .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT))
}

pub(crate) fn is_word_erase(key: KeyEvent) -> bool {
    key.code == KeyCode::Char('w') && key.modifiers == KeyModifiers::CONTROL
}

pub(crate) fn erase_word(text: &mut String) {
    text.truncate(previous_word(text));
}

fn previous_word(text: &str) -> usize {
    text.trim_end()
        .char_indices()
        .rev()
        .find_map(|(index, character)| {
            character
                .is_whitespace()
                .then_some(index + character.len_utf8())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erase_word_respects_the_cursor_and_unicode_whitespace() {
        let prefix = "alpha\u{2003}blåbär  ";
        let mut composer = Composer::from_draft(format!("{prefix}tail"), prefix.len());
        composer.erase_word();
        assert_eq!(composer.text, "alpha\u{2003}tail");
        assert_eq!(composer.cursor, "alpha\u{2003}".len());

        composer.erase_word();
        composer.erase_word();
        assert_eq!(composer.text, "tail");
        assert_eq!(composer.cursor, 0);
    }

    #[test]
    fn vertical_editing_uses_wrapped_rows_and_undo_restores_the_cursor() {
        let mut composer = Composer::at_end("ab界cd\nx\nhey".into());
        composer.move_wrapped(4, false);
        assert_eq!(composer.cursor, "ab界cd\nx".len());
        composer.move_wrapped(4, false);
        assert_eq!(&composer.text[composer.cursor..], "\nx\nhey");
        composer.move_wrapped(4, false);
        assert_eq!(&composer.text[composer.cursor..], "界cd\nx\nhey");
        composer.insert("å");
        composer.undo();
        assert_eq!(&composer.text[composer.cursor..], "界cd\nx\nhey");
    }

    #[test]
    fn erase_word_keeps_hyphenated_ids_and_paths_as_single_words() {
        let mut query = "compare gpt-6.2 src/main.rs  ".to_owned();
        erase_word(&mut query);
        assert_eq!(query, "compare gpt-6.2 ");
        erase_word(&mut query);
        assert_eq!(query, "compare ");
    }
}
