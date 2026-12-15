use crate::{actions::filter_text, composer};
use crossterm::event::KeyCode;
use rexy_protocol::{ConnectionModel, ModelChoices};

#[derive(Default)]
pub(crate) struct Picker {
    pub(crate) choices: Option<ModelChoices>,
    pub(crate) generation: u64,
    pub(crate) pending: bool,
    pub(crate) polling: bool,
    pub(crate) query: String,
    pub(crate) position: usize,
    pub(crate) manual: Option<String>,
    pub(crate) manual_connection: Option<(String, String)>,
    pub(crate) effort: Option<EffortStep>,
    pub(crate) saving: bool,
    pub(crate) failure: Option<String>,
}

pub(crate) struct EffortStep {
    pub(crate) model: String,
    pub(crate) connection: String,
    pub(crate) provider: String,
    pub(crate) levels: Vec<String>,
    pub(crate) position: usize,
}

impl EffortStep {
    pub(crate) fn value(&self) -> &str {
        self.position
            .checked_sub(1)
            .and_then(|index| self.levels.get(index))
            .map_or("default", String::as_str)
    }
}

impl Picker {
    pub(crate) fn load(&mut self, choices: ModelChoices) {
        let selected = self
            .matches()
            .get(self.position)
            .map(|entry| (entry.connection.clone(), entry.id.clone()));
        self.choices = Some(choices);
        let matches = self.matches();
        let position = selected.as_ref().and_then(|(connection, id)| {
            matches
                .iter()
                .position(|entry| entry.connection == *connection && entry.id == *id)
        });
        self.position = position
            .or_else(|| {
                matches.iter().position(|entry| {
                    self.choices.as_ref().is_some_and(|choices| {
                        entry.id == choices.current
                            && entry.connection == choices.current_connection
                    })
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

    pub(crate) fn begin_effort(&mut self, model: &str, connection: &str) -> bool {
        let Some(choices) = &self.choices else {
            return false;
        };
        let Some(entry) = choices.models.iter().find(|entry| {
            entry.id == model
                && entry.connection == connection
                && !entry.reasoning_efforts.is_empty()
        }) else {
            return false;
        };
        let position = if choices.current == model && choices.current_connection == connection {
            entry
                .reasoning_efforts
                .iter()
                .position(|level| Some(level) == choices.current_effort.as_ref())
                .map_or(0, |index| index + 1)
        } else {
            0
        };
        self.effort = Some(EffortStep {
            model: model.to_owned(),
            connection: connection.to_owned(),
            provider: entry.provider.clone(),
            levels: entry.reasoning_efforts.clone(),
            position,
        });
        self.failure = None;
        true
    }

    pub(crate) fn key(&mut self, code: KeyCode) {
        if let Some(step) = &mut self.effort {
            match code {
                KeyCode::Up => step.position = step.position.saturating_sub(1),
                KeyCode::Down | KeyCode::Tab => {
                    step.position = (step.position + 1).min(step.levels.len());
                }
                _ => return,
            }
            self.failure = None;
            return;
        }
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
        if !self.saving && self.effort.is_none() {
            filter_text(self.manual.as_mut().unwrap_or(&mut self.query), text, 256);
            self.position = 0;
            self.failure = None;
        }
    }

    pub(crate) fn erase_word(&mut self) {
        if !self.saving && self.effort.is_none() {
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
    fn effort_draft_keeps_its_connection_and_value_across_catalog_refresh() -> std::io::Result<()> {
        let mut picker = Picker::default();
        let choices = ModelChoices {
            current: "model".into(),
            current_connection: "first".into(),
            current_effort: Some("high".into()),
            selectable: true,
            notice: None,
            models: vec![ConnectionModel {
                id: "model".into(),
                connection: "first".into(),
                provider: "First".into(),
                label: "Model".into(),
                reasoning_efforts: vec!["low".into(), "high".into()],
            }],
        };
        picker.load(choices);
        assert!(picker.begin_effort("model", "first"));
        assert_eq!(picker.effort.as_ref().map(EffortStep::value), Some("high"));
        picker.key(KeyCode::Up);

        let mut choices = picker
            .choices
            .take()
            .ok_or_else(|| std::io::Error::other("expected a loaded model catalog"))?;
        choices.models[0].connection = "second".into();
        choices.models[0].reasoning_efforts.clear();
        picker.load(choices);

        let draft = picker
            .effort
            .as_ref()
            .map(|step| (step.connection.as_str(), step.value()));
        assert_eq!(draft, Some(("first", "low")));
        assert!(!picker.begin_effort("model", "second"));
        Ok(())
    }

    #[test]
    fn progressive_results_keep_filter_and_selected_connection() {
        let row = |id: &str, connection: &str| ConnectionModel {
            id: id.into(),
            label: id.into(),
            connection: connection.into(),
            provider: connection.into(),
            reasoning_efforts: Vec::new(),
        };
        let choices = |models| ModelChoices {
            current: "model".into(),
            current_connection: "first".into(),
            current_effort: None,
            models,
            selectable: true,
            notice: None,
        };
        let mut picker = Picker::default();
        picker.insert("model");
        picker.load(choices(vec![row("model", "first"), row("model", "second")]));
        picker.key(KeyCode::Down);
        picker.load(choices(vec![
            row("model-extra", "third"),
            row("model", "second"),
            row("model", "first"),
        ]));
        assert_eq!(picker.query, "model");
        assert_eq!(picker.selection(), Some(("model".into(), "second".into())));
    }

    #[test]
    fn equal_model_ids_and_manual_entry_keep_the_connection() {
        let mut picker = Picker::default();
        picker.load(ModelChoices {
            current: "same".into(),
            current_connection: "chatgpt".into(),
            current_effort: None,
            models: vec![
                ConnectionModel {
                    id: "same".into(),
                    label: "Same".into(),
                    connection: "chatgpt".into(),
                    provider: "ChatGPT · personal".into(),
                    reasoning_efforts: Vec::new(),
                },
                ConnectionModel {
                    id: "same".into(),
                    label: "Same".into(),
                    connection: "api".into(),
                    reasoning_efforts: Vec::new(),
                    provider: "OpenAI API · gateway".into(),
                },
                ConnectionModel {
                    id: String::new(),
                    label: "Enter model ID".into(),
                    connection: "api".into(),
                    reasoning_efforts: Vec::new(),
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
