//! Session facts for display: provider label, command approvals, and the info text.

use super::{clean, App, Phase};
use std::path::PathBuf;

impl App {
    pub(super) fn copy_session_info(&mut self) -> bool {
        let Some(summary) = self.session_info() else {
            self.error = Some("Open a session before copying its information.".into());
            return false;
        };
        match crate::selection::copy(&summary) {
            Ok(()) => self.status = Some("Sent session info to the terminal clipboard.".into()),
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
            Phase::Stopped(reason) => format!("Stopped ({})", one_line(reason)),
            _ => self
                .command_approval_status()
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
