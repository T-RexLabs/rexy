use crate::{actions::filter_text, composer};
use crossterm::event::KeyCode;
use rexy_protocol::{ConnectionModel, ModelChoices};

#[derive(Default)]
pub(crate) struct Picker {
    pub(crate) choices: Option<ModelChoices>,
    pub(crate) query: String,
    pub(crate) position: usize,
    pub(crate) manual: Option<String>,
    pub(crate) manual_connection: Option<(String, String)>,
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
                self.choices.as_ref().is_some_and(|choices| {
                    entry.id == choices.current && entry.connection == choices.current_connection
                })
            })
            .unwrap_or_default();
    }

    pub(crate) fn matches(&self) -> Vec<&ConnectionModel> {
        let query = self.query.trim().to_ascii_lowercase();
        let mut matches: Vec<_> = self
            .choices
            .iter()
            .flat_map(|choices| &choices.models)
            .filter(|entry| {
                entry.id.to_ascii_lowercase().contains(&query)
                    || entry.label.to_ascii_lowercase().contains(&query)
                    || entry.provider.to_ascii_lowercase().contains(&query)
            })
            .collect();
        if !query.is_empty() {
            matches.sort_by_key(|entry| !entry.id.eq_ignore_ascii_case(&query));
        }
        matches
    }

    pub(crate) fn begin_manual(&mut self) {
        let target = self
            .matches()
            .get(self.position)
            .map(|entry| (entry.connection.clone(), entry.provider.clone()))
            .or_else(|| {
                let choices = self.choices.as_ref()?;
                choices
                    .models
                    .iter()
                    .find(|entry| entry.connection == choices.current_connection)
                    .map(|entry| (entry.connection.clone(), entry.provider.clone()))
            });
        if target.is_some() {
            self.manual_connection = target;
            self.manual = Some(String::new());
            self.failure = None;
        }
    }

    pub(crate) fn selection(&self) -> Option<(String, String)> {
        self.choices.as_ref().filter(|choices| choices.selectable)?;
        if let Some(input) = &self.manual {
            let (connection, _) = self.manual_connection.as_ref()?;
            let model = input.trim();
            return (!model.is_empty() && !model.contains(char::is_whitespace))
                .then(|| (model.into(), connection.clone()));
        }
        self.matches()
            .get(self.position)
            .filter(|entry| !entry.id.is_empty())
            .map(|entry| (entry.id.clone(), entry.connection.clone()))
    }

    pub(crate) fn manual_entry_selected(&self) -> bool {
        self.manual.is_none()
            && self
                .matches()
                .get(self.position)
                .is_some_and(|entry| entry.id.is_empty())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_model_ids_and_manual_entry_keep_the_connection() {
        let mut picker = Picker::default();
        picker.load(ModelChoices {
            current: "same".into(),
            current_connection: "chatgpt".into(),
            models: vec![
                ConnectionModel {
                    id: "same".into(),
                    label: "Same".into(),
                    connection: "chatgpt".into(),
                    provider: "ChatGPT · personal".into(),
                },
                ConnectionModel {
                    id: "same".into(),
                    label: "Same".into(),
                    connection: "api".into(),
                    provider: "OpenAI API · gateway".into(),
                },
                ConnectionModel {
                    id: String::new(),
                    label: "Enter model ID".into(),
                    connection: "api".into(),
                    provider: "OpenAI API · gateway".into(),
                },
            ],
            selectable: true,
            notice: None,
        });
        assert_eq!(picker.selection(), Some(("same".into(), "chatgpt".into())));
        picker.key(KeyCode::Down);
        assert_eq!(picker.selection(), Some(("same".into(), "api".into())));
        picker.key(KeyCode::Down);
        assert!(picker.manual_entry_selected());
        picker.begin_manual();
        picker.insert("custom-model");
        assert_eq!(
            picker.selection(),
            Some(("custom-model".into(), "api".into()))
        );
    }
}
