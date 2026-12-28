//! Result screens: the text result view and task-result details.

use super::{App, LineKind, ResultView, Unanswered, HISTORY_RESULTS_TITLE};
use crate::connection::Connection;
use crate::permissions::PROFILES;
use crossterm::{event::KeyCode, event::KeyEvent};
use rexy_protocol::{Call, EditState, ImprovementCall, TaskEdits};
use std::io;

const TASK_EDIT_TITLE: &str = "Task edits · Recorded links only · F3 for session edits";

pub(crate) struct TaskEditPage {
    pub(crate) data: Option<TaskEdits>,
    pending: Option<PageRequest>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PageRequest {
    Latest,
    Before(i64),
}

impl App {
    pub(super) fn result_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        let Some(result) = &mut self.result else {
            return Ok(());
        };
        if result.choices.is_some() {
            return self.choice_key(key, connection);
        }
        if let Some(decision) = result
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.decision(self.session.as_deref(), key))
        {
            connection.send(decision)?;
            self.result = self.result_stack.pop();
            return Ok(());
        }
        if result.task_edits.is_some() {
            return self.task_edit_key(key.code, connection);
        }
        if let Some(source) = result.task_source {
            if matches!(key.code, KeyCode::Char('e' | 's' | 'c')) {
                return self.task_link(source, key.code, connection);
            }
        }
        if let Some(cursor) = &mut result.profile_cursor {
            match key.code {
                KeyCode::Up => *cursor = cursor.saturating_sub(1),
                KeyCode::Down => *cursor = (*cursor + 1).min(PROFILES.len() - 1),
                KeyCode::Enter => {
                    let profile = PROFILES[*cursor].0;
                    if Some(profile) != self.permission_profile
                        && !self.unanswered.contains(&Unanswered::PermissionChange)
                        && self.permissions(profile.name(), connection)?
                    {
                        self.error = None;
                        self.unanswered.insert(Unanswered::PermissionChange);
                    }
                    return Ok(());
                }
                KeyCode::F(2) => self.commands.open(),
                KeyCode::Esc => self.result = self.result_stack.pop(),
                KeyCode::PageUp => result.scroll = result.scroll.saturating_sub(8),
                KeyCode::PageDown => result.scroll = result.scroll.saturating_add(8),
                _ => {}
            }
            return Ok(());
        }
        if result.title == HISTORY_RESULTS_TITLE && !self.history_findings.is_empty() {
            return self.history_result_key(key, connection);
        }
        if let Some(suggestion) = &result.suggestion {
            let id = suggestion.id;
            let request = match key.code {
                KeyCode::Char('d' | 'D') => Some(ImprovementCall::DismissSuggestion { id }),
                KeyCode::Char('r' | 'R') | KeyCode::F(6) => {
                    Some(ImprovementCall::ReviewSuggestion { id })
                }
                KeyCode::Enter if suggestion.can_draft => {
                    Some(ImprovementCall::DraftSuggestion { id })
                }
                _ => None,
            };
            if let Some(request) = request {
                return self.request_improvement(request, connection).map(|_| ());
            }
        }
        if let Some(request) = result.improvement_actions.request(key.code) {
            return self.request_improvement(request, connection).map(|_| ());
        }
        match key.code {
            KeyCode::Esc => self.result = self.result_stack.pop(),
            KeyCode::Enter => {
                if let Some(item) = result.shares.get(usize::from(result.scroll)) {
                    connection.send(Call::SharedRead {
                        id: item.id.clone(),
                    })?;
                    self.result_stack.extend(self.result.take());
                }
            }
            KeyCode::Down | KeyCode::PageDown => {
                let step = if key.code == KeyCode::Down { 1 } else { 8 };
                let next = result.scroll.saturating_add(step);
                result.scroll = if result.shares.is_empty() {
                    next
                } else {
                    next.min(u16::try_from(result.shares.len() - 1).unwrap_or(u16::MAX))
                };
            }
            KeyCode::Up => result.scroll = result.scroll.saturating_sub(1),
            KeyCode::PageUp => result.scroll = result.scroll.saturating_sub(8),
            _ => {}
        }
        Ok(())
    }

    pub(super) fn show_result(&mut self, title: &'static str, text: String) {
        self.result = Some(ResultView {
            choices: None,
            title,
            text,
            scroll: 0,
            shares: Vec::new(),
            profile_cursor: None,
            suggestion: None,
            improvement_actions: crate::improvements::Actions::default(),
            task_source: None,
            task_edits: None,
            proposal: None,
        });
    }

    pub(super) fn show_task_result(&mut self, arguments: &str) {
        let source = if arguments.is_empty() {
            let latest_message = self
                .transcript
                .iter()
                .rev()
                .find(|line| line.kind == LineKind::User)
                .map(|line| line.sequence);
            latest_message.max(self.tasks.keys().next_back().copied())
        } else {
            arguments.parse().ok()
        };
        self.open_task_result(source);
    }

    pub(crate) fn task_updates_at(
        &self,
        through: i64,
    ) -> impl Iterator<Item = (i64, &rexy_protocol::TaskUpdate)> {
        self.tasks
            .values()
            .filter_map(move |history| history.update_at(through))
    }

    pub(super) fn open_task_result(&mut self, source: Option<i64>) {
        let Some(source) = source else {
            self.show_result("Task details", "No matching task in this session.".into());
            return;
        };
        let text = if let Some(history) = self.tasks.get(&source) {
            history.details()
        } else if let Some(message) = self
            .transcript
            .iter()
            .find(|line| line.sequence == source && line.kind == LineKind::User)
        {
            format!("Request #{source}\n\n{}", message.text)
        } else {
            self.show_result("Task details", "No matching task in this session.".into());
            return;
        };
        self.show_result("Task details", text);
        if let Some(view) = &mut self.result {
            view.task_source = Some(source);
        }
    }

    fn task_link(&mut self, source: i64, key: KeyCode, connection: &Connection) -> io::Result<()> {
        match key {
            KeyCode::Char('e') => self.open_task_edits(source, connection)?,
            KeyCode::Char('c') => self.commands.open(),
            KeyCode::Char('s') => {
                self.delegation_command(crate::actions::Action::Children, "", connection)?;
                self.result_stack.extend(self.result.take());
            }
            _ => {}
        }
        Ok(())
    }

    fn open_task_edits(&mut self, source: i64, connection: &Connection) -> io::Result<()> {
        let Some(session) = self.session.clone() else {
            return Ok(());
        };
        connection.send(Call::TaskEdits {
            session,
            source,
            before: None,
        })?;
        self.result_stack.extend(self.result.take());
        self.show_result(TASK_EDIT_TITLE, "Loading recorded edits…".into());
        if let Some(view) = &mut self.result {
            view.task_source = Some(source);
            view.task_edits = Some(TaskEditPage {
                data: None,
                pending: Some(PageRequest::Latest),
            });
        }
        Ok(())
    }

    fn task_edit_key(&mut self, key: KeyCode, connection: &Connection) -> io::Result<()> {
        let Some(view) = &mut self.result else {
            return Ok(());
        };
        let Some(page) = &mut view.task_edits else {
            return Ok(());
        };
        if key == KeyCode::Esc {
            self.result = self.result_stack.pop();
            return Ok(());
        }
        if key == KeyCode::F(3) {
            self.edits.open();
            return Ok(());
        }
        let Some(data) = &page.data else {
            return Ok(());
        };
        let selected = data.edits.get(usize::from(view.scroll));
        match key {
            KeyCode::Up => view.scroll = view.scroll.saturating_sub(1),
            KeyCode::Down => {
                if usize::from(view.scroll) + 1 < data.edits.len() {
                    view.scroll += 1;
                }
            }
            KeyCode::Enter => {
                if let Some(edit) = selected {
                    let action = self.edits.open_task_edit(edit.clone());
                    self.edit_action(action, connection)?;
                }
            }
            KeyCode::Char('r') => {
                if let Some(edit) = selected.filter(|edit| edit.state == EditState::Applied) {
                    let id = edit.id.to_string();
                    self.revert_edit(&id, connection)?;
                }
            }
            KeyCode::Char('n') if page.pending.is_none() => {
                if let (Some(session), Some(source), Some(before)) =
                    (self.session.clone(), view.task_source, data.before)
                {
                    connection.send(Call::TaskEdits {
                        session,
                        source,
                        before: Some(before),
                    })?;
                    page.pending = Some(PageRequest::Before(before));
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn task_edits_reply(
        &mut self,
        session: &str,
        source: i64,
        before: Option<i64>,
        reply: Result<serde_json::Value, String>,
    ) -> io::Result<()> {
        if self.session.as_deref() != Some(session) {
            return Ok(());
        }
        let Some(view) = self
            .result
            .as_mut()
            .filter(|view| view.task_source == Some(source))
        else {
            return Ok(());
        };
        let request = before.map_or(PageRequest::Latest, PageRequest::Before);
        let Some(page) = view
            .task_edits
            .as_mut()
            .filter(|page| page.pending == Some(request))
        else {
            return Ok(());
        };
        page.pending = None;
        match reply {
            Ok(value) => {
                page.data = Some(serde_json::from_value(value)?);
                view.scroll = 0;
                view.text = "No edits have recorded attribution to this task. Older or unassociated edits are not included.".into();
            }
            Err(message) if page.data.is_none() => view.text = message,
            Err(message) => self.error = Some(message),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{Input, Phase},
        connection::Notice,
        ui::Ui,
    };
    use crossterm::event::KeyModifiers;
    use serde_json::json;

    #[test]
    fn task_edits_open_the_selected_diff_and_only_prepare_reversal() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.session = Some("session".into());
        app.events(
            serde_json::from_value(json!({
                "through": 13, "more": false, "paused": false, "edits": [], "commands": [],
                "events": [
                    {"sequence":12,"kind":"user","message_id":"edit","text":"Edit the notes"},
                    {"sequence":13,"kind":"assistant","text":"Done"}
                ]
            }))?,
            &connection,
        )?;
        app.show_task_result("13");
        assert_eq!(app.result.take().and_then(|view| view.task_source), None);
        app.show_task_result("12");
        assert!(app
            .result
            .take()
            .is_some_and(|view| view.text.contains("Edit the notes")));
        app.show_task_result("");
        let press = |app: &mut App, code| {
            app.input(
                Input::Key(KeyEvent::new(code, KeyModifiers::NONE)),
                &connection,
            )
        };

        press(&mut app, KeyCode::Char('e'))?;
        let request = calls.try_recv().map_err(io::Error::other)?;
        assert!(
            matches!(request, Call::TaskEdits { ref session, source: 12, before: None } if session == "session")
        );
        let page = json!({"edits": [
            {"id": 8, "path": "first.txt", "digest": "first", "state": "pending"},
            {"id": 7, "path": "second.txt", "digest": "second", "state": "applied"}
        ], "before": 7});
        app.notice(
            Notice::Reply(
                Call::TaskEdits {
                    session: "session".into(),
                    source: 11,
                    before: None,
                },
                page.clone(),
            ),
            &connection,
        )?;
        press(&mut app, KeyCode::Enter)?;
        assert!(calls.try_recv().is_err());

        app.notice(Notice::Reply(request, page), &connection)?;
        press(&mut app, KeyCode::Char('r'))?;
        assert!(calls.try_recv().is_err());
        press(&mut app, KeyCode::Down)?;
        press(&mut app, KeyCode::Enter)?;
        assert!(
            matches!(calls.try_recv().map_err(io::Error::other)?, Call::EditDiff { id: 7, session } if session == "session")
        );
        press(&mut app, KeyCode::Esc)?;
        assert!(!app.edits.visible);
        assert_eq!(
            app.result.as_ref().map(|view| view.title),
            Some(TASK_EDIT_TITLE)
        );

        press(&mut app, KeyCode::Char('r'))?;
        assert!(
            matches!(calls.try_recv().map_err(io::Error::other)?, Call::EditRevert { id: 7, session, .. } if session == "session")
        );
        assert!(calls.try_recv().is_err());
        press(&mut app, KeyCode::Esc)?;
        assert_eq!(
            app.result.as_ref().and_then(|view| view.task_source),
            Some(12)
        );
        Ok(())
    }
}
