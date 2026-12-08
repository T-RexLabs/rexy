//! The dialog that shows a `rexy.ui.select` or `rexy.ui.input` request.

use crate::{
    actions::filter_text,
    ui::prompts::{Answer, Kind, Request},
};
use crossterm::event::KeyCode;

const MAX_QUERY: usize = 128;

pub(crate) struct Dialog {
    pub(crate) request: Request,
    /// Filter text for a select, or the answer for an input.
    pub(crate) text: String,
    pub(crate) position: usize,
}

impl Dialog {
    pub(crate) fn new(request: Request) -> Self {
        let text = match &request.kind {
            Kind::Input { default } => default.clone(),
            Kind::Select(_) => String::new(),
        };
        Self {
            request,
            text,
            position: 0,
        }
    }

    /// Positions of the select items whose label or detail contains every
    /// word of the filter, ignoring case.
    pub(crate) fn matches(&self) -> Vec<usize> {
        let Kind::Select(items) = &self.request.kind else {
            return Vec::new();
        };
        let filter = self.text.to_lowercase();
        let words: Vec<_> = filter.split_whitespace().collect();
        items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                let label = item.label.to_lowercase();
                let detail = item.detail.to_lowercase();
                words
                    .iter()
                    .all(|word| label.contains(word) || detail.contains(word))
            })
            .map(|(index, _)| index)
            .collect()
    }

    pub(crate) fn insert(&mut self, text: &str) {
        let limit = match self.request.kind {
            Kind::Select(_) => MAX_QUERY,
            Kind::Input { .. } => rexy_protocol::MAX_MESSAGE_BYTES,
        };
        filter_text(&mut self.text, text, limit);
        self.position = 0;
    }

    pub(crate) fn erase_word(&mut self) {
        crate::composer::erase_word(&mut self.text);
        self.position = 0;
    }

    /// Handles a key and returns the answer once the user decides.
    pub(crate) fn key(&mut self, key: KeyCode) -> Option<Answer> {
        match key {
            KeyCode::Esc => return Some(Answer::Cancelled),
            KeyCode::Enter => {
                return match self.request.kind {
                    Kind::Select(_) => self
                        .matches()
                        .get(self.position)
                        .map(|index| Answer::Chosen(*index)),
                    Kind::Input { .. } => Some(Answer::Text(self.text.clone())),
                };
            }
            KeyCode::Up => self.position = self.position.saturating_sub(1),
            KeyCode::Down => {
                let last = self.matches().len().saturating_sub(1);
                self.position = (self.position + 1).min(last);
            }
            KeyCode::Backspace => {
                self.text.pop();
                self.position = 0;
            }
            KeyCode::Char(ch) => self.insert(ch.encode_utf8(&mut [0; 4])),
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::prompts::Item;

    fn select(labels: &[&str]) -> Dialog {
        Dialog::new(Request {
            id: 1,
            title: "Pick".into(),
            kind: Kind::Select(
                labels
                    .iter()
                    .map(|label| Item {
                        label: (*label).into(),
                        detail: String::new(),
                    })
                    .collect(),
            ),
        })
    }

    #[test]
    fn select_filters_moves_and_chooses_by_original_position() {
        let mut dialog = select(&["main", "feature/lua", "feature/theme"]);
        for ch in "THEME".chars() {
            assert_eq!(dialog.key(KeyCode::Char(ch)), None);
        }
        assert_eq!(dialog.matches(), vec![2]);
        assert_eq!(dialog.key(KeyCode::Enter), Some(Answer::Chosen(2)));
        dialog.text = "nothing".into();
        assert_eq!(dialog.key(KeyCode::Enter), None);
        assert_eq!(dialog.key(KeyCode::Esc), Some(Answer::Cancelled));
    }

    #[test]
    fn input_starts_from_the_default_and_returns_the_edited_text() {
        let mut dialog = Dialog::new(Request {
            id: 2,
            title: "Name".into(),
            kind: Kind::Input {
                default: "draft".into(),
            },
        });
        dialog.key(KeyCode::Backspace);
        dialog.key(KeyCode::Char('y'));
        assert_eq!(
            dialog.key(KeyCode::Enter),
            Some(Answer::Text("drafy".into()))
        );
    }
}
