use crate::{
    actions::{self, Palette},
    activity::{Detail, Tone},
    app::{clean, App, ConnectionMode, LineKind, MessageMetadata, Phase},
    composer::{Composer, WrapLayout},
    diff::{Preview, PREVIEW_LIMIT},
    models::Picker as ModelPicker,
    sessions::{self, Picker},
    theme::{ActivityColors, SurfaceColors, Theme},
    ui::{ModelAlignment, Panel, Placement, Ui, UserAlignment},
};
use jiff::{civil::Date, tz::TimeZone, Timestamp, Zoned};
use ratatui_core::{
    layout::{Alignment, Constraint, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::{
    block::Block,
    borders::{BorderType, Borders},
    clear::Clear,
    paragraph::{Paragraph, Wrap},
};
use rexy_protocol::CommandState;
use std::{borrow::Cow, fmt::Write as _};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

mod dialog;
mod session_popup;

pub(crate) use session_popup::queue_editor_width;

const INLINE_INSET: u16 = 2;
const COLUMN_WIDTH: u16 = 176;
const REPLY_WIDTH: u16 = 132;
const INLINE_MENU_WIDTH: u16 = 92;
const MENU_PADDING: u16 = 2;
const INLINE_MENU_CHROME: u16 = 2;
const DIALOG_CHROME: u16 = 3;
const WORK_FRAMES: [char; 8] = ['⠋', '⠙', '⠸', '⠴', '⠦', '⠇', '⠏', '⠹'];

#[derive(Default)]
pub(crate) struct Viewport {
    pub(crate) height: Option<u16>,
    pub(crate) transcript: Option<Rect>,
    pub(crate) rendered_scroll: Option<usize>,
    pub(crate) rendered_command_scroll: Option<u16>,
    activity: Vec<(Rect, i64)>,
    edits: Vec<(Rect, i64)>,
    tasks: Vec<(Rect, i64)>,
}

impl Viewport {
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
        self.edits.last().map(|(_, id)| *id)
    }

    pub(crate) fn edit_at(&self, column: u16, row: u16) -> Option<i64> {
        self.edits
            .iter()
            .find(|(area, _)| area.contains(ratatui_core::layout::Position::new(column, row)))
            .map(|(_, id)| *id)
    }

    pub(crate) fn task_at(&self, column: u16, row: u16) -> Option<i64> {
        self.tasks
            .iter()
            .find(|(area, _)| area.contains(ratatui_core::layout::Position::new(column, row)))
            .map(|(_, source)| *source)
    }
}

pub(crate) fn draw(frame: &mut Frame, app: &App) -> Viewport {
    draw_at(frame, app, Timestamp::now().as_millisecond())
}

fn draw_at(frame: &mut Frame, app: &App, now_ms: i64) -> Viewport {
    let surface = &app.ui.theme.surface;
    let mut viewport = Viewport::default();
    let outer = frame.area();
    if outer.width < 12 || outer.height < 6 {
        frame.render_widget(Paragraph::new("Enlarge terminal"), outer);
        return viewport;
    }
    let auxiliary =
        app.edits.visible || app.commands.visible || app.show_workspace || app.result.is_some();
    let area = conversation_area(outer, app.ui.max_width);
    let editor = Editor::new(&app.composer, inset_row(area).width);
    let editor_rows = editor.height(area.height);
    let header_rows = if outer.height >= 15 { 2 } else { 1 };
    let scene = Rect {
        y: outer.y + header_rows,
        height: outer.height - header_rows,
        ..outer
    };
    let dialog_rows = if auxiliary { 0 } else { modal_rows(app, scene) };
    let suggestions = if auxiliary || dialog_rows > 0 || app.phase == Phase::Disconnected {
        None
    } else {
        Suggestions::from_app(app)
    };
    let status_rows = 1 + u16::from(feedback(app).is_some());
    let composer_rows = if auxiliary {
        0
    } else {
        editor_rows + 1 + 2 * u16::from(area.height >= 18)
    };
    let activity = activity_status(app, now_ms);
    let available = area
        .height
        .saturating_sub(header_rows + composer_rows + status_rows);
    let show_activity = composer_rows > 0 && !activity.label.is_empty();
    let activity_padding = u16::from(show_activity && available >= 6);
    let activity_rows =
        u16::from(show_activity || (composer_rows > 0 && area.height >= 18)) + 2 * activity_padding;
    let spare = available.saturating_sub(activity_rows);
    let inline_rows = suggestions.as_ref().map_or(0, |menu| {
        let rows = menu.height().min(spare.saturating_sub(1));
        if rows > INLINE_MENU_CHROME {
            rows
        } else {
            0
        }
    });
    let [header, body, inline, activity_area, composer, status] = Layout::vertical([
        Constraint::Length(header_rows),
        Constraint::Min(0),
        Constraint::Length(inline_rows),
        Constraint::Length(activity_rows),
        Constraint::Length(composer_rows),
        Constraint::Length(status_rows),
    ])
    .areas(area);
    header_view(frame, app, inset_row(header));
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
        render_activity(
            frame,
            &activity,
            phase_style(&app.phase, &app.ui.theme.activity),
            activity_area,
            activity_padding,
            surface,
        );
        let focused = dialog_rows == 0
            && app.access_review.is_none()
            && app.references.is_none()
            && !matches!(app.phase, Phase::Connecting | Phase::Disconnected);
        editor.draw(frame, app, composer, editor_rows, focused);
        if let Some(suggestions) = suggestions {
            suggestions.draw(frame, inline, surface);
        }
    }
    if dialog_rows > 0 || app.access_review.is_some() || app.references.is_some() {
        viewport.transcript = None;
    }
    draw_overlays(frame, app, status, scene, dialog_rows);
    viewport
}

fn draw_overlays(frame: &mut Frame, app: &App, status: Rect, scene: Rect, dialog_rows: usize) {
    let surface = &app.ui.theme.surface;
    if app.references.is_none() {
        footer(frame, app, inset_row(status));
    }
    if dialog_rows > 0 {
        draw_dialog(frame, app, scene, dialog_rows);
    }
    if let Some((request, (_, scroll))) = app.access.as_ref().zip(app.access_review.as_ref()) {
        draw_access_review(frame, scene, request, *scroll, surface);
    }
}

fn draw_access_review(
    frame: &mut Frame,
    scene: Rect,
    request: &rexy_protocol::AccessRequest,
    scroll: u16,
    surface: &SurfaceColors,
) {
    let height = scene.height.saturating_sub(2).min(20);
    let area = Rect {
        y: scene.y + (scene.height - height) / 2,
        height,
        ..centered(scene, 98)
    };
    frame.render_widget(Clear, area);
    frame.render_widget(
        Block::default().style(Style::new().bg(surface.menu_background)),
        area,
    );
    let [title, content, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area.inner(Margin {
        horizontal: 2,
        vertical: 1,
    }));
    frame.render_widget(
        Paragraph::new("Allow outside access once?").style(Style::new().fg(surface.accent)),
        title,
    );
    let mut text = format!("{}\n{}\n", request.operation, request.path);
    if let Some((before, after)) = request
        .expected_text
        .as_ref()
        .zip(request.replacement.as_ref())
    {
        use std::fmt::Write as _;
        let _ = write!(text, "\nReplace\n{before}\n\nWith\n{after}");
    }
    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        content,
    );
    frame.render_widget(
        Paragraph::new("A Allow once   D Deny   Esc Back").style(muted(surface)),
        keys,
    );
}

fn render_activity(
    frame: &mut Frame,
    status: &WorkStatus<'_>,
    style: Style,
    area: Rect,
    padding: u16,
    surface: &SurfaceColors,
) {
    let area = inset_row(area);
    if status.label.is_empty() || area.is_empty() {
        return;
    }
    let width = usize::from(area.width);
    let action = if status.label.width() + status.action.width() + 3 <= width {
        status.action
    } else {
        status.shortcut
    };
    let show_action = !action.is_empty()
        && width >= action.width() + 8
        && !(status.shortcut.starts_with("Ctrl+") && width < 22);
    let action_width = if show_action { action.width() + 3 } else { 0 };
    let left_width = width - action_width;
    let marker = status
        .marker
        .map(|mark| format!("{mark} "))
        .unwrap_or_default();
    let details = status.details();
    let details = if marker.width() + details.width() + 10 <= left_width {
        details
    } else {
        String::new()
    };
    let label = trim_menu_text(
        &status.label,
        left_width.saturating_sub(marker.width() + details.width()),
    );
    let mut row = Line::from(vec![
        Span::styled(marker, style),
        Span::styled(label, style),
        Span::styled(details, muted(surface)),
    ]);
    if show_action {
        row.spans
            .push(Span::raw(" ".repeat(width - row.width() - action.width())));
        row.spans.push(Span::styled(action, muted(surface)));
    }
    frame.render_widget(
        Paragraph::new(row),
        Rect {
            y: area.y + padding,
            height: 1,
            ..area
        },
    );
}

fn modal_rows(app: &App, scene: Rect) -> usize {
    if app.search.is_some() || app.context.is_some() || app.queue.is_some() {
        return 1;
    }
    let limit = dialog::list_capacity(scene);
    let input = usize::from(dialog::input_rows(scene));
    let content = if let Some(dialog) = &app.lua_dialog {
        dialog.matches().len().clamp(1, limit) + input + 3
    } else if let Some(palette) = &app.palette {
        app.command_entries(palette.priority).len().clamp(1, limit) + input + 3
    } else if let Some(picker) = &app.models {
        if picker.manual.is_some() {
            input + 4
        } else {
            picker
                .choices
                .as_ref()
                .map_or(2, |choices| choices.models.len().clamp(2, limit))
                + input
                + 4
        }
    } else if let Some(editor) = &app.session_editor {
        let tags = editor.tags.as_ref().map_or(0, |tags| {
            tags.choices(&editor.input.text).len().min(limit) + 1
        });
        input + 4 + tags
    } else if let Some(picker) = &app.picker {
        picker.sessions.len().clamp(1, limit / 2) * 2 + input + 3
    } else if let Some(position) = app.activity.position {
        let turns = app.activity.turns(i64::MAX);
        let details = turns
            .get(position)
            .filter(|turn| app.activity.is_expanded(turn.id))
            .map_or(0, |turn| turn.details().len());
        turns.len().clamp(1, limit) + details.min(limit / 2) + 3
    } else {
        return 0;
    };
    content + usize::from(DIALOG_CHROME) + 2
}

fn draw_dialog(frame: &mut Frame, app: &App, scene: Rect, rows: usize) {
    if session_popup::draw(frame, app, scene) {
        return;
    }
    let area = if scene.width < 58 || scene.height < 11 {
        scene
    } else {
        let height = dialog::height(scene, u16::try_from(rows).unwrap_or(u16::MAX));
        frame
            .buffer_mut()
            .set_style(scene, Style::new().add_modifier(Modifier::DIM));
        Rect {
            y: scene.y + (scene.height - height) / 2,
            height,
            ..dialog::horizontal(scene)
        }
    };
    let menu = Menu {
        area,
        dialog: true,
        input_rows: dialog::input_rows(scene),
    };
    if let Some(dialog) = &app.lua_dialog {
        lua_dialog_view(frame, dialog, &app.ui.theme.surface, menu);
    } else if let Some(palette) = &app.palette {
        palette_view(frame, app, palette, menu);
    } else if let Some(picker) = &app.models {
        model_view(frame, app, picker, menu);
    } else if let Some(editor) = &app.session_editor {
        session_editor_view(frame, editor, app, menu);
    } else if let Some(picker) = &app.picker {
        picker_view(frame, picker, app, menu);
    } else if let Some(position) = app.activity.position {
        activity_view(frame, app, position, menu);
    }
}

pub(crate) fn centered(area: Rect, limit: u16) -> Rect {
    let gutter = if area.width >= 72 { 2 } else { 1 };
    let width = area.width.saturating_sub(gutter * 2).min(limit);
    Rect {
        x: area.x + (area.width - width) / 2,
        width,
        ..area
    }
}

fn conversation_area(outer: Rect, max_width: Option<u16>) -> Rect {
    centered(outer, max_width.unwrap_or(COLUMN_WIDTH))
}

pub(crate) fn composer_width(columns: u16, max_width: Option<u16>) -> u16 {
    inset_row(conversation_area(Rect::new(0, 0, columns, 1), max_width)).width
}

pub(crate) fn review_areas(area: Rect) -> Option<[Rect; 3]> {
    (area.width >= 88).then(|| {
        Layout::horizontal([
            Constraint::Length(28),
            Constraint::Length(2),
            Constraint::Min(1),
        ])
        .areas(area)
    })
}

pub(crate) fn section(frame: &mut Frame, area: Rect, title: &str, surface: &SurfaceColors) -> Rect {
    let title = Block::new()
        .title(Line::styled(
            format!(" {title} "),
            accent(surface).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::TOP)
        .border_style(Style::new().fg(surface.menu_border));
    let inner = inset_row(title.inner(area));
    frame.render_widget(title, area);
    inner
}

fn palette_view(frame: &mut Frame, app: &App, palette: &Palette, menu: Menu) {
    let surface = &app.ui.theme.surface;
    let entries = app.command_entries(palette.priority);
    let matches = palette.matches(&entries);
    let show_description = menu.rows() > menu.search_rows() + 1;
    let rows = menu
        .rows()
        .saturating_sub(menu.search_rows() + usize::from(show_description));
    let mut lines = menu_entries(
        matches.iter().map(|entry| {
            let shortcut = entry
                .shortcut
                .clone()
                .unwrap_or_else(|| format!("/{}", entry.name));
            (entry.title.clone(), shortcut)
        }),
        palette.position,
        rows,
        menu.width(),
        surface,
    );
    let selected = matches.get(palette.position).copied();
    if let Some(entry) = selected {
        if show_description {
            lines.push(Line::styled(
                single_line(&entry.description),
                muted(surface),
            ));
        }
    } else {
        lines.push(Line::styled("No matching commands", muted(surface)));
    }
    let hint = list_hint(matches.len(), palette.position, rows, action_hint(selected));
    search_menu(
        frame,
        menu,
        "Commands",
        &dialog::Input::new(&palette.query, "Search commands"),
        lines,
        &hint,
        surface,
    );
}

struct Suggestions {
    title: Option<&'static str>,
    rows: Vec<(String, String)>,
    position: usize,
    action: &'static str,
}

impl Suggestions {
    fn from_app(app: &App) -> Option<Self> {
        if let Some(picker) = &app.references {
            return Some(Self {
                title: Some(picker.title),
                rows: picker
                    .entries
                    .iter()
                    .map(|entry| (entry.label.clone(), entry.detail.clone()))
                    .collect(),
                position: picker.position,
                action: "Enter Insert",
            });
        }
        let position = app.slash?;
        let prefix = actions::slash_prefix(&app.composer.text)?;
        let entries = app.command_entries(actions::Priority::Regular);
        let matches = actions::slash_matches(prefix, &entries);
        Some(Self {
            title: None,
            rows: matches
                .iter()
                .map(|entry| (format!("/{}", entry.name), entry.description.clone()))
                .collect(),
            position,
            action: action_hint(matches.get(position).copied()),
        })
    }

    fn height(&self) -> u16 {
        let rows = u16::try_from(self.rows.len().clamp(1, 6)).unwrap_or(6);
        rows + INLINE_MENU_CHROME + u16::from(self.title.is_some())
    }

    fn draw(self, frame: &mut Frame, area: Rect, surface: &SurfaceColors) {
        let area = Rect {
            width: area.width.min(INLINE_MENU_WIDTH),
            ..area
        };
        let menu = Menu {
            area,
            dialog: false,
            input_rows: 0,
        };
        let rows = menu
            .rows()
            .saturating_sub(usize::from(self.title.is_some()));
        let total = self.rows.len();
        let mut lines: Vec<_> = self
            .title
            .into_iter()
            .map(|title| Line::styled(title, accent(surface)))
            .collect();
        lines.extend(menu_entries(
            self.rows.into_iter(),
            self.position,
            rows,
            menu.width(),
            surface,
        ));
        if lines.is_empty() && rows > 0 {
            lines.push(Line::styled("No matching commands", muted(surface)));
        }
        let hint = list_hint(total, self.position, rows, self.action);
        menu.paint(frame, lines, &hint, surface);
    }
}

fn action_hint(entry: Option<&actions::Entry>) -> &'static str {
    match entry {
        Some(entry) if entry.takes_arguments => "Enter Add arguments",
        Some(_) => "Enter Run",
        None => "",
    }
}

