//! The prompt queue: its screen, keys, and replies.

use super::App;
use crate::{connection::Connection, queue::Action as QueueAction, queue::Queue};
use crossterm::event::KeyEvent;
use rexy_protocol::Call;
use serde_json::Value;
use std::io;

impl App {
    pub(super) fn show_queue(&mut self, connection: &Connection) -> io::Result<()> {
        if let Some(session) = self.session.clone() {
            connection.send(Call::SessionQueue { session })?;
            self.slash = None;
            self.queue = Some(Queue {
                waiting: true,
                ..Queue::default()
            });
        }
        Ok(())
    }

    pub(super) fn queue_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        let (Some(queue), Some(session)) = (&mut self.queue, &self.session) else {
            return Ok(());
        };
        let call = match queue.key(key, self.queue_editor_width) {
            QueueAction::None => return Ok(()),
            QueueAction::Close => {
                self.queue = None;
                return Ok(());
            }
            QueueAction::Refresh => Call::SessionQueue {
                session: session.clone(),
            },
            QueueAction::UseDraft => {
                self.use_queue_draft();
                return Ok(());
            }
            QueueAction::Revise(change) => {
                let Some(row) = queue.selected() else {
                    return Ok(());
                };
                Call::QueueRevise {
                    session: session.clone(),
                    ordinal: row.ordinal,
                    revision: row.revision,
                    change,
                }
            }
        };
        connection.send(call)?;
        queue.waiting = true;
        queue.failure = None;
        queue.status = None;
        Ok(())
    }

    pub(super) fn use_queue_draft(&mut self) {
        if self.sending_prompt() {
            return;
        }
        if let Some(editor) = self.queue.take().and_then(|queue| queue.editor) {
            self.restore_command_draft();
            if self.composer.text.is_empty() {
                self.composer = editor;
            } else {
                self.composer
                    .replace(0..self.composer.text.len(), &editor.text);
            }
            self.return_palette = None;
            self.refresh_slash();
            self.local_notice("Queued edit moved to the composer.".into());
        }
    }

    pub(super) fn queue_reply(
        &mut self,
        call: Call,
        result: Value,
        connection: &Connection,
    ) -> io::Result<()> {
        let (session, status) = match call {
            Call::SessionQueue { session } => (session, None),
            Call::QueueRevise {
                session, change, ..
            } => {
                let label = match change {
                    rexy_protocol::QueueChange::Edit { .. } => "Prompt updated",
                    rexy_protocol::QueueChange::Withdraw => "Prompt withdrawn",
                };
                (session, Some(label))
            }
            _ => return Ok(()),
        };
        if self.session.as_ref() == Some(&session) {
            if let Some(queue) = &mut self.queue {
                let rows = serde_json::from_value(result)?;
                if let Some(status) = status {
                    queue.load(rows);
                    queue.status = Some(status);
                } else {
                    queue.refresh(rows);
                }
            }
            self.refresh(connection)?;
        }
        Ok(())
    }
}
