use crate::app::{Line, LineKind};
use crate::{actions, composer};
use crossterm::event::KeyCode;
use rexy_protocol::{ContextRecord, ContextReport};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) struct Search {
    pub(crate) query: String,
    pub(crate) position: usize,
    through: i64,
    delivered_through: i64,
}

impl Search {
    pub(crate) fn new(through: i64, delivered_through: i64) -> Self {
        Self {
            query: String::new(),
            position: 0,
            through,
            delivered_through,
        }
    }

    pub(crate) fn messages<'a>(&self, transcript: &'a [Line]) -> impl Iterator<Item = &'a Line> {
        let through = self.through;
        let delivered = self.delivered_through;
        transcript.iter().rev().filter(move |line| {
            line.sequence <= through
                && (matches!(line.kind, LineKind::Assistant)
                    || (matches!(line.kind, LineKind::User) && line.sequence <= delivered))
        })
    }

    pub(crate) fn matches<'a>(&self, transcript: &'a [Line]) -> impl Iterator<Item = &'a Line> {
        let query = self.query.trim().to_lowercase();
        self.messages(transcript)
            .filter(move |line| query.is_empty() || line.text.to_lowercase().contains(&query))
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

    pub(crate) fn match_range(&self, text: &str) -> Option<Range<usize>> {
        let query = self.query.trim().to_lowercase();
        if query.is_empty() {
            return None;
        }
        let hit = text.to_lowercase().find(&query)?;
        let mut lowered_offset = 0;
        let mut start = None;
        for (offset, character) in text.char_indices() {
            lowered_offset += character.to_lowercase().map(char::len_utf8).sum::<usize>();
            if lowered_offset > hit && start.is_none() {
                start = Some(offset);
            }
            if lowered_offset >= hit + query.len() {
                return start.map(|start| start..offset + character.len_utf8());
            }
        }
        None
    }
}

pub(crate) struct Jump {
    pub(crate) sequence: i64,
    pub(crate) offset: isize,
}

pub(crate) struct Context {
    pub(crate) report: Option<ContextReport>,
    pub(crate) position: usize,
}

impl Context {
    pub(crate) fn selected(&self) -> Option<&ContextRecord> {
        self.report
            .as_ref()?
            .records
            .iter()
            .rev()
            .nth(self.position)
    }

    pub(crate) fn move_selection(&mut self, key: KeyCode) {
        let last = self
            .report
            .as_ref()
            .map_or(0, |report| report.records.len().saturating_sub(1));
        self.position = match key {
            KeyCode::Up => self.position.saturating_sub(1),
            KeyCode::Down => (self.position + 1).min(last),
            KeyCode::PageUp => self.position.saturating_sub(7),
            KeyCode::PageDown => (self.position + 7).min(last),
            _ => self.position,
        };
    }
}