/// Draws a `rexy.ui.select` list with its filter, or a `rexy.ui.input` field.
fn lua_dialog_view(
    frame: &mut Frame,
    dialog: &crate::lua_dialog::Dialog,
    surface: &SurfaceColors,
    menu: Menu,
) {
    use crate::ui::prompts::Kind;
    let (lines, hint, placeholder) = match &dialog.request.kind {
        Kind::Select(items) => {
            let matches = dialog.matches();
            let rows = menu.rows().saturating_sub(menu.search_rows());
            let mut lines = menu_entries(
                matches.iter().map(|index| {
                    let item = &items[*index];
                    (item.label.clone(), item.detail.clone())
                }),
                dialog.position,
                rows,
                menu.width(),
                surface,
            );
            if matches.is_empty() {
                lines.push(Line::styled("No matching choices", muted(surface)));
            }
            let action = if matches.is_empty() {
                ""
            } else {
                "Enter Choose"
            };
            let hint = list_hint(matches.len(), dialog.position, rows, action);
            (lines, hint, "Filter")
        }
        Kind::Input { .. } => (Vec::new(), "Enter Confirm  Esc Cancel".into(), ""),
    };
    search_menu(
        frame,
        menu,
        &dialog.request.title,
        &dialog::Input::new(&dialog.text, placeholder),
        lines,
        &hint,
        surface,
    );
}

fn list_hint(total: usize, position: usize, rows: usize, action: &str) -> String {
    let keys = if action.is_empty() {
        "Esc Back".into()
    } else {
        format!("{action}  Esc Back")
    };
    if total > rows {
        format!("↑↓  {keys}  ·  {}/{total}", position + 1)
    } else if total > 1 {
        format!("↑↓  {keys}")
    } else {
        keys
    }
}

fn model_view(frame: &mut Frame, app: &App, picker: &ModelPicker, menu: Menu) {
    let surface = &app.ui.theme.surface;
    let matches = picker.matches();
    let scope = picker
        .manual_connection
        .as_ref()
        .map_or("This session", |(_, provider)| provider.as_str());
    let mut detail = vec![Line::styled(clean(scope), muted(surface))];
    if picker.saving {
        detail.push(Line::styled("Switching model…", muted(surface)));
    } else if let Some(error) = &picker.failure {
        detail.push(Line::styled(
            clean(error),
            Style::new().fg(app.ui.theme.activity.error),
        ));
    } else if let Some(notice) = picker
        .choices
        .as_ref()
        .and_then(|choices| choices.notice.as_deref())
    {
        detail.push(Line::styled(clean(notice), muted(surface)));
    } else if picker.choices.is_none() {
        detail.push(Line::styled("Loading models…", muted(surface)));
    } else if matches.is_empty() && picker.manual.is_none() {
        detail.push(Line::styled("No matching models", muted(surface)));
    }
    if let Some(input) = &picker.manual {
        search_menu(
            frame,
            menu,
            "Enter model ID",
            &dialog::Input::new(input, "Exact provider model ID"),
            detail,
            "Enter Switch  Esc Back",
            surface,
        );
        return;
    }
    let rows = menu
        .rows()
        .saturating_sub(menu.search_rows() + detail.len());
    detail.extend(menu_entries(
        matches.iter().map(|entry| {
            let active = picker.choices.as_ref().is_some_and(|choices| {
                entry.id == choices.current && entry.connection == choices.current_connection
            });
            (
                entry.label.clone(),
                if active {
                    format!("Current · {}", entry.provider)
                } else {
                    entry.provider.clone()
                },
            )
        }),
        picker.position,
        rows,
        menu.width(),
        surface,
    ));
    let hint = model_hint(app, picker, matches.len(), rows);
    search_menu(
        frame,
        menu,
        "Switch model",
        &dialog::Input::new(&picker.query, "Search models"),
        detail,
        &hint,
        surface,
    );
}

fn model_hint(app: &App, picker: &ModelPicker, total: usize, rows: usize) -> String {
    if !picker
        .choices
        .as_ref()
        .is_some_and(|choices| choices.selectable)
    {
        return "Esc Back".into();
    }
    if matches!(app.phase, Phase::Running | Phase::Pausing) {
        return "Ctrl+C Pause  Esc Back".into();
    }
    list_hint(
        total,
        picker.position,
        rows,
        if total == 0 {
            "F4 Enter ID"
        } else {
            "Enter Switch  F4 Enter ID"
        },
    )
}

fn menu_entries(
    entries: impl Iterator<Item = (String, String)>,
    position: usize,
    height: usize,
    width: usize,
    surface: &SurfaceColors,
) -> Vec<Line<'static>> {
    let offset = if position == usize::MAX {
        0
    } else {
        (position + 1).saturating_sub(height)
    };
    entries
        .enumerate()
        .skip(offset)
        .take(height)
        .map(|(index, (name, description))| {
            let description = trim_menu_text(&single_line(&description), width / 2);
            let gap = usize::from(!description.is_empty()) * 2;
            let name_room = width.saturating_sub(3 + gap + description.width());
            let name = trim_menu_text(&single_line(&name), name_room);
            let space = name_room.saturating_sub(name.width()) + gap;
            let focused = index == position;
            let marker = if focused { "› " } else { "  " };
            let mut row = Line::from(vec![
                Span::styled(marker, accent(surface)),
                Span::raw(name),
                Span::raw(" ".repeat(space)),
                Span::styled(description, muted(surface)),
                Span::raw(" "),
            ]);
            if focused {
                row = row.style(
                    Style::new()
                        .bg(surface.selection_background)
                        .add_modifier(Modifier::BOLD),
                );
            }
            row
        })
        .collect()
}

fn trim_menu_text(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut remaining = width - 1;
    let mut clipped: String = text
        .graphemes(true)
        .take_while(|grapheme| {
            let columns = grapheme.width();
            if columns > remaining {
                return false;
            }
            remaining -= columns;
            true
        })
        .collect();
    clipped.push('…');
    clipped
}

fn search_menu(
    frame: &mut Frame,
    menu: Menu,
    title: &str,
    input: &dialog::Input<'_>,
    entries: Vec<Line<'static>>,
    hint: &str,
    surface: &SurfaceColors,
) {
    let mut lines = vec![Line::styled(
        title.to_owned(),
        accent(surface).add_modifier(Modifier::BOLD),
    )];
    lines.resize(menu.search_rows(), Line::default());
    lines.extend(entries);
    menu.paint(frame, lines, hint, surface);
    let body = menu.body();
    let height = menu.input_rows.min(body.height.saturating_sub(1));
    input.paint(
        frame,
        Rect {
            y: body.y + 1,
            height,
            ..body
        },
        surface,
    );
}

#[derive(Clone, Copy)]
struct Menu {
    area: Rect,
    dialog: bool,
    input_rows: u16,
}

impl Menu {
    fn outlined(self) -> bool {
        self.dialog && self.area.height >= 6
    }

    fn rows(self) -> usize {
        let chrome = if self.outlined() {
            DIALOG_CHROME
        } else {
            INLINE_MENU_CHROME
        };
        usize::from(self.area.height.saturating_sub(chrome))
    }

    fn search_rows(self) -> usize {
        let rows = 1 + usize::from(self.input_rows);
        rows + usize::from(self.rows() >= rows + 4)
    }

    fn width(self) -> usize {
        usize::from(self.area.width.saturating_sub(MENU_PADDING * 2))
    }

    fn body(self) -> Rect {
        Rect::new(
            self.area.x + MENU_PADDING.min(self.area.width),
            self.area.y + 1,
            self.area.width.saturating_sub(MENU_PADDING * 2),
            u16::try_from(self.rows()).unwrap_or_default(),
        )
    }

    fn paint(self, frame: &mut Frame, lines: Vec<Line<'_>>, hint: &str, surface: &SurfaceColors) {
        let area = self.area;
        if area.is_empty() {
            return;
        }
        let borders = if self.outlined() {
            Borders::ALL
        } else {
            Borders::TOP
        };
        let body = self.body();
        frame.render_widget(Clear, area);
        frame.render_widget(
            Block::new()
                .borders(borders)
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(surface.menu_border))
                .style(Style::new().bg(surface.menu_background)),
            area,
        );
        if !body.is_empty() {
            frame.render_widget(
                Paragraph::new(lines)
                    .style(Style::new().fg(surface.text).bg(surface.menu_background)),
                body,
            );
        }
        if area.height > 1 {
            frame.render_widget(
                Paragraph::new(hint).style(muted(surface).bg(surface.menu_background)),
                Rect::new(body.x, body.bottom(), body.width, 1),
            );
        }
    }
}

fn activity_view(frame: &mut Frame, app: &App, position: usize, menu: Menu) {
    let surface = &app.ui.theme.surface;
    let turns = app.activity.turns(i64::MAX);
    let expanded = turns
        .get(position)
        .filter(|turn| app.activity.is_expanded(turn.id));
    let details = expanded.map_or_else(Vec::new, crate::activity::Turn::details);
    let rows = turns.len().max(1);
    let width = menu.width();
    let available = menu.rows().saturating_sub(2);
    let rows = rows.min(
        available
            .saturating_sub(details.len().min(available / 3))
            .max(1),
    );
    let mut lines = vec![
        Line::styled("Activity", accent(surface)),
        Line::styled(
            format!("Transcript tools  {}", app.activity.tools.label()),
            muted(surface),
        ),
    ];
    if turns.is_empty() {
        lines.push(Line::styled("No activity yet", muted(surface)));
    } else {
        lines.extend(menu_entries(
            turns.iter().map(|turn| (turn.title(), String::new())),
            position,
            rows,
            width,
            surface,
        ));
        let detail_rows = available.saturating_sub(rows);
        let remaining = details.len().saturating_sub(app.activity.detail_offset);
        let show_range =
            detail_rows > 1 && (remaining > detail_rows || app.activity.detail_offset > 0);
        let shown = (detail_rows - usize::from(show_range)).min(remaining);
        lines.extend(
            details
                .iter()
                .skip(app.activity.detail_offset)
                .take(shown)
                .enumerate()
                .map(|(index, detail)| {
                    let selected = index == 0;
                    let marker = if selected { "▸" } else { " " };
                    let text = trim_menu_text(&single_line(&detail.text), width.saturating_sub(4));
                    let style = activity_style(detail.tone, &app.ui.theme.activity);
                    let style = if selected {
                        style.add_modifier(Modifier::BOLD)
                    } else {
                        style
                    };
                    Line::styled(format!("  {marker} {text}"), style)
                }),
        );
        if show_range {
            let hint = format!(
                "Details {}–{} of {}   PgUp/PgDn",
                app.activity.detail_offset + 1,
                app.activity.detail_offset + shown,
                details.len(),
            );
            lines.push(Line::styled(hint, muted(surface)));
        }
    }
    let action = if turns.is_empty() {
        ""
    } else if details
        .get(app.activity.detail_offset)
        .is_some_and(|detail| detail.output.is_some())
    {
        "Enter Collapse  O Output"
    } else if expanded.is_some() {
        "Enter Collapse"
    } else {
        "Enter Expand"
    };
    let hint = list_hint(turns.len(), position, rows, action);
    menu.paint(frame, lines, &hint, surface);
}

/// Draws script panels around the transcript, in the order the script lists them.
///
/// Each panel takes space from what the previous panels left. A `replace`
/// panel uses all remaining space, so the transcript and later panels are not
/// drawn. A panel that does not fit is skipped.
fn panels_view(frame: &mut Frame, app: &App, area: Rect) -> Viewport {
    let mut remaining = area;
    for panel in &app.ui.panels {
        let Some((panel_area, rest)) = split_panel(panel, remaining) else {
            continue;
        };
        draw_panel(frame, app, panel, panel_area);
        match rest {
            Some(rest) => remaining = rest,
            None => return Viewport::default(),
        }
    }
    transcript_view(frame, app, remaining)
}

/// Returns the panel's area and the area left for the rest of the view.
fn split_panel(panel: &Panel, area: Rect) -> Option<(Rect, Option<Rect>)> {
    match panel.placement {
        Placement::Replace => Some((area, None)),
        Placement::Top | Placement::Bottom if area.height >= 8 => {
            let height = u16::try_from(panel.lines.len() + 2)
                .unwrap_or_default()
                .clamp(3, area.height / 2);
            let bottom = matches!(panel.placement, Placement::Bottom);
            let rest = Rect {
                height: area.height - height,
                y: area.y + if bottom { 0 } else { height },
                ..area
            };
            let panel_area = Rect {
                height,
                y: if bottom { rest.bottom() } else { area.y },
                ..area
            };
            Some((panel_area, Some(rest)))
        }
        Placement::Left | Placement::Right if area.width >= 36 => {
            let width = area.width / 3;
            let right = matches!(panel.placement, Placement::Right);
            let rest = Rect {
                width: area.width - width,
                x: area.x + if right { 0 } else { width },
                ..area
            };
            let panel_area = Rect {
                width,
                x: if right { rest.right() } else { area.x },
                ..area
            };
            Some((panel_area, Some(rest)))
        }
        _ => None,
    }
}

