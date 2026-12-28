//! Workspace history results: their keys and search replies.

use super::{App, HISTORY_RESULTS_TITLE};
use crate::{actions::Action, connection::Connection};
use crossterm::{event::KeyCode, event::KeyEvent};
use rexy_protocol::Call;
use serde_json::Value;
use std::{fmt::Write as _, io};

impl App {
    pub(super) fn history_result_key(
        &mut self,
        key: KeyEvent,
        connection: &Connection,
    ) -> io::Result<()> {
        let Some(view) = &mut self.result else {
            return Ok(());
        };
        match key.code {
            KeyCode::Esc => self.result = None,
            KeyCode::Down | KeyCode::PageDown => {
                let step = if key.code == KeyCode::Down { 1 } else { 8 };
                let last = u16::try_from(self.history_findings.len().saturating_sub(1))
                    .unwrap_or(u16::MAX);
                view.scroll = view.scroll.saturating_add(step).min(last);
            }
            KeyCode::Up | KeyCode::PageUp => {
                let step = if key.code == KeyCode::Up { 1 } else { 8 };
                view.scroll = view.scroll.saturating_sub(step);
            }
            KeyCode::Enter | KeyCode::F(5) => {
                let number = (usize::from(view.scroll) + 1).to_string();
                let action = if key.code == KeyCode::Enter {
                    Action::OpenFinding
                } else {
                    Action::SendFinding
                };
                if self.workspace_history_call(action, &number, connection)? {
                    let previous = self.result.take();
                    if key.code == KeyCode::Enter {
                        self.result_stack.extend(previous);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn history_search_reply(&mut self, call: &Call, result: Value) -> io::Result<()> {
        match call {
            Call::HistorySearch { session, .. } if self.session.as_ref() == Some(session) => {
                let results: rexy_protocol::HistoryResults = serde_json::from_value(result)?;
                self.history_findings = results.findings;
                self.result_stack.clear();
                self.show_result(
                    HISTORY_RESULTS_TITLE,
                    "No matching workspace history.".into(),
                );
                if results.partial {
                    self.local_notice("Some workspace history could not be searched.".into());
                }
            }
            Call::HistoryRead { session, .. } if self.session.as_ref() == Some(session) => {
                let item: rexy_protocol::HistoryFinding = serde_json::from_value(result)?;
                let mut detail = format!(
                    "{} · {} · {}\n{}\n\n{}",
                    item.workspace_path,
                    item.source.session,
                    item.source.record,
                    item.reason,
                    item.excerpt
                );
                if let Some(git) = item.git {
                    let branch = git["branch"].as_str().unwrap_or("detached HEAD");
                    let head = git["head"].as_str().unwrap_or("unknown commit");
                    let root = git["root"].as_str().unwrap_or(".");
                    let _ = write!(detail, "\n\n{root} · {branch} · {head}");
                }
                self.show_result("Related finding", detail);
            }
            Call::HistorySend { session, .. } if self.session.as_ref() == Some(session) => {
                self.local_notice(if result["added"] == true {
                    "Related finding queued for this session.".into()
                } else {
                    "This finding is already in the session.".into()
                });
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn workspace_history_call(
        &mut self,
        action: Action,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        let call = if matches!(action, Action::WorkspaceHistory) {
            if arguments.is_empty() {
                self.error = Some("Use /search-history QUERY.".into());
                return Ok(false);
            }
            self.history_findings.clear();
            Call::HistorySearch {
                session,
                query: rexy_protocol::HistoryQuery {
                    query: arguments.into(),
                    repository: None,
                    session: None,
                    kind: None,
                },
            }
        } else {
            let finding = arguments
                .parse::<usize>()
                .ok()
                .and_then(|number| number.checked_sub(1))
                .and_then(|index| self.history_findings.get(index));
            let Some(finding) = finding else {
                self.error = Some("Enter a result number from /search-history.".into());
                return Ok(false);
            };
            let source = finding.source.clone();
            if matches!(action, Action::SendFinding) {
                Call::HistorySend { session, source }
            } else {
                Call::HistoryRead { session, source }
            }
        };
        connection.send(call)?;
        Ok(true)
    }
}
