//! The inline model picker menu.

use super::dialog;
use super::menu::{list_hint, menu_entries, search_menu, Menu};
use super::style::muted;
use crate::{
    app::{clean, App, Phase},
    models::{EffortStep, Picker as ModelPicker},
};
use ratatui_core::{style::Style, terminal::Frame, text::Line};

pub(super) fn model_view(frame: &mut Frame, app: &App, picker: &ModelPicker, menu: Menu) {
    if let Some(step) = &picker.effort {
        effort_view(frame, app, picker, step, menu);
        return;
    }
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
    if picker.choices.is_some() && (picker.pending || picker.polling) && !picker.saving {
        detail.push(Line::styled("Refreshing provider models…", muted(surface)));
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

fn effort_view(frame: &mut Frame, app: &App, picker: &ModelPicker, step: &EffortStep, menu: Menu) {
    let surface = &app.ui.theme.surface;
    let target = format!("{} · {}", clean(&step.model), clean(&step.provider));
    let mut lines = vec![
        Line::raw("Step 2 of 2 · Reasoning effort"),
        Line::styled(target, muted(surface)),
    ];
    if picker.saving {
        lines.push(Line::styled("Saving selection…", muted(surface)));
    } else if let Some(error) = &picker.failure {
        lines.push(Line::styled(
            clean(error),
            Style::new().fg(app.ui.theme.activity.error),
        ));
    }
    let entries = std::iter::once("Use connection default")
        .chain(step.levels.iter().map(String::as_str))
        .map(|label| (clean(label), String::new()));
    let rows = menu.rows().saturating_sub(lines.len());
    lines.extend(menu_entries(
        entries,
        step.position,
        rows,
        menu.width(),
        surface,
    ));
    let hint = list_hint(
        step.levels.len() + 1,
        step.position,
        rows,
        "Enter Save  Esc Back",
    );
    menu.paint(frame, lines, &hint, surface);
}

pub(super) fn model_hint(app: &App, picker: &ModelPicker, total: usize, rows: usize) -> String {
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
            "F4 Enter ID  Ctrl+R Refresh"
        } else if picker
            .matches()
            .get(picker.position)
            .is_some_and(|entry| !entry.reasoning_efforts.is_empty())
        {
            "Enter Next  F4 Enter ID  Ctrl+R Refresh"
        } else {
            "Enter Switch  F4 Enter ID  Ctrl+R Refresh"
        },
    )
}
