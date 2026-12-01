use crate::composer::Composer;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rexy_protocol::{QueueChange, QueuedPrompt};

#[derive(Default)]
pub(crate) struct Queue {
    pub(crate) rows: Vec<QueuedPrompt>,
    pub(crate) position: usize,
    pub(crate) editor: Option<Composer>,
    pub(crate) waiting: bool,
    pub(crate) failure: Option<String>,
    pub(crate) status: Option<&'static str>,
    pub(crate) stale: bool,
}

pub(crate) enum Action {
    None,
    Close,
    Refresh,
    UseDraft,
    Revise(QueueChange),
}

impl Queue {
    pub(crate) fn selected(&self) -> Option<&QueuedPrompt> {
        self.rows.get(self.position)
    }

    pub(crate) fn load(&mut self, rows: Vec<QueuedPrompt>) {
        self.position = self
            .selected()
            .and_then(|item| rows.iter().position(|row| row.ordinal == item.ordinal))
            .unwrap_or_else(|| self.position.min(rows.len().saturating_sub(1)));
        self.rows = rows;
        self.editor = None;
        self.waiting = false;
        self.failure = None;
        self.stale = false;
    }

    pub(crate) fn insert(&mut self, text: &str) {
        if self.waiting {
            return;
        }
        if let Some(editor) = &mut self.editor {
            self.failure = if editor.insert(text) {
                None
            } else {
                Some("A prompt can contain up to 4 KiB".into())
            };
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent, editor_width: u16) -> Action {
        if self.waiting {
            return Action::None;
        }
        if self.editor.is_some() {
            return self.edit_key(key, editor_width);
        }
        match key.code {
            KeyCode::Esc => return Action::Close,
            KeyCode::F(5) => return Action::Refresh,
            KeyCode::Delete if self.selected().is_some() => {
                return Action::Revise(QueueChange::Withdraw);
            }
            KeyCode::Enter => {
                if let Some(item) = self.selected() {
                    self.editor = Some(Composer::at_end(item.text.clone()));
                    self.failure = None;
                    self.status = None;
                    self.stale = false;
                }
            }
            KeyCode::Up => self.position = self.position.saturating_sub(1),
            KeyCode::Down => {
                self.position = (self.position + 1).min(self.rows.len().saturating_sub(1));
            }
            _ => {}
        }
        Action::None
    }

    fn edit_key(&mut self, key: KeyEvent, width: u16) -> Action {
        let Some(editor) = &mut self.editor else {
            return Action::None;
        };
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if matches!(key.code, KeyCode::Char('_' | '/'))
                && (key.modifiers - KeyModifiers::SHIFT) == KeyModifiers::CONTROL
            {
                editor.undo();
            }
            return Action::None;
        }
        match key.code {
            KeyCode::Esc => {
                self.editor = None;
                self.failure = None;
                self.stale = false;
            }
            KeyCode::Enter
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) =>
            {
                self.insert("\n");
            }
            KeyCode::F(6) if self.stale && !editor.text.trim().is_empty() => {
                return Action::UseDraft;
            }
            KeyCode::Enter if self.stale => {}
            KeyCode::Enter if !editor.text.trim().is_empty() => {
                return Action::Revise(QueueChange::Edit {
                    text: editor.text.clone(),
                });
            }
            KeyCode::Enter => self.failure = Some("Enter prompt text or press Esc".into()),
            KeyCode::Left => editor.left(),
            KeyCode::Right => editor.right(),
            KeyCode::Up => editor.move_wrapped(width, false),
            KeyCode::Down => editor.move_wrapped(width, true),
            KeyCode::Home => editor.home(),
            KeyCode::End => editor.end(),
            KeyCode::Backspace => editor.backspace(),
            KeyCode::Delete => editor.delete(),
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::ALT) => {
                self.failure = if editor.type_text(ch.encode_utf8(&mut [0; 4])) {
                    None
                } else {
                    Some("A prompt can contain up to 4 KiB".into())
                };
            }
            _ => {}
        }
        Action::None
    }
}
