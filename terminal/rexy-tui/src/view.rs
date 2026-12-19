//! Draws the whole screen from the app state.

use self::activity::render_activity;
use self::bottom_pane::{footer, Editor};
use self::dialog::{draw_access_review, draw_dialog, modal_rows};
use self::layout::{conversation_area, inset_row};
use self::palette::Suggestions;
use self::panels::panels_view;
use self::results::result_view;
use self::status::activity_status;
use self::style::phase_style;
use self::workspace::{header_view, workspace_view};
use crate::app::{App, Phase};
#[cfg(test)]
use jiff::Timestamp;
use ratatui_core::{
    layout::{Constraint, Layout, Rect},
    terminal::Frame,
};
use ratatui_widgets::paragraph::Paragraph;

mod activity;
mod bottom_pane;
mod dialog;
mod layout;
mod menu;
mod model_menu;
mod palette;
mod panels;
mod question;
mod results;
mod session_menu;
mod session_popup;
#[cfg(test)]
mod snapshots;
mod startup;
mod status;
mod style;
#[cfg(test)]
mod tests;
mod theme_menu;
mod transcript;
mod workspace;

pub(crate) use layout::{centered, composer_width, review_areas, section};
pub(crate) use session_popup::queue_editor_width;
pub(crate) use startup::opening_workspace;

#[derive(Default)]
pub(crate) struct Viewport {
    pub(crate) redraw_after: Option<std::time::Duration>,
    pub(crate) height: Option<u16>,
    pub(crate) transcript: Option<Rect>,
    pub(crate) rendered_scroll: Option<usize>,
    pub(crate) rendered_command_scroll: Option<u16>,
    activity: Vec<(Rect, i64)>,
    summaries: Vec<(Rect, i64)>,
    edits: Vec<(Rect, i64)>,
    last_edit: Option<i64>,
    tasks: Vec<(Rect, i64)>,
    commands: Vec<(Rect, i64)>,
    files: Vec<(Rect, std::rc::Rc<str>)>,
}

impl Viewport {
    pub(crate) fn last_summary(&self) -> Option<i64> {
        self.summaries.last().map(|(_, sequence)| *sequence)
    }

    pub(crate) fn summary_at(&self, column: u16, row: u16) -> Option<i64> {
        self.summaries
            .iter()
            .find(|(area, _)| area.contains(ratatui_core::layout::Position::new(column, row)))
            .map(|(_, sequence)| *sequence)
    }

    pub(crate) fn last_activity(&self) -> Option<i64> {
        self.activity.last().map(|(_, turn)| *turn)
    }

    pub(crate) fn activity_at(&self, column: u16, row: u16) -> Option<i64> {
        let (_, turn) = self.activity.iter().find(|(area, _)| {
            (area.x..area.right()).contains(&column) && (area.y..area.bottom()).contains(&row)
        })?;
        Some(*turn)
    }

    pub(crate) fn last_edit(&self) -> Option<i64> {
        self.last_edit
    }

    pub(crate) fn edit_at(&self, column: u16, row: u16) -> Option<i64> {
        self.edits
            .iter()
            .find(|(area, _)| area.contains(ratatui_core::layout::Position::new(column, row)))
            .map(|(_, id)| *id)
    }

    pub(crate) fn file_at(&self, column: u16, row: u16) -> Option<&str> {
        self.files
            .iter()
            .find(|(area, _)| area.contains(ratatui_core::layout::Position::new(column, row)))
            .map(|(_, file)| file.as_ref())
    }

    pub(crate) fn command_at(&self, column: u16, row: u16) -> Option<i64> {
        self.commands
            .iter()
            .find(|(area, _)| area.contains(ratatui_core::layout::Position::new(column, row)))
            .map(|(_, sequence)| *sequence)
    }

    pub(crate) fn task_at(&self, column: u16, row: u16) -> Option<i64> {
        self.tasks
            .iter()
            .find(|(area, _)| area.contains(ratatui_core::layout::Position::new(column, row)))
            .map(|(_, source)| *source)
    }
}

#[cfg(test)]
pub(crate) fn draw(frame: &mut Frame, app: &App) -> Viewport {
    draw_at(frame, app, Timestamp::now().as_millisecond())
}

#[cfg(test)]
fn draw_at(frame: &mut Frame, app: &App, now_ms: i64) -> Viewport {
    draw_in(frame, app, frame.area(), true, now_ms)
}

