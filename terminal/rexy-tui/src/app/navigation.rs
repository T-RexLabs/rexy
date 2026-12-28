//! Transcript navigation: search, turn jumps, scrolling, and clicks.

use super::{identifier, App, Line, LineKind, Unanswered};
use crate::{connection::Connection, history::Jump, history::Search};
use crossterm::{event::KeyCode, event::KeyEvent, event::KeyModifiers};
use rexy_protocol::Call;
use std::io;

impl App {
    pub(super) fn show_search(&mut self) {
        if self.session.is_some() {
            self.slash = None;
            self.search = Some(Search::new(self.cursor, self.searchable_through()));
        }
    }

    pub(super) fn searchable_through(&self) -> i64 {
        self.conversation
            .as_ref()
            .map_or(i64::MAX, |view| view.source_through)
    }

    pub(crate) fn context_message(&self, record: &rexy_protocol::ContextRecord) -> Option<&Line> {
        let kind = match record.kind.as_str() {
            "message" => LineKind::User,
            "model_output" => LineKind::Assistant,
            _ => return None,
        };
        self.transcript
            .iter()
            .find(|line| line.sequence == record.sequence && line.kind == kind)
    }

    pub(super) fn context_key(&mut self, key: KeyEvent) {
        let Some(context) = &self.context else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.context = None,
            KeyCode::Enter => {
                if let Some(line) = context
                    .selected()
                    .and_then(|record| self.context_message(record))
                {
                    self.jump_to(line.sequence);
                    self.context = None;
                }
            }
            _ => {
                if let Some(context) = &mut self.context {
                    context.move_selection(key.code);
                }
            }
        }
    }

    pub(super) fn jump_to(&mut self, sequence: i64) {
        if self.jump.is_none() && self.scroll == 0 {
            self.scroll_height = self.viewport.height;
        }
        self.jump = Some(Jump {
            sequence,
            offset: 0,
        });
        self.scroll_through = self.cursor;
        self.scroll = 0;
        self.scroll_draft = None;
        self.return_palette = None;
        self.status = None;
    }

    pub(super) fn navigate_turn(&mut self, next: bool) {
        let through = if self.jump.is_some() || self.scroll != 0 {
            self.scroll_through
        } else {
            self.cursor
        };
        let boundary = through.min(self.searchable_through());
        let current = self.jump.as_ref().map(|jump| jump.sequence);
        let mut prompts = self
            .transcript
            .iter()
            .filter(|line| line.kind == LineKind::User && line.sequence <= boundary);
        let target = if next {
            current.and_then(|sequence| prompts.find(|line| line.sequence > sequence))
        } else {
            prompts.rfind(|line| current.is_none_or(|sequence| line.sequence < sequence))
        };
        if let Some(line) = target {
            self.jump_to(line.sequence);
            self.scroll_through = through;
        } else if next {
            self.follow_latest();
        }
    }

    pub(super) fn follow_latest(&mut self) {
        self.jump = None;
        self.older.want_page = false;
        self.scroll = 0;
        self.scroll_draft = None;
    }

    pub(crate) fn latest_hint(&self) -> Option<&'static str> {
        if (self.scroll == 0 && self.jump.is_none()) || self.has_surface() {
            return None;
        }
        let new_reply = self
            .transcript
            .iter()
            .rev()
            .take_while(|line| line.sequence > self.scroll_through)
            .any(|line| line.kind == LineKind::Assistant);
        if new_reply {
            Some("New reply · Ctrl+End Latest")
        } else if self.draft.is_some() {
            Some("Reply streaming · Ctrl+End Latest")
        } else {
            self.scroll_draft
                .as_ref()
                .map(|_| "Earlier draft · Ctrl+End Latest")
        }
    }

    pub(crate) fn click_transcript(
        &mut self,
        column: u16,
        row: u16,
        connection: &Connection,
    ) -> io::Result<()> {
        if let Some(review) = self.inline.as_mut() {
            if self.viewport.review_target.as_ref() == Some(&review.target) {
                if let Some(index) = self
                    .viewport
                    .review_buttons
                    .iter()
                    .position(|rect| rect.contains((column, row).into()))
                {
                    review.selected = Some(index);
                }
            }
            return Ok(());
        }
        if self.has_surface() || self.access_review.is_some() {
            return Ok(());
        }
        if self
            .viewport
            .agents
            .is_some_and(|area| area.contains((column, row).into()))
        {
            self.delegation_command(crate::actions::Action::Children, "", connection)?;
            return Ok(());
        }
        if self
            .viewport
            .pending
            .is_some_and(|area| area.contains((column, row).into()))
        {
            return self.open_pending(connection);
        }
        if self
            .viewport
            .goal
            .into_iter()
            .chain(self.viewport.progress)
            .any(|area| area.contains((column, row).into()))
        {
            self.roadmap_command("", connection)?;
        } else if let Some(id) = self.viewport.edit_at(column, row) {
            self.open_applied_edit(id, connection)?;
        } else if let Some(sequence) = self.viewport.summary_at(column, row) {
            self.activity.toggle_summary(sequence);
        } else if let Some(turn) = self.viewport.activity_at(column, row) {
            self.toggle_activity(turn, connection)?;
        } else if let Some(source) = self.viewport.task_at(column, row) {
            self.run_builtin("task-result", &source.to_string(), connection)?;
        } else if let Some(sequence) = self.viewport.command_at(column, row) {
            if let Some(expanded) = self
                .transcript
                .iter_mut()
                .find(|line| line.sequence == sequence)
                .and_then(|line| line.command_expanded.as_mut())
            {
                *expanded = !*expanded;
            }
        } else if let Some(path) = self.viewport.file_at(column, row) {
            self.open_file = Some(path.to_owned());
        }
        Ok(())
    }

    pub(crate) fn scroll_wheel(&mut self, down: bool) {
        if let Some(review) = self.inline.as_mut() {
            review.scroll(down, 3);
        } else if self.session.is_some() && !self.has_surface() && self.access_review.is_none() {
            self.scroll_transcript(down, 3);
        }
    }

    pub(super) fn scroll_transcript(&mut self, down: bool, rows: usize) {
        if let Some(jump) = &mut self.jump {
            let rows = isize::try_from(rows).unwrap_or(isize::MAX);
            jump.offset = jump.offset.saturating_add(if down { rows } else { -rows });
        } else if down {
            self.scroll = self.scroll.saturating_sub(rows);
            if self.scroll == 0 {
                self.follow_latest();
            }
        } else {
            if self.scroll == 0 {
                self.scroll_through = self.cursor;
                self.scroll_height = self.viewport.height;
                // Freeze the transient tail along with the saved event boundary.
                self.scroll_draft.clone_from(&self.draft);
            }
            self.scroll = self.scroll.saturating_add(rows);
            self.older.retry();
            self.older.want_page = true;
        }
    }

    pub(super) fn search_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        if self.unanswered.contains(&Unanswered::Open) {
            return Ok(());
        }
        let Some(search) = &mut self.search else {
            return Ok(());
        };
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('b') {
            let reply = search.matches(&self.transcript).nth(search.position);
            if let Some(line) = reply.filter(|line| matches!(line.kind, LineKind::Assistant)) {
                if let Some(session) = self.session.clone() {
                    let target = format!("session-{}", identifier(8)?);
                    connection.send(Call::SessionFork {
                        session,
                        through: line.sequence,
                        target,
                    })?;
                    self.error = None;
                    self.unanswered.insert(Unanswered::Open);
                }
            }
            return Ok(());
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Ok(());
        }
        match key.code {
            KeyCode::Esc => self.search = None,
            KeyCode::Enter => {
                let selected = search.matches(&self.transcript).nth(search.position);
                if let Some(line) = selected {
                    self.jump_to(line.sequence);
                    self.search = None;
                }
            }
            _ => {
                let count = match key.code {
                    KeyCode::Down | KeyCode::PageDown => search.matches(&self.transcript).count(),
                    _ => 0,
                };
                search.key(key.code, count);
            }
        }
        Ok(())
    }
}
