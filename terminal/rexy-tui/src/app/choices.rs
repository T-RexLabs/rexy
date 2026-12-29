//! Pick a session setting, inspect a child, or answer without touching the draft.
use super::{
    commands::{DELEGATION_CHOICES, VERIFICATION_CHOICES},
    App,
};
use crate::{actions::Action, composer::Composer, connection::Connection};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rexy_protocol::{Call, Question, WorkspaceMode};
use std::io;

pub(crate) struct Row {
    pub(crate) label: String,
    pub(crate) detail: String,
}

pub(crate) enum Panel {
    Setting(Action, Vec<Row>),
    Children(Vec<super::delegation::Child>),
    ConfirmCancel(Box<Call>),
    SendDraft {
        sequence: i64,
        can_answer: bool,
    },
    Answer {
        sequence: i64,
        options: Vec<String>,
        editor: Option<Composer>,
    },
    File {
        path: Option<String>,
        editor: Composer,
    },
}

const MODES: [(WorkspaceMode, &str); 3] = [
    (
        WorkspaceMode::Work,
        "Allow changes under session permissions",
    ),
    (WorkspaceMode::ReadOnly, "Inspect without changing files"),
    (WorkspaceMode::Plan, "Prepare a plan without changing files"),
];

impl Panel {
    pub(crate) fn hints(&self, index: usize) -> &'static str {
        match self {
            Self::Setting(..) => "↑↓ Move  Enter Apply  Esc Back",
            Self::Children(children) => match children.get(index) {
                Some(child) if child.can_review() => "Enter Inspect  P Review patch  Esc Back",
                Some(child) if child.has_patch() => "Enter Inspect  P View patch  Esc Back",
                Some(child) if child.can_cancel() => "Enter Inspect  C Cancel agent  Esc Back",
                _ => "↑↓ Move  Enter Inspect  Esc Back",
            },
            Self::ConfirmCancel(_) => "Y Cancel agent  Esc Back",
            Self::SendDraft { .. } => "↑↓ Move  Enter Send  Esc Back",
            Self::Answer {
                editor: None,
                options,
                ..
            } if index < options.len() => "Press a number or Enter  Type a reply  Esc Later",
            Self::Answer { editor: None, .. } => "↑↓ Move  Enter Write answer  Esc Later",
            Self::Answer { options, .. } if options.is_empty() => "Enter Send answer  Esc Later",
            Self::Answer { .. } => "Enter Send answer  Esc Back",
            Self::File { path: None, .. } => "Enter Next  Esc Back",
            Self::File { .. } => "Enter Check file  Esc Back",
        }
    }

    pub(crate) fn rows(&self) -> Vec<(String, String)> {
        match self {
            Self::Children(children) => {
                children.iter().map(super::delegation::Child::row).collect()
            }
            Self::Setting(_, rows) => rows
                .iter()
                .map(|row| (row.label.clone(), row.detail.clone()))
                .collect(),
            Self::SendDraft { can_answer, .. } => {
                let mut rows = Vec::new();
                if *can_answer {
                    rows.push(("Answer the question".into(), String::new()));
                }
                rows.push(("Replace request with this message".into(), String::new()));
                rows
            }
            Self::Answer { options, .. } => options
                .iter()
                .cloned()
                .chain(std::iter::once("Write another answer".into()))
                .enumerate()
                .map(|(index, s)| (format!("{}. {s}", index + 1), String::new()))
                .collect(),
            Self::File { .. } | Self::ConfirmCancel(_) => Vec::new(),
        }
    }

    pub(crate) fn editor(&self) -> Option<&Composer> {
        match self {
            Self::Answer { editor, .. } => editor.as_ref(),
            Self::File { editor, .. } => Some(editor),
            _ => None,
        }
    }
}

impl App {
    pub(super) fn show_choices(
        &mut self,
        title: &'static str,
        text: String,
        panel: Panel,
        selected: usize,
    ) {
        self.show_result(title, text);
        if let Some(view) = &mut self.result {
            view.choices = Some(panel);
            view.scroll = u16::try_from(selected).unwrap_or_default();
        }
    }