fn draw_panel(frame: &mut Frame, app: &App, panel: &Panel, area: Rect) {
    let surface = &app.ui.theme.surface;
    let title = single_line(&panel.title);
    let lines: Vec<_> = panel
        .lines
        .iter()
        .map(|line| line.render(&app.ui.theme))
        .collect();
    let block = Block::bordered().title(title).border_style(muted(surface));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn single_line(text: &str) -> String {
    clean(text).replace('\n', " ")
}

fn header_view(frame: &mut Frame, app: &App, area: Rect) {
    let surface = &app.ui.theme.surface;
    let project = app.info.as_ref().and_then(|info| {
        info.workspace
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
    });
    let title = sessions::title(app.title.as_deref(), app.fallback_title.as_deref());
    if area.is_empty() {
        return;
    }
    let row = Rect { height: 1, ..area };
    let project = project.map_or_else(String::new, |name| {
        trim_menu_text(&single_line(name), usize::from(area.width / 3).min(24))
    });
    let project_width = u16::try_from(project.width()).unwrap_or_default();
    let available = row
        .width
        .saturating_sub(project_width + u16::from(!project.is_empty()) * 2);
    let title = trim_menu_text(&single_line(title), usize::from(available));
    frame.render_widget(
        Paragraph::new(title).style(Style::new().add_modifier(Modifier::BOLD)),
        Rect {
            width: available,
            ..row
        },
    );
    if project_width != 0 {
        frame.render_widget(
            Paragraph::new(project).style(muted(surface)),
            Rect::new(row.right() - project_width, row.y, project_width, 1),
        );
    }
}

fn transcript_view(frame: &mut Frame, app: &App, area: Rect) -> Viewport {
    let surface = &app.ui.theme.surface;
    let mut viewport = Viewport {
        height: Some(area.height),
        ..Viewport::default()
    };
    if area.is_empty() {
        return viewport;
    }
    let height = if app.scroll == 0 && app.jump.is_none() {
        area.height
    } else {
        app.scroll_height.unwrap_or(area.height)
    };
    let available = transcript_blocks(app, Rect { height, ..area });
    let blocks: Vec<_> = if app.jump.is_some() {
        available.collect()
    } else {
        // Layout starts at the newest end. Older blocks cannot change the visible rows.
        let mut needed = app.scroll.saturating_add(usize::from(height) + 1);
        let mut tail = Vec::new();
        for (sequence, block) in available.rev() {
            needed = needed.saturating_sub(block.height() + 1);
            tail.push((sequence, block));
            if needed == 0 {
                break;
            }
        }
        tail.reverse();
        tail
    };
    if blocks.is_empty() {
        viewport.rendered_scroll = app.jump.is_none().then_some(0);
        empty_transcript(frame, app, area);
        return viewport;
    }
    viewport.transcript = Some(area);
    let total = blocks
        .iter()
        .map(|(_, block)| block.height() + 1)
        .sum::<usize>()
        .saturating_sub(1);
    let bottom = total.saturating_sub(usize::from(height));
    let mut skip = if let Some(jump) = &app.jump {
        let start = blocks
            .iter()
            .take_while(|(sequence, _)| *sequence != jump.sequence)
            .map(|(_, block)| block.height() + 1)
            .sum::<usize>();
        start.saturating_add_signed(jump.offset).min(bottom)
    } else {
        // The layout can reach the oldest block before it uses the requested offset.
        let scroll = app.scroll.min(bottom);
        viewport.rendered_scroll = Some(scroll);
        bottom - scroll
    };
    let mut remaining = area;
    for (sequence, block) in blocks {
        let height = block.height();
        if skip > height {
            skip -= height + 1;
            continue;
        }
        let shown = u16::try_from(height - skip)
            .unwrap_or(u16::MAX)
            .min(remaining.height);
        if shown != 0 {
            let selected = app
                .jump
                .as_ref()
                .is_some_and(|jump| jump.sequence == sequence);
            let visible = Rect {
                height: shown,
                ..remaining
            };
            if block.toggle_activity {
                viewport.activity.push((inset_row(visible), sequence));
            }
            if let Some((kind, link)) = block.visible_link(visible, skip) {
                match kind {
                    TranscriptLink::Edit(id) => viewport.edits.push((link, id)),
                    TranscriptLink::Task(source) => viewport.tasks.push((link, source)),
                }
            }
            block.draw(frame, visible, skip, selected, surface);
        }
        let used = shown.saturating_add(1).min(remaining.height);
        remaining.y += used;
        remaining.height -= used;
        skip = 0;
        if remaining.height == 0 {
            break;
        }
    }
    viewport
}

fn empty_transcript(frame: &mut Frame, app: &App, area: Rect) {
    let surface = &app.ui.theme.surface;
    let text = match app.phase {
        Phase::Connecting => "Opening workspace…",
        Phase::Disconnected => "Server connection closed.",
        _ if app.mode == ConnectionMode::Offline => {
            "Offline session. Type hello to try a local reply."
        }
        _ => return,
    };
    frame.render_widget(
        Paragraph::new(text)
            .style(muted(surface))
            .wrap(Wrap { trim: true }),
        inset_row(area),
    );
}

fn inset_row(area: Rect) -> Rect {
    Rect {
        x: area.x + INLINE_INSET.min(area.width),
        width: area.width.saturating_sub(INLINE_INSET * 2),
        ..area
    }
}

struct TranscriptBlock {
    paragraph: Paragraph<'static>,
    rows: usize,
    width: u16,
    padding: usize,
    user: Option<UserAlignment>,
    toggle_activity: bool,
    link: Option<(TranscriptLink, u16)>,
}

#[derive(Clone, Copy)]
enum TranscriptLink {
    Edit(i64),
    Task(i64),
}

impl TranscriptBlock {
    fn new(lines: Vec<Line<'static>>, kind: LineKind, area: Rect, ui: &Ui) -> Self {
        let surface = &ui.theme.surface;
        let user = matches!(kind, LineKind::User).then_some(ui.user_alignment);
        let padding = usize::from(user.is_some() && area.height >= 12);
        let style = match kind {
            LineKind::User => Style::new().fg(surface.text),
            LineKind::Assistant | LineKind::AppliedEdit => Style::new(),
            LineKind::Tool => muted(surface),
        };
        let text_alignment = if user == Some(UserAlignment::Right) {
            Alignment::Right
        } else {
            Alignment::Left
        };
        let width = transcript_width(kind, area, ui.max_width);
        let mut rows = lines.len();
        let mut paragraph = Paragraph::new(lines).style(style).alignment(text_alignment);
        if kind != LineKind::AppliedEdit {
            paragraph = paragraph.wrap(Wrap { trim: false });
            rows = paragraph.line_count(width);
        }
        Self {
            paragraph,
            rows,
            width,
            padding,
            user,
            toggle_activity: false,
            link: None,
        }
    }

    fn height(&self) -> usize {
        self.rows + self.padding * 2
    }

    fn message(
        entry: &crate::app::Line,
        area: Rect,
        ui: &Ui,
        tool_count: Option<usize>,
        today: Date,
    ) -> Self {
        if let Some(preview) = &entry.edit {
            return Self::applied_edit(preview, area, ui);
        }
        let mut lines = if let Some(markdown) = entry.markdown(ui.theme.markdown) {
            let width = usize::from(transcript_width(entry.kind, area, ui.max_width));
            markdown.lines(width)
        } else if entry.kind == LineKind::Tool {
            tool_rows(&entry.text)
        } else {
            text_rows(&entry.text)
        };
        lines.extend(
            ui.annotation(entry.sequence)
                .iter()
                .map(|line| line.render(&ui.theme)),
        );
        if let Some(details) = message_details(entry.metadata, today, tool_count, ui.theme.metadata)
        {
            if entry.kind == LineKind::Assistant && !lines.is_empty() && area.height >= 6 {
                lines.push(Line::default());
            }
            lines.push(details);
        }
        Self::new(lines, entry.kind, area, ui)
    }

    fn task(update: &rexy_protocol::TaskUpdate, area: Rect, ui: &Ui) -> Self {
        let surface = &ui.theme.surface;
        let mut lines = text_rows(&crate::task_result::transcript_text(update));
        let link = crate::task_result::DETAILS_LINK;
        lines.push(Line::styled(link, Style::new().fg(surface.accent)));
        let mut block = Self::new(lines, LineKind::Assistant, area, ui);
        let link_width = u16::try_from(link.width()).unwrap_or_default();
        block.link = Some((TranscriptLink::Task(update.source_sequence), link_width));
        block
    }

    fn applied_edit(preview: &Preview, area: Rect, ui: &Ui) -> Self {
        let surface = &ui.theme.surface;
        let width = usize::from(transcript_width(LineKind::AppliedEdit, area, ui.max_width));
        let colors = ui.theme.markdown;
        let title = match preview.patch.path() {
            Some(path) => format!("Applied edit · {path}"),
            None => "Applied edit".into(),
        };
        let mut lines = vec![Line::styled(
            trim_menu_text(&title, width),
            Style::new().fg(colors.strong).add_modifier(Modifier::BOLD),
        )];
        let mut patch = preview.patch.lines(width, colors, false);
        let partial = preview.partial || patch.len() > PREVIEW_LIMIT;
        patch.truncate(PREVIEW_LIMIT);
        if patch.is_empty() && !partial {
            patch.push(Line::styled("No textual changes", muted(surface)));
        }
        lines.extend(patch);

        let edit_link = if let Some(id) = preview.id {
            let label = if partial {
                "Partial diff · Open full diff (Alt+D)"
            } else {
                "Open full diff (Alt+D)"
            };
            lines.push(Line::styled(
                label,
                Style::new()
                    .fg(colors.link)
                    .add_modifier(Modifier::UNDERLINED),
            ));
            Some((id, u16::try_from(label.width()).unwrap_or_default()))
        } else {
            if partial {
                lines.push(Line::styled(
                    "Partial diff · F3 for full diff",
                    muted(surface),
                ));
            }
            None
        };
        let mut block = Self::new(lines, LineKind::AppliedEdit, area, ui);
        block.link = edit_link.map(|(id, width)| (TranscriptLink::Edit(id), width));
        block
    }

    fn visible_link(&self, visible: Rect, skip: usize) -> Option<(TranscriptLink, Rect)> {
        let (kind, width) = self.link?;
        let offset = self.rows.checked_sub(1 + skip)?;
        if offset >= usize::from(visible.height) || width == 0 || self.width == 0 {
            return None;
        }
        let content = inset_row(visible);
        let link = Rect::new(
            content.x,
            content.y + u16::try_from(offset).ok()?,
            self.width.min(width),
            1,
        );
        Some((kind, link))
    }

    fn draw(
        self,
        frame: &mut Frame,
        area: Rect,
        skip: usize,
        selected: bool,
        surface: &SurfaceColors,
    ) {
        let right = self.user == Some(UserAlignment::Right);
        let shows_content =
            skip < self.padding + self.rows && skip + usize::from(area.height) > self.padding;
        if selected && shows_content {
            paint_surface(
                frame,
                area,
                surface.composer_background,
                surface.accent,
                right,
            );
        } else if self.user.is_some() && shows_content {
            paint_surface(
                frame,
                area,
                surface.message_background,
                surface.message_border,
                right,
            );
        }
        let blank = u16::try_from(self.padding.saturating_sub(skip))
            .unwrap_or_default()
            .min(area.height);
        let offset = skip.saturating_sub(self.padding);
        let mut text = inset_row(area);
        text.width = self.width;
        text.y += blank;
        text.height = (area.height - blank)
            .min(u16::try_from(self.rows.saturating_sub(offset)).unwrap_or(u16::MAX));
        if !text.is_empty() {
            frame.render_widget(
                self.paragraph
                    .scroll((u16::try_from(offset).unwrap_or(u16::MAX), 0)),
                text,
            );
        }
    }
}

fn transcript_width(kind: LineKind, area: Rect, max_width: Option<u16>) -> u16 {
    let width = inset_row(area).width;
    if matches!(kind, LineKind::Assistant | LineKind::AppliedEdit) {
        width.min(max_width.unwrap_or(REPLY_WIDTH))
    } else {
        width
    }
}

fn message_details(
    metadata: MessageMetadata,
    today: Date,
    tool_count: Option<usize>,
    color: Color,
) -> Option<Line<'static>> {
    let mut parts = Vec::new();
    parts.extend(message_time(metadata, today));
    if let Some(elapsed) = metadata.turn_elapsed_ms {
        parts.push(format!("{} elapsed", elapsed_label(elapsed)));
    }
    if let Some(generation) = metadata.generation {
        parts.push(format!("{} output tokens", generation.output_tokens));
        let speed = if let Some(duration) = generation.duration_ms.filter(|ms| *ms > 0) {
            let rate = f64::from(generation.output_tokens) * 1000.0 / f64::from(duration);
            format!("{rate:.1}\u{a0}tok/s")
        } else {
            "Speed unavailable".into()
        };
        parts.push(speed);
    }
    if let Some(total) = tool_count {
        let label = if total == 1 {
            "tool call"
        } else {
            "tool calls"
        };
        parts.push(format!("{total} {label}"));
    }
    (!parts.is_empty()).then(|| Line::styled(parts.join("  ·  "), Style::new().fg(color)))
}

fn message_time(metadata: MessageMetadata, today: Date) -> Option<String> {
    let timestamp = Timestamp::from_millisecond(metadata.at_ms?).ok()?;
    let local = timestamp.to_zoned(TimeZone::system());
    let format = if local.date() == today {
        "%H:%M"
    } else {
        "%Y-%m-%d %H:%M"
    };
    Some(local.strftime(format).to_string())
}

fn text_rows(text: &str) -> Vec<Line<'static>> {
    clean(text)
        .split('\n')
        .map(|line| Line::raw(line.to_owned()))
        .collect()
}

fn tool_rows(text: &str) -> Vec<Line<'static>> {
    let indented = clean(text).replace('\n', "\n    ");
    text_rows(&format!("└─  {indented}"))
}

enum TranscriptEntry<'a> {
    Message(&'a crate::app::Line),
    Task(&'a rexy_protocol::TaskUpdate),
    Activity(Vec<Detail>, bool),
}

fn transcript_blocks(
    app: &App,
    area: Rect,
) -> impl DoubleEndedIterator<Item = (i64, TranscriptBlock)> + '_ {
    let boundary = app.conversation.as_ref().map(|view| view.source_through);
    let following = app.scroll == 0 && app.jump.is_none();
    let through = if following {
        i64::MAX
    } else {
        app.scroll_through
    };
    let width = usize::from(transcript_width(
        LineKind::Assistant,
        area,
        app.ui.max_width,
    ));
    let today = Zoned::now().date();
    let mut messages: Vec<_> = app
        .transcript
        .iter()
        .filter(|entry| {
            entry.sequence <= through
                && (!matches!(entry.kind, LineKind::User)
                    || boundary.is_none_or(|limit| entry.sequence <= limit))
        })
        .map(|entry| {
            (
                entry.anchor,
                entry.sequence,
                TranscriptEntry::Message(entry),
            )
        })
        .collect();
    messages.extend(
        app.task_updates_at(through)
            .map(|(sequence, update)| (sequence, sequence, TranscriptEntry::Task(update))),
    );
    let turns = app.activity.turns(through);
    let mut tool_counts = std::collections::BTreeMap::new();
    for turn in &turns {
        if let Some(reply) = turn.reply.filter(|_| turn.tool_count() > 0) {
            tool_counts.insert(reply, turn.tool_count());
        }
        let lines = app.activity.transcript(turn);
        if !lines.is_empty() {
            messages.push((
                turn.anchor,
                turn.id,
                TranscriptEntry::Activity(lines, app.activity.can_toggle(turn)),
            ));
        }
    }
    // Keep the activity after all user messages delivered for this reply.
    messages.sort_by_key(|(anchor, sequence, _)| (*anchor, (*sequence).max(*anchor)));
    let blocks = messages.into_iter().map(move |(_, sequence, item)| {
        let block = match item {
            TranscriptEntry::Message(entry) => {
                let tool_count = tool_counts.get(&sequence).copied();
                TranscriptBlock::message(entry, area, &app.ui, tool_count, today)
            }
            TranscriptEntry::Task(update) => TranscriptBlock::task(update, area, &app.ui),
            TranscriptEntry::Activity(details, toggle) => {
                let lines = activity_rows(details, &app.ui.theme.activity);
                let mut block = TranscriptBlock::new(lines, LineKind::Tool, area, &app.ui);
                block.toggle_activity = toggle;
                block
            }
        };
        (sequence, block)
    });
    let draft = app.displayed_draft().into_iter().map(move |draft| {
        let lines = draft.markdown.lines(width);
        (
            i64::MAX,
            TranscriptBlock::new(lines, LineKind::Assistant, area, &app.ui),
        )
    });
    let queued = app
        .conversation
        .iter()
        .filter(move |view| following && view.waiting > 0)
        .map(move |view| {
            let mut preview = vec![Line::raw(format!("Queued ({})", view.waiting))];
            preview.extend(
                view.previews
                    .iter()
                    .map(|text| Line::raw(single_line(text))),
            );
            (
                i64::MAX,
                TranscriptBlock::new(preview, LineKind::Tool, area, &app.ui),
            )
        });
    blocks.chain(draft).chain(queued)
}

fn activity_rows(details: Vec<Detail>, colors: &ActivityColors) -> Vec<Line<'static>> {
    details
        .into_iter()
        .enumerate()
        .map(|(index, detail)| {
            let prefix = if index == 0 { "└─  " } else { "    " };
            Line::from(vec![
                Span::raw(prefix),
                Span::styled(
                    single_line(&detail.text),
                    activity_style(detail.tone, colors),
                ),
            ])
        })
        .collect()
}

fn paint_surface(frame: &mut Frame, area: Rect, background: Color, rail: Color, right: bool) {
    frame.render_widget(Block::new().style(Style::new().bg(background)), area);
    if !area.is_empty() {
        let x = if right { area.right() - 1 } else { area.x };
        let rail_area = Rect {
            x,
            width: 1,
            ..area
        };
        let lines = std::iter::repeat_n(
            Line::styled(if right { "▕" } else { "▏" }, Style::new().fg(rail)),
            usize::from(area.height),
        )
        .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), rail_area);
    }
}

fn workspace_view(frame: &mut Frame, info: &rexy_protocol::ServerInfo, app: &App, area: Rect) {
    let surface = &app.ui.theme.surface;
    let body = section(frame, area, "Workspace details", surface);
    let model = app.current_model.as_deref();
    let backend = clean(&info.sandbox.backend);
    let starting = info.sandbox.startup == rexy_protocol::SandboxStartup::Starting;
    let sandbox_status = if starting {
        "starting"
    } else if info.sandbox.unavailable.is_some() {
        "unavailable"
    } else {
        "ready"
    };
    let mut lines = vec![
        Line::styled(
            clean(&workspace_label(&info.workspace)),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Line::raw(format!("Model  {}", clean(model.unwrap_or(&info.model)))),
    ];
    lines.push(Line::raw(match info.project_config {
        Some(true) => "Project settings  enabled",
        Some(false) => "Project settings  disabled (use --workspace-config or --trust-workspace)",
        None => "Project settings  not reported by server",
    }));
    if let Some(id) = &app.session {
        lines.push(Line::styled(
            format!("Session  {}", clean(id)),
            muted(surface),
        ));
    }
    if let Some(provider) = app.provider_label() {
        lines.push(Line::styled(
            format!("Connection  {}", clean(provider)),
            muted(surface),
        ));
    }
    if model.is_some_and(|model| model != info.model) {
        lines.push(Line::styled(
            format!("Provider default  {}", clean(&info.model)),
            muted(surface),
        ));
    }
    if let Phase::Stopped(reason) = &app.phase {
        if let Some(problem) = sign_in_problem(app.provider_label(), reason) {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                format!("Sign-in  {problem}"),
                activity_style(Tone::Error, &app.ui.theme.activity),
            ));
        }
    }
    lines.extend([
        Line::raw(""),
        Line::raw(format!("Sandbox  {backend} {sandbox_status}")),
    ]);
    if let Some(reason) = info.sandbox.unavailable.as_ref().filter(|_| !starting) {
        lines.push(Line::styled(clean(reason), muted(surface)));
    }
    if let Some(guest) = &info.sandbox.development {
        let status = if guest.starting {
            "starting"
        } else if guest.unavailable.is_some() {
            "unavailable"
        } else {
            "ready"
        };
        lines.push(Line::raw(format!("Development guest  {status}")));
        if let Some(reason) = &guest.unavailable {
            lines.push(Line::styled(clean(reason), muted(surface)));
        }
    }
    if info.sandbox.unavailable != info.commands_unavailable {
        if let Some(reason) = &info.commands_unavailable {
            lines.push(Line::raw(""));
            lines.push(Line::raw(format!("Commands  {}", clean(reason))));
        }
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), body);
}

