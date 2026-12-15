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

    pub(crate) fn refresh(&mut self, rows: Vec<QueuedPrompt>) {
        let Some(editor) = self.editor.take() else {
            self.load(rows);
            self.status = None;
            return;
        };
        let was_stale = self.stale;
        let (same_revision, same_text) = self
            .selected()
            .and_then(|previous| {
                let row = rows.iter().find(|row| row.ordinal == previous.ordinal)?;
                Some((row.revision == previous.revision, row.text == editor.text))
            })
            .unwrap_or_default();
        self.load(rows);
        self.status = None;

        if !was_stale && !same_revision && same_text {
            self.status = Some("Prompt updated");
            return;
        }
        self.editor = Some(editor);
        self.stale = was_stale || !same_revision;
        if self.stale {
            self.failure =
                Some("The queued prompt changed or was delivered. Your edit is still here.".into());
        }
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
        if crate::composer::is_line_break(key) {
            self.insert("\n");
            return Action::None;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn row(ordinal: i64, revision: i64, text: &str) -> QueuedPrompt {
        QueuedPrompt {
            ordinal,
            revision,
            text: text.into(),
            deferred: false,
        }
    }

    fn editing() -> Queue {
        Queue {
            rows: vec![row(10, 0, "original")],
            editor: Some(Composer::from_draft("my edit".into(), 2)),
            ..Queue::default()
        }
    }

    #[test]
    fn ctrl_j_inserts_a_line_break_without_saving_the_queued_prompt() {
        let mut queue = editing();
        let ctrl_j = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL);
        assert!(matches!(queue.key(ctrl_j, 80), Action::None));
        assert_eq!(
            queue.editor.as_ref().map(|editor| editor.text.as_str()),
            Some("my\n edit")
        );
        assert!(matches!(
            queue.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 80),
            Action::Revise(QueueChange::Edit { text }) if text == "my\n edit"
        ));
    }

    #[test]
    fn refresh_retains_an_edit_and_cursor_on_the_same_revision() {
        let mut queue = editing();
        queue.refresh(vec![row(4, 0, "earlier"), row(10, 0, "original")]);

        assert_eq!(queue.selected().map(|row| row.ordinal), Some(10));
        assert_eq!(
            queue
                .editor
                .as_ref()
                .map(|editor| (editor.text.as_str(), editor.cursor)),
            Some(("my edit", 2))
        );
        assert!(!queue.stale);
    }

    #[test]
    fn refresh_recognizes_a_saved_revision_when_its_reply_was_lost() {
        let mut queue = editing();
        queue.refresh(vec![row(10, 1, "my edit")]);

        assert!(queue.editor.is_none());
        assert_eq!(queue.status, Some("Prompt updated"));
    }

    #[test]
    fn refresh_cannot_apply_a_stale_edit_to_another_prompt() {
        let mut queue = editing();
        queue.refresh(vec![row(10, 1, "another edit")]);
        assert!(queue.stale);

        for _ in 0..2 {
            queue.refresh(vec![row(11, 0, "next prompt")]);
            assert!(queue.stale);
            assert!(matches!(
                queue.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 80),
                Action::None
            ));
        }
        assert!(matches!(
            queue.key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE), 80),
            Action::UseDraft
        ));
    }
}