    pub(super) fn choose_setting(&mut self, action: Action) {
        let mut selected = 0;
        let mut rows = Vec::new();
        let mut add = |value: &str, description: &str, active: bool| {
            if active {
                selected = rows.len();
            }
            let label = if active {
                format!("{value} · active")
            } else {
                value.to_owned()
            };
            rows.push(Row {
                label,
                detail: description.into(),
            });
        };
        let title = match action {
            Action::Mode => {
                for (mode, detail) in MODES {
                    add(mode.label(), detail, self.workspace_mode == Some(mode));
                }
                "Session mode"
            }
            Action::Delegation => {
                for (mode, detail) in DELEGATION_CHOICES {
                    add(mode.name(), detail, self.delegation == Some(mode));
                }
                "Sub-agent permissions · This session"
            }
            _ => {
                for (name, detail, enabled) in VERIFICATION_CHOICES {
                    add(name, detail, self.verification == Some(enabled));
                }
                "Task verification · This session"
            }
        };
        self.show_choices(title, String::new(), Panel::Setting(action, rows), selected);
    }

    pub(super) fn update_question(&mut self, question: Option<Question>) {
        let changed =
            self.question.as_ref().map(|q| q.sequence) != question.as_ref().map(|q| q.sequence);
        if changed {
            self.answer_draft = Composer::default();
            self.presented_question = None;
        }
        if let Some(Panel::Answer { sequence, .. } | Panel::SendDraft { sequence, .. }) =
            self.result.as_ref().and_then(|view| view.choices.as_ref())
        {
            if question
                .as_ref()
                .is_none_or(|next| next.sequence != *sequence)
            {
                self.result = None;
                self.return_palette = None;
            }
        }
        self.question = question;
        self.present_decision();
    }

    pub(super) fn open_question(&mut self) {
        if let Some(question) = &self.question {
            self.presented_question = Some(question.sequence);
            let panel = Panel::Answer {
                sequence: question.sequence,
                options: question.choices.clone(),
                editor: question
                    .choices
                    .is_empty()
                    .then(|| std::mem::take(&mut self.answer_draft)),
            };
            self.show_choices("Question", question.text.clone(), panel, 0);
        }
    }

    pub(super) fn choose_file(&mut self) {
        self.show_choices(
            "Check workspace file",
            "File path".into(),
            Panel::File {
                path: None,
                editor: Composer::default(),
            },
            0,
        );
    }

    pub(super) fn choice_editor(&mut self) -> Option<&mut Composer> {
        match self.result.as_mut()?.choices.as_mut()? {
            Panel::Answer { editor, .. } => editor.as_mut(),
            Panel::File { editor, .. } => Some(editor),
            _ => None,
        }
    }

    pub(super) fn start_custom_answer(&mut self) {
        if let Some(Panel::Answer { editor, .. }) =
            self.result.as_mut().and_then(|view| view.choices.as_mut())
        {
            if editor.is_none() {
                *editor = Some(std::mem::take(&mut self.answer_draft));
            }
        }
    }

