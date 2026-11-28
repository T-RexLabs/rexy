use crossterm::event::KeyCode;
use rexy_protocol::{CommandDecision, CommandOutput, CommandState, CommandSummary};

#[derive(Default)]
pub(crate) struct CommandPanel {
    pub(crate) visible: bool,
    pub(crate) items: Vec<CommandSummary>,
    pub(crate) selected: Option<i64>,
    pub(crate) reviewing: bool,
    pub(crate) scroll: u16,
    pub(crate) output: Option<CommandOutput>,
    requested_output: Option<i64>,
    pub(crate) deciding: bool,
}

pub(crate) enum Action {
    Decide {
        id: i64,
        snapshot: String,
        decision: CommandDecision,
    },
    Fetch(i64),
    None,
}

impl CommandPanel {
    pub(crate) fn open(&mut self) {
        self.visible = true;
        self.reviewing = false;
        self.validate_selection();
        if let Some(command) = self
            .items
            .iter()
            .find(|row| row.state == CommandState::Pending)
        {
            self.select(Some(command.id));
        }
    }

    pub(crate) fn pending(&self) -> usize {
        self.items
            .iter()
            .filter(|row| row.state == CommandState::Pending)
            .count()
    }

    pub(crate) fn selected(&self) -> Option<&CommandSummary> {
        self.selected
            .and_then(|id| self.items.iter().find(|command| command.id == id))
    }

    pub(crate) fn update(&mut self, rows: Vec<CommandSummary>) -> Action {
        self.items = rows;
        self.validate_selection();
        self.fetch()
    }

    pub(crate) fn save_output(&mut self, id: i64, output: Option<CommandOutput>) {
        if self.selected == Some(id) {
            self.output = output;
        }
    }

    pub(crate) fn key(&mut self, key: KeyCode) -> Action {
        if matches!(key, KeyCode::Esc | KeyCode::F(2)) {
            if self.reviewing && key == KeyCode::Esc {
                self.reviewing = false;
            } else {
                self.visible = false;
                self.reviewing = false;
            }
            return Action::None;
        }
        if self.reviewing {
            return self.review_key(key);
        }
        match key {
            KeyCode::Up => self.move_selection(false),
            KeyCode::Down => self.move_selection(true),
            KeyCode::Enter if self.selected.is_some() => {
                self.reviewing = true;
                self.scroll = 0;
                return self.fetch();
            }
            _ => {}
        }
        Action::None
    }

    fn review_key(&mut self, key: KeyCode) -> Action {
        match key {
            KeyCode::Up => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Down => self.scroll = self.scroll.saturating_add(1),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(8),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(8),
            _ if !self.deciding => {
                let Some(command) = self.selected() else {
                    return Action::None;
                };
                let decision = match (command.state, key) {
                    (CommandState::Pending, KeyCode::Char('a' | 'A')) => CommandDecision::Approve,
                    (CommandState::Pending, KeyCode::Char('r' | 'R')) => CommandDecision::Reject,
                    (CommandState::Approved | CommandState::Running, KeyCode::Char('x' | 'X')) => {
                        CommandDecision::Cancel
                    }
                    _ => return Action::None,
                };
                let action = Action::Decide {
                    id: command.id,
                    snapshot: command.snapshot.clone(),
                    decision,
                };
                self.deciding = true;
                return action;
            }
            _ => {}
        }
        Action::None
    }

    fn move_selection(&mut self, down: bool) {
        if let Some(position) = self
            .items
            .iter()
            .position(|row| Some(row.id) == self.selected)
        {
            let to = if down {
                (position + 1).min(self.items.len() - 1)
            } else {
                position.saturating_sub(1)
            };
            self.select(Some(self.items[to].id));
        }
    }

    fn validate_selection(&mut self) {
        if self.selected().is_none() {
            self.select(self.items.first().map(|command| command.id));
            self.reviewing = false;
        }
    }

    fn select(&mut self, id: Option<i64>) {
        if self.selected != id {
            self.selected = id;
            self.output = None;
            self.requested_output = None;
        }
    }

    fn fetch(&mut self) -> Action {
        if self.visible && self.reviewing {
            if let Some(command) = self.selected() {
                let id = command.id;
                if command.state.settled() && self.requested_output != Some(id) {
                    self.requested_output = Some(id);
                    return Action::Fetch(id);
                }
            }
        }
        Action::None
    }
}
