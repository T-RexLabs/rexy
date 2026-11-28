use crate::app::{Line, LineKind};
use crate::{actions, composer};
use crossterm::event::KeyCode;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default)]
pub(crate) struct Search {
    pub(crate) query: String,
    pub(crate) position: usize,
}

impl Search {
    pub(crate) fn matches<'a>(
        &self,
        transcript: &'a [Line],
        through: i64,
    ) -> impl Iterator<Item = &'a Line> + Clone {
        let query = self.query.trim().to_lowercase();
        transcript.iter().rev().filter(move |line| {
            (matches!(line.kind, LineKind::Assistant)
                || (matches!(line.kind, LineKind::User) && line.sequence <= through))
                && (query.is_empty() || line.text.to_lowercase().contains(&query))
        })
    }

    pub(crate) fn insert(&mut self, text: &str) {
        actions::filter_text(&mut self.query, text, 128);
        self.position = 0;
    }

    pub(crate) fn erase_word(&mut self) {
        composer::erase_word(&mut self.query);
        self.position = 0;
    }

    pub(crate) fn key(&mut self, key: KeyCode, count: usize) {
        match key {
            KeyCode::Up => self.position = self.position.saturating_sub(1),
            KeyCode::Down => self.position = (self.position + 1).min(count.saturating_sub(1)),
            KeyCode::PageUp => self.position = self.position.saturating_sub(7),
            KeyCode::PageDown => self.position = (self.position + 7).min(count.saturating_sub(1)),
            KeyCode::Backspace => {
                if let Some((index, _)) = self.query.grapheme_indices(true).next_back() {
                    self.query.truncate(index);
                }
                self.position = 0;
            }
            KeyCode::Char(ch) => self.insert(ch.encode_utf8(&mut [0; 4])),
            _ => {}
        }
    }

    pub(crate) fn preview<'a>(&self, text: &'a str) -> &'a str {
        let query = self.query.trim().to_lowercase();
        text.lines()
            .find(|line| !line.trim().is_empty() && line.to_lowercase().contains(&query))
            .unwrap_or(text)
    }
}

pub(crate) struct Jump {
    pub(crate) sequence: i64,
    pub(crate) offset: isize,
}