/// Explains a sign-in stop using the provider the server reported.
fn sign_in_problem(provider: Option<&str>, reason: &str) -> Option<String> {
    if !matches!(
        reason,
        "provider_unauthorized" | "chatgpt_account_needs_attention"
    ) {
        return None;
    }
    let provider = provider.map(clean);
    let text = match provider
        .as_deref()
        .map(|label| label.split_once(" · ").map_or(label, |(name, _)| name))
    {
        Some("ChatGPT") => {
            "ChatGPT sign-in was rejected or has expired. Run `rexy login`, then press Ctrl+R."
                .to_owned()
        }
        Some("Anthropic" | "Anthropic API") => {
            "Anthropic rejected the API key (401). Check ANTHROPIC_API_KEY, then press Ctrl+R."
                .to_owned()
        }
        Some("OpenAI" | "OpenAI API") => {
            "OpenAI rejected the API key (401). Check OPENAI_API_KEY, then press Ctrl+R.".to_owned()
        }
        Some(other) => {
            format!("{other} rejected the credentials (401). Check them, then press Ctrl+R.")
        }
        None => {
            "The provider rejected the credentials (401). Check them, then press Ctrl+R.".to_owned()
        }
    };
    Some(text)
}

fn workspace_label(path: &str) -> Cow<'_, str> {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return Cow::Owned(format!(r"\\{share}"));
    }
    if let Some(drive_path) = path.strip_prefix(r"\\?\") {
        if matches!(drive_path.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic())
        {
            return Cow::Borrowed(drive_path);
        }
    }
    Cow::Borrowed(path)
}

fn picker_view(frame: &mut Frame, picker: &Picker, app: &App, menu: Menu) {
    let surface = &app.ui.theme.surface;
    let matches = picker.matches();
    let width = menu.width();
    let rows = menu.rows().saturating_sub(menu.search_rows() + 1) / 2;
    let offset = (picker.position + 1).saturating_sub(rows);
    let mut lines = vec![Line::styled("F5  New session", accent(surface))];
    for (index, item) in matches.iter().enumerate().skip(offset).take(rows) {
        lines.extend(session_row(
            item,
            app.session.as_deref(),
            width,
            index == picker.position,
            surface,
        ));
    }
    if matches.is_empty() {
        let message = if picker.query.is_empty() {
            "No saved sessions"
        } else {
            "No matching sessions"
        };
        lines.push(Line::styled(message, muted(surface)));
    }
    let action = if matches.is_empty() {
        ""
    } else if width < 56 {
        "Enter Open  ^E Rename  ^T Tags"
    } else {
        "Enter Open  Ctrl+E Rename  Ctrl+T Tags"
    };
    let hint = list_hint(matches.len(), picker.position, rows, action);
    search_menu(
        frame,
        menu,
        "Sessions",
        &dialog::Input::new(&picker.query, "Search or use tag:NAME"),
        lines,
        &hint,
        surface,
    );
}

fn session_editor_view(frame: &mut Frame, editor: &sessions::Editor, app: &App, menu: Menu) {
    let surface = &app.ui.theme.surface;
    let mut lines: Vec<_> = app
        .error
        .as_ref()
        .map(|error| {
            Line::styled(
                trim_menu_text(&single_line(error), menu.width()),
                Style::new().fg(app.ui.theme.activity.error),
            )
        })
        .into_iter()
        .collect();
    let (title, placeholder, hint) = if let Some(tags) = &editor.tags {
        let assigned = if tags.assigned.is_empty() {
            "No tags".to_owned()
        } else {
            tags.assigned
                .iter()
                .map(|tag| format!("#{tag}"))
                .collect::<Vec<_>>()
                .join("  ")
        };
        lines.push(Line::styled(
            trim_menu_text(&assigned, menu.width()),
            muted(surface),
        ));
        let rows = menu.rows().saturating_sub(menu.search_rows() + lines.len());
        lines.extend(menu_entries(
            tags.choices(&editor.input.text).into_iter().map(|tag| {
                let action = if tags.assigned.iter().any(|assigned| assigned == tag) {
                    "Remove"
                } else {
                    "Add"
                };
                (format!("#{tag}"), action.into())
            }),
            tags.position,
            rows,
            menu.width(),
            surface,
        ));
        (
            "Edit session tags",
            "Tag name",
            "↑↓ Select  Tab Complete  Enter Add/Remove  Esc Back",
        )
    } else {
        ("Rename session", "Session title", "Enter Save  Esc Back")
    };
    let mut input = dialog::Input::new(&editor.input.text, placeholder);
    input.cursor = editor.input.cursor;
    search_menu(frame, menu, title, &input, lines, hint, surface);
}

fn session_row(
    item: &rexy_protocol::SessionSummary,
    current: Option<&str>,
    width: usize,
    focused: bool,
    surface: &SurfaceColors,
) -> [Line<'static>; 2] {
    let title = sessions::display_title(item);
    let active = current == Some(&item.session);
    let mut context = if active {
        vec!["Open".to_owned()]
    } else {
        Vec::new()
    };
    if let Some(time) = item.activity_ms {
        context.push(relative_activity(time));
    }
    context.extend(item.tags.iter().map(|tag| format!("#{tag}")));
    if let Some(preview) = item.preview.as_deref().filter(|preview| *preview != title) {
        context.push(trim_menu_text(&single_line(preview), 80));
    }
    let detail = if context.is_empty() {
        "Empty session".into()
    } else {
        context.join(" · ")
    };
    let title = trim_menu_text(&single_line(title), width.saturating_sub(2));
    let detail = trim_menu_text(&detail, width.saturating_sub(2));
    let marker = if focused { "› " } else { "  " };
    let row = |marker, text: String, style| {
        let padding = " ".repeat(width.saturating_sub(text.width() + 2));
        let line = Line::from(vec![
            Span::styled(marker, accent(surface)),
            Span::styled(text, style),
            Span::raw(padding),
        ]);
        if focused {
            line.style(Style::new().bg(surface.selection_background))
        } else {
            line
        }
    };
    [
        row(marker, title, Style::new().add_modifier(Modifier::BOLD)),
        row("  ", detail, muted(surface)),
    ]
}

fn relative_activity(at_ms: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let elapsed = now
        .as_secs()
        .saturating_sub(u64::try_from(at_ms / 1000).unwrap_or_default());
    match elapsed {
        0..=59 => "Just now".into(),
        60..=3599 => format!("{}m ago", elapsed / 60),
        3600..=86399 => format!("{}h ago", elapsed / 3600),
        _ => format!("{}d ago", elapsed / 86400),
    }
}

fn result_view(frame: &mut Frame, app: &App, result: &crate::app::ResultView, area: Rect) {
    let surface = &app.ui.theme.surface;
    let body = section(frame, area, result.title, surface);
    if result.title == crate::app::HISTORY_RESULTS_TITLE && !app.history_findings.is_empty() {
        let lines = menu_entries(
            app.history_findings
                .iter()
                .enumerate()
                .map(|(index, finding)| {
                    (
                        format!("{}. {}", index + 1, finding.excerpt),
                        format!(
                            "{} · {} · {}",
                            finding.workspace_path, finding.source.session, finding.kind
                        ),
                    )
                }),
            usize::from(result.scroll),
            usize::from(body.height),
            usize::from(body.width),
            surface,
        );
        frame.render_widget(Paragraph::new(lines), body);
        return;
    }
    if !result.shares.is_empty() {
        let lines = menu_entries(
            result.shares.iter().map(|share| {
                (
                    share.session.clone(),
                    workspace_label(&share.workspace).into_owned(),
                )
            }),
            usize::from(result.scroll),
            usize::from(body.height),
            usize::from(body.width),
            surface,
        );
        frame.render_widget(Paragraph::new(lines), body);
        return;
    }
    let text = Paragraph::new(clean(&result.text)).wrap(Wrap { trim: false });
    let limit = text
        .line_count(body.width)
        .saturating_sub(usize::from(body.height));
    frame.render_widget(
        text.scroll((
            result.scroll.min(u16::try_from(limit).unwrap_or(u16::MAX)),
            0,
        )),
        body,
    );
}

fn feedback(app: &App) -> Option<(Cow<'_, str>, Style)> {
    let surface = &app.ui.theme.surface;
    let error = app.error.as_deref().or(app.ui.error.as_deref());
    if let Some(error) = error {
        return Some((
            error.into(),
            activity_style(Tone::Error, &app.ui.theme.activity),
        ));
    }
    if let (Phase::Queued, Some(detail)) = (&app.phase, &app.suspension_detail) {
        return Some((
            detail.as_str().into(),
            activity_style(Tone::Warning, &app.ui.theme.activity),
        ));
    }
    if let Phase::Stopped(reason) = &app.phase {
        let description = match reason.as_str() {
            "provider_unauthorized" | "chatgpt_account_needs_attention" => {
                "Sign-in needs attention. Check Workspace details (F1)."
            }
            "provider_rate_limit" => "Provider usage limit reached. Retry when available.",
            "provider_deadline" => "The model request timed out. Press Ctrl+R to retry it.",
            "provider_output_shape" => {
                "The provider returned an invalid response. Press Ctrl+R to retry."
            }
            "provider_model_unavailable" => {
                "The provider does not offer this model. Press Ctrl+L to choose another."
            }
            "provider_endpoint_not_found" => {
                "The provider URL was not found. Check OPENAI_BASE_URL or ANTHROPIC_BASE_URL."
            }
            "provider_unavailable" => "The provider had a server error. Press Ctrl+R to retry.",
            "provider_http_status" => "The provider rejected the request. Press Ctrl+R to retry.",
            "provider_response_failed" | "provider_transport" => {
                "Provider request failed. Press Ctrl+R to retry."
            }
            "tool_call_limit" => "Run reached its tool-call limit. Press Ctrl+R to continue.",
            "model_call_limit" => "Run reached its model-call limit. Press Ctrl+R to continue.",
            "token_limit" => "Run reached its token limit. Press Ctrl+R to continue.",
            "provider_token_overrun" => {
                "Provider exceeded the token allowance. Ctrl+R starts a fresh model call."
            }
            "model_context_limit" => {
                "Remaining context is too large. Use a shorter prompt or a model with a larger context window."
            }
            "provider_context_overflow" => "The provider rejected the reduced context. Switch models or start a new session.",
            "model_request_budget" => "Request exceeds the run budget. Check worker.tokens.",
            "time_limit" => "An operation reached its time limit. Press Ctrl+R to continue.",
            "provider_selection_changed" => {
                "The saved request uses a different model configuration."
            }
            _ => "Request stopped. Press Ctrl+R to retry.",
        };
        let text = match &app.suspension_detail {
            Some(detail) => Cow::Owned(format!("{detail} {description}")),
            None => Cow::Borrowed(description),
        };
        return Some((text, activity_style(Tone::Error, &app.ui.theme.activity)));
    }
    let edit_notice = if app.activity.notices {
        app.activity.edit_notice.as_deref()
    } else {
        None
    };
    let sandbox_status = app
        .info
        .as_ref()
        .filter(|_| !app.show_workspace)
        .and_then(|info| {
            if info.sandbox.startup == rexy_protocol::SandboxStartup::Starting {
                Some("Starting sandbox · F1 Workspace")
            } else if info.commands_unavailable.is_some() && app.phase == Phase::Ready {
                Some("Checks unavailable · F1 Workspace")
            } else if let Some(guest) = &info.sandbox.development {
                if guest.starting {
                    Some("Starting Rust sandbox · F1 Workspace")
                } else {
                    guest
                        .unavailable
                        .as_ref()
                        .map(|_| "Rust sandbox unavailable · F1 Workspace")
                }
            } else {
                None
            }
        });
    app.status
        .as_deref()
        .or(sandbox_status)
        .or(edit_notice)
        .map(|status| (status.into(), muted(surface)))
}

fn footer(frame: &mut Frame, app: &App, area: Rect) {
    let surface = &app.ui.theme.surface;
    let [hints, message] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    let improvement_shortcuts;
    let shortcuts = if app.phase == Phase::Disconnected {
        if app.mode == ConnectionMode::Attached {
            "Ctrl+R Reconnect  Ctrl+Q Quit"
        } else {
            "Ctrl+R Restart server  Ctrl+Q Quit"
        }
    } else if app.edits.visible {
        app.edits.shortcuts()
    } else if app.commands.visible {
        command_shortcuts(app, area.width)
    } else if app.show_workspace {
        "Esc Back"
    } else if let Some(result) = &app.result {
        let mut actions = result.improvement_actions.hints().collect::<Vec<_>>();
        if let Some(suggestion) = &result.suggestion {
            if suggestion.can_draft {
                actions.insert(0, "Enter Draft");
            }
            actions.extend(["D Dismiss", "R Refresh"]);
        }
        if !actions.is_empty() {
            actions.extend(["↑↓ Scroll", "Esc Back"]);
            improvement_shortcuts = actions.join("  ");
            &improvement_shortcuts
        } else if result.title == crate::app::HISTORY_RESULTS_TITLE
            && !app.history_findings.is_empty()
        {
            "↑↓ Move  Enter Open  F5 Send to this session  Esc Back"
        } else if result.shares.is_empty() {
            "↑↓ Scroll  Esc Back"
        } else {
            "↑↓ Move  Enter Open  Esc Back"
        }
    } else if app.slash.is_some() {
        "↑↓ Move  Tab Fill"
    } else if app.phase == Phase::Connecting {
        "Ctrl+Q Quit"
    } else if app.jump.is_some() {
        if area.width >= 59 {
            "Alt+↑/↓ Turns  PgUp/PgDn Scroll  Esc Latest"
        } else {
            "PgUp/PgDn Scroll  Esc Latest"
        }
    } else if app.commands.pending() != 0 && app.edits.pending() {
        "F2 Review command  F3 Review edit"
    } else if app.commands.pending() != 0 {
        "F2 Review command"
    } else if app.edits.pending() {
        "F3 Review edit"
    } else if area.width < 22 && matches!(app.phase, Phase::Running | Phase::Queued) {
        "Ctrl+C Pause"
    } else if area.width < 22 && app.phase == Phase::Paused {
        "Ctrl+R Resume"
    } else if matches!(app.phase, Phase::Running | Phase::Pausing | Phase::Paused) {
        "Ctrl+P Commands"
    } else if matches!(app.phase, Phase::Stopped(_)) {
        "Ctrl+R Resume  Ctrl+P Commands"
    } else if area.width < 58 {
        "Ctrl+P Menu  Ctrl+S Sessions  Ctrl+L Model"
    } else {
        "Ctrl+P Commands  Ctrl+S Sessions  Ctrl+L Model"
    };
    let hint = app.latest_hint();
    let width = usize::from(hints.width);
    let status = app
        .ui
        .status
        .as_ref()
        .filter(|status| hint.is_none() && shortcuts.width() + status.width() + 3 <= width);
    let hints_text = if let Some(latest) = hint {
        if shortcuts.width() + latest.width() + 3 <= width {
            let spaces = " ".repeat(width - shortcuts.width() - latest.width());
            format!("{shortcuts}{spaces}{latest}").into()
        } else if latest.width() <= width {
            Cow::Borrowed(latest)
        } else {
            Cow::Borrowed("Ctrl+End Latest")
        }
    } else {
        Cow::Borrowed(shortcuts)
    };
    frame.render_widget(Paragraph::new(hints_text).style(muted(surface)), hints);
    if let Some(status) = status {
        frame.render_widget(
            Paragraph::new(status.render(&app.ui.theme)).alignment(Alignment::Right),
            hints,
        );
    }
    if let Some((text, style)) = feedback(app) {
        frame.render_widget(
            Paragraph::new(clean(text.lines().next().unwrap_or_default())).style(style),
            message,
        );
    }
}

