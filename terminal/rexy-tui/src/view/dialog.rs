//! Dialogs and overlays: their geometry, the modal dialog, access review, and Lua dialogs.

use super::{
    activity::activity_view,
    layout::centered,
    menu::{list_hint, menu_entries, search_menu, trim_menu_text, Menu},
    model_menu::model_view,
    palette::palette_view,
    session_menu::{picker_view, session_editor_view},
    session_popup,
    style::muted,
};
use crate::{app::App, theme::SurfaceColors};
use ratatui_core::{
    layout::{Constraint, Layout, Margin, Rect},
    style::{Modifier, Style},
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::{
    block::Block,
    clear::Clear,
    paragraph::{Paragraph, Wrap},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) fn horizontal(scene: Rect) -> Rect {
    let preferred = scene.width - scene.width / 3;
    centered(scene, preferred.clamp(76, 160))
}

pub(super) fn height(scene: Rect, content: u16) -> u16 {
    let available = if scene.height >= 24 {
        scene.height - scene.height / 4
    } else {
        scene
            .height
            .saturating_sub(2 * u16::from(scene.height >= 13))
    };
    content.min(available)
}

pub(super) fn list_capacity(scene: Rect) -> usize {
    usize::from((scene.height / 3).clamp(7, 24))
}

pub(super) fn input_rows(scene: Rect) -> u16 {
    if scene.height >= 17 {
        3
    } else {
        1
    }
}

pub(super) struct Input<'a> {
    value: &'a str,
    placeholder: &'a str,
    pub(super) cursor: usize,
}

impl<'a> Input<'a> {
    pub(super) fn new(value: &'a str, placeholder: &'a str) -> Self {
        Self {
            value,
            placeholder,
            cursor: value.len(),
        }
    }

    pub(super) fn paint(&self, frame: &mut Frame, area: Rect, surface: &SurfaceColors) {
        if area.is_empty() {
            return;
        }
        frame.render_widget(
            Block::new().style(Style::new().bg(surface.field_background)),
            area,
        );
        let inset = u16::from(area.width >= 12);
        let line = Rect::new(
            area.x + inset,
            area.y + area.height / 2,
            area.width - inset * 2,
            1,
        );
        let room = usize::from(line.width.saturating_sub(3));
        let before = tail(&self.value[..self.cursor], room);
        let input = if self.value.is_empty() {
            Span::styled(trim_menu_text(self.placeholder, room), muted(surface))
        } else {
            let remaining = room.saturating_sub(before.width());
            let after = self.value[self.cursor..]
                .graphemes(true)
                .scan(remaining, |columns, part| {
                    *columns = columns.checked_sub(part.width())?;
                    Some(part)
                })
                .collect::<String>();
            Span::styled(format!("{before}{after}"), Style::new().fg(surface.text))
        };
        let text = Line::from(vec![
            Span::styled("› ", Style::new().fg(surface.accent)),
            input,
        ]);
        frame.render_widget(Paragraph::new(text), line);
        if room > 0 {
            let column = u16::try_from(before.width()).unwrap_or_default();
            frame.set_cursor_position((line.x + 2 + column, line.y));
        }
    }
}

pub(super) fn tail(text: &str, width: usize) -> &str {
    let mut remaining = width;
    let mut start = text.len();
    for (index, grapheme) in text.grapheme_indices(true).rev() {
        let Some(left) = remaining.checked_sub(grapheme.width()) else {
            break;
        };
        remaining = left;
        start = index;
    }
    &text[start..]
}

pub(super) const DIALOG_CHROME: u16 = 3;

pub(super) fn draw_access_review(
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
        Block::default().style(Style::new().bg(surface.menu_background).fg(surface.text)),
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
    let (heading, shortcuts) = if request.assignments.is_empty() {
        (
            "Allow outside access once?",
            "A Allow once   D Deny   Esc Back",
        )
    } else if keys.width < 46 {
        ("Use sub-agents?", "A Approve   D Decline")
    } else {
        (
            "Use sub-agents for this request?",
            "A Use sub-agents   D Continue alone   Esc Back",
        )
    };
    frame.render_widget(
        Paragraph::new(heading).style(Style::new().fg(surface.accent)),
        title,
    );
    let mut text = format!("{}\n{}\n", request.operation, request.path);
    for assignment in &request.assignments {
        text.push('\n');
        text.push_str(assignment);
        text.push('\n');
    }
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
    frame.render_widget(Paragraph::new(shortcuts).style(muted(surface)), keys);
}

pub(super) fn modal_rows(app: &App, scene: Rect) -> usize {
    if let Some(picker) = &app.theme_picker {
        return picker.choices.len() + if scene.width >= 38 { 7 } else { 4 };
    }
    if app.search.is_some() || app.context.is_some() || app.queue.is_some() {
        return 1;
    }
    let limit = list_capacity(scene);
    let input = usize::from(input_rows(scene));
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

pub(super) fn draw_dialog(frame: &mut Frame, app: &App, scene: Rect, rows: usize) {
    if app.theme_picker.is_some() {
        super::theme_menu::draw(frame, app, scene, rows);
        return;
    }
    if session_popup::draw(frame, app, scene) {
        return;
    }
    let area = if scene.width < 58 || scene.height < 11 {
        scene
    } else {
        let height = height(scene, u16::try_from(rows).unwrap_or(u16::MAX));
        frame
            .buffer_mut()
            .set_style(scene, Style::new().add_modifier(Modifier::DIM));
        Rect {
            y: scene.y + (scene.height - height) / 2,
            height,
            ..horizontal(scene)
        }
    };
    let menu = Menu {
        area,
        dialog: true,
        border: app.ui.theme.components.menu.border,
        input_rows: input_rows(scene),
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

/// Draws a `rexy.ui.select` list with its filter, or a `rexy.ui.input` field.
pub(super) fn lua_dialog_view(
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
        &Input::new(&dialog.text, placeholder),
        lines,
        &hint,
        surface,
    );
}
