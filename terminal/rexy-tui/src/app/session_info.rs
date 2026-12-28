//! Session facts for display: provider label, command approvals, and the info text.

use super::{clean, App, Phase};
use std::path::PathBuf;

impl App {
    pub(crate) fn empty_composer(&self) -> bool {
        self.composer.text.is_empty() && self.composer.images.is_empty()
    }

    pub(crate) fn access_label(&self) -> Option<&'static str> {
        self.access
            .as_ref()
            .filter(|_| self.access_sending.is_none())
            .map(|request| {
                if request.assignments.is_empty() {
                    "Outside access requested"
                } else {
                    "Use sub-agents?"
                }
            })
    }

    pub(crate) fn pending_label(&self) -> Option<String> {
        let label = self.decision_label().or_else(|| {
            self.pending_patch()
                .map(|_| "Sub-agent patch ready".to_string())
        });
        if self.suspended_children == 0 || self.child_stop_in_history() {
            return label;
        }
        let stopped = match self.suspended_children {
            1 => self
                .child_reviews
                .iter()
                .find_map(|child| {
                    let reason = child.suspension.as_deref()?;
                    Some(format!(
                        "Sub-agent #{} stopped · {}",
                        child.child_goal,
                        clean(reason).replace('_', " ")
                    ))
                })
                .unwrap_or_else(|| "1 sub-agent suspended".into()),
            count => format!("{count} sub-agents suspended"),
        };
        Some(match label {
            Some(label) => format!("{label} · {stopped}"),
            None if self.phase != Phase::Ready => format!("{} · {stopped}", self.phase.label()),
            None => stopped,
        })
    }

    pub(crate) fn child_stop_in_history(&self) -> bool {
        self.phase == Phase::Ready
            && self
                .child_reviews
                .iter()
                .any(|child| child.suspension.is_some())
            && self
                .transcript
                .last()
                .is_some_and(|entry| entry.kind == super::LineKind::Assistant)
    }

    fn decision_label(&self) -> Option<String> {
        if let Some(label) = self.access_label() {
            return Some(if self.question.is_some() {
                format!("{label} · 1 question")
            } else {
                label.into()
            });
        }
        if let Some(question) = &self.question {
            return Some(if question.blocking {
                "Waiting for your answer".into()
            } else {
                format!("{} · 1 question", self.phase.label())
            });
        }
        if let Some(label) = self.command_approval_status() {
            return Some(label);
        }
        if self.commands.pending() > 0 || self.edits.pending() {
            let action = if self.commands.pending() > 0 {
                "Command review pending"
            } else {
                "Edit staged"
            };
            return Some(if self.phase == Phase::Ready {
                action.into()
            } else {
                format!("{} · {action}", self.phase.label())
            });
        }
        None
    }

    pub(super) fn copy_session_info(&mut self) -> bool {
        let Some(summary) = self.session_info() else {
            self.error = Some("Open a session before copying its information.".into());
            return false;
        };
        match crate::clipboard::copy(&summary) {
            Ok(message) => self.status = Some(message.into()),
            Err(error) => {
                self.error = Some(format!("Could not copy session info: {error}"));
                return false;
            }
        }
        true
    }

    pub(crate) fn provider_label(&self) -> Option<&str> {
        self.current_provider
            .as_deref()
            .or_else(|| self.info.as_ref()?.provider.as_deref())
    }

    /// Describes outstanding command reviews while the worker is idle.
    pub(crate) fn command_approval_status(&self) -> Option<String> {
        if self.phase != Phase::Ready {
            return None;
        }
        let pending = self.commands.pending();
        if pending != 0
            && self
                .workspace_mode
                .is_some_and(|mode| mode != rexy_protocol::WorkspaceMode::Work)
        {
            return Some("Command reviews pending in Work mode".into());
        }
        let required = self
            .commands
            .items
            .iter()
            .filter(|command| {
                command.state == rexy_protocol::CommandState::Pending
                    && !command
                        .permission
                        .as_ref()
                        .is_some_and(|permission| permission.optional)
            })
            .count();
        if pending > 0 && required == 0 {
            return Some(format!(
                "Ready · {pending} optional command review{}",
                if pending == 1 { "" } else { "s" }
            ));
        }
        match required {
            0 => None,
            1 => Some("Waiting for command approval".into()),
            count => Some(format!("Waiting for {count} command approvals")),
        }
    }

    pub(super) fn session_info(&self) -> Option<String> {
        let session = self.session.as_deref()?;
        let info = self.info.as_ref()?;
        let one_line = |text: &str| clean(text).split_whitespace().collect::<Vec<_>>().join(" ");
        let workspace = PathBuf::from(&info.workspace);
        let workspace = workspace
            .file_name()
            .and_then(|part| part.to_str())
            .unwrap_or("Unknown");
        let model = self.current_model.as_deref().unwrap_or(&info.model);
        let model = model
            .split_once(" (ChatGPT: ")
            .map_or(model, |(model, _)| model);
        let mode = self
            .workspace_mode
            .map_or("Unknown", rexy_protocol::WorkspaceMode::label);
        let profile = self.permission_profile.map_or_else(String::new, |value| {
            format!("\nPermissions: {}", value.label())
        });
        let status = match &self.phase {
            Phase::Paused | Phase::Disconnected | Phase::Connecting => self.phase.label().into(),
            Phase::Stopped(reason) => format!("Stopped ({})", one_line(reason)),
            _ => self
                .pending_label()
                .unwrap_or_else(|| self.phase.label().into()),
        };
        let context = self
            .context_window_tokens
            .map_or_else(String::new, |tokens| {
                format!("\nContext window: {tokens} tokens")
            });
        Some(format!(
            "Rexy {} ({} {})\nProtocol: {}\nWorkspace: {}\nSession: {}\nProvider: {}\nModel: {}{}\nMode: {}{profile}\nStatus: {}\nLast event: {}",
            env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH,
            info.version, one_line(workspace), one_line(session),
            one_line(self.provider_label().unwrap_or("Unknown")), one_line(model), context, mode,
            status, self.cursor,
        ))
    }
}