    fn answer_character(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<bool> {
        let KeyCode::Char(ch) = key.code else {
            return Ok(false);
        };
        let Some(view) = &mut self.result else {
            return Ok(false);
        };
        let Some(Panel::Answer {
            editor: None,
            options,
            ..
        }) = &view.choices
        else {
            return Ok(false);
        };
        if let Some(index) = ch
            .to_digit(10)
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| usize::from(*n) <= options.len())
        {
            if key.kind == crossterm::event::KeyEventKind::Press && key.modifiers.is_empty() {
                view.scroll = index;
                self.confirm_choice(connection)?;
            }
            return Ok(true);
        }
        if !ch.is_control()
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            self.start_custom_answer();
        }
        Ok(false)
    }

    pub(super) fn choice_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        if !matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
            if self.answer_character(key, connection)? {
                return Ok(());
            }
            if let Some(editor) = self.choice_editor() {
                match key.code {
                    KeyCode::Char(ch)
                        if !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            && !ch.is_control() =>
                    {
                        editor.type_text(ch.encode_utf8(&mut [0; 4]));
                    }
                    KeyCode::Left => editor.left(),
                    KeyCode::Right => editor.right(),
                    KeyCode::Home => editor.home(),
                    KeyCode::End => editor.end(),
                    KeyCode::Backspace => editor.backspace(),
                    KeyCode::Delete => editor.delete(),
                    _ => {}
                }
                return Ok(());
            }
        }
        let Some(view) = self.result.as_mut() else {
            return Ok(());
        };
        let Some(panel) = view.choices.as_mut() else {
            return Ok(());
        };
        if key.kind == crossterm::event::KeyEventKind::Press && key.modifiers.is_empty() {
            if matches!(panel, Panel::ConfirmCancel(_)) && key.code == KeyCode::Char('y') {
                if let Some(Panel::ConfirmCancel(call)) = view.choices.take() {
                    connection.send(*call)?;
                    self.result = self.result_stack.pop();
                }
                return Ok(());
            }
            if let Panel::Children(children) = panel {
                if let Some((child, session)) = children
                    .get(usize::from(view.scroll))
                    .zip(self.session.clone())
                {
                    if key.code == KeyCode::Char('p') {
                        if let Some(call) = child.proposal(session) {
                            connection.send(call)?;
                            self.result_stack.extend(self.result.take());
                        }
                        return Ok(());
                    }
                    if key.code == KeyCode::Char('c') && child.can_cancel() {
                        let call = child.cancel(session);
                        let label = child.row().0;
                        self.result_stack.extend(self.result.take());
                        self.show_choices(
                            "Cancel sub-agent?",
                            label,
                            Panel::ConfirmCancel(Box::new(call)),
                            0,
                        );
                        return Ok(());
                    }
                }
            }
        }
        match key.code {
            KeyCode::Up => view.scroll = view.scroll.saturating_sub(1),
            KeyCode::Down if usize::from(view.scroll) + 1 < panel.rows().len() => view.scroll += 1,
            KeyCode::Esc => match panel {
                Panel::Answer {
                    editor, options, ..
                } => {
                    let editing = editor.is_some();
                    if let Some(draft) = editor.take() {
                        self.answer_draft = draft;
                    }
                    if !editing || options.is_empty() {
                        self.result = self.result_stack.pop();
                    }
                }
                Panel::File { path, editor } if path.is_some() => {
                    *editor = Composer::at_end(path.take().unwrap_or_default());
                    view.text = "File path".into();
                }
                _ => self.result = self.result_stack.pop(),
            },
            KeyCode::Enter
                if key.modifiers.is_empty()
                    && key.kind == crossterm::event::KeyEventKind::Press =>
            {
                self.confirm_choice(connection)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn confirm_choice(&mut self, connection: &Connection) -> io::Result<()> {
        let Some(session) = self.session.clone() else {
            return Ok(());
        };
        let Some(view) = self.result.as_mut() else {
            return Ok(());
        };
        let index = usize::from(view.scroll);
        let Some(panel) = view.choices.as_mut() else {
            return Ok(());
        };
        match panel {
            Panel::ConfirmCancel(_) => return Ok(()),
            Panel::SendDraft {
                sequence,
                can_answer,
            } => {
                if *can_answer && index == 0 {
                    connection.send(Call::Answer {
                        session,
                        question: *sequence,
                        text: self.composer.text.clone(),
                    })?;
                    self.composer = Composer::default();
                } else {
                    self.result = None;
                    return self.send_new_message(connection);
                }
            }
            Panel::Setting(action, _) => {
                let call = match action {
                    Action::Mode => Call::SessionMode {
                        session,
                        mode: MODES[index].0,
                    },
                    Action::Delegation => Call::SessionDelegation {
                        session,
                        mode: Some(DELEGATION_CHOICES[index].0),
                    },
                    _ => Call::SessionVerification {
                        session,
                        enabled: VERIFICATION_CHOICES[index].2,
                    },
                };
                connection.send(call)?;
            }
            Panel::Children(children) => {
                if let Some(child) = children.get(index) {
                    connection.send(child.inspect(session))?;
                    self.result_stack.extend(self.result.take());
                }
                return Ok(());
            }
            Panel::Answer {
                sequence,
                options,
                editor,
            } => {
                let Some(text) = editor
                    .as_ref()
                    .map(|input| &input.text)
                    .or_else(|| options.get(index))
                else {
                    *editor = Some(std::mem::take(&mut self.answer_draft));
                    return Ok(());
                };
                if text.trim().is_empty() {
                    return Ok(());
                }
                connection.send(Call::Answer {
                    session,
                    question: *sequence,
                    text: text.clone(),
                })?;
            }
            Panel::File { path, editor } => {
                let Some(file) = path else {
                    if editor.text.trim().is_empty() {
                        return Ok(());
                    }
                    view.text = format!("Expected content of {}", editor.text);
                    *path = Some(std::mem::take(editor).text);
                    return Ok(());
                };
                let input = serde_json::json!({"path":file,"expected":editor.text});
                self.file_goal(Action::VerifyFile, &input.to_string(), connection)?;
            }
        }
        self.result = None;
        self.return_palette = None;
        Ok(())
    }
}
