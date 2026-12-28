//! Slash commands and the command palette: completion, activation, and built-in commands.

use super::{App, ConnectionMode, Phase, Unanswered};
use crate::{
    actions,
    actions::Action,
    actions::Priority,
    commands::Action as CommandAction,
    composer::Composer,
    connection::Connection,
    references,
    references::Suggestion,
    references::Target,
    ui::{Choice, CommandResult},
};
use crossterm::event::KeyCode;
use rexy_protocol::Call;
use std::io;

const VERIFICATION_CHOICES: [(&str, &str, bool); 2] = [
    ("on", "Enable task verification from the next run", true),
    ("off", "Disable task verification from the next run", false),
];
use rexy_protocol::DelegationMode;

const DELEGATION_CHOICES: [(DelegationMode, &str); 3] = [
    (
        DelegationMode::Ask,
        "Review sub-agents once per request (default)",
    ),
    (
        DelegationMode::Manual,
        "Require a direct instruction to delegate",
    ),
    (
        DelegationMode::Auto,
        "Allow independent work without asking",
    ),
];

const KNOWLEDGE_INIT: &str = "init";

fn builtin_choices(name: &str, arguments: &str) -> Option<Vec<Choice>> {
    let prefix = arguments.trim_start();
    match name {
        "delegation" => Some(
            DELEGATION_CHOICES
                .iter()
                .filter(|(mode, _)| mode.name().starts_with(prefix))
                .map(|(mode, description)| Choice {
                    value: mode.name().into(),
                    description: (*description).into(),
                })
                .collect(),
        ),
        "verify-task" => Some(
            VERIFICATION_CHOICES
                .iter()
                .filter(|(value, _, _)| value.starts_with(prefix))
                .map(|&(value, description, _)| Choice {
                    value: value.into(),
                    description: description.into(),
                })
                .collect(),
        ),
        "knowledge" => Some(if KNOWLEDGE_INIT.starts_with(prefix) {
            vec![Choice {
                value: KNOWLEDGE_INIT.into(),
                description: "Initialize the workspace knowledge directory".into(),
            }]
        } else {
            Vec::new()
        }),
        _ => None,
    }
}

impl App {
    pub(super) fn command_action(
        &self,
        action: CommandAction,
        connection: &Connection,
    ) -> io::Result<()> {
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        let call = match action {
            CommandAction::None => return Ok(()),
            CommandAction::Fetch(id) => Call::CommandOutput {
                session: session.clone(),
                id,
            },
            CommandAction::Decide {
                id,
                snapshot,
                decision,
            } => Call::CommandDecide {
                session: session.clone(),
                id,
                snapshot,
                decision,
            },
        };
        connection.send(call)
    }

    pub(super) fn complete(&mut self, connection: &Connection) -> io::Result<()> {
        // A switch argument is a literal path, including any `@` characters.
        let switch = self
            .composer
            .text
            .strip_prefix("/switch")
            .is_some_and(|suffix| suffix.starts_with(char::is_whitespace));
        if switch {
            self.complete_arguments();
        } else if let Some(target) = Target::at(&self.composer.text, self.composer.cursor) {
            if self.reference_target.is_none() {
                connection.send(Call::References {
                    prefix: target.prefix.clone(),
                })?;
                self.reference_target = Some(target);
            }
        } else if actions::slash_prefix(&self.composer.text).is_some() {
            self.slash = Some(0);
        } else {
            self.complete_arguments();
        }
        Ok(())
    }

