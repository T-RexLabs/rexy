use crossterm::event::KeyCode;
use rexy_protocol::{CommandDecision, CommandOutput, CommandState, CommandSummary};

#[derive(Default)]
pub(crate) struct CommandPanel {
    pub(crate) visible: bool,
    pub(crate) items: Vec<CommandSummary>,
    pub(crate) selected: Option<i64>,
    view: PanelView,
    pub(crate) scroll: u16,
    pub(crate) output: Option<CommandOutput>,
    requested_output: Option<i64>,
    pub(crate) deciding: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum PanelView {
    #[default]
    List,
    WaitingForPending,
    Review,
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
        self.view = PanelView::WaitingForPending;
        self.validate_selection();
        self.select_pending();
    }

    pub(crate) fn reviewing(&self) -> bool {
        self.view == PanelView::Review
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
        if self.visible && self.view == PanelView::WaitingForPending {
            self.select_pending();
        }
        self.fetch()
    }

    pub(crate) fn save_output(&mut self, id: i64, output: Option<CommandOutput>) {
        if self.selected == Some(id) {
            self.output = output;
        }
    }

    pub(crate) fn key(&mut self, key: KeyCode) -> Action {
        if matches!(key, KeyCode::Esc | KeyCode::F(2)) {
            if !self.reviewing() || key == KeyCode::F(2) {
                self.visible = false;
            }
            self.view = PanelView::List;
            return Action::None;
        }
        if self.reviewing() {
            return self.review_key(key);
        }
        match key {
            KeyCode::Up => self.move_selection(false),
            KeyCode::Down => self.move_selection(true),
            KeyCode::Enter if self.selected.is_some() => {
                self.view = PanelView::Review;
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
                    (CommandState::Pending, KeyCode::Char('s' | 'S')) => {
                        match &command.permission {
                            Some(p) if p.config_session_allowed => {
                                CommandDecision::ConfigSessionApprove
                            }
                            Some(p) if p.session_allowed => CommandDecision::SessionApprove,
                            _ => return Action::None,
                        }
                    }
                    (CommandState::Pending, KeyCode::Char('x' | 'X')) => CommandDecision::Withdraw,
                    (CommandState::Pending, KeyCode::Char('w' | 'W'))
                        if command
                            .permission
                            .as_ref()
                            .is_some_and(|permission| !permission.suggested_rules.is_empty()) =>
                    {
                        CommandDecision::AlwaysApprove
                    }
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
            self.view = PanelView::List;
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
            if self.reviewing() {
                self.view = PanelView::List;
            }
        }
    }

    fn select_pending(&mut self) {
        if let Some(id) = self
            .items
            .iter()
            .find(|row| row.state == CommandState::Pending)
            .map(|row| row.id)
        {
            self.select(Some(id));
            self.view = PanelView::List;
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
        if self.visible && self.reviewing() {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn command(id: i64, state: CommandState) -> CommandSummary {
        CommandSummary {
            id,
            argv: vec!["/bin/sh".into()],
            directory: ".".into(),
            snapshot: "a".repeat(64),
            policy: "Native sandbox".into(),
            edit_id: None,
            state,
            permission: None,
        }
    }

    #[test]
    fn open_list_selects_pending_command_on_first_refresh() {
        let mut panel = CommandPanel::default();
        let completed = command(1, CommandState::Succeeded);
        panel.update(vec![completed.clone()]);
        panel.open();
        assert_eq!(panel.selected, Some(1));

        panel.update(vec![command(2, CommandState::Pending), completed]);
        assert_eq!(panel.selected, Some(2));
        panel.key(KeyCode::Enter);
        assert!(matches!(
            panel.key(KeyCode::Char('a')),
            Action::Decide {
                id: 2,
                decision: CommandDecision::Approve,
                ..
            }
        ));
    }

    #[test]
    fn pending_command_does_not_replace_a_selected_history_row() {
        let mut panel = CommandPanel::default();
        let first = command(2, CommandState::Succeeded);
        let selected = command(1, CommandState::Failed);
        panel.update(vec![first.clone(), selected.clone()]);
        panel.open();
        panel.key(KeyCode::Down);

        panel.update(vec![command(3, CommandState::Pending), first, selected]);
        assert_eq!(panel.selected, Some(1));
        assert!(matches!(panel.key(KeyCode::Enter), Action::Fetch(1)));
        assert!(matches!(panel.key(KeyCode::Char('a')), Action::None));
    }

    #[test]
    fn always_allow_needs_a_suggested_rule() {
        let mut panel = CommandPanel::default();
        let plain = command(1, CommandState::Pending);
        let mut suggested = command(2, CommandState::Pending);
        suggested.permission = Some(rexy_protocol::CommandPermission {
            config_session_allowed: false,
            session_allowed: true,
            optional: false,
            reason: "no allow rule covers touch x".into(),
            suggested_rules: vec!["touch *".into()],
        });
        panel.update(vec![suggested, plain]);
        panel.open();
        panel.key(KeyCode::Enter);
        assert!(matches!(
            panel.key(KeyCode::Char('w')),
            Action::Decide {
                id: 2,
                decision: CommandDecision::AlwaysApprove,
                ..
            }
        ));

        let mut panel = CommandPanel::default();
        panel.update(vec![command(1, CommandState::Pending)]);
        panel.open();
        panel.key(KeyCode::Enter);
        assert!(matches!(panel.key(KeyCode::Char('w')), Action::None));
    }
}