fn command_shortcuts(app: &App, width: u16) -> &'static str {
    if !app.commands.reviewing() {
        return "↑↓ Move   Enter Review   Esc Back";
    }
    let state = app.commands.selected().map(|command| command.state);
    let saves_rule = app.commands.selected().is_some_and(|command| {
        command
            .permission
            .as_ref()
            .is_some_and(|permission| !permission.suggested_rules.is_empty())
    });
    match state {
        Some(CommandState::Pending)
            if app
                .workspace_mode
                .is_some_and(|mode| mode != rexy_protocol::WorkspaceMode::Work) =>
        {
            "R Reject   Esc Back · Approve in Work mode"
        }
        Some(CommandState::Pending) if saves_rule && width >= 72 => {
            "A Approve   W Always allow   R Reject   ↑↓ Scroll   Esc Back"
        }
        Some(CommandState::Pending) if saves_rule => "A Approve  W Always  R Reject  Esc Back",
        Some(CommandState::Pending) if width >= 52 => "A Approve   R Reject   ↑↓ Scroll   Esc Back",
        Some(CommandState::Pending) => "A Approve  R Reject  ↑↓  Esc Back",
        Some(CommandState::Approved | CommandState::Running) => "X Cancel   ↑↓ Scroll   Esc Back",
        _ => "↑↓ Scroll   Esc Back",
    }
}

struct Editor {
    rows: Vec<String>,
    row: usize,
    column: u16,
}

impl Editor {
    fn new(composer: &Composer, width: u16) -> Self {
        let layout = WrapLayout::new(composer, width);
        Self {
            rows: layout
                .rows
                .into_iter()
                .map(|row| composer.text[row].to_owned())
                .collect(),
            row: layout.row,
            column: u16::try_from(layout.column).unwrap_or(width).min(width),
        }
    }

    fn height(&self, terminal_height: u16) -> u16 {
        let limit = (terminal_height / 4).clamp(1, 5);
        u16::try_from(self.rows.len())
            .unwrap_or(u16::MAX)
            .min(limit)
    }

    fn draw(&self, frame: &mut Frame, app: &App, area: Rect, height: u16, focused: bool) {
        let surface = &app.ui.theme.surface;
        if area.is_empty() {
            return;
        }
        paint_surface(
            frame,
            area,
            surface.composer_background,
            if focused {
                surface.accent
            } else {
                surface.text_muted
            },
            false,
        );
        let padding = u16::from(area.height > height + 1);
        let inner = inset_row(area);
        let [input, context] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(Rect {
                y: inner.y + padding,
                height: inner.height.saturating_sub(padding * 2),
                ..inner
            });
        let offset = (self.row + 1).saturating_sub(usize::from(input.height));
        let lines: Vec<_> = if focused && app.composer.text.is_empty() {
            let placeholder = if app.transcript.is_empty() {
                "Write a prompt"
            } else {
                "Write a follow-up"
            };
            vec![Line::styled(
                format!(" {placeholder}"),
                Style::new().fg(surface.text_muted),
            )]
        } else {
            self.rows
                .iter()
                .skip(offset)
                .take(input.height.into())
                .map(|row| Line::raw(row.as_str()))
                .collect()
        };
        frame.render_widget(
            Paragraph::new(lines).style(Style::new().fg(surface.text)),
            input,
        );
        if !context.is_empty() {
            composer_context(frame, app, context, focused);
        }
        if focused && !input.is_empty() {
            frame.set_cursor_position((
                (input.x + self.column).min(input.right() - 1),
                (input.y + u16::try_from(self.row.saturating_sub(offset)).unwrap_or_default())
                    .min(input.bottom() - 1),
            ));
        }
    }
}

fn composer_context(frame: &mut Frame, app: &App, area: Rect, focused: bool) {
    let surface = &app.ui.theme.surface;
    let width = usize::from(area.width);
    let model = app.current_model.as_deref().or_else(|| {
        app.info.as_ref().map(|info| {
            info.model
                .split_once(" (ChatGPT: ")
                .map_or(info.model.as_str(), |(model, _)| model)
        })
    });
    let waiting = app.conversation.as_ref().map_or(0, |view| view.waiting);
    let action = if focused && waiting > 0 && width >= 58 {
        "Ctrl+G Queue"
    } else if focused
        && !app.replaying
        && app.slash.is_none()
        && width >= 42
        && matches!(app.phase, Phase::Queued | Phase::Running | Phase::Pausing)
    {
        "Enter queue"
    } else {
        ""
    };
    let mode = app
        .workspace_mode
        .map_or("", rexy_protocol::WorkspaceMode::label);
    let reserved = action.width()
        + 2 * usize::from(!action.is_empty())
        + mode.width()
        + 2 * usize::from(!mode.is_empty());
    let provider = app.provider_label();
    let identity = model_label(model, provider, width.saturating_sub(reserved), surface);
    let mut context = Line::styled(mode, Style::new().fg(surface.accent));
    if !action.is_empty() {
        if !mode.is_empty() {
            context.spans.push(Span::raw("  "));
        }
        context
            .spans
            .push(Span::styled(action, Style::new().fg(surface.text_muted)));
    }

    let (mut left, right) = match app.ui.model_alignment {
        ModelAlignment::Left => (identity, context),
        ModelAlignment::Right => (context, identity),
    };
    let padding = width.saturating_sub(left.width() + right.width());
    left.spans.push(Span::raw(" ".repeat(padding)));
    left.spans.extend(right.spans);
    frame.render_widget(Paragraph::new(left), area);
}

#[derive(Default)]
struct WorkStatus<'a> {
    label: Cow<'a, str>,
    marker: Option<char>,
    elapsed_ms: Option<u64>,
    paused: bool,
    queued: usize,
    shortcut: &'static str,
    action: &'static str,
}

impl WorkStatus<'_> {
    fn details(&self) -> String {
        let mut details = String::new();
        if let Some(elapsed) = self.elapsed_ms {
            let duration = elapsed_label(elapsed);
            details = if self.paused {
                format!(" after {duration}")
            } else {
                format!(" · {duration}")
            };
        }
        if self.queued != 0 {
            let _ = write!(details, " · {} queued", self.queued);
        }
        details
    }
}

fn elapsed_label(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 => "<1s".into(),
        1..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
    }
}

fn activity_status(app: &App, now_ms: i64) -> WorkStatus<'_> {
    let (label, shortcut, action) = current_work(app);
    let queued = app.conversation.as_ref().map_or(0, |view| view.waiting);
    if label.is_empty() && queued != 0 {
        return WorkStatus {
            label: format!("{queued} queued").into(),
            ..WorkStatus::default()
        };
    }
    let running = matches!(app.phase, Phase::Running)
        && app.access.is_none()
        && !app.replaying
        && !app.sending_prompt()
        && app.submission != crate::app::Submission::Acknowledged;
    let paused = shortcut == "Ctrl+R" && app.phase == Phase::Paused;
    let elapsed_ms = if running {
        app.activity
            .started_at_ms
            .and_then(|start| now_ms.checked_sub(start))
            .and_then(|elapsed| u64::try_from(elapsed).ok())
    } else if paused {
        app.activity.paused_elapsed_ms
    } else {
        None
    };
    let marker = running.then(|| {
        let step = (now_ms / 120).rem_euclid(8);
        WORK_FRAMES[usize::try_from(step).unwrap_or_default()]
    });
    WorkStatus {
        label,
        marker,
        elapsed_ms,
        paused,
        queued,
        shortcut,
        action,
    }
}

fn current_work(app: &App) -> (Cow<'_, str>, &'static str, &'static str) {
    if app.access.is_some() {
        return ("Outside access requested".into(), "F7", "F7 Review");
    }
    if app.sending_prompt() {
        return ("Sending prompt…".into(), "", "");
    }
    if app.submission == crate::app::Submission::Acknowledged {
        return ("Prompt queued".into(), "", "");
    }
    if app.replaying {
        return ("Restoring history…".into(), "", "");
    }
    if let Some(label) = app.command_approval_status() {
        return (label.into(), "F2", "F2 Review commands");
    }
    match app.phase {
        Phase::Ready if app.edits.applying() => ("Applying edit".into(), "", ""),
        Phase::Ready
            if app
                .commands
                .items
                .iter()
                .any(|command| command.state == CommandState::Running) =>
        {
            ("Running approved command".into(), "F2", "F2 View command")
        }
        Phase::Ready if app.edits.pending() => ("Edit staged".into(), "F3", "F3 Review edit"),
        Phase::Ready if app.improvement_suggestion.is_some() => {
            ("Improvement suggested".into(), "F6", "F6 Review")
        }
        Phase::Ready if app.pending_findings > 0 => (
            format!("Related findings queued: {}", app.pending_findings).into(),
            "",
            "",
        ),
        Phase::Ready => ("".into(), "", ""),
        Phase::Running => {
            let provider = app.provider_label();
            let label = app
                .activity
                .work_label(provider)
                .map_or_else(|| "Working".into(), |label| single_line(&label).into());
            (label, "Ctrl+C", "Ctrl+C Pause")
        }
        Phase::Queued => ("Queued".into(), "Ctrl+C", "Ctrl+C Pause"),
        Phase::Paused => ("Paused".into(), "Ctrl+R", "Ctrl+R Resume"),
        _ => (app.phase.label().into(), "", ""),
    }
}

fn model_label(
    model: Option<&str>,
    provider: Option<&str>,
    width: usize,
    surface: &SurfaceColors,
) -> Line<'static> {
    let Some(model) = model.filter(|model| !model.is_empty() && width >= 5) else {
        return Line::default();
    };
    let model = trim_menu_text(&single_line(model), width);
    let provider = provider.map(single_line).filter(|name| {
        !name.is_empty() && name != &model && model.width() + 2 + name.width() <= width
    });
    let mut label = Line::styled(
        model,
        Style::new().fg(surface.text).add_modifier(Modifier::BOLD),
    );
    if let Some(provider) = provider {
        label.spans.push(Span::styled(
            format!("  {provider}"),
            Style::new().fg(surface.text_muted),
        ));
    }
    label
}

fn accent(surface: &SurfaceColors) -> Style {
    Style::new().fg(surface.accent).add_modifier(Modifier::BOLD)
}

fn muted(surface: &SurfaceColors) -> Style {
    Style::new().fg(surface.muted)
}

fn phase_style(phase: &Phase, colors: &ActivityColors) -> Style {
    let tone = match phase {
        Phase::Disconnected | Phase::Stopped(_) => Tone::Error,
        Phase::Paused | Phase::Pausing => Tone::Warning,
        Phase::Running | Phase::Queued => Tone::Working,
        _ => Tone::Notice,
    };
    activity_style(tone, colors)
}

