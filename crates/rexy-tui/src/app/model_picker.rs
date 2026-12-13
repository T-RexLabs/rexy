//! The model picker and the reply that selects a model.

use super::{App, Unanswered};
use crate::{connection::Connection, models};
use crossterm::event::KeyCode;
use rexy_protocol::{Call, ModelCatalogSnapshot, RemoteError};
use serde_json::Value;
use std::io;

impl App {
    pub(super) fn model_select_reply(&mut self, session: &str, model: String, result: &Value) {
        self.unanswered.remove(&Unanswered::ModelSelect);
        if self.session.as_deref() != Some(session) {
            return;
        }
        if let Some(picker) = &self.models {
            self.current_provider = picker
                .manual_connection
                .as_ref()
                .map(|(_, provider)| provider.clone())
                .or_else(|| {
                    picker
                        .matches()
                        .get(picker.position)
                        .map(|entry| entry.provider.clone())
                });
        }
        self.models = None;
        self.return_palette = None;
        if result["changed"] != false {
            let model = if model == rexy_protocol::AUTO_MODEL {
                "Auto".to_owned()
            } else {
                model
            };
            let retry = if result["retry"] == true {
                " Press Ctrl+R to retry the saved prompt."
            } else {
                ""
            };
            self.local_notice(format!("Model changed to {model}.{retry}"));
            self.current_model = Some(model);
            self.context_window_tokens = None;
        }
    }

    pub(super) fn show_models(&mut self, connection: &Connection) -> io::Result<()> {
        if self.session.is_none() {
            self.error = Some("Open a session to choose a model.".into());
            return Ok(());
        }
        if self.unanswered.contains(&Unanswered::ModelSelect) {
            return Ok(());
        }
        self.models = Some(models::Picker::default());
        self.start_model_catalog(connection, false)
    }

    pub(super) fn refresh_model_catalog(&mut self, connection: &Connection) -> io::Result<()> {
        if self.models.as_ref().is_some_and(|picker| !picker.saving) {
            self.start_model_catalog(connection, true)?;
        }
        Ok(())
    }

    fn start_model_catalog(&mut self, connection: &Connection, force: bool) -> io::Result<()> {
        let (Some(picker), Some(session)) = (&mut self.models, &self.session) else {
            return Ok(());
        };
        self.model_catalog_generation = self.model_catalog_generation.wrapping_add(1);
        picker.generation = self.model_catalog_generation;
        connection.send(Call::ModelCatalogSnapshot {
            session: session.clone(),
            generation: picker.generation,
            refresh: Some(force),
        })?;
        picker.polling = true;
        picker.failure = None;
        Ok(())
    }

    pub(super) fn poll_model_catalog(&mut self, connection: &Connection) -> io::Result<()> {
        let (Some(picker), Some(session)) = (&mut self.models, &self.session) else {
            return Ok(());
        };
        if picker.pending && !picker.polling && !picker.saving {
            connection.send(Call::ModelCatalogSnapshot {
                session: session.clone(),
                generation: picker.generation,
                refresh: None,
            })?;
            picker.polling = true;
        }
        Ok(())
    }

    fn catalog_picker(&mut self, session: &str, generation: u64) -> Option<&mut models::Picker> {
        if self.session.as_deref() != Some(session) {
            return None;
        }
        self.models
            .as_mut()
            .filter(|picker| picker.generation == generation)
    }

    pub(super) fn model_snapshot_reply(
        &mut self,
        session: &str,
        generation: u64,
        snapshot: ModelCatalogSnapshot,
    ) {
        if let Some(picker) = self.catalog_picker(session, generation) {
            picker.polling = false;
            picker.pending = snapshot.pending;
            if !picker.saving {
                picker.load(snapshot.choices);
            }
        }
    }

    pub(super) fn model_snapshot_rejected(
        &mut self,
        session: String,
        generation: u64,
        error: RemoteError,
        connection: &Connection,
    ) -> io::Result<()> {
        let Some(picker) = self.catalog_picker(&session, generation) else {
            return Ok(());
        };
        picker.polling = false;
        picker.pending = false;
        if error.code == -32601 {
            if !self.unanswered.contains(&Unanswered::ModelCatalog) {
                connection.send(Call::ModelCatalog { session })?;
                self.unanswered.insert(Unanswered::ModelCatalog);
            }
        } else {
            picker.failure = Some(error.message);
        }
        Ok(())
    }

    pub(super) fn model_key(&mut self, key: KeyCode, connection: &Connection) -> io::Result<()> {
        let (Some(picker), Some(session)) = (&mut self.models, &self.session) else {
            return Ok(());
        };
        if picker.saving {
            return Ok(());
        }
        match key {
            KeyCode::Esc if picker.manual.is_some() => {
                picker.manual = None;
                picker.manual_connection = None;
                picker.failure = None;
            }
            KeyCode::Esc => self.models = None,
            KeyCode::F(4)
                if picker
                    .choices
                    .as_ref()
                    .is_some_and(|choices| choices.selectable) =>
            {
                picker.begin_manual();
            }
            KeyCode::Enter if picker.manual_entry_selected() => picker.begin_manual(),
            KeyCode::Enter => {
                if let Some((model, selected_connection)) = picker.selection() {
                    connection.send(Call::ModelSelect {
                        session: session.clone(),
                        model,
                        connection: Some(selected_connection),
                    })?;
                    self.unanswered.insert(Unanswered::ModelSelect);
                    picker.saving = true;
                }
            }
            _ => picker.key(key),
        }
        Ok(())
    }
}