    /// Offers built-in or `ui.lua` choices for arguments without running the command.
    pub(super) fn complete_arguments(&mut self) {
        let text = &self.composer.text;
        let Some((name, start)) = text.strip_prefix('/').and_then(|rest| {
            let end = rest.find(char::is_whitespace)?;
            let start = 1 + end + rest[end..].chars().next()?.len_utf8();
            Some((rest[..end].to_owned(), start))
        }) else {
            return;
        };
        let Some(arguments) = text.get(start..self.composer.cursor) else {
            return;
        };
        if name == "switch" && self.composer.cursor != text.len() {
            return;
        }
        let target = Target {
            start,
            end: self.composer.cursor,
            prefix: arguments.to_owned(),
        };
        let mut choices = if name == "switch" && self.mode == ConnectionMode::Attached {
            self.status = Some("Use /attach ENDPOINT to switch from an attached server.".into());
            return;
        } else if name == "permissions" {
            crate::permissions::choices(arguments)
        } else if let Some(choices) = self
            .ui
            .complete(&name, arguments)
            .or_else(|| builtin_choices(&name, arguments))
            .or_else(|| (name == "switch").then(|| self.recent_workspace_choices(arguments)))
        {
            choices
        } else {
            return;
        };
        match choices.len() {
            0 if name == "switch" => {
                self.status = Some("No matching recent workspaces. Enter an absolute path.".into());
            }
            0 => self.status = Some(format!("/{name} has no matching choices.")),
            1 => self.insert_suggestion(&target, &choices.remove(0).value),
            _ => {
                self.references = Some(references::Picker {
                    title: if name == "switch" {
                        "Workspace paths"
                    } else {
                        "Choices"
                    },
                    target,
                    entries: choices
                        .into_iter()
                        .map(|choice| Suggestion {
                            label: choice.value.clone(),
                            detail: choice.description,
                            insertion: choice.value,
                        })
                        .collect(),
                    position: 0,
                });
            }
        }
    }

    fn recent_workspace_choices(&self, arguments: &str) -> Vec<Choice> {
        let Some(store) = &self.recent_workspaces else {
            return Vec::new();
        };
        let current = self
            .info
            .as_ref()
            .map_or("", |info| info.workspace.as_str());
        store
            .matching(current, arguments.trim_start())
            .into_iter()
            .map(|value| Choice {
                value,
                description: String::new(),
            })
            .collect()
    }

    pub(super) fn open_command_palette(&mut self) {
        self.slash = None;
        self.palette = Some(actions::Palette {
            priority: self.palette_priority(),
            ..actions::Palette::default()
        });
    }

    fn palette_priority(&self) -> Priority {
        if self.commands.pending() != 0 {
            Priority::Commands
        } else if self.edits.pending() {
            Priority::Edits
        } else if matches!(self.phase, Phase::Paused | Phase::Stopped(_)) {
            Priority::Resume
        } else if self.phase.can_pause() {
            Priority::Pause
        } else {
            Priority::Regular
        }
    }

    pub(crate) fn command_entries(&self, priority: Priority) -> Vec<actions::Entry> {
        let mut entries = self.ui.entries();
        priority.order(&mut entries);
        entries
    }

    pub(super) fn palette_key(&mut self, key: KeyCode, connection: &Connection) -> io::Result<()> {
        let Some(priority) = self.palette.as_ref().map(|palette| palette.priority) else {
            return Ok(());
        };
        let entries = self.command_entries(priority);
        let Some(palette) = &mut self.palette else {
            return Ok(());
        };
        match key {
            KeyCode::Esc => {
                self.palette = None;
                self.refresh_slash();
            }
            KeyCode::Enter => {
                let choices = palette.matches(&entries);
                let Some(entry) = choices.get(palette.position).copied() else {
                    return Ok(());
                };
                let palette = self.palette.take();
                if entry.takes_arguments
                    && self.command_draft.is_none()
                    && !self.composer.text.is_empty()
                {
                    self.command_draft = Some(std::mem::take(&mut self.composer));
                }
                self.activate_entry(entry, connection)?;
                if self.has_surface()
                    || self.unanswered.contains(&Unanswered::List)
                    || matches!(
                        entry.name.as_str(),
                        "extensions" | "memory" | "shared" | "read-shared" | "context"
                    )
                {
                    self.return_palette = palette;
                }
            }
            _ => palette.key(key, &entries),
        }
        Ok(())
    }

    pub(super) fn complete_command(&mut self, name: &str) {
        self.composer = Composer::default();
        if name == "knowledge" {
            self.insert("/knowledge init");
        } else {
            self.insert(&format!("/{name} "));
        }
    }

    pub(super) fn activate_entry(
        &mut self,
        entry: &actions::Entry,
        connection: &Connection,
    ) -> io::Result<bool> {
        if entry.takes_arguments {
            self.complete_command(&entry.name);
            Ok(false)
        } else {
            self.run_local(&entry.name, "", connection)
        }
    }