fn activity_style(tone: Tone, colors: &ActivityColors) -> Style {
    let color = match tone {
        Tone::Working => colors.working,
        Tone::Success => colors.success,
        Tone::Warning => colors.warning,
        Tone::Error => colors.error,
        Tone::Summary => colors.summary,
        Tone::Notice => colors.notice,
    };
    Style::new().fg(color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Line as TranscriptLine;
    use ratatui_core::{backend::TestBackend, terminal::Terminal};

    fn screen(app: &App, width: u16, height: u16) -> io::Result<String> {
        screen_at(app, width, height, Timestamp::now().as_millisecond())
    }

    fn screen_at(app: &App, width: u16, height: u16, now_ms: i64) -> io::Result<String> {
        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| {
                draw_at(frame, app, now_ms);
            })
            .map_err(io::Error::other)?;
        let buffer = terminal.backend().buffer();
        Ok(buffer
            .content
            .chunks(usize::from(width))
            .map(|line| {
                line.iter()
                    .map(ratatui_core::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    #[test]
    fn work_row_uses_one_timer_and_stops_animating_during_pause() -> io::Result<()> {
        use rexy_protocol::{ActivityPage, WorkStep};

        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Running;
        let mut phase = |step, now_ms| {
            app.activity.ingest(
                ActivityPage {
                    work: Some(step),
                    task_stage: None,
                    work_started_at_ms: Some(1000),
                    records: Vec::new(),
                    tool_calls: Vec::new(),
                },
                0,
                0,
            );
            screen_at(&app, 76, 22, now_ms)
        };
        let waiting = phase(WorkStep::WaitingForModel, 3200)?;
        let streaming = phase(WorkStep::WritingReply, 5320)?;
        let row = |display: &str, label: &str| {
            display
                .lines()
                .find(|line| line.contains(label))
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let waiting_row = row(&waiting, "Waiting for model");
        let reply_row = row(&streaming, "Writing reply");
        assert!(
            waiting_row.contains("Waiting for model · 2s") && waiting_row.ends_with("Ctrl+C Pause"),
            "{waiting}"
        );
        assert!(
            reply_row.contains("Writing reply · 4s") && reply_row.ends_with("Ctrl+C Pause"),
            "{streaming}"
        );
        assert_ne!(waiting_row.chars().next(), reply_row.chars().next());

        app.phase = Phase::Paused;
        app.activity.paused_elapsed_ms = Some(4500);
        let paused = screen_at(&app, 76, 22, 20000)?;
        assert_eq!(paused, screen_at(&app, 76, 22, 30000)?);
        let paused_row = row(&paused, "Paused after 4s");
        assert!(
            paused_row.starts_with("Paused after 4s") && paused_row.ends_with("Ctrl+R Resume"),
            "{paused}"
        );
        assert!(!paused.contains("Ctrl+C Pause"), "{paused}");
        Ok(())
    }

    use std::io;

    #[test]
    fn configured_colors_reach_saved_replies_drafts_and_tool_results() -> io::Result<()> {
        use rexy_protocol::{Generation, ToolOutcome};

        let config = tempfile::NamedTempFile::new()?;
        std::fs::write(
            config.path(),
            br"return {
                theme = {
                    metadata = '#879bbc',
                    markdown = { heading = '#ca87f0', strong = '#fbb0a9', inline_code = '#83e4bb' },
                    activity = { success = '#a9ee71', error = '#ff888a', warning = '214' },
                },
            }",
        )?;
        let ui = Ui::load(Some(config.path()), true);
        assert!(ui.error.is_none(), "{:?}", ui.error);
        let mut app = App::new(None, ui);
        app.phase = Phase::Running;
        app.transcript.push(TranscriptLine::message(
            1,
            1,
            LineKind::Assistant,
            "# Saved heading\n\n**Bold text** and `a command`.".into(),
            MessageMetadata {
                at_ms: None,
                generation: Some(Generation {
                    output_tokens: 15,
                    duration_ms: Some(500),
                }),
                ..MessageMetadata::default()
            },
        ));
        app.activity
            .legacy_tool(2, "workspace.read".into(), ToolOutcome::Succeeded);
        app.activity
            .legacy_tool(3, "workspace.list".into(), ToolOutcome::Unknown);
        app.activity
            .legacy_tool(4, "workspace.search".into(), ToolOutcome::Failed);
        app.update_draft(Some("# Draft heading".into()));

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| {
                draw(frame, &app);
            })
            .map_err(io::Error::other)?;
        let buffer = terminal.backend().buffer();
        for (label, color) in [
            ("Saved heading", Color::Rgb(202, 135, 240)),
            ("Draft heading", Color::Rgb(202, 135, 240)),
            ("Bold text", Color::Rgb(251, 176, 169)),
            ("a command", Color::Rgb(131, 228, 187)),
            ("15 output tokens", Color::Rgb(135, 155, 188)),
            ("Read workspace file", Color::Rgb(169, 238, 113)),
            ("outcome unknown", Color::Indexed(214)),
            ("failed", Color::Rgb(255, 136, 138)),
        ] {
            let cells = buffer
                .content
                .windows(label.len())
                .find(|cells| {
                    cells
                        .iter()
                        .flat_map(|cell| cell.symbol().chars())
                        .eq(label.chars())
                })
                .ok_or_else(|| io::Error::other(format!("Missing text: {label}")))?;
            assert!(
                cells.iter().all(|cell| cell.fg == color),
                "Unexpected color for {label}"
            );
        }
        Ok(())
    }

    #[test]
    fn annotate_adds_lines_under_messages_a_few_per_update() -> io::Result<()> {
        let ui = Ui::from_source(
            "return { annotate = function(message)
                if message.role == 'assistant' then
                    return { { { text = 'note ' .. message.sequence, role = 'success' } } }
                end
            end }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        for sequence in 1..=40 {
            app.transcript.push(crate::app::Line::message(
                sequence,
                sequence,
                LineKind::Assistant,
                format!("reply {sequence}"),
                crate::app::MessageMetadata::default(),
            ));
        }
        app.update_ui(100, 30);
        assert_eq!(app.ui.annotation(40).len(), 1);
        assert!(
            app.ui.annotation(24).is_empty(),
            "newest messages come first"
        );
        app.update_ui(100, 30);
        assert_eq!(app.ui.annotation(24).len(), 1);

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| {
                draw(frame, &app);
            })
            .map_err(io::Error::other)?;
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(ratatui_core::buffer::Cell::symbol)
            .collect();
        let reply = text
            .find("reply 40")
            .ok_or_else(|| io::Error::other("no reply"))?;
        let note = text
            .find("note 40")
            .ok_or_else(|| io::Error::other("no note"))?;
        assert!(note > reply);
        Ok(())
    }

    #[test]
    fn surface_and_status_colors_follow_the_theme() -> io::Result<()> {
        let ui = Ui::from_source(
            "return { theme = {
                surface = { accent = '#0d0e0f', composer_background = '#0a0b0c' },
                activity = { warning = '#123456' },
            } }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        app.workspace_mode = Some(rexy_protocol::WorkspaceMode::Work);
        app.update_ui(100, 30);
        let render = |app: &App| -> io::Result<ratatui_core::buffer::Buffer> {
            let mut terminal =
                Terminal::new(TestBackend::new(100, 30)).map_err(io::Error::other)?;
            terminal
                .draw(|frame| {
                    draw(frame, app);
                })
                .map_err(io::Error::other)?;
            Ok(terminal.backend().buffer().clone())
        };
        let find = |buffer: &ratatui_core::buffer::Buffer, label: &str| {
            buffer
                .content
                .windows(label.len())
                .position(|cells| {
                    cells
                        .iter()
                        .flat_map(|cell| cell.symbol().chars())
                        .eq(label.chars())
                })
                .ok_or_else(|| io::Error::other(format!("Missing text: {label}")))
        };
        let buffer = render(&app)?;
        let work = find(&buffer, "Work")?;
        assert_eq!(buffer.content[work].fg, Color::Rgb(13, 14, 15));
        assert_eq!(buffer.content[work].bg, Color::Rgb(10, 11, 12));

        app.edits.update(vec![rexy_protocol::EditSummary {
            id: 3,
            path: "notes.md".into(),
            digest: "d".into(),
            state: rexy_protocol::EditState::Pending,
            detail: None,
        }]);
        app.edits.visible = true;
        let buffer = render(&app)?;
        let pending = find(&buffer, "Needs approval")?;
        assert_eq!(buffer.content[pending].fg, Color::Rgb(18, 52, 86));
        Ok(())
    }

    #[test]
    fn script_panels_stack_and_the_status_line_uses_theme_roles() -> io::Result<()> {
        let ui = Ui::from_source(
            "return {
                theme = { activity = { success = '#a9ee71' } },
                panels = {
                    a = function() return { placement = 'top', title = 'Build', lines = {
                        { 'Tests ', { text = 'passing', role = 'success' } },
                    } } end,
                    b = function() return { placement = 'right', title = 'Notes', lines = { 'one' } } end,
                },
                status = function() return { { text = 'lua-status', fg = '#010203' } } end,
            }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        app.update_ui(100, 30);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| {
                draw(frame, &app);
            })
            .map_err(io::Error::other)?;
        let buffer = terminal.backend().buffer();
        let find = |label: &str| {
            buffer
                .content
                .windows(label.len())
                .position(|cells| {
                    cells
                        .iter()
                        .flat_map(|cell| cell.symbol().chars())
                        .eq(label.chars())
                })
                .ok_or_else(|| io::Error::other(format!("Missing text: {label}")))
        };
        let width = usize::from(buffer.area.width);
        let (build, notes, passing, status) = (
            find("Build")?,
            find("Notes")?,
            find("passing")?,
            find("lua-status")?,
        );
        assert!(
            build / width < notes / width,
            "top panel is above the side panel"
        );
        assert!(notes % width > width / 2, "side panel is on the right");
        assert_eq!(buffer.content[passing].fg, Color::Rgb(169, 238, 113));
        assert_eq!(buffer.content[status].fg, Color::Rgb(1, 2, 3));
        Ok(())
    }

    #[test]
    fn narrow_history_shows_a_match_near_the_end_of_a_long_line() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.transcript.push(TranscriptLine::message(
            2,
            2,
            LineKind::Assistant,
            format!("{} Återställning klar", " Earlier detail".repeat(9)),
            MessageMetadata::default(),
        ));
        let mut search = crate::history::Search::new(2, 2);
        search.insert("återställning");
        app.search = Some(search);

        let display = screen(&app, 44, 14)?;
        assert!(display.contains("Återställning"), "{display}");
        assert!(
            display.contains("Enter Jump") && display.contains("Ctrl+B Fork"),
            "{display}"
        );
        Ok(())
    }

    #[test]
    fn history_uses_extra_rows_and_columns_on_a_large_terminal() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        for sequence in 1..=14 {
            app.transcript.push(TranscriptLine::message(
                sequence,
                sequence,
                LineKind::User,
                format!("Saved message {sequence}"),
                MessageMetadata::default(),
            ));
        }
        app.search = Some(crate::history::Search::new(14, 14));
        let compact = screen(&app, 44, 14)?;
        let compact_results = compact
            .lines()
            .filter(|row| row.contains("You   Saved message"))
            .count();
        assert!((1..14).contains(&compact_results), "{compact}");
        assert!(
            compact.contains("Enter Jump") && compact.contains("Esc Back"),
            "{compact}"
        );

        let mut terminal = Terminal::new(TestBackend::new(212, 64)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| {
                draw(frame, &app);
            })
            .map_err(io::Error::other)?;
        let buffer = terminal.backend().buffer();
        let rows: Vec<_> = buffer
            .content
            .chunks(212)
            .map(|row| {
                row.iter()
                    .map(ratatui_core::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect();
        assert_eq!(
            rows.iter()
                .filter(|row| row.contains("You   Saved message"))
                .count(),
            14
        );
        let input_row = rows
            .iter()
            .position(|row| row.contains("Search messages"))
            .ok_or_else(|| io::Error::other("missing history search field"))?;
        let field = &buffer.content[212 * input_row..212 * (input_row + 1)];
        assert!(
            field
                .iter()
                .filter(|cell| cell.bg == SurfaceColors::default().field_background)
                .count()
                > 130
        );
        for row in input_row - 1..=input_row + 1 {
            assert_eq!(
                buffer.content[212 * row + 106].bg,
                SurfaceColors::default().field_background
            );
        }
        Ok(())
    }

    #[test]
    fn history_dialog_and_search_field_stay_in_place_while_filtering() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        for sequence in 1..=13 {
            app.transcript.push(TranscriptLine::message(
                sequence,
                sequence,
                LineKind::User,
                format!("Short target {sequence}"),
                MessageMetadata::default(),
            ));
        }
        app.transcript.push(TranscriptLine::message(
            14,
            14,
            LineKind::Assistant,
            format!("Long target\n{}", "More detail\n".repeat(8)),
            MessageMetadata::default(),
        ));

        for (width, height) in [(212, 64), (44, 14)] {
            let mut terminal =
                Terminal::new(TestBackend::new(width, height)).map_err(io::Error::other)?;
            let mut initial = None;
            for query in ["", "Short target 13", "Long target", "No matching text", ""] {
                let mut search = crate::history::Search::new(14, 14);
                search.insert(query);
                app.search = Some(search);
                terminal
                    .draw(|frame| {
                        draw(frame, &app);
                    })
                    .map_err(io::Error::other)?;
                let cursor = terminal.get_cursor_position().map_err(io::Error::other)?;
                let bounds: Vec<_> = terminal
                    .backend()
                    .buffer()
                    .content
                    .chunks(usize::from(width))
                    .enumerate()
                    .filter_map(|(y, row)| {
                        (row[usize::from(width / 2)].bg == SurfaceColors::default().menu_background)
                            .then_some(y)
                    })
                    .collect();
                let layout = (bounds.first().copied(), bounds.last().copied(), cursor.y);
                assert!(layout.0.is_some(), "missing dialog at {width}x{height}");
                assert_eq!(
                    *initial.get_or_insert(layout),
                    layout,
                    "{width}x{height}, query {query:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn context_dialog_shows_saved_content_and_keeps_the_composer_in_view() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.composer.insert("Preserve this draft");
        app.transcript.push(TranscriptLine::message(
            2,
            2,
            LineKind::User,
            "Review the change".into(),
            MessageMetadata::default(),
        ));
        app.context = Some(crate::history::Context {
            report: Some(rexy_protocol::ContextReport {
                request: 3,
                model: "Example model".into(),
                memory: 1,
                output_limit: 4096,
                input_tokens: Some(103),
                records: vec![
                    rexy_protocol::ContextRecord {
                        sequence: 1,
                        kind: "context_summary".into(),
                        truncated: false,
                    },
                    rexy_protocol::ContextRecord {
                        sequence: 2,
                        kind: "message".into(),
                        truncated: true,
                    },
                ],
            }),
            position: 0,
        });
        let display = screen(&app, 100, 25)?;
        for label in [
            "Preserve this draft",
            "Model context",
            "Review the change",
            "Clipped",
            "Earlier context compacted",
            "Earlier context summary",
            "Enter Jump",
        ] {
            assert!(display.contains(label), "{display}");
        }
        Ok(())
    }

    #[test]
    fn queued_prompt_has_feedback_before_the_history_reply() -> io::Result<()> {
        use crate::{
            app::Input,
            connection::{Connection, Notice},
        };
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use rexy_protocol::Call;
        use serde_json::json;

        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("fixture".into());
        app.phase = Phase::Running;
        app.composer = Composer::at_end("Queued follow-up".into());
        app.refresh(&connection)?;
        let earlier_history = calls.try_recv().map_err(io::Error::other)?;
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &connection,
        )?;
        let send = calls.try_recv().map_err(io::Error::other)?;
        assert!(matches!(send, Call::Send { .. }));
        assert!(screen(&app, 90, 22)?.contains("Sending prompt…"));
        let snapshot = json!({
            "through": 0, "more": false, "paused": false, "events": [], "commands": [], "edits": []
        });
        app.notice(
            Notice::Reply(earlier_history, snapshot.clone()),
            &connection,
        )?;
        assert!(screen(&app, 90, 22)?.contains("Sending prompt…"));

        app.notice(Notice::Reply(send, json!({ "added": true })), &connection)?;
        assert!(screen(&app, 90, 22)?.contains("Prompt queued"));
        let history = calls.try_recv().map_err(io::Error::other)?;
        assert!(matches!(history, Call::Events { .. }));
        app.notice(Notice::Reply(history, snapshot), &connection)?;
        assert!(!screen(&app, 90, 22)?.contains("Prompt queued"));

        app.phase = Phase::Stopped("tool_call_limit".into());
        assert!(screen(&app, 90, 22)?.contains("Run reached its tool-call limit"));
        Ok(())
    }

    #[test]
    fn narrow_queue_editor_keeps_text_error_and_controls_visible() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        let text = "First line\nSecond line";
        app.queue = Some(crate::queue::Queue {
            editor: Some(Composer::at_end(text.into())),
            failure: Some("The worker has taken this prompt".into()),
            ..crate::queue::Queue::default()
        });
        let display = screen(&app, 42, 14)?;
        for label in [
            "Edit queued prompt",
            "Second line",
            "The worker has taken this prompt",
            "Enter Save",
            "Esc Back",
            "Ctrl+J New line",
        ] {
            assert!(display.contains(label), "{display}");
        }
        Ok(())
    }

    #[test]
    fn renders_latest_reply_and_controls_on_small_terminal() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.session = Some("main".into());
        app.phase = Phase::Ready;
        for _ in 0..20 {
            app.transcript.push(TranscriptLine::message(
                0,
                0,
                LineKind::User,
                "Earlier request".into(),
                MessageMetadata::default(),
            ));
        }
        app.transcript.push(TranscriptLine::message(
            0,
            0,
            LineKind::Assistant,
            "This is the latest reply.".into(),
            MessageMetadata::default(),
        ));
        let display = screen(&app, 44, 13)?;
        assert!(display.contains("This is the latest reply."), "{display}");
        assert!(display.contains("Write a follow-up"));
        assert!(display.contains("Ctrl+P Menu"));
        Ok(())
    }

    #[test]
    fn command_menus_keep_the_composer_and_transcript_in_view() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.transcript.push(TranscriptLine::message(
            0,
            0,
            LineKind::Assistant,
            "Reply still visible".into(),
            MessageMetadata::default(),
        ));
        app.composer.insert("/mod");
        app.slash = Some(0);
        let slash = screen(&app, 48, 22)?;
        assert!(
            slash.contains("/models") && slash.contains("Reply still visible"),
            "{slash}"
        );

        app.slash = None;
        app.palette = Some(Palette {
            query: "memory".into(),
            ..Palette::default()
        });
        let palette = screen(&app, 100, 22)?;
        assert!(palette.contains("Search memory"), "{palette}");
        assert!(
            palette.contains("Reply still visible") && palette.contains("/mod"),
            "{palette}"
        );
        assert!(!palette.contains("/models"), "{palette}");
        Ok(())
    }

    #[test]
    fn wide_dialog_keeps_the_transcript_position_while_filtering() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.transcript.push(TranscriptLine::message(
            1,
            1,
            LineKind::Assistant,
            format!("{}Last reply line", "Earlier reply\n".repeat(36)),
            MessageMetadata::default(),
        ));
        let width = 212;
        let height = 31;
        let baseline = screen(&app, width, height)?;
        let before = baseline
            .lines()
            .position(|row| row.contains("Last reply line"));
        assert!(before.is_some());
        app.palette = Some(Palette::default());
        let opened = screen(&app, width, height)?;
        let border = |display: &str| {
            display
                .lines()
                .enumerate()
                .find_map(|(row, line)| line.find('╭').map(|byte| (row, line[..byte].width())))
        };
        let (top, left) =
            border(&opened).ok_or_else(|| io::Error::other("dialog outline missing"))?;
        assert_eq!(left, 35);
        assert!(top > 2);
        let bottom = opened
            .lines()
            .position(|row| row.contains('╰'))
            .ok_or_else(|| io::Error::other("dialog bottom edge missing"))?;
        assert!(bottom - top + 1 > 17, "{opened}");
        assert_eq!(
            opened
                .lines()
                .position(|row| row.contains("Last reply line")),
            before,
            "{opened}"
        );

        app.palette = Some(Palette {
            query: "memory".into(),
            ..Palette::default()
        });
        let filtered = screen(&app, width, height)?;
        assert_eq!(border(&filtered), Some((top, left)), "{filtered}");
        assert!(filtered.contains("Search memory"), "{filtered}");
        assert_eq!(
            filtered
                .lines()
                .position(|row| row.contains("Last reply line")),
            before,
            "{filtered}"
        );
        Ok(())
    }

    #[test]
    fn wide_slash_menu_has_six_rows_without_covering_the_reply() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        let reply = format!("{} reply suffix\n", "word ".repeat(21)).repeat(32);
        app.transcript.push(TranscriptLine::message(
            1,
            1,
            LineKind::Assistant,
            reply,
            MessageMetadata::default(),
        ));
        app.composer.insert("/");
        app.slash = Some(0);
        let display = screen(&app, 212, 31)?;
        let lines: Vec<_> = display.lines().collect();
        let menu_top = lines
            .iter()
            .position(|row| row.contains("──────"))
            .ok_or_else(|| io::Error::other("inline menu boundary missing"))?;
        assert!(lines[..menu_top]
            .iter()
            .any(|row| row.contains("reply suffix")));
        assert!(
            !lines[menu_top..]
                .iter()
                .any(|row| row.contains("reply suffix")),
            "{display}"
        );
        assert_eq!(
            lines[menu_top + 1..menu_top + 7]
                .iter()
                .filter(|row| row.trim_start_matches([' ', '›']).starts_with('/'))
                .count(),
            6,
            "{display}"
        );
        Ok(())
    }

    #[test]
    fn clipped_message_padding_does_not_leave_an_empty_user_card() -> io::Result<()> {
        let mut terminal = Terminal::new(TestBackend::new(40, 1)).map_err(io::Error::other)?;
        let block = TranscriptBlock::new(
            text_rows("A user message"),
            LineKind::User,
            Rect::new(0, 0, 40, 20),
            &Ui::default(),
        );
        let skip = block.height() - 1;
        terminal
            .draw(|frame| block.draw(frame, frame.area(), skip, false, &SurfaceColors::default()))
            .map_err(io::Error::other)?;
        assert_eq!(terminal.backend().buffer()[(0, 0)].symbol(), " ");
        Ok(())
    }

    #[test]
    fn activity_modes_keep_tool_failures_and_review_prompts_visible() -> io::Result<()> {
        use crate::activity::ToolVisibility;
        use rexy_protocol::{
            ActivityItem, ActivityPage, ActivityRecord, EditState, EditSummary, ToolOutcome,
            WorkStep,
        };

        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Running;
        app.edits.update(vec![EditSummary {
            id: 1,
            path: "sample.txt".into(),
            digest: "fixture".into(),
            state: EditState::Pending,
            detail: None,
        }]);
        let tools = [
            ("workspace.read", ToolOutcome::Succeeded),
            ("workspace.read", ToolOutcome::Succeeded),
            ("workspace.search", ToolOutcome::Failed),
        ];
        let records = tools
            .into_iter()
            .enumerate()
            .map(|(index, (name, outcome))| ActivityRecord {
                sequence: i64::try_from(index).unwrap_or_default() + 2,
                turn: 1,
                item: ActivityItem::Tool {
                    name: name.into(),
                    outcome,
                    call_id: None,
                    summary: None,
                },
            })
            .chain([ActivityRecord {
                sequence: 5,
                turn: 1,
                item: ActivityItem::MemorySaved,
            }])
            .collect();
        app.activity.ingest(
            ActivityPage {
                work: Some(WorkStep::WaitingForModel),
                task_stage: None,
                work_started_at_ms: None,
                records,
                tool_calls: Vec::new(),
            },
            0,
            5,
        );
        let display = screen(&app, 88, 22)?;
        assert!(display.contains("Waiting for model"), "{display}");
        assert_eq!(
            display.matches("Read workspace file").count(),
            2,
            "{display}"
        );
        assert!(display.contains("Saved 1 workspace memory"), "{display}");
        assert!(display.contains("F3 Review edit"), "{display}");

        app.activity.toggle_turn(2);
        let display = screen(&app, 88, 22)?;
        assert_eq!(
            display.matches("Read workspace file").count(),
            2,
            "{display}"
        );
        app.activity.tools = ToolVisibility::Hidden;
        app.activity.notices = false;
        let display = screen(&app, 88, 22)?;
        assert!(!display.contains("Read workspace file"), "{display}");
        assert!(!display.contains("Saved 1 workspace memory"), "{display}");
        assert!(
            display.contains("Searched workspace files (failed)"),
            "{display}"
        );
        assert!(display.contains("F3 Review edit"), "{display}");

        app.activity.position = Some(0);
        let display = screen(&app, 88, 24)?;
        assert!(display.contains("Transcript tools  Hidden"), "{display}");
        assert!(display.contains("2 file reads"), "{display}");
        assert_eq!(
            display.matches("Read workspace file").count(),
            2,
            "{display}"
        );
        app.activity.position = None;
        app.phase = Phase::Stopped("provider_transport".into());
        app.status = Some("Activity notices off.".into());
        let display = screen(&app, 88, 24)?;
        assert!(display.contains("Provider request failed"), "{display}");
        app.phase = Phase::Stopped("provider_model_unavailable".into());
        let display = screen(&app, 88, 24)?;
        assert!(
            display.contains("The provider does not offer this model. Press Ctrl+L"),
            "{display}"
        );
        Ok(())
    }

    #[test]
    fn a_stop_or_scheduled_retry_shows_the_providers_explanation() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Stopped("provider_http_status".into());
        app.suspension_detail = Some("HTTP 400: Unsupported parameter".into());
        let display = screen(&app, 88, 24)?;
        assert!(
            display.contains("HTTP 400: Unsupported parameter"),
            "{display}"
        );
        app.phase = Phase::Queued;
        app.suspension_detail = Some("HTTP 503: overloaded; retrying automatically".into());
        let display = screen(&app, 88, 24)?;
        assert!(display.contains("HTTP 503: overloaded"), "{display}");
        Ok(())
    }

    #[test]
    fn tool_calls_stay_visible_until_the_reply_and_replay_with_one_count() -> io::Result<()> {
        use crate::connection::{Connection, Notice};
        use rexy_protocol::Call;
        use serde_json::json;

        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("fixture".into());
        let server = json!({
            "version": rexy_protocol::VERSION, "workspace": "/fixture", "model": "Offline",
            "sandbox": {"backend": "fixture", "unavailable": null}
        });
        app.info = Some(serde_json::from_value(server.clone())?);
        let page = |app: &mut App, after, payload| {
            app.notice(
                Notice::Reply(
                    Call::Events {
                        session: "fixture".into(),
                        after,
                    },
                    payload,
                ),
                &connection,
            )
        };
        let first = json!({
            "through": 3, "more": false, "paused": false, "commands": [], "edits": [],
            "events": [
                {"sequence": 1, "kind": "user", "message_id": "prompt", "text": "Find the marker"},
                {"sequence": 2, "kind": "started"}
            ],
            "activity": {
                "work": {"step": "tool", "name": "workspace.read", "id": "a"}, "records": [],
                "tool_calls": [{"sequence": 3, "turn": 1, "id": "a", "name": "workspace.read", "label": "Read notes.txt"}]
            }
        });
        page(&mut app, 0, first.clone())?;
        let dispatch = screen(&app, 100, 24)?;
        assert!(dispatch.contains("Read notes.txt · Result pending"));
        assert!(dispatch
            .lines()
            .any(|row| row.contains("Read notes.txt") && row.contains("Ctrl+C Pause")));

        let second = json!({
            "through": 7, "more": false, "paused": false, "commands": [], "edits": [],
            "events": [{"sequence": 5, "kind": "user", "message_id": "followup", "text": "Also search"}],
            "conversation": {"source_through": 5, "replies": [], "waiting": 0, "previews": []},
            "activity": {
                "work": {"step": "waiting_for_model"},
                "tool_calls": [{"sequence": 6, "turn": 5, "id": "b", "name": "workspace.search", "label": "Search for marker in docs"}],
                "records": [
                    {"sequence": 4, "turn": 1, "kind": "tool", "name": "workspace.read", "outcome": "succeeded", "call_id": "a", "summary": "Lines 1–3"},
                    {"sequence": 7, "turn": 5, "kind": "tool", "name": "workspace.search", "outcome": "failed", "call_id": "b", "summary": "Path unavailable"}
                ]
            }
        });
        page(&mut app, 3, second.clone())?;
        let live = screen(&app, 100, 24)?;
        for expected in [
            "Read notes.txt · Lines 1–3",
            "Search for marker in docs · Failed: Path unavailable",
            "Waiting for model",
        ] {
            assert!(live.contains(expected), "{live}");
        }
        assert_eq!(live.matches("Read notes.txt").count(), 1, "{live}");

        let reply = json!({
            "through": 9, "more": false, "paused": false, "commands": [], "edits": [],
            "events": [
                {"sequence": 8, "at_ms": 1_712_329_620_000_i64, "kind": "assistant", "text": "I found the marker.", "turn_elapsed_ms": 8300, "generation": {"output_tokens": 75, "duration_ms": 2500}},
                {"sequence": 9, "kind": "ended"}
            ],
            "activity": {"work": null, "records": []},
            "conversation": {"source_through": 5, "replies": [[8, 5]], "waiting": 0, "previews": []}
        });
        page(&mut app, 7, reply.clone())?;
        let collapsed = screen(&app, 100, 24)?;
        assert!(
            collapsed.contains("1 file read · 1 search · 1 failed · Alt+T Toggle"),
            "{collapsed}"
        );
        assert!(!collapsed.contains("Path unavailable"), "{collapsed}");
        assert!(collapsed.find("Also search") < collapsed.find("1 file read"));
        let footer = collapsed
            .lines()
            .find(|line| line.contains("75 output tokens"));
        assert!(
            footer.is_some_and(|line| line.contains("8s elapsed")
                && line.contains("30.0")
                && line.contains("2 tool calls")),
            "{collapsed}"
        );

        let mut reopened = App::new(None, Ui::default());
        reopened.session = Some("fixture".into());
        reopened.info = Some(serde_json::from_value(server)?);
        page(&mut reopened, 0, first)?;
        page(&mut reopened, 3, second)?;
        page(&mut reopened, 7, reply)?;
        assert_eq!(screen(&reopened, 100, 24)?, collapsed);

        toggle_transcript_activity(&mut app, &connection)?;
        inspect_tool_output(&mut app, &connection, &calls)
    }

    fn toggle_transcript_activity(
        app: &mut App,
        connection: &crate::connection::Connection,
    ) -> io::Result<()> {
        use crate::app::Input;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut terminal = Terminal::new(TestBackend::new(100, 24)).map_err(io::Error::other)?;
        let mut viewport = Viewport::default();
        terminal
            .draw(|frame| viewport = draw(frame, app))
            .map_err(io::Error::other)?;
        let (area, _) = *viewport
            .activity
            .last()
            .ok_or_else(|| io::Error::other("tool group missing"))?;
        app.viewport = viewport;
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::ALT)),
            connection,
        )?;
        assert!(screen(app, 100, 24)?.contains("Failed: Path unavailable"));
        terminal
            .draw(|frame| app.viewport = draw(frame, app))
            .map_err(io::Error::other)?;
        let (expanded, _) = *app
            .viewport
            .activity
            .last()
            .ok_or_else(|| io::Error::other("expanded group missing"))?;
        assert_eq!(area.x, expanded.x);
        let (connection, _) = crate::connection::Connection::test_requests();
        app.click_transcript(expanded.x, expanded.y, &connection)?;
        assert!(!screen(app, 100, 24)?.contains("Path unavailable"));
        Ok(())
    }

    fn inspect_tool_output(
        app: &mut App,
        connection: &crate::connection::Connection,
        calls: &std::sync::mpsc::Receiver<rexy_protocol::Call>,
    ) -> io::Result<()> {
        use crate::{app::Input, connection::Notice};
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use rexy_protocol::Call;

        let key = |app: &mut App, code, modifiers| {
            app.input(Input::Key(KeyEvent::new(code, modifiers)), connection)
        };
        key(app, KeyCode::Char('t'), KeyModifiers::CONTROL)?;
        key(app, KeyCode::Enter, KeyModifiers::NONE)?;
        let expanded = screen(app, 100, 24)?;
        assert!(expanded.contains("O Output"), "{expanded}");
        assert!(
            expanded.contains("Read notes.txt · Lines 1–3"),
            "{expanded}"
        );
        key(app, KeyCode::Char('o'), KeyModifiers::NONE)?;
        let request = calls.try_recv().map_err(io::Error::other)?;
        assert!(matches!(request, Call::ToolOutput { sequence: 4, .. }));
        app.notice(
            Notice::Reply(request, serde_json::json!("Recorded file text")),
            connection,
        )?;
        assert!(screen(app, 100, 24)?.contains("Recorded file text"));
        key(app, KeyCode::Esc, KeyModifiers::NONE)?;
        assert!(screen(app, 100, 24)?.contains("O Output"));
        Ok(())
    }

    #[test]
    fn user_messages_use_configured_alignment_without_moving_the_composer() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.current_model = Some("fixture-model".into());
        app.composer.insert("My draft");
        app.transcript = vec![
            TranscriptLine::message(
                1,
                1,
                LineKind::User,
                "My question".into(),
                MessageMetadata::default(),
            ),
            TranscriptLine::message(
                2,
                2,
                LineKind::Tool,
                "Read the checklist".into(),
                MessageMetadata::default(),
            ),
            TranscriptLine::message(
                3,
                3,
                LineKind::Assistant,
                "My answer".into(),
                MessageMetadata::default(),
            ),
        ];
        for width in [48, 88, 160, 212] {
            let display = screen(&app, width, 23)?;
            let column = |text: &str| {
                display
                    .lines()
                    .rev()
                    .find_map(|line| line.find(text).map(|index| line[..index].width()))
            };
            let left = centered(Rect::new(0, 0, width, 23), COLUMN_WIDTH).x + INLINE_INSET;
            assert_eq!(column("My question"), Some(usize::from(left)), "{display}");
            assert_eq!(column("My answer"), column("My question"), "{display}");
            assert_eq!(column("My draft"), column("My question"), "{display}");
            assert!(display.contains("└─  Read the checklist"));
            assert!(!display.contains("Ready  ·"));
        }
        app.ui.user_alignment = UserAlignment::Right;
        let display = screen(&app, 160, 23)?;
        let prompt = display
            .lines()
            .find(|line| line.contains("My question") && line.contains('▕'));
        let aligned = prompt.and_then(|line| line.find("My question"));
        assert!(aligned.is_some_and(|column| column > 100), "{display}");
        assert!(display
            .lines()
            .any(|line| line.trim_start().starts_with("▏ My draft")));
        Ok(())
    }

    #[test]
    fn wide_transcript_leaves_room_for_the_composer_gap() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.transcript.push(TranscriptLine::message(
            1,
            1,
            LineKind::Assistant,
            "Reply text\n".repeat(35),
            MessageMetadata::default(),
        ));
        let terminal_width = 212;
        let display = screen(&app, terminal_width, 28)?;
        let rows: Vec<_> = display.lines().collect();
        let composer = rows
            .iter()
            .position(|row| row.contains('▏'))
            .ok_or_else(|| io::Error::other("composer rail missing"))?;
        let gutter = rows[composer]
            .find('▏')
            .ok_or_else(|| io::Error::other("composer gutter missing"))?;
        assert!(gutter < usize::from(terminal_width / 10), "{display}");
        assert!(rows[composer - 1].trim().is_empty(), "{display}");
        assert!(rows[composer - 2].contains("Reply text"), "{display}");
        assert!(
            rows[composer + 1].contains("▏  Write a follow-up"),
            "{display}"
        );
        Ok(())
    }

    #[test]
    fn layout_width_controls_reply_and_composer_wrapping() -> io::Result<()> {
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        let reply = format!("Reply start {}reply end", "word ".repeat(30));
        let prompt = format!("Prompt start {}prompt end", "word ".repeat(35));
        app.composer = Composer::at_end(prompt.clone());
        app.transcript.push(TranscriptLine::message(
            1,
            1,
            LineKind::Assistant,
            reply.clone(),
            MessageMetadata::default(),
        ));

        let default = screen(&app, 220, 25)?;
        assert!(!default.contains(&reply));
        assert!(!default.contains(&prompt));
        assert!(default.contains("reply end") && default.contains("prompt end"));

        app.ui.max_width = Some(u16::MAX);
        let full = screen(&app, 220, 25)?;
        assert!(full.contains(&reply) && full.contains(&prompt));
        assert_eq!(composer_width(220, app.ui.max_width), 212);

        app.ui.max_width = Some(80);
        let capped = screen(&app, 220, 25)?;
        let composer_x = capped.lines().find_map(|row| row.find('▏'));
        assert_eq!(composer_x, Some(70));
        assert_eq!(composer_width(220, app.ui.max_width), 76);
        assert_eq!(composer_width(60, app.ui.max_width), 54);
        assert!(!capped.contains(&reply) && !capped.contains(&prompt));
        assert!(capped.contains("reply end") && capped.contains("prompt end"));
        Ok(())
    }

    #[test]
    fn long_transcript_keeps_older_replies_available_when_scrolling() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        for sequence in 1..=100 {
            app.transcript.push(TranscriptLine::message(
                sequence,
                sequence,
                LineKind::Assistant,
                format!("Saved reply {sequence:03}"),
                MessageMetadata::default(),
            ));
        }

        let latest = screen(&app, 80, 24)?;
        assert!(latest.contains("Saved reply 100"), "{latest}");
        assert!(!latest.contains("Saved reply 050"), "{latest}");

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
        terminal
            .draw(|frame| app.viewport = draw(frame, &app))
            .map_err(io::Error::other)?;
        app.scroll_height = app.viewport.height;
        app.scroll_through = 100;
        app.scroll = 100;
        let previous = screen(&app, 80, 24)?;
        assert!(previous.contains("Saved reply 050"), "{previous}");
        assert!(!previous.contains("Saved reply 100"), "{previous}");

        app.phase = Phase::Running;
        app.transcript.push(TranscriptLine::message(
            101,
            101,
            LineKind::Assistant,
            "New saved reply".into(),
            MessageMetadata::default(),
        ));
        let updated = screen(&app, 80, 24)?;
        let first_visible_reply = |display: &str| {
            display.lines().enumerate().find_map(|(index, row)| {
                row.trim()
                    .starts_with("Saved reply")
                    .then(|| (index, row.to_owned()))
            })
        };
        assert_eq!(
            first_visible_reply(&previous),
            first_visible_reply(&updated),
            "{updated}"
        );
        assert!(updated.contains("New reply · Ctrl+End Latest"), "{updated}");
        assert!(!updated.contains("New saved reply"), "{updated}");
        Ok(())
    }

    #[test]
    fn markdown_and_generation_details_fit_the_conversation_column() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        let stamp = jiff::civil::datetime(2024, 4, 5, 16, 7, 0, 0)
            .to_zoned(TimeZone::system())
            .map_err(io::Error::other)?;
        let metadata = MessageMetadata {
            at_ms: Some(stamp.timestamp().as_millisecond()),
            generation: Some(rexy_protocol::Generation {
                output_tokens: 75,
                duration_ms: Some(2500),
            }),
            ..MessageMetadata::default()
        };
        app.transcript.push(TranscriptLine::message(
            1,
            1,
            LineKind::Assistant,
            "# Release notes

**Ready** with `cargo build`.

- Verify the build

```rust
    run();
```"
            .into(),
            metadata,
        ));
        let display = screen(&app, 52, 24)?;
        for expected in [
            "Release notes",
            "Ready with cargo build.",
            "• Verify the build",
            "    run();",
            "2024-04-05 16:07",
            "75 output tokens",
            "30.0\u{a0}tok/s",
        ] {
            assert!(display.contains(expected), "{display}");
        }
        assert!(
            !display.contains("**") && !display.contains("```"),
            "{display}"
        );
        let rows: Vec<_> = display.lines().collect();
        let details = rows
            .iter()
            .position(|row| row.contains("75 output tokens"))
            .ok_or_else(|| io::Error::other("missing reply details"))?;
        assert!(rows[details - 1].trim().is_empty(), "{display}");
        assert!(rows[details - 2].contains("run();"), "{display}");
        let today = message_details(metadata, stamp.date(), None, app.ui.theme.metadata)
            .ok_or_else(|| io::Error::other("missing metadata"))?;
        assert!(today.to_string().starts_with("16:07  ·"));
        Ok(())
    }

    #[test]
    fn reply_token_count_stays_visible_when_speed_is_unavailable() -> io::Result<()> {
        let today = Zoned::now().date();
        for duration_ms in [None, Some(0)] {
            let details = message_details(
                MessageMetadata {
                    at_ms: None,
                    generation: Some(rexy_protocol::Generation {
                        output_tokens: 150,
                        duration_ms,
                    }),
                    ..MessageMetadata::default()
                },
                today,
                None,
                crate::theme::Theme::default().metadata,
            )
            .ok_or_else(|| io::Error::other("missing reply details"))?;
            assert_eq!(
                details.to_string(),
                "150 output tokens  ·  Speed unavailable"
            );
        }
        Ok(())
    }

    #[test]
    fn composer_keeps_model_and_shortcuts_on_the_configured_sides() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.current_model = Some("fixture-model".into());
        let display = screen(&app, 65, 22)?;
        let context = display
            .lines()
            .find(|line| line.contains("fixture-model"))
            .ok_or_else(|| io::Error::other("missing composer model"))?;
        assert!(!display.contains("Enter send"), "{display}");
        assert!(
            context
                .find("fixture-model")
                .is_some_and(|column| column > 40),
            "{display}"
        );
        assert!(context.trim_end().ends_with("fixture-model"), "{display}");

        app.ui.model_alignment = ModelAlignment::Left;
        let display = screen(&app, 65, 22)?;
        let context = display
            .lines()
            .find(|line| line.contains("fixture-model"))
            .ok_or_else(|| io::Error::other("missing composer model"))?;
        assert!(
            context.trim_start().starts_with("▏ fixture-model"),
            "{display}"
        );
        app.ui.model_alignment = ModelAlignment::Right;
        app.phase = Phase::Running;
        app.transcript.push(TranscriptLine::message(
            1,
            1,
            LineKind::Assistant,
            "Prior reply\n".repeat(32),
            MessageMetadata::default(),
        ));
        app.activity.legacy_tool(
            2,
            "workspace.read".into(),
            rexy_protocol::ToolOutcome::Succeeded,
        );
        for (width, height) in [(65, 22), (25, 14)] {
            let display = screen(&app, width, height)?;
            let rows: Vec<_> = display.lines().collect();
            let start = rows
                .iter()
                .position(|row| row.trim_start().starts_with('▏'))
                .ok_or_else(|| io::Error::other("missing composer surface"))?;
            assert!(start >= 4, "{display}");
            assert!(rows[start - 1].trim().is_empty(), "{display}");
            assert!(rows[start - 2].contains("Working"), "{display}");
            assert!(rows[start - 3].trim().is_empty(), "{display}");
            assert!(
                rows[start.saturating_sub(5)..start - 3]
                    .iter()
                    .any(|row| row.contains("Read workspace")),
                "{display}"
            );
            assert!(
                rows[start..]
                    .iter()
                    .any(|row| row.contains("fixture-model")),
                "{display}"
            );
            assert!(
                !rows[start..].iter().any(|row| row.contains("Working")),
                "{display}"
            );
        }
        Ok(())
    }

    #[test]
    fn conversation_groups_saved_replies_and_distinguishes_pending_prompts() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Running;
        app.transcript = [
            (2, 2, LineKind::User, "First question"),
            (4, 4, LineKind::User, "Pending question"),
            (5, 2, LineKind::Assistant, "First answer"),
        ]
        .into_iter()
        .map(|(sequence, anchor, kind, text)| {
            TranscriptLine::message(
                sequence,
                anchor,
                kind,
                text.into(),
                MessageMetadata::default(),
            )
        })
        .collect();
        app.conversation = Some(rexy_protocol::Conversation {
            source_through: 2,
            replies: vec![(5, 2)],
            waiting: 1,
            previews: vec!["Pending question".into()],
        });

        for width in [48, 80, 160] {
            let display = screen(&app, width, 20)?;
            let first = display.find("First question");
            let answer = display.find("First answer");
            let waiting = display.find("Queued (1)");
            assert!(
                first.is_some() && first < answer && answer < waiting,
                "{display}"
            );
            assert_eq!(display.matches("Pending question").count(), 1);
        }
        Ok(())
    }

    #[test]
    fn narrow_session_picker_shows_a_full_title_without_mixing_transcript() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.session = Some("active".into());
        app.composer.insert("Private unsent draft");
        app.picker = Some(Picker {
            sessions: vec![rexy_protocol::SessionSummary {
                session: "active".into(),
                title: Some("Review release notes with the team".into()),
                fallback_title: None,
                preview: Some("First prompt preview".into()),
                activity_ms: None,
                tags: Vec::new(),
            }],
            ..Picker::default()
        });
        let narrow = screen(&app, 48, 20)?;
        assert!(
            narrow.contains("Review release notes with the team"),
            "{narrow}"
        );
        assert!(narrow.contains("Open · First prompt preview"), "{narrow}");
        assert!(narrow.contains("F5  New session"));
        assert!(!narrow.contains("Private unsent draft"));
        app.picker = None;
        assert!(screen(&app, 48, 20)?.contains("Private unsent draft"));
        Ok(())
    }

    #[test]
    fn model_picker_separates_keyboard_focus_from_the_active_model() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        let mut picker = ModelPicker::default();
        picker.load(rexy_protocol::ModelChoices {
            current: "first-id".into(),
            current_connection: "first-connection".into(),
            models: vec![
                rexy_protocol::ConnectionModel {
                    id: "first-id".into(),
                    connection: "first-connection".into(),
                    provider: "ChatGPT".into(),
                    label: "First model".into(),
                },
                rexy_protocol::ConnectionModel {
                    id: "second-id".into(),
                    connection: "second-connection".into(),
                    provider: "OpenAI API".into(),
                    label: "Second model".into(),
                },
            ],
            selectable: true,
            notice: None,
        });
        picker.position = 1;
        app.models = Some(picker);
        for width in [48, 80, 160] {
            let display = screen(&app, width, 20)?;
            assert!(display
                .lines()
                .any(|line| line.contains("First model") && line.contains("Current")));
            assert!(display.contains("› Second model"), "{display}");
            assert!(!display.contains("first-id"));
        }
        Ok(())
    }

    #[test]
    fn renders_the_draft_and_pause_control_on_a_narrow_terminal() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Running;
        app.update_draft(Some("Draft arrives now.".into()));
        let display = screen(&app, 24, 8)?;
        assert!(display.contains("Draft arrives now."), "{display}");
        assert!(display.contains("Working"), "{display}");
        assert!(display.contains("Ctrl+C Pause"), "{display}");
        Ok(())
    }

    #[test]
    fn picker_shows_selected_session_and_quit_restores_composer() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.session = Some("main".into());
        app.picker = Some(Picker {
            sessions: vec![rexy_protocol::SessionSummary {
                session: "main".into(),
                tags: vec!["review".into()],
                title: Some("Review the changes".into()),
                fallback_title: None,
                preview: None,
                activity_ms: None,
            }],
            position: 0,
            ..Picker::default()
        });
        let display = screen(&app, 64, 16)?;
        assert!(display.contains("New session"));
        assert!(display.contains("Review the changes") && display.contains("Open"));
        assert!(display.contains("Esc Back"));
        Ok(())
    }

    #[test]
    fn edit_review_shows_the_diff_and_waits_to_allow_apply() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.edits.update(vec![rexy_protocol::EditSummary {
            id: 5,
            path: "sample.txt".into(),
            digest: "a".repeat(64),
            state: rexy_protocol::EditState::Pending,
            detail: None,
        }]);
        let display = screen(&app, 64, 16)?;
        assert!(
            display
                .lines()
                .any(|line| line.contains("Edit staged") && line.contains("F3 Review edit")),
            "{display}"
        );
        app.edits.open();
        app.edits.key(crossterm::event::KeyCode::Enter);
        assert!(!screen(&app, 44, 15)?.contains("A Apply"));
        app.edits.save_diff(
            5,
            Some("--- a/sample.txt\n+++ b/sample.txt\n@@ -1 +1 @@\n-old\n+new\n".into()),
        );
        let display = screen(&app, 44, 15)?;
        assert!(
            display.contains("- old") && display.contains("+ new") && display.contains("A Apply"),
            "{display}"
        );
        Ok(())
    }

    #[test]
    fn waiting_command_approvals_are_visible_when_the_worker_is_idle() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        let pending = |id| rexy_protocol::CommandSummary {
            id,
            argv: vec!["dotnet".into(), "--list-sdks".into()],
            directory: ".".into(),
            policy: "Host v1 · workspace write · network on".into(),
            edit_id: None,
            snapshot: "a".repeat(64),
            state: CommandState::Pending,
            permission: None,
        };
        app.commands.update(vec![pending(1), pending(2)]);
        let display = screen(&app, 100, 24)?;
        assert!(
            display.contains("Waiting for 2 command approvals"),
            "{display}"
        );
        assert!(display.contains("F2 Review commands"), "{display}");

        app.commands.update(vec![pending(2)]);
        let display = screen(&app, 100, 24)?;
        assert!(
            display.contains("Waiting for command approval"),
            "{display}"
        );

        let mut settled = pending(2);
        settled.state = CommandState::Succeeded;
        app.commands.update(vec![settled]);
        let display = screen(&app, 100, 24)?;
        assert!(
            !display.contains("Waiting for command approval"),
            "{display}"
        );
        Ok(())
    }

    #[test]
    fn command_review_shows_separate_arguments_and_decision_controls() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.commands.open();
        app.commands.update(vec![rexy_protocol::CommandSummary {
            id: 17,
            argv: vec!["printf".into(), "two words".into()],
            directory: ".".into(),
            policy: "Bubblewrap · network off".into(),
            edit_id: None,
            snapshot: "a".repeat(64),
            state: CommandState::Pending,
            permission: None,
        }]);
        app.commands.key(crossterm::event::KeyCode::Enter);
        let display = screen(&app, 44, 15)?;
        assert!(display.contains("#17  Needs approval"), "{display}");
        assert!(display.contains("1  \"two words\""));
        assert!(display.contains("A Approve") && display.contains("R Reject"));
        Ok(())
    }

    #[test]
    fn host_command_review_explains_why_it_asks() -> io::Result<()> {
        let mut app = App::new(None, crate::ui::Ui::default());
        app.commands.open();
        app.commands.update(vec![rexy_protocol::CommandSummary {
            id: 4,
            argv: vec!["touch".into(), "build.log".into()],
            directory: ".".into(),
            policy: "Host v1 · workspace write · network on".into(),
            edit_id: None,
            snapshot: "host".repeat(16),
            state: CommandState::Pending,
            permission: Some(rexy_protocol::CommandPermission {
                reason: "no allow rule covers touch build.log".into(),
                suggested_rules: vec!["touch *".into()],
            }),
        }]);
        app.commands.key(crossterm::event::KeyCode::Enter);
        let display = screen(&app, 100, 24)?;
        assert!(
            display.contains("no allow rule covers touch build.log"),
            "{display}"
        );
        assert!(display.contains("  touch *"), "{display}");
        assert!(display.contains("W Always allow"), "{display}");
        assert!(!display.contains("Snapshot SHA-256"), "{display}");
        Ok(())
    }

    #[test]
    fn command_review_pages_up_immediately_after_repeated_page_down() -> io::Result<()> {
        use crossterm::event::KeyCode;

        let mut app = App::new(None, crate::ui::Ui::default());
        app.commands.open();
        app.commands.update(vec![rexy_protocol::CommandSummary {
            id: 17,
            argv: (0..64).map(|index| format!("argument-{index}")).collect(),
            directory: ".".into(),
            policy: "Bubblewrap · network off".into(),
            edit_id: None,
            snapshot: "a".repeat(64),
            state: CommandState::Pending,
            permission: None,
        }]);
        app.commands.key(KeyCode::Enter);

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
        let mut render = |app: &mut App| -> io::Result<bool> {
            let mut viewport = Viewport::default();
            terminal
                .draw(|frame| viewport = draw_at(frame, app, 0))
                .map_err(io::Error::other)?;
            app.update_viewport(viewport);
            Ok(terminal.backend().buffer().content.chunks(80).any(|row| {
                row.iter()
                    .map(ratatui_core::buffer::Cell::symbol)
                    .collect::<String>()
                    .contains("Snapshot SHA-256")
            }))
        };

        assert!(!render(&mut app)?, "review should start above the snapshot");
        for _ in 0..32 {
            app.commands.key(KeyCode::PageDown);
            render(&mut app)?;
        }
        assert!(render(&mut app)?, "review should be at the bottom");

        app.commands.key(KeyCode::PageUp);
        assert!(
            !render(&mut app)?,
            "the first Page Up should leave the bottom",
        );
        Ok(())
    }

    #[test]
    fn workspace_details_explain_a_rejected_sign_in() -> io::Result<()> {
        for (provider, expected) in [
            ("OpenAI", "OpenAI rejected the API key (401)"),
            ("ChatGPT", "rexy login"),
        ] {
            let mut app = App::new(None, crate::ui::Ui::default());
            app.phase = Phase::Stopped("provider_unauthorized".into());
            app.info = Some(rexy_protocol::ServerInfo {
                version: rexy_protocol::VERSION,
                project_config: None,
                workspace: "/local/project".into(),
                model: "gpt".into(),
                account: None,
                provider: Some(provider.into()),
                commands_unavailable: None,
                sandbox: rexy_protocol::SandboxInfo {
                    backend: "Fixture".into(),
                    output_publication: false,
                    external_inputs: false,
                    https_grants: false,
                    unavailable: None,
                    startup: rexy_protocol::SandboxStartup::Finished,
                    development: None,
                },
            });
            app.show_workspace = true;
            let display = screen(&app, 100, 20)?;
            assert!(display.contains(expected), "{display}");
        }
        Ok(())
    }

    #[test]
    fn workspace_view_wraps_sandbox_reason_on_a_narrow_terminal() -> io::Result<()> {
        let reason = "Bubblewrap cannot create an isolated user namespace.".to_owned();
        let mut app = App::new(None, crate::ui::Ui::default());
        app.phase = Phase::Ready;
        app.info = Some(rexy_protocol::ServerInfo {
            version: rexy_protocol::VERSION,
            project_config: None,
            workspace: "/local/project".into(),
            model: "Offline".into(),
            account: None,
            provider: None,
            commands_unavailable: Some(reason.clone()),
            sandbox: rexy_protocol::SandboxInfo {
                backend: "Bubblewrap".into(),
                output_publication: false,
                external_inputs: false,
                https_grants: false,
                unavailable: Some(reason),
                startup: rexy_protocol::SandboxStartup::Finished,
                development: None,
            },
        });
        assert!(screen(&app, 44, 13)?.contains("Checks unavailable · F1 Workspace"));
        app.show_workspace = true;
        let display = screen(&app, 44, 13)?;
        assert!(
            display.contains("Sandbox  Bubblewrap unavailable"),
            "{display}"
        );
        assert!(
            display.contains("isolated") && display.contains("namespace."),
            "{display}"
        );
        assert!(display.contains("Esc Back"));
        Ok(())
    }

    #[test]
    fn windows_workspace_labels_hide_the_internal_path_prefix() {
        assert_eq!(workspace_label(r"\\?\C:\source"), r"C:\source");
        assert_eq!(workspace_label(r"\\?\UNC\server\share"), r"\\server\share");
        assert_eq!(workspace_label("/source"), "/source");
    }

    #[test]
    fn layout_preserves_a_wide_grapheme_and_cursor() {
        let composer = Composer::from_draft("a界b".into(), "a界".len());
        let editor = Editor::new(&composer, 3);
        assert_eq!(editor.rows, ["a界", "b"]);
        assert_eq!((editor.row, editor.column), (1, 0));
    }
}