pub(crate) fn draw_in(
    frame: &mut Frame,
    app: &App,
    outer: Rect,
    chat_focus: bool,
    now_ms: i64,
) -> Viewport {
    let surface = &app.ui.theme.surface;
    canvas(frame, outer, surface);
    let mut viewport = Viewport::default();
    if outer.width < 12 || outer.height < 6 {
        frame.render_widget(Paragraph::new("Enlarge terminal"), outer);
        return viewport;
    }
    let auxiliary =
        app.edits.visible || app.commands.visible || app.show_workspace || app.result.is_some();
    let area = conversation_area(outer, app.ui.max_width);
    let editor = Editor::new(&app.composer, inset_row(area).width);
    let editor_rows = editor.height(area.height);
    let question = app.question.as_ref().filter(|_| app.question_active());
    let header_rows = if outer.height >= 15 { 2 } else { 1 };
    let scene = Rect {
        y: outer.y + header_rows,
        height: outer.height - header_rows,
        ..outer
    };
    let dialog_rows = if auxiliary && app.theme_picker.is_none() {
        0
    } else {
        modal_rows(app, scene)
    };
    let suggestions =
        if auxiliary || dialog_rows > 0 || question.is_some() || app.phase == Phase::Disconnected {
            None
        } else {
            Suggestions::from_app(app)
        };
    let (mut composer_rows, status_rows) =
        bottom_pane::row_counts(app, auxiliary, editor_rows, area.height);
    if let Some(dock) = question {
        let available = area.height.saturating_sub(header_rows + status_rows);
        composer_rows = question::height(dock, inset_row(area).width).min(available);
    }
    let activity = activity_status(app, now_ms);
    let ([header, body, inline, activity_area, composer, status], activity_padding) = chat_rows(
        area,
        header_rows,
        composer_rows,
        status_rows,
        !activity.label.is_empty(),
        suggestions.as_ref(),
    );
    if let Some(label) = startup::label(app) {
        startup::draw(frame, outer, surface, label);
        footer(frame, app, inset_row(status), "");
        return viewport;
    }
    header_view(frame, app, inset_row(header));
    let mut visible_shortcut = "";
    let review = Rect::new(body.x, body.y, body.width, body.height + composer.height);
    if app.edits.visible {
        app.edits
            .draw(frame, &app.commands.items, review, &app.ui.theme);
    } else if app.commands.visible {
        viewport.rendered_command_scroll =
            crate::command_view::draw(frame, &app.commands, review, &app.ui.theme);
    } else if app.show_workspace {
        if let Some(info) = &app.info {
            workspace_view(frame, info, app, body);
        }
    } else if let Some(result) = &app.result {
        result_view(frame, app, result, body);
    } else {
        viewport = panels_view(frame, app, body);
        (viewport.redraw_after, visible_shortcut) = render_activity(
            frame,
            &activity,
            phase_style(&app.phase, &app.ui.theme.activity),
            activity_area,
            activity_padding,
            surface,
        );
        let focused = chat_focus
            && dialog_rows == 0
            && app.access_review.is_none()
            && app.references.is_none()
            && !matches!(app.phase, Phase::Connecting | Phase::Disconnected);
        if let Some(dock) = question {
            question::draw(frame, app, dock, composer, focused);
        } else {
            editor.draw(frame, app, composer, editor_rows, focused);
        }
        if let Some(suggestions) = suggestions {
            suggestions.draw(frame, inline, surface);
        }
    }
    if dialog_rows > 0 || app.access_review.is_some() || app.references.is_some() {
        viewport.transcript = None;
        viewport.redraw_after = None;
    }
    if app.references.is_none() {
        footer(frame, app, inset_row(status), visible_shortcut);
    }
    draw_overlays(frame, app, scene, dialog_rows);
    viewport
}

fn chat_rows(
    area: Rect,
    header_rows: u16,
    composer_rows: u16,
    status_rows: u16,
    has_activity: bool,
    suggestions: Option<&Suggestions>,
) -> ([Rect; 6], u16) {
    let available = area
        .height
        .saturating_sub(header_rows + composer_rows + status_rows);
    let show_activity = composer_rows > 0 && has_activity;
    let activity_padding = u16::from(show_activity && available >= 6);
    let activity_rows =
        u16::from(show_activity || (composer_rows > 0 && area.height >= 18)) + 2 * activity_padding;
    let activity_rows = activity_rows.min(available);
    let spare = available.saturating_sub(activity_rows);
    let inline_rows = suggestions.map_or(0, |menu| menu.visible_height(spare));
    let areas = Layout::vertical([
        Constraint::Length(header_rows),
        Constraint::Min(0),
        Constraint::Length(inline_rows),
        Constraint::Length(activity_rows),
        Constraint::Length(composer_rows),
        Constraint::Length(status_rows),
    ])
    .areas(area);
    (areas, activity_padding)
}

fn draw_overlays(frame: &mut Frame, app: &App, scene: Rect, dialog_rows: usize) {
    let surface = &app.ui.theme.surface;
    if dialog_rows > 0 {
        draw_dialog(frame, app, scene, dialog_rows);
    }
    if let Some((request, (_, scroll))) = app.access.as_ref().zip(app.access_review.as_ref()) {
        draw_access_review(frame, scene, request, *scroll, surface);
    }
}

pub(crate) fn canvas(frame: &mut Frame, area: Rect, surface: &crate::theme::SurfaceColors) {
    if surface.background == ratatui_core::style::Color::Reset
        && surface.foreground == ratatui_core::style::Color::Reset
    {
        return;
    }
    let style = ratatui_core::style::Style::new()
        .bg(surface.background)
        .fg(surface.foreground);
    frame.buffer_mut().set_style(area, style);
}
