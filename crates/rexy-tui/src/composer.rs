use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rexy_protocol::MAX_MESSAGE_BYTES;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default)]
pub(crate) struct Composer {
    pub(crate) text: String,
    pub(crate) cursor: usize,
}

impl Composer {
    pub(crate) fn insert(&mut self, text: &str) -> bool {
        if self.text.len() + text.len() > MAX_MESSAGE_BYTES {
            return false;
        }
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        true
    }

    pub(crate) fn left(&mut self) {
        self.cursor = self.previous();
    }

    pub(crate) fn right(&mut self) {
        self.cursor = self.next();
    }

    pub(crate) fn backspace(&mut self) {
        let previous = self.previous();
        self.text.drain(previous..self.cursor);
        self.cursor = previous;
    }

    pub(crate) fn erase_word(&mut self) {
        let start = previous_word(&self.text[..self.cursor]);
        self.text.drain(start..self.cursor);
        self.cursor = start;
    }

    pub(crate) fn delete(&mut self) {
        self.text.drain(self.cursor..self.next());
    }

    pub(crate) fn home(&mut self) {
        self.cursor = self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |position| position + 1);
    }

    pub(crate) fn end(&mut self) {
        self.cursor += self.text[self.cursor..]
            .find('\n')
            .unwrap_or(self.text.len() - self.cursor);
    }

    pub(crate) fn move_line(&mut self, down: bool) {
        let start = self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |index| index + 1);
        let column = self.text[start..self.cursor].graphemes(true).count();
        let next = if down {
            let Some(end) = self.text[self.cursor..].find('\n') else {
                return;
            };
            self.cursor + end + 1
        } else if let Some(previous) = start.checked_sub(1) {
            self.text[..previous]
                .rfind('\n')
                .map_or(0, |index| index + 1)
        } else {
            return;
        };
        let tail = &self.text[next..];
        let line = &tail[..tail.find('\n').unwrap_or(tail.len())];
        let offset = line
            .grapheme_indices(true)
            .nth(column)
            .map_or(line.len(), |(index, _)| index);
        self.cursor = next + offset;
    }

    fn previous(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(position, _)| position)
    }

    fn next(&self) -> usize {
        self.text[self.cursor..]
            .graphemes(true)
            .next()
            .map_or(self.cursor, |grapheme| self.cursor + grapheme.len())
    }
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
        let mut composer = Composer {
            text: format!("{prefix}tail"),
            cursor: prefix.len(),
        };
        composer.erase_word();
        assert_eq!(composer.text, "alpha\u{2003}tail");
        assert_eq!(composer.cursor, "alpha\u{2003}".len());

        composer.erase_word();
        composer.erase_word();
        assert_eq!(composer.text, "tail");
        assert_eq!(composer.cursor, 0);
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