    pub(super) fn slash_key(&mut self, key: KeyCode, connection: &Connection) -> io::Result<bool> {
        let (Some(position), Some(prefix)) =
            (self.slash, actions::slash_prefix(&self.composer.text))
        else {
            return Ok(false);
        };
        let entries = self.command_entries(Priority::Regular);
        let matches = actions::slash_matches(prefix, &entries);
        let handled = match key {
            KeyCode::Esc => {
                self.slash = None;
                true
            }
            KeyCode::Up => {
                self.slash = Some(position.saturating_sub(1));
                true
            }
            KeyCode::Down => {
                self.slash = Some((position + 1).min(matches.len().saturating_sub(1)));
                true
            }
            KeyCode::Tab | KeyCode::Enter if !matches.is_empty() => {
                let entry = matches[position.min(matches.len() - 1)];
                self.slash = None;
                if key == KeyCode::Tab {
                    self.complete_command(&entry.name);
                } else if self.activate_entry(entry, connection)? {
                    self.composer = Composer::default();
                }
                true
            }
            KeyCode::Enter if prefix.is_empty() => true,
            _ => false,
        };
        Ok(handled)
    }

    pub(super) fn run_local(
        &mut self,
        name: &str,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        self.share_with_ui();
        match self.ui.run(name, arguments) {
            Some(CommandResult::Completed(Some(request))) => {
                self.run_builtin(&request.action, request.arguments.trim(), connection)
            }
            Some(CommandResult::Completed(None)) => {
                self.error = None;
                self.status = None;
                Ok(true)
            }
            Some(CommandResult::Failed) => {
                self.error = self.ui.error.take();
                Ok(false)
            }
            None => self.run_builtin(name, arguments, connection),
        }
    }

    pub(super) fn switch_mode(&self, connection: &Connection) -> io::Result<()> {
        if let Some((session, mode)) = self.session.clone().zip(self.workspace_mode) {
            let mode = mode.next();
            connection.send(Call::SessionMode { session, mode })?;
        }
        Ok(())
    }

    fn delegation_mode(&mut self, arguments: &str, connection: &Connection) -> io::Result<bool> {
        let mode = DELEGATION_CHOICES
            .iter()
            .find(|(mode, _)| mode.name() == arguments)
            .map(|(mode, _)| *mode);
        if mode.is_none() && !arguments.is_empty() {
            self.error = Some("Use /delegation manual, ask or auto.".into());
            return Ok(false);
        }
        self.session_call(
            |session| Call::SessionDelegation { session, mode },
            connection,
        )?;
        Ok(true)
    }

    pub(super) fn set_verification(
        &mut self,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(&(_, _, enabled)) = VERIFICATION_CHOICES
            .iter()
            .find(|&&(value, _, _)| value == arguments)
        else {
            self.error = Some("Use /verify-task on or /verify-task off.".into());
            return Ok(false);
        };
        self.session_call(
            |session| Call::SessionVerification { session, enabled },
            connection,
        )?;
        Ok(true)
    }

    pub(super) fn session_call(
        &self,
        call: impl FnOnce(String) -> Call,
        connection: &Connection,
    ) -> io::Result<()> {
        if let Some(session) = self.session.clone() {
            connection.send(call(session))?;
        }
        Ok(())
    }

    fn knowledge_command(&mut self, arguments: &str, connection: &Connection) -> io::Result<bool> {
        if arguments != KNOWLEDGE_INIT {
            self.error = Some("Usage: /knowledge init".into());
            return Ok(false);
        }
        if let Some(session) = self.session.clone() {
            connection.send(Call::KnowledgeInit { session })?;
            Ok(true)
        } else {
            self.error = Some("Open a session before initializing workspace knowledge.".into());
            Ok(false)
        }
    }

    fn run_memory_command(
        &mut self,
        command: &actions::Builtin,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let call = match command.memory_call(arguments) {
            Ok(call) => call,
            Err(usage) => {
                self.error = Some(usage);
                return Ok(false);
            }
        };
        connection.send(call)?;
        Ok(true)
    }

