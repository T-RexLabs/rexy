//! The activity screen: its keys and tool-output requests.

use super::App;
use crate::connection::Connection;
use crossterm::{event::KeyCode, event::KeyEvent, event::KeyModifiers};
use rexy_protocol::Call;
use serde_json::Value;
use std::io;

impl App {
    pub(super) fn activity_key(
        &mut self,
        key: KeyEvent,
        connection: &Connection,
    ) -> io::Result<()> {
        let Some(position) = self.activity.position else {
            return Ok(());
        };
        let code = if key.code == KeyCode::Char('t') && key.modifiers == KeyModifiers::CONTROL {
            KeyCode::Esc
        } else {
            key.code
        };
        self.activity.output_request = None;
        match code {
            KeyCode::Up => {
                self.activity.position = Some(position.saturating_sub(1));
                self.activity.detail_offset = 0;
            }
            KeyCode::Down => {
                let last = self.activity.turns(i64::MAX).len().saturating_sub(1);
                self.activity.position = Some((position + 1).min(last));
                self.activity.detail_offset = 0;
            }
            KeyCode::PageUp => {
                self.activity.detail_offset = self.activity.detail_offset.saturating_sub(1);
            }
            KeyCode::PageDown => {
                let turns = self.activity.turns(i64::MAX);
                if let Some(turn) = turns
                    .get(position)
                    .filter(|turn| self.activity.is_expanded(turn.id))
                {
                    let last = turn.details().len().saturating_sub(1);
                    self.activity.detail_offset = (self.activity.detail_offset + 1).min(last);
                }
            }
            KeyCode::Enter => {
                if let Some(id) = self
                    .activity
                    .turns(i64::MAX)
                    .get(position)
                    .map(|turn| turn.id)
                {
                    self.activity.toggle_turn(id);
                    self.activity.detail_offset = 0;
                }
            }
            KeyCode::Char('o' | 'O')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                let turns = self.activity.turns(i64::MAX);
                let selected = turns
                    .get(position)
                    .filter(|turn| self.activity.is_expanded(turn.id));
                let output = selected.and_then(|turn| {
                    turn.details()
                        .get(self.activity.detail_offset)
                        .and_then(|detail| detail.output)
                });
                if let (Some(session), Some(sequence)) = (self.session.clone(), output) {
                    connection.send(Call::ToolOutput { session, sequence })?;
                    self.activity.output_request = Some(sequence);
                }
            }
            KeyCode::Esc => {
                self.activity.position = None;
                self.palette = self.return_palette.take();
                if self.palette.is_none() {
                    self.refresh_slash();
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn accept_tool_output(&mut self, session: &str, sequence: i64) -> bool {
        if self.session.as_deref() == Some(session)
            && self.activity.position.is_some()
            && self.activity.output_request == Some(sequence)
        {
            self.activity.output_request = None;
            return true;
        }
        false
    }

    pub(super) fn tool_output_reply(
        &mut self,
        session: &str,
        sequence: i64,
        result: Value,
    ) -> io::Result<()> {
        if self.accept_tool_output(session, sequence) {
            let output = serde_json::from_value(result)?;
            self.show_result("Recorded tool output", output);
        }
        Ok(())
    }

    pub(super) fn show_activity(&mut self) {
        self.activity.detail_offset = 0;
        self.activity.position = Some(self.activity.turns(i64::MAX).len().saturating_sub(1));
    }
}
