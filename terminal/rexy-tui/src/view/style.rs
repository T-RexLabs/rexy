//! Style helpers derived from the theme.

use crate::{
    activity::Tone,
    app::Phase,
    theme::{ActivityColors, SurfaceColors},
};
use ratatui_core::style::{Modifier, Style};

pub(super) fn accent(surface: &SurfaceColors) -> Style {
    Style::new().fg(surface.accent).add_modifier(Modifier::BOLD)
}

pub(super) fn muted(surface: &SurfaceColors) -> Style {
    Style::new().fg(surface.muted)
}

pub(super) fn phase_style(phase: &Phase, colors: &ActivityColors) -> Style {
    let tone = match phase {
        Phase::Disconnected | Phase::Stopped(_) => Tone::Error,
        Phase::Paused | Phase::Pausing => Tone::Warning,
        Phase::Starting | Phase::Running | Phase::Queued => Tone::Working,
        _ => Tone::Notice,
    };
    activity_style(tone, colors)
}

pub(super) fn activity_style(tone: Tone, colors: &ActivityColors) -> Style {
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
