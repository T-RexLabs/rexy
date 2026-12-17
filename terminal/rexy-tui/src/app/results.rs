//! Result screens: the text result view and task-result details.

use super::{App, ResultView, Unanswered, HISTORY_RESULTS_TITLE};
use crate::connection::Connection;
use crate::permissions::PROFILES;
use crossterm::{event::KeyCode, event::KeyEvent};
use rexy_protocol::{Call, ImprovementCall};
use std::io;

impl App {
    pub(super) fn result_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        let Some(result) = &mut self.result else {
            return Ok(());
        };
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
                KeyCode::Esc => self.result = self.return_result.take(),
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
            KeyCode::Esc => self.result = self.return_result.take(),
            KeyCode::Enter => {
                if let Some(item) = result.shares.get(usize::from(result.scroll)) {
                    connection.send(Call::SharedRead {
                        id: item.id.clone(),
                    })?;
                    self.return_result = self.result.take();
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
            title,
            text,
            scroll: 0,
            shares: Vec::new(),
            profile_cursor: None,
            suggestion: None,
            improvement_actions: crate::improvements::Actions::default(),
        });
    }

    pub(super) fn show_task_result(&mut self, arguments: &str) {
        let source = if arguments.is_empty() {
            self.tasks.last_key_value().map(|(source, _)| *source)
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
        let history = source.and_then(|source| self.tasks.get(&source));
        let text = history.map_or_else(
            || "No matching task in this session.".into(),
            crate::task_result::History::details,
        );
        self.show_result("Task details", text);
    }
}