    pub(super) fn run_builtin(
        &mut self,
        name: &str,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(command) = actions::find(name) else {
            self.error = Some(format!(
                "Unknown command /{name}. Press Ctrl+P for commands."
            ));
            return Ok(false);
        };
        self.error = None;
        self.status = None;
        match command.action {
            Action::Help => self.open_command_palette(),
            Action::Models => self.show_models(connection)?,
            Action::Theme => self.show_themes(),
            Action::Mode => self.switch_mode(connection)?,
            Action::Knowledge => return self.knowledge_command(arguments, connection),
            Action::History => self.show_search(),
            Action::WorkspaceHistory | Action::OpenFinding | Action::SendFinding => {
                return self.workspace_history_call(command.action, arguments, connection);
            }
            Action::Children
            | Action::InspectSubAgent
            | Action::InspectSubAgentProposal
            | Action::CancelChild => {
                return self.delegation_command(command.action, arguments, connection);
            }
            Action::Queue => self.show_queue(connection)?,
            Action::Steer | Action::QueueNext => {
                return self.send_action(
                    arguments,
                    matches!(command.action, Action::QueueNext),
                    connection,
                )
            }
            Action::Roadmap => return self.roadmap_command(arguments, connection),
            Action::Usage => {
                self.session_call(|session| Call::SessionUsage { session }, connection)?;
            }
            Action::Context | Action::Activity | Action::TaskResult => {
                self.history_action(command.action, arguments, connection)?;
            }
            Action::Sessions => self.request_session_catalog(connection)?,
            Action::NewSession => self.new_session(connection)?,
            Action::RenameSession => return self.rename_active(arguments, connection),
            Action::CopySessionInfo => return Ok(self.copy_session_info()),
            Action::CopyReply => return Ok(self.copy_reply()),
            Action::RecallPrompt => return Ok(self.recall_prompt()),
            Action::RevertEdit => return self.revert_edit(arguments, connection),
            Action::Improvements | Action::DraftImprovement => {
                return self.improvements("", connection)
            }
            Action::Train => return self.training(arguments, connection),
            Action::VerifyFile | Action::FileChecks => {
                return self.file_goal(command.action, arguments, connection)
            }
            Action::Delegation => return self.delegation_mode(arguments, connection),
            Action::VerifyTask => return self.set_verification(arguments, connection),
            Action::Extensions => connection.send(Call::ExtensionCatalog)?,
            Action::Permissions => return self.permissions(arguments, connection),
            Action::Workspace => self.show_workspace = self.info.is_some(),
            Action::SwitchWorkspace | Action::Attach => {
                return Ok(self.request_switch(command.action, arguments))
            }
            Action::ShareSession
            | Action::UnshareSession
            | Action::SharedCatalog
            | Action::SharedRead => {
                return self.run_share(command.action, arguments, connection);
            }
            Action::Tag | Action::Untag => {
                return self.tag_active(
                    arguments,
                    matches!(command.action, Action::Tag),
                    connection,
                )
            }

            Action::ToolActivity => self.cycle_tool_activity(),
            Action::ExtraActivity => {
                self.activity.notices = !self.activity.notices;
                let setting = if self.activity.notices { "on" } else { "off" };
                self.local_notice(format!("Activity notices {setting}."));
            }
            Action::LuaMessages | Action::ReloadUi => return Ok(self.script_action(command.action)),
            Action::Commands => self.commands.open(),
            Action::Edits => self.edits.open(),
            Action::Pause => {
                self.session_call(|session| Call::Interrupt { session }, connection)?;
            }
            Action::Resume => self.session_call(|session| Call::Resume { session }, connection)?,
            Action::Memory
            | Action::Remember
            | Action::Forget
            | Action::ShareMemory
            | Action::UnshareMemory => {
                return self.run_memory_command(command, arguments, connection);
            }
        }
        Ok(true)
    }

    fn cycle_tool_activity(&mut self) {
        self.activity.tools = self.activity.tools.cycle();
        self.local_notice(format!(
            "Tool activity set to {}.",
            self.activity.tools.label()
        ));
    }
}
