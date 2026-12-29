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
    pub(super) agents: Option<String>,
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
    pub(super) fn visible(&self) -> bool {
        !self.label.is_empty() || self.agents.is_some()
    }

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
    let agents = if app.replaying || app.pending_label().is_some() || app.sending_prompt() {
        None
    } else {
        running_agents(app)
    };
    let queued = app.conversation.as_ref().map_or(0, |view| view.waiting);
    if label.is_empty() && queued != 0 {
        return WorkStatus {
            agents,
            label: format!("{queued} queued").into(),
            ..WorkStatus::default()
        };
    }
    let running = matches!(app.phase, Phase::Running)
        && app.access.is_none()
        && !app.question.as_ref().is_some_and(|q| q.blocking)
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
        agents,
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

fn running_agents(app: &App) -> Option<String> {
    let mut running = app.child_reviews.iter().filter(|child| child.running);
    let first = running.next()?;
    let count = 1 + running.count();
    Some(if count == 1 {
        let task = first
            .assignment
            .as_deref()
            .map_or_else(String::new, |text| format!(" · {}", single_line(text)));
        format!("Sub-agent #{} working{task}", first.child_goal)
    } else {
        format!("{count} sub-agents working · /sub-agents")
    })
}

pub(super) fn current_work(app: &App) -> (Cow<'_, str>, &'static str, &'static str) {
    if let Some(decision) = pending_action(app) {
        return decision;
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

fn pending_action(app: &App) -> Option<(Cow<'_, str>, &'static str, &'static str)> {
    if app.phase == Phase::Running
        && app.access.is_none()
        && app.question.is_none()
        && !app.replaying
        && !app.sending_prompt()
        && app.suspended_children == 0
        && (app.commands.pending() > 0 || app.edits.pending())
    {
        let work = app
            .activity
            .work_label(app.provider_label())
            .unwrap_or_else(|| "Working".into());
        let label = single_line(&work);
        return Some(if app.empty_composer() {
            (label.into(), "Enter", "Enter Review")
        } else {
            (label.into(), "Ctrl+P", "Ctrl+P Review")
        });
    }
    if let Some(mut label) = app.pending_label().filter(|_| {
        !app.replaying
            && !app.sending_prompt()
            && !matches!(
                app.phase,
                Phase::Disconnected | Phase::Connecting | Phase::Stopped(_) | Phase::Paused
            )
    }) {
        if let Some(question) = app
            .question
            .as_ref()
            .filter(|_| app.access.is_none() && !app.has_surface())
        {
            let text = single_line(&question.text);
            let _ = write!(label, " · {text}");
        }
        if app.question.is_some()
            && app.access.is_none()
            && (app.suspended_children == 0 || app.child_stop_in_history())
            && app.pending_patch().is_none()
            && app.commands.pending() == 0
            && !app.edits.pending()
        {
            return Some(if app.empty_composer() {
                (label.into(), "Enter", "Enter Answer")
            } else {
                (label.into(), "Ctrl+P", "Ctrl+P Answer")
            });
        }
        if app.access.is_none() && app.question.is_none() && app.commands.pending() == 1 {
            if let Some(command) = app
                .commands
                .items
                .iter()
                .find(|command| command.state == CommandState::Pending)
            {
                if let Some(name) = command.argv.first() {
                    let _ = write!(label, " · #{} {}", command.id, single_line(name));
                }
            }
        }
        if app.empty_composer() {
            return Some((label.into(), "Enter", "Enter Review"));
        }
        return Some((label.into(), "Ctrl+P", "Ctrl+P Review"));
    }
    None
}
