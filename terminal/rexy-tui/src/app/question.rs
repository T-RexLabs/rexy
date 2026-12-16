//! A blocking question has its own editor so answering never replaces a draft.

use super::{identifier, App, Phase, Submission};
use crate::{composer, composer::Composer, connection::Connection};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rexy_protocol::{Call, Question};
use std::io;

pub(crate) struct Dock {
    pub(crate) sequence: i64,
    pub(crate) text: String,
    pub(crate) question: Question,
    pub(crate) selected: Option<usize>,
    pub(crate) answer: Option<Composer>,
    custom_draft: Option<Composer>,
    attempt: Option<(String, String)>,
}

impl Dock {
    pub(crate) fn new(sequence: i64, text: String, question: Question) -> Self {
        let answer = question.choices.is_empty().then(Composer::default);
        Self {
            sequence,
            text,
            question,
            selected: None,
            answer,
            custom_draft: None,
            attempt: None,
        }
    }

    fn select(&mut self, index: usize) -> Option<String> {
        if let Some(choice) = self.question.choices.get(index) {
            self.selected = Some(index);
            Some(choice.clone())
        } else {
            self.selected = Some(index);
            self.answer = Some(self.custom_draft.take().unwrap_or_default());
            None
        }
    }

    fn choice_key(&mut self, code: KeyCode) -> Option<String> {
        let last = self.question.choices.len();
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected =
                    Some(self.selected.map_or(
                        last,
                        |index| {
                            if index == 0 {
                                last
                            } else {
                                index - 1
                            }
                        },
                    ));
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = Some(self.selected.map_or(0, |index| (index + 1) % (last + 1)));
            }
            KeyCode::Enter => {
                return self.selected.and_then(|index| self.select(index));
            }
            KeyCode::Char(digit @ '1'..='5') => {
                let index = digit as usize - '1' as usize;
                if index <= last {
                    return self.select(index);
                }
            }
            _ => {}
        }
        None
    }
}

impl App {
    pub(crate) fn question_active(&self) -> bool {
        self.question.is_some()
            && self.phase == Phase::Ready
            && !self.replaying
            && !self.has_surface()
            && self.access_review.is_none()
    }

    pub(super) fn paste_answer(&mut self, text: &str) {
        if !self.sending_prompt() {
            if let Some(answer) = self.question.as_mut().and_then(|dock| dock.answer.as_mut()) {
                answer.type_text(&super::clean(text));
            }
        }
    }

    pub(super) fn question_key(
        &mut self,
        key: KeyEvent,
        connection: &Connection,
    ) -> io::Result<bool> {
        if matches!(
            key.code,
            KeyCode::F(_) | KeyCode::PageUp | KeyCode::PageDown
        ) || key.modifiers.contains(KeyModifiers::ALT)
            || (key.modifiers.contains(KeyModifiers::CONTROL) && !composer::is_word_erase(key))
        {
            return Ok(false);
        }
        if self.sending_prompt() {
            return Ok(true);
        }
        let Some(dock) = &mut self.question else {
            return Ok(false);
        };
        if key.code == KeyCode::Esc {
            if dock.answer.is_some() && !dock.question.choices.is_empty() {
                dock.custom_draft = dock.answer.take();
            } else {
                self.question = None;
                self.refresh_slash();
            }
            return Ok(true);
        }
        let answer = if let Some(editor) = &mut dock.answer {
            edit_answer(editor, key)
        } else {
            dock.choice_key(key.code)
        };
        if let Some(answer) = answer {
            self.send_question_answer(answer, connection)?;
        }
        Ok(true)
    }

    fn send_question_answer(&mut self, text: String, connection: &Connection) -> io::Result<()> {
        let (Some(dock), Some(session)) = (&mut self.question, self.session.clone()) else {
            return Ok(());
        };
        let id = match &dock.attempt {
            Some((id, previous)) if previous == &text => id.clone(),
            _ => identifier(16)?,
        };
        dock.attempt = Some((id.clone(), text.clone()));
        connection.send(Call::Send {
            session,
            message_id: id,
            text,
        })?;
        self.error = None;
        self.submission = Submission::SendingAnswer(dock.sequence);
        Ok(())
    }
}

fn edit_answer(editor: &mut Composer, key: KeyEvent) -> Option<String> {
    if composer::is_word_erase(key) {
        editor.erase_word();
        return None;
    }
    match key.code {
        KeyCode::Enter if !editor.text.trim().is_empty() => {
            return Some(editor.text.trim().to_owned());
        }
        KeyCode::Char(character) if !character.is_control() => {
            editor.type_text(character.encode_utf8(&mut [0; 4]));
        }
        KeyCode::Left => editor.left(),
        KeyCode::Right => editor.right(),
        KeyCode::Home => editor.home(),
        KeyCode::End => editor.end(),
        KeyCode::Backspace => editor.backspace(),
        KeyCode::Delete => editor.delete(),
        _ => {}
    }
    None
}
