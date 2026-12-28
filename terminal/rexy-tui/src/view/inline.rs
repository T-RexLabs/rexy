//! Inline review keeps the action row visible while long scopes scroll.
use super::{
    inset_row, panels_view, section,
    style::{accent, muted},
    Viewport,
};
use crate::app::{
    clean,
    inline::{Review, Target},
    App,
};
use ratatui_core::{
    layout::Rect,
    style::Modifier,
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use std::fmt::Write as _;

fn description(app: &App, target: &Target) -> Option<(String, String)> {
    match target {
        Target::Access(id) => {
            let request = app.access.as_ref().filter(|request| &request.id == id)?;
            let mut text = format!("{} · {}", request.operation, request.path);
            if request.assignments.is_empty() {
                if let Some((before, after)) = request
                    .expected_text
                    .as_ref()
                    .zip(request.replacement.as_ref())
                {
                    let _ = write!(text, "\nReplace\n{before}\nWith\n{after}");
                }
                return Some(("Allow outside access?".into(), clean(&text)));
            }
            for assignment in &request.assignments {
                let _ = write!(text, "\n\n{assignment}");
            }
            let title = if request.assignments.len() == 1 {
                "Start a sub-agent?"
            } else {
                "Start sub-agents?"
            };
            Some((title.into(), clean(&text)))
        }
        Target::Command(id, snapshot) => {
            let item = app
                .commands
                .items
                .iter()
                .find(|row| row.id == *id && row.snapshot == *snapshot)?;
            let args = item
                .argv
                .iter()
                .map(|arg| {
                    if !arg.is_empty()
                        && arg
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
                    {
                        arg.clone()
                    } else {
                        serde_json::to_string(arg).unwrap_or_default()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            let mut text = format!("$ {args}\nDirectory  {}\n{}", item.directory, item.policy);
            if let Some(edit) = item.edit_id {
                let _ = write!(text, "\nStaged edit #{edit}");
            }
            if let Some(permission) = &item.permission {
                let _ = write!(text, "\n{}", permission.reason);
            }
            Some((format!("Run command #{id}?"), clean(&text)))
        }
        Target::Edit(id, digest) => {
            let edit = app
                .edits
                .items()
                .iter()
                .find(|row| row.id == *id && row.digest == *digest)?;
            Some((format!("Review edit #{id}"), clean(&edit.path)))
        }
        Target::Patch(_, _, id, _) => {
            let child = app
                .child_reviews
                .iter()
                .find(|child| child.child_goal == *id)?;
            Some((
                format!("Sub-agent #{id} · Patch ready"),
                clean(child.assignment.as_deref().unwrap_or("Private changes")),
            ))
        }
    }
}

fn action_rows(app: &App, review: &Review, width: u16) -> Vec<Line<'static>> {
    let surface = &app.ui.theme.surface;
    let mut rows = Vec::new();
    let mut row = Line::default();
    for (i, label) in review
        .target
        .actions(app.delegated_access())
        .iter()
        .enumerate()
    {
        let active = review.selected == Some(i);
        let style = if active {
            accent(surface).add_modifier(Modifier::REVERSED)
        } else {
            accent(surface)
        };
        let text = if active {
            format!("› {label} ")
        } else {
            format!("  {label} ")
        };
        if row.width() > 0 && row.width() + label.len() + 3 > usize::from(width) {
            rows.push(row);
            row = Line::default();
        }
        row.push_span(Span::styled(text, style));
    }
    rows.push(row);
    rows
}

pub(super) fn draw(frame: &mut Frame, app: &App, review: &Review, area: Rect) -> Viewport {
    let Some((title, text)) = description(app, &review.target) else {
        return Viewport::default();
    };
    let surface = &app.ui.theme.surface;
    let width = inset_row(area).width;
    let actions = action_rows(app, review, width);
    let action_height = u16::try_from(actions.len()).unwrap_or_default();
    let chrome = action_height + 3;
    if width < 18 || area.height <= chrome {
        frame.render_widget(Paragraph::new("Enlarge terminal"), area);
        return Viewport::default();
    }
    let body = Paragraph::new(text).wrap(Wrap { trim: false });
    let lines = u16::try_from(body.line_count(width)).unwrap_or(u16::MAX);
    let height = if review.expanded {
        area.height
    } else {
        lines
            .saturating_add(chrome + 1)
            .min(area.height.saturating_sub(3).max(chrome + 1))
    };
    let history = Rect {
        height: area.height - height,
        ..area
    };
    let mut viewport = if history.is_empty() {
        Viewport::default()
    } else {
        panels_view(frame, app, history)
    };
    let box_area = Rect::new(area.x, history.bottom(), area.width, height);
    let count = app.review_count();
    let title = if count > 1 {
        format!("{title} · {count} pending")
    } else {
        title
    };
    let inner = section(frame, box_area, &title, surface);
    let content = Rect {
        height: height - chrome,
        ..inner
    };
    let scroll = review.scroll.min(lines.saturating_sub(content.height));
    frame.render_widget(body.scroll((scroll, 0)), content);
    if scroll.saturating_add(content.height) < lines {
        viewport.review_next_page = Some(scroll.saturating_add(content.height));
    }
    let buttons = Rect::new(
        inner.x,
        inner.bottom() - action_height - 1,
        width,
        action_height,
    );
    for (offset, line) in actions.iter().enumerate() {
        let y = buttons.y + u16::try_from(offset).unwrap_or_default();
        let mut x = buttons.x;
        for span in &line.spans {
            let extent = u16::try_from(span.width()).unwrap_or_default();
            viewport.review_buttons.push(Rect::new(x, y, extent, 1));
            x += extent;
        }
    }
    frame.render_widget(Paragraph::new(actions), buttons);
    let hint = if viewport.review_next_page.is_some()
        && review.selected == Some(0)
        && matches!(review.target, Target::Access(_) | Target::Command(..))
    {
        "Enter More  ↑↓ Scroll  Esc"
    } else if width < 38 {
        if lines > content.height {
            "↑↓ Scroll  ←→ Pick  Esc"
        } else {
            "←→ Pick  Enter  Esc"
        }
    } else if lines > content.height {
        if width >= 52 {
            "↑↓ Scroll  ←→ Pick  Enter  Esc  Ctrl+F Expand"
        } else {
            "↑↓ Scroll  ←→ Pick  Enter  Esc Later"
        }
    } else if matches!(review.target, Target::Edit(..) | Target::Patch(..)) {
        "Enter Open  Esc Later"
    } else if width < 50 {
        "←→ Select  Enter Confirm  Esc Later"
    } else if count > 1 {
        "←→ Select  Enter Confirm  Esc Later  Ctrl+P All"
    } else if review.expanded {
        "←→ Select  Enter Confirm  Esc Back"
    } else {
        "←→ Select  Enter Confirm  Esc Later  Ctrl+F Expand"
    };
    frame.render_widget(
        Paragraph::new(hint).style(muted(surface)),
        Rect::new(inner.x, buttons.bottom(), width, 1),
    );
    viewport.review_target = Some(review.target.clone());
    viewport.review_scroll = scroll;
    viewport
}
