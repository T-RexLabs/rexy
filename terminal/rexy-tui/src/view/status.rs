//! The work status row: phase label, elapsed time, and the current work description.

use super::layout::single_line;
use crate::{
    app::{App, Phase},
    theme::{ActivityStyle, PanelStyle, SpinnerStyle},
};
use rexy_protocol::CommandState;
use std::{borrow::Cow, fmt::Write as _, time::Duration};

pub(super) struct Spinner {
    pub(super) frame: &'static str,
    pub(super) redraw_after: Duration,
}

impl Spinner {
    fn at(now_ms: i64, style: ActivityStyle) -> Option<Self> {
        let frames: &[&str] = match style.spinner {
            SpinnerStyle::Braille => &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"],
            SpinnerStyle::Line => &["|", "/", "-", "\\"],
            SpinnerStyle::Segments => &["█··", "·█·", "··█", "·█·"],
            SpinnerStyle::None => return None,
        };

        // A redraw for input or streamed text must not restart the current step.
        let ms = now_ms.unsigned_abs();
        let step = (ms / style.interval_ms) % frames.len() as u64;
        Some(Self {
            frame: frames[usize::try_from(step).unwrap_or_default()],
            redraw_after: Duration::from_millis(style.interval_ms - ms % style.interval_ms),
        })
    }
}

#[derive(Default)]
pub(super) struct WorkStatus<'a> {
    pub(super) label: Cow<'a, str>,
    pub(super) spinner: Option<Spinner>,
    pub(super) elapsed_ms: Option<u64>,
    pub(super) timer: PanelStyle,
    pub(super) paused: bool,
    pub(super) queued: usize,
    pub(super) shortcut: &'static str,
    pub(super) action: &'static str,
}

impl WorkStatus<'_> {
    pub(super) fn details(&self) -> String {
        let mut details = String::new();
        if let Some(elapsed) = self.elapsed_ms.filter(|_| self.timer == PanelStyle::Plain) {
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

pub(super) fn elapsed_label(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 => "<1s".into(),
        1..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
    }
}

pub(super) fn activity_status(app: &App, now_ms: i64) -> WorkStatus<'_> {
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
    let style = app.ui.theme.components.activity;
    WorkStatus {
        label,
        spinner: if running {
            Spinner::at(now_ms, style)
        } else {
            None
        },
        timer: style.timer,
        elapsed_ms,
        paused,
        queued,
        shortcut,
        action,
    }
}

pub(super) fn current_work(app: &App) -> (Cow<'_, str>, &'static str, &'static str) {
    if let Some(request) = &app.access {
        let label = if request.assignments.is_empty() {
            "Outside access requested"
        } else {
            "Use sub-agents?"
        };
        return (label.into(), "F7", "F7 Review");
    }
    if app.sending_prompt() {
        return ("Sending prompt…".into(), "", "");
    }
    if app.phase != Phase::Starting && app.submission == crate::app::Submission::Acknowledged {
        return ("Prompt queued".into(), "", "");
    }
    if app.replaying {
        return ("Restoring history…".into(), "", "");
    }
    if let Some(mut label) = app.command_approval_status() {
        let mut pending = app
            .commands
            .items
            .iter()
            .filter(|command| command.state == CommandState::Pending);
        if let (Some(command), None) = (pending.next(), pending.next()) {
            if let Some(name) = command.argv.first() {
                let _ = write!(label, " · #{} {}", command.id, single_line(name));
            }
        }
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
        Phase::Starting | Phase::Queued => (app.phase.label().into(), "Ctrl+C", "Ctrl+C Pause"),
        Phase::Paused => ("Paused".into(), "Ctrl+R", "Ctrl+R Resume"),
        _ => (app.phase.label().into(), "", ""),
    }
}
