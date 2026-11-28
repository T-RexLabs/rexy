use crossterm::event::KeyCode;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Paragraph, Wrap},
    Frame,
};
use rexy_protocol::{CommandSummary, EditState, EditSummary};

#[derive(Default)]
pub(crate) struct Edits {
    pub(crate) visible: bool,
    items: Vec<EditSummary>,
    selected: usize,
    reviewing: Option<i64>,
    diff: Option<String>,
    scroll: u16,
    pub(crate) deciding: bool,
}

pub(crate) enum Action {
    Fetch(i64),
    Decide {
        id: i64,
        digest: String,
        approve: bool,
    },
    None,
}

impl Edits {
    pub(crate) fn open(&mut self) {
        self.visible = true;
        self.reviewing = None;
        self.selected = self
            .items
            .iter()
            .position(|edit| edit.state == EditState::Pending)
            .unwrap_or_default();
    }

    pub(crate) fn pending(&self) -> bool {
        self.items
            .iter()
            .any(|edit| edit.state == EditState::Pending)
    }

    pub(crate) fn applying(&self) -> bool {
        self.items
            .iter()
            .any(|edit| edit.state == EditState::Applying)
    }

    pub(crate) fn update(&mut self, items: Vec<EditSummary>) {
        let selected = self.items.get(self.selected).map(|row| row.id);
        self.items = items;
        if let Some(index) = self.items.iter().position(|row| Some(row.id) == selected) {
            self.selected = index;
        } else {
            self.selected = self.selected.min(self.items.len().saturating_sub(1));
        }
        if self.reviewing.is_some() && self.edit().is_none() {
            self.reviewing = None;
        }
    }

    pub(crate) fn save_diff(&mut self, id: i64, diff: Option<String>) {
        if self.reviewing == Some(id) {
            self.diff = diff;
        }
    }

    fn edit(&self) -> Option<&EditSummary> {
        let id = self.reviewing?;
        self.items.iter().find(|edit| edit.id == id)
    }

    pub(crate) fn key(&mut self, key: KeyCode) -> Action {
        if key == KeyCode::F(3) || key == KeyCode::Esc && self.reviewing.is_none() {
            self.visible = false;
            return Action::None;
        }
        if self.reviewing.is_some() {
            return self.review_key(key);
        }
        match key {
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.items.len().saturating_sub(1));
            }
            KeyCode::Enter => {
                if let Some(edit) = self.items.get(self.selected) {
                    self.reviewing = Some(edit.id);
                    self.diff = None;
                    self.scroll = 0;
                    return Action::Fetch(edit.id);
                }
            }
            _ => {}
        }
        Action::None
    }

    fn review_key(&mut self, key: KeyCode) -> Action {
        match key {
            KeyCode::Esc => self.reviewing = None,
            KeyCode::Up => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Down => self.scroll = self.scroll.saturating_add(1),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(8),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(8),
            KeyCode::Char('a' | 'A' | 'r' | 'R') if self.diff.is_some() && !self.deciding => {
                if let Some(edit) = self.edit().filter(|edit| edit.state == EditState::Pending) {
                    let action = Action::Decide {
                        id: edit.id,
                        digest: edit.digest.clone(),
                        approve: matches!(key, KeyCode::Char('a' | 'A')),
                    };
                    self.deciding = true;
                    return action;
                }
            }
            _ => {}
        }
        Action::None
    }

    pub(crate) fn shortcuts(&self) -> &'static str {
        if let Some(edit) = self.edit() {
            if edit.state == EditState::Pending && self.diff.is_some() {
                return "A Apply  R Reject  ↑↓ Scroll  Esc Back";
            }
            "↑↓ Scroll   Esc Back"
        } else {
            "↑↓ Move   Enter Review   Esc Back"
        }
    }

    pub(crate) fn draw(&self, frame: &mut Frame, commands: &[CommandSummary], area: Rect) {
        if let Some(edit) = self.edit() {
            let detail = if let Some([left, _, right]) = crate::view::review_areas(area) {
                let rows = crate::view::section(frame, left, "Edits");
                self.draw_list(frame, rows);
                right
            } else {
                area
            };
            let body = crate::view::section(frame, detail, "Review edit");
            self.draw_diff(frame, commands, edit, body);
        } else {
            let body = crate::view::section(frame, area, "Edits");
            self.draw_list(frame, body);
        }
    }

    fn draw_list(&self, frame: &mut Frame, body: Rect) {
        if self.items.is_empty() {
            frame.render_widget(Paragraph::new("No edit requests in this session."), body);
            return;
        }
        let skip = (self.selected + 1).saturating_sub(body.height.into());
        let lines: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .skip(skip)
            .take(body.height.into())
            .map(|(index, edit)| {
                let style = Style::new().fg(color(edit.state));
                let style = if index == self.selected {
                    style.add_modifier(Modifier::REVERSED)
                } else {
                    style
                };
                Line::styled(
                    format!(
                        "{} #{}  {}  {}",
                        if index == self.selected { "›" } else { " " },
                        edit.id,
                        edit.state.label(),
                        crate::app::clean(&edit.path)
                    ),
                    style,
                )
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }

    fn draw_diff(
        &self,
        frame: &mut Frame,
        commands: &[CommandSummary],
        edit: &EditSummary,
        body: Rect,
    ) {
        let header = vec![
            Line::styled(
                format!("#{}  {}", edit.id, edit.state.label()),
                Style::new()
                    .fg(color(edit.state))
                    .add_modifier(Modifier::BOLD),
            ),
            Line::raw(crate::app::clean(&edit.path)),
        ];
        let [title, contents] = ratatui::layout::Layout::vertical([
            ratatui::layout::Constraint::Length(2),
            ratatui::layout::Constraint::Min(1),
        ])
        .areas(body);
        frame.render_widget(Paragraph::new(header), title);

        let mut lines = Vec::new();
        if let Some(detail) = &edit.detail {
            lines.push(Line::raw(crate::app::clean(detail)));
        }
        for command in commands
            .iter()
            .filter(|command| command.edit_id == Some(edit.id))
        {
            lines.push(Line::raw(format!(
                "Test #{}  {}  (F2)",
                command.id,
                command.state.label()
            )));
        }
        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        if let Some(diff) = &self.diff {
            lines.extend(diff.split_terminator('\n').map(diff_line));
        } else {
            lines.push(Line::raw("Loading diff"));
        }
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let max = paragraph
            .line_count(contents.width)
            .saturating_sub(contents.height.into());
        frame.render_widget(
            paragraph.scroll((self.scroll.min(u16::try_from(max).unwrap_or(u16::MAX)), 0)),
            contents,
        );
    }
}

fn diff_line(line: &str) -> Line<'static> {
    let color = if line.starts_with("---") || line.starts_with("+++") || line.starts_with("@@") {
        Color::LightCyan
    } else if line.starts_with('+') {
        Color::LightGreen
    } else if line.starts_with('-') {
        Color::LightRed
    } else {
        Color::Reset
    };
    let mut text = String::new();
    for ch in line.chars() {
        if ch.is_control()
            || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            text.extend(ch.escape_default());
        } else {
            text.push(ch);
        }
    }
    Line::styled(text, Style::new().fg(color))
}

fn color(state: EditState) -> Color {
    match state {
        EditState::Pending | EditState::Stale => Color::Yellow,
        EditState::Applying => Color::LightCyan,
        EditState::Applied => Color::LightGreen,
        EditState::Rejected => Color::Gray,
        EditState::Interrupted => Color::LightRed,
    }
}
