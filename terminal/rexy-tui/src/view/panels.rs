//! Panels that `ui.lua` places beside or below the transcript.

use super::layout::single_line;
use super::style::muted;
use super::transcript::transcript_view;
use super::Viewport;
use crate::{
    app::App,
    ui::{Panel, Placement},
};
use ratatui_core::{layout::Rect, terminal::Frame};
use ratatui_widgets::{
    block::Block,
    paragraph::{Paragraph, Wrap},
};

/// Draws script panels around the transcript, in the order the script lists them.
///
/// Each panel takes space from what the previous panels left. A `replace`
/// panel uses all remaining space, so the transcript and later panels are not
/// drawn. A panel that does not fit is skipped.
pub(super) fn panels_view(frame: &mut Frame, app: &App, area: Rect) -> Viewport {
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
pub(super) fn split_panel(panel: &Panel, area: Rect) -> Option<(Rect, Option<Rect>)> {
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

pub(super) fn draw_panel(frame: &mut Frame, app: &App, panel: &Panel, area: Rect) {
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
