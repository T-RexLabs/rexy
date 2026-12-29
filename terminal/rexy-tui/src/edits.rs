use crate::{
    diff::Diff,
    theme::{ActivityColors, MarkdownColors, Theme},
};
use crossterm::event::KeyCode;
use ratatui_core::{
    layout::Rect,
    style::{Color, Modifier, Style},
    terminal::Frame,
    text::Line,
};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use rexy_protocol::{CommandSummary, EditState, EditSummary};

#[derive(Default)]
pub(crate) struct Edits {
    pub(crate) visible: bool,
    items: Vec<EditSummary>,
    selected: usize,
    pending_selection: Option<i64>,
    reviewing: Option<Review>,
    diff: Patch,
    scroll: u16,
    pub(crate) deciding: bool,
    /// Counts list updates so readers can tell when `items` changed.
    revision: u64,
}

enum Review {
    Listed(i64),
    Task(EditSummary),
    Applied { id: i64, path: Option<String> },
}

impl Review {
    fn id(&self) -> i64 {
        match self {
            Self::Listed(id) | Self::Applied { id, .. } => *id,
            Self::Task(edit) => edit.id,
        }
    }
}

#[derive(Default)]
enum Patch {
    #[default]
    Loading,
    Loaded(Diff),
    Unavailable,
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
        self.pending_selection = None;
        self.selected = self
            .items
            .iter()
            .position(|edit| edit.state == EditState::Pending)
            .unwrap_or_default();
    }

    pub(crate) fn open_prepared(&mut self, id: i64) {
        self.open();
        if let Some(index) = self.items.iter().position(|edit| edit.id == id) {
            self.selected = index;
        } else {
            self.pending_selection = Some(id);
        }
    }

    pub(crate) fn open_applied(&mut self, id: i64, path: Option<String>) -> Action {
        self.visible = true;
        self.review(Review::Applied { id, path })
    }

    pub(crate) fn open_task_edit(&mut self, edit: EditSummary) -> Action {
        self.visible = true;
        self.review(Review::Task(edit))
    }

    fn review(&mut self, review: Review) -> Action {
        let id = review.id();
        self.reviewing = Some(review);
        self.diff = Patch::Loading;
        self.scroll = 0;
        Action::Fetch(id)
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
        self.revision += 1;
        let selected = self.items.get(self.selected).map(|row| row.id);
        self.items = items;
        if let Some(index) = self
            .items
            .iter()
            .position(|row| Some(row.id) == self.pending_selection)
        {
            self.selected = index;
            self.pending_selection = None;
        } else if let Some(index) = self.items.iter().position(|row| Some(row.id) == selected) {
            self.selected = index;
        } else {
            self.selected = self.selected.min(self.items.len().saturating_sub(1));
        }
        if matches!(self.reviewing, Some(Review::Listed(_))) && self.edit().is_none() {
            self.reviewing = None;
        }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn items(&self) -> &[EditSummary] {
        &self.items
    }

    pub(crate) fn save_diff(&mut self, id: i64, diff: Option<String>) {
        if self
            .reviewing
            .as_ref()
            .is_some_and(|review| review.id() == id)
        {
            self.diff = match diff {
                Some(diff) => Patch::Loaded(Diff::parse(&diff)),
                None => Patch::Unavailable,
            };
        }
    }

    fn edit(&self) -> Option<&EditSummary> {
        let Review::Listed(id) = *self.reviewing.as_ref()? else {
            return None;
        };
        self.items.iter().find(|edit| edit.id == id)
    }

    pub(crate) fn key(&mut self, key: KeyCode) -> Action {
        if key == KeyCode::F(3) || key == KeyCode::Esc && self.reviewing.is_none() {
            self.visible = false;
            self.pending_selection = None;
            return Action::None;
        }
        if self.reviewing.is_some() {
            return self.review_key(key);
        }
        if key == KeyCode::Enter && self.pending_selection.is_some() {
            return Action::None;
        }
        if matches!(key, KeyCode::Up | KeyCode::Down) {
            self.pending_selection = None;
        }
        match key {
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.items.len().saturating_sub(1));
            }
            KeyCode::Enter => {
                if let Some(edit) = self.items.get(self.selected) {
                    return self.review(Review::Listed(edit.id));
                }
            }
            _ => {}
        }
        Action::None
    }

    fn review_key(&mut self, key: KeyCode) -> Action {
        match key {
            KeyCode::Esc => {
                if matches!(
                    self.reviewing,
                    Some(Review::Applied { .. } | Review::Task(_))
                ) {
                    self.visible = false;
                }
                self.reviewing = None;
            }
            KeyCode::Up => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Down => self.scroll = self.scroll.saturating_add(1),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(8),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(8),
            KeyCode::Char('a' | 'A' | 'r' | 'R')
                if matches!(self.diff, Patch::Loaded(_)) && !self.deciding =>
            {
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
        if self.reviewing.is_some() {
            if self
                .edit()
                .is_some_and(|edit| edit.state == EditState::Pending)
                && matches!(self.diff, Patch::Loaded(_))
            {
                return "A Apply  R Reject  ↑↓ Scroll  Esc Back";
            }
            "↑↓ Scroll   Esc Back"
        } else if self.items.is_empty() {
            "Esc Back"
        } else {
            "↑↓ Move   Enter Review   Esc Back"
        }
    }

    pub(crate) fn draw(
        &self,
        frame: &mut Frame,
        commands: &[CommandSummary],
        area: Rect,
        theme: &Theme,
    ) {
        let surface = &theme.surface;
        if let Some(edit) = self.edit() {
            let detail = if let Some([left, _, right]) = crate::view::review_areas(area) {
                let rows = crate::view::section(frame, left, "Edits", surface);
                self.draw_list(frame, rows, &theme.activity);
                right
            } else {
                area
            };
            let body = crate::view::section(frame, detail, "Review edit", surface);
            let path = crate::app::clean(&edit.path);
            self.draw_review(frame, commands, (edit.id, edit.state, &path), body, theme);
        } else if let Some(Review::Task(edit)) = &self.reviewing {
            let body = crate::view::section(frame, area, "Task edit", surface);
            let path = crate::app::clean(&edit.path);
            self.draw_review(frame, commands, (edit.id, edit.state, &path), body, theme);
        } else if let Some(Review::Applied { id, path }) = &self.reviewing {
            let body = crate::view::section(frame, area, "Applied edit", surface);
            let header = (*id, EditState::Applied, path.as_deref().unwrap_or(""));
            self.draw_review(frame, commands, header, body, theme);
        } else {
            let body = crate::view::section(frame, area, "Edits", surface);
            self.draw_list(frame, body, &theme.activity);
        }
    }

    fn draw_list(&self, frame: &mut Frame, body: Rect, activity: &ActivityColors) {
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
                let style = Style::new().fg(color(edit.state, activity));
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

    fn draw_review(
        &self,
        frame: &mut Frame,
        commands: &[CommandSummary],
        (id, state, path): (i64, EditState, &str),
        body: Rect,
        theme: &Theme,
    ) {
        let colors: MarkdownColors = theme.markdown;
        let path = match &self.diff {
            Patch::Loaded(diff) if path.is_empty() => diff.path().unwrap_or(""),
            _ => path,
        };
        let header = vec![
            Line::styled(
                format!("#{id}  {}", state.label()),
                Style::new()
                    .fg(color(state, &theme.activity))
                    .add_modifier(Modifier::BOLD),
            ),
            Line::raw(path),
        ];
        let [title, contents] = ratatui_core::layout::Layout::vertical([
            ratatui_core::layout::Constraint::Length(2),
            ratatui_core::layout::Constraint::Min(1),
        ])
        .areas(body);
        frame.render_widget(Paragraph::new(header), title);

        let mut lines = Vec::new();
        if let Some(detail) = self.edit().and_then(|edit| edit.detail.as_deref()) {
            lines.push(Line::raw(crate::app::clean(detail)));
        }
        for command in commands
            .iter()
            .filter(|command| command.edit_id == Some(id))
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
        match &self.diff {
            Patch::Loaded(diff) => {
                let patch_rows = diff.lines(contents.width.into(), colors, false);
                if patch_rows.is_empty() {
                    lines.push(Line::raw("No textual changes"));
                }
                lines.extend(patch_rows);
            }
            Patch::Loading => lines.push(Line::raw("Loading diff")),
            Patch::Unavailable => lines.push(Line::raw("Diff unavailable")),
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

fn color(state: EditState, activity: &ActivityColors) -> Color {
    match state {
        EditState::Pending | EditState::Stale => activity.warning,
        EditState::Applying => activity.working,
        EditState::Applied => activity.success,
        EditState::Rejected => activity.notice,
        EditState::Interrupted => activity.error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: i64, state: EditState) -> EditSummary {
        EditSummary {
            undo_of: None,
            undo_edits: Vec::new(),
            id,
            state,
            path: "file.txt".into(),
            digest: "0".repeat(64),
            detail: None,
        }
    }

    #[test]
    fn prepared_edit_waits_for_its_own_row_before_review() {
        let mut panel = Edits::default();
        let original = summary(1, EditState::Applied);
        panel.update(vec![original.clone()]);
        panel.open_prepared(2);
        panel.update(vec![original.clone()]);
        assert!(matches!(panel.key(KeyCode::Enter), Action::None));
        panel.update(vec![original, summary(2, EditState::Pending)]);
        assert!(matches!(panel.key(KeyCode::Enter), Action::Fetch(2)));
    }
}
