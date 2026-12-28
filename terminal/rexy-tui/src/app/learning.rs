//! Improvement and training requests and their replies.

use super::{identifier, App, ConnectionMode, ResultView};
use crate::connection::Connection;
use rexy_protocol::{Call, ImprovementCall};
use serde_json::Value;
use std::io;

impl App {
    pub(super) fn improvements(
        &mut self,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let request = match crate::improvements::request(arguments) {
            Ok(request) => request,
            Err(reason) => {
                self.error = Some(reason);
                return Ok(false);
            }
        };
        self.request_improvement(request, connection)
    }

    pub(super) fn training(
        &mut self,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        match crate::training::command(arguments) {
            Ok(crate::training::Command::Request(request)) => {
                self.request_improvement(*request, connection)
            }
            Ok(crate::training::Command::Use(id)) => self.request_improvement(
                ImprovementCall::TrainingUse {
                    id,
                    target: format!("trained-{}", identifier(5)?),
                },
                connection,
            ),
            Ok(crate::training::Command::Export { id, path }) => {
                if self
                    .training_export
                    .as_ref()
                    .is_some_and(|(owner, _, _)| Some(owner) != self.session.as_ref())
                {
                    self.training_export = None;
                }
                if self.training_export.is_some() {
                    self.error = Some("A profile export is already pending.".into());
                    return Ok(false);
                }
                if self.request_improvement(ImprovementCall::TrainingExport { id }, connection)? {
                    if let Some(owner) = self.session.clone() {
                        self.training_export = Some((owner, id, path));
                    }
                    return Ok(true);
                }
                Ok(false)
            }
            Err(reason) => {
                self.error = Some(reason);
                Ok(false)
            }
        }
    }

    pub(super) fn request_improvement(
        &mut self,
        request: ImprovementCall,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        if self.mode == ConnectionMode::Attached {
            self.error = Some("Open Rexy locally to manage improvements.".into());
            return Ok(false);
        }
        if matches!(&request, ImprovementCall::DraftStatus { id } if self.improvement_poll.as_ref().is_some_and(|(owner, draft)| owner == &session && draft == id))
        {
            return Ok(true);
        }
        if matches!(&request, ImprovementCall::TrainingStatus { id } if self.training_poll.as_ref().is_some_and(|(owner, run)| owner == &session && run == id))
        {
            return Ok(true);
        }
        connection.send(Call::Improvement { session, request })?;
        Ok(true)
    }

    pub(super) fn receive_improvement(
        &mut self,
        session: &str,
        request: &ImprovementCall,
        value: &Value,
        connection: &Connection,
    ) -> io::Result<()> {
        let poll = self.take_improvement_poll(session, request);
        let training = self.take_training_poll(session, request);
        if self.session.as_deref() == Some(session)
            && poll.is_none_or(|id| self.watched_draft() == Some(id))
            && training.is_none_or(|id| self.watched_training() == Some(id))
        {
            self.improvement_reply(request, value, connection)?;
        }
        Ok(())
    }

    pub(super) fn improvement_reply(
        &mut self,
        request: &ImprovementCall,
        value: &Value,
        connection: &Connection,
    ) -> io::Result<()> {
        self.error = None;
        if let ImprovementCall::TrainingUse { id, .. } = request {
            if let Some(session) = value["training_session"].as_str() {
                self.open(session.to_owned(), connection)?;
                self.opening_training_profile = Some((session.to_owned(), *id));
            }
            return Ok(());
        }
        if let ImprovementCall::TrainingExport { id } = request {
            if self
                .training_export
                .as_ref()
                .is_some_and(|(owner, run, _)| Some(owner) == self.session.as_ref() && run == id)
            {
                if let Some((_, _, path)) = self.training_export.take() {
                    match crate::training::export(value, &path) {
                        Ok(()) => self.show_result(
                            "Training export",
                            format!("Saved profile.json and cases.json in {}", path.display()),
                        ),
                        Err(error) => self.show_result(
                            "Training export",
                            format!("Could not export to {}. {error}", path.display()),
                        ),
                    }
                }
            }
            return Ok(());
        }
        if let Some(text) = crate::training::summary(value) {
            let scroll = self
                .result
                .as_ref()
                .filter(|view| view.title == "Training")
                .map_or(0, |view| view.scroll);
            self.show_result("Training", text);
            if let Some(result) = &mut self.result {
                result.scroll = scroll;
                result.improvement_actions =
                    crate::improvements::Actions::for_reply(request, value);
            }
            return Ok(());
        }
        if let ImprovementCall::DismissSuggestion { id } = request {
            if self.improvement_suggestion == Some(*id) {
                self.improvement_suggestion = None;
            }
            self.result = None;
            return self.refresh(connection);
        }
        if value["suggestion"].is_object() {
            let (text, suggestion) = crate::improvements::suggestion_review(value)?;
            let scroll = self
                .result
                .as_ref()
                .filter(|view| {
                    view.suggestion
                        .as_ref()
                        .is_some_and(|previous| previous.id == suggestion.id)
                })
                .map_or(0, |view| view.scroll);
            self.result = Some(ResultView {
                choices: None,
                title: "Improvement suggestion",
                text,
                scroll,
                shares: Vec::new(),
                profile_cursor: None,
                suggestion: Some(suggestion),
                improvement_actions: crate::improvements::Actions::for_reply(request, value),
                task_source: None,
                task_edits: None,
                proposal: None,
            });
        } else {
            if let Some(text) = crate::improvements::draft_result(request, value) {
                self.show_result("Improvement draft", text);
            } else {
                self.show_result("Improvements", crate::improvements::result(value)?);
            }
            if let Some(result) = &mut self.result {
                result.improvement_actions =
                    crate::improvements::Actions::for_reply(request, value);
            }
        }
        Ok(())
    }

    pub(super) fn improvement_rejected(
        &mut self,
        session: &str,
        request: &ImprovementCall,
        error: rexy_protocol::RemoteError,
    ) {
        let poll = self.take_improvement_poll(session, request);
        let training = self.take_training_poll(session, request);
        if matches!(request, ImprovementCall::TrainingExport { id } if self.training_export.as_ref().is_some_and(|(owner, run, _)| owner == session && run == id))
        {
            self.training_export = None;
        }
        if self.session.as_deref() != Some(session)
            || poll.is_some_and(|id| self.watched_draft() != Some(id))
            || training.is_some_and(|id| self.watched_training() != Some(id))
        {
            return;
        }
        if training.is_some() {
            if let Some(result) = &mut self.result {
                result.improvement_actions.watched_training = None;
            }
        }
        if poll.is_some() {
            if let Some(result) = &mut self.result {
                result.improvement_actions.watched_draft = None;
                result.text = "Could not refresh the draft. Press R to try again.".into();
            }
        }
        self.error = Some(if error.code == -32601 {
            "This Rexy server does not support improvements.".into()
        } else {
            error.message
        });
    }
}
