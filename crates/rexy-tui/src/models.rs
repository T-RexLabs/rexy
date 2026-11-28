use crate::{actions::filter_text, composer};
use crossterm::event::KeyCode;
use rexy_protocol::{ChatGptModel, ModelChoices};

#[derive(Default)]
pub(crate) struct Picker {
    pub(crate) choices: Option<ModelChoices>,
    pub(crate) query: String,
    pub(crate) position: usize,
    pub(crate) manual: Option<String>,
    pub(crate) saving: bool,
    pub(crate) failure: Option<String>,
}

impl Picker {
    pub(crate) fn load(&mut self, choices: ModelChoices) {
        self.choices = Some(choices);
        self.position = self
            .matches()
            .iter()
            .position(|entry| {
                self.choices
                    .as_ref()
                    .is_some_and(|choices| entry.id == choices.current)
            })
            .unwrap_or_default();
    }

    pub(crate) fn matches(&self) -> Vec<&ChatGptModel> {
        let query = self.query.trim().to_ascii_lowercase();
        let mut matches: Vec<_> = self
            .choices
            .iter()
            .flat_map(|choices| &choices.models)
            .filter(|entry| {
                entry.id.to_ascii_lowercase().contains(&query)
                    || entry.label.to_ascii_lowercase().contains(&query)
            })
            .collect();
        matches.sort_by_key(|entry| !entry.id.eq_ignore_ascii_case(&query));
        matches
    }

    pub(crate) fn selection(&self) -> Option<String> {
        self.choices.as_ref().filter(|choices| choices.selectable)?;
        if let Some(input) = &self.manual {
            let model = input.trim();
            return (!model.is_empty() && !model.contains(char::is_whitespace))
                .then(|| model.into());
        }
        self.matches()
            .get(self.position)
            .map(|entry| entry.id.clone())
    }

    pub(crate) fn key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up => self.position = self.position.saturating_sub(1),
            KeyCode::Down | KeyCode::Tab => {
                self.position = (self.position + 1).min(self.matches().len().saturating_sub(1));
            }
            KeyCode::Backspace => {
                self.manual.as_mut().unwrap_or(&mut self.query).pop();
                self.position = 0;
                self.failure = None;
            }
            KeyCode::Char(ch) => self.insert(ch.encode_utf8(&mut [0; 4])),
            _ => {}
        }
    }

    pub(crate) fn insert(&mut self, text: &str) {
        if !self.saving {
            filter_text(self.manual.as_mut().unwrap_or(&mut self.query), text, 256);
            self.position = 0;
            self.failure = None;
        }
    }

    pub(crate) fn erase_word(&mut self) {
        if !self.saving {
            composer::erase_word(self.manual.as_mut().unwrap_or(&mut self.query));
            self.position = 0;
            self.failure = None;
        }
    }
}
