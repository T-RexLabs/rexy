use crossterm::event::KeyCode;
use rexy_protocol::Call;

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Help,
    Models,
    Theme,
    Mode,
    Knowledge,
    Sessions,
    NewSession,
    RenameSession,
    CopySessionInfo,
    CopyReply,
    RecallPrompt,
    RevertEdit,
    VerifyFile,
    Improvements,
    Train,
    DraftImprovement,
    FileChecks,
    TaskResult,
    VerifyTask,
    Delegation,
    History,
    WorkspaceHistory,
    Children,
    InspectSubAgent,
    InspectSubAgentProposal,
    CancelChild,
    OpenFinding,
    SendFinding,
    Context,
    Usage,
    Roadmap,
    Queue,
    Steer,
    QueueNext,
    Extensions,
    Permissions,
    Workspace,
    SwitchWorkspace,
    Attach,
    Tag,
    Untag,
    Commands,
    Edits,
    Activity,
    ToolActivity,
    ExtraActivity,
    Pause,
    Resume,
    Memory,
    Remember,
    Forget,
    ShareMemory,
    ShareSession,
    UnshareSession,
    SharedCatalog,
    SharedRead,
    UnshareMemory,
    LuaMessages,
    ReloadUi,
}

pub(crate) struct Builtin {
    pub(crate) action: Action,
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) arguments: Option<&'static str>,
}

use Action::{
    Attach, Commands, Edits, Forget, LuaMessages, Memory, Pause, ReloadUi, Remember, Resume,
    Sessions, ShareMemory, SwitchWorkspace, Tag, UnshareMemory, Untag, Workspace,
};

pub(crate) const BUILTINS: &[Builtin] = &[
    Builtin {
        action: Action::Help,
        name: "help",
        description: "Browse commands and their keyboard shortcuts",
        arguments: None,
    },
    Builtin {
        action: Action::Train,
        name: "train",
        description: "Test a task and train a portable profile",
        arguments: Some("TASK"),
    },
    Builtin {
        action: Action::Improvements,
        name: "improvements",
        description: "Review instruction and skill revisions",
        arguments: None,
    },
    Builtin {
        action: Action::DraftImprovement,
        name: "draft-improvement",
        description: "Draft a change to workspace instructions and skills",
        arguments: Some("DESCRIPTION"),
    },
    Builtin {
        action: Action::VerifyFile,
        name: "verify-file",
        description: "Check the contents of a workspace file",
        arguments: Some(r#"{"path":"FILE","expected":"TEXT"}"#),
    },
    Builtin {
        action: Action::FileChecks,
        name: "goals",
        description: "View saved workspace file checks",
        arguments: None,
    },
    Builtin {
        action: Action::VerifyTask,
        name: "verify-task",
        description: "Turn independent verification of Work requests on or off",
        arguments: Some("on|off"),
    },
    Builtin {
        action: Action::TaskResult,
        name: "task-result",
        description: "Review the latest task or open one by request number",
        arguments: None,
    },
    Builtin {
        action: Action::Mode,
        name: "mode",
        description: "Choose Work, Read-only or Plan",
        arguments: None,
    },
    Builtin {
        action: Action::Knowledge,
        name: "knowledge",
        description: "Set up notes with /knowledge init",
        arguments: Some("init"),
    },
    Builtin {
        action: Action::Models,
        name: "models",
        description: "Change the model for this session",
        arguments: None,
    },
    Builtin {
        action: Action::Extensions,
        name: "extensions",
        description: "List skills, plugins, and MCP servers",
        arguments: None,
    },
    Builtin {
        action: Action::Permissions,
        name: "permissions",
        description: "View permissions or set restricted, standard or trusted",
        arguments: None,
    },
    Builtin {
        action: Sessions,
        name: "sessions",
        description: "Open the session picker",
        arguments: None,
    },
    Builtin {
        action: Action::NewSession,
        name: "new-session",
        description: "Start a session in this workspace",
        arguments: None,
    },
    Builtin {
        action: Action::RenameSession,
        name: "rename",
        description: "Rename the current session",
        arguments: None,
    },
    Builtin {
        action: Action::CopySessionInfo,
        name: "copy-session-info",
        description: "Copy diagnostics for the current session",
        arguments: None,
    },
    Builtin {
        action: Action::CopyReply,
        name: "copy-reply",
        description: "Copy the latest saved assistant reply",
        arguments: None,
    },
    Builtin {
        action: Action::RecallPrompt,
        name: "recall-prompt",
        description: "Edit the latest sent prompt without sending it",
        arguments: None,
    },
    Builtin {
        action: Action::RevertEdit,
        name: "revert-edit",
        description: "Prepare a reverse edit for approval",
        arguments: Some("ID"),
    },
    Builtin {
        action: Action::History,
        name: "history",
        description: "Find a message or branch from a reply",
        arguments: None,
    },
    Builtin {
        action: Action::WorkspaceHistory,
        name: "search-history",
        description: "Search workspace history",
        arguments: Some("QUERY"),
    },
    Builtin {
        action: Action::Delegation,
        name: "delegation",
        description: "View or set sub-agent delegation to auto, ask, manual or off",
        arguments: None,
    },
    Builtin {
        action: Action::Children,
        name: "sub-agents",
        description: "List recent sub-agents and advice",
        arguments: None,
    },
    Builtin {
        action: Action::InspectSubAgent,
        name: "inspect-sub-agent",
        description: "Inspect a sub-agent's steering and result",
        arguments: Some("GOAL ATTEMPT SUB_AGENT"),
    },
    Builtin {
        action: Action::InspectSubAgentProposal,
        name: "inspect-sub-agent-proposal",
        description: "Read a sub-agent's settled patch without approving it",
        arguments: Some("GOAL ATTEMPT SUB_AGENT SUB_AGENT_ATTEMPT"),
    },
    Builtin {
        action: Action::CancelChild,
        name: "cancel-sub-agent",
        description: "Cancel a sub-agent",
        arguments: Some("GOAL ATTEMPT SUB_AGENT"),
    },
    Builtin {
        action: Action::OpenFinding,
        name: "open-finding",
        description: "Open a workspace history result",
        arguments: Some("NUMBER"),
    },
    Builtin {
        action: Action::SendFinding,
        name: "send-finding",
        description: "Send a history result to this session",
        arguments: Some("NUMBER"),
    },
    Builtin {
        action: Action::Roadmap,
        name: "roadmap",
        description: "View tasks for the current goal or /roadmap ID",
        arguments: None,
    },
    Builtin {
        action: Action::Usage,
        name: "usage",
        description: "Inspect measured conversation token usage",
        arguments: None,
    },
    Builtin {
        action: Action::Context,
        name: "context",
        description: "Inspect the latest saved model context",
        arguments: None,
    },
    Builtin {
        action: Action::Steer,
        name: "steer",
        description: "Send a correction at the next safe work boundary",
        arguments: Some("MESSAGE"),
    },
    Builtin {
        action: Action::QueueNext,
        name: "queue-next",
        description: "Send a follow-up after current work finishes",
        arguments: Some("MESSAGE"),
    },
    Builtin {
        action: Action::Queue,
        name: "queue",
        description: "Edit or withdraw a queued prompt",
        arguments: None,
    },
    Builtin {
        action: Workspace,
        name: "workspace",
        description: "Show workspace details",
        arguments: None,
    },
    Builtin {
        action: SwitchWorkspace,
        name: "switch",
        description: "Open another workspace",
        arguments: Some("ABSOLUTE_DIRECTORY"),
    },
    Builtin {
        action: Attach,
        name: "attach",
        description: "Switch to a running workspace server",
        arguments: Some("ENDPOINT"),
    },
    Builtin {
        action: Action::ShareSession,
        name: "share-session",
        description: "Share a read-only session snapshot",
        arguments: Some("ABSOLUTE_DIRECTORY"),
    },
    Builtin {
        action: Action::UnshareSession,
        name: "unshare-session",
        description: "Revoke a session snapshot",
        arguments: Some("ABSOLUTE_DIRECTORY"),
    },
    Builtin {
        action: Action::SharedCatalog,
        name: "shared",
        description: "List transcripts shared with this workspace",
        arguments: None,
    },
    Builtin {
        action: Action::SharedRead,
        name: "read-shared",
        description: "Read one shared transcript",
        arguments: Some("SNAPSHOT_ID"),
    },
    Builtin {
        action: Tag,
        name: "tag",
        description: "Tag the current session",
        arguments: Some("NAME"),
    },
    Builtin {
        action: Untag,
        name: "untag",
        description: "Remove a session tag",
        arguments: Some("NAME"),
    },
    Builtin {
        action: Commands,
        name: "commands",
        description: "Review commands",
        arguments: None,
    },
    Builtin {
        action: Edits,
        name: "edits",
        description: "Review edits",
        arguments: None,
    },
    Builtin {
        action: Action::Activity,
        name: "activity",
        description: "Inspect activity by turn",
        arguments: None,
    },
    Builtin {
        action: Action::ToolActivity,
        name: "tool-activity",
        description: "Cycle summary, expanded, and hidden",
        arguments: None,
    },
    Builtin {
        action: Action::ExtraActivity,
        name: "extra-activity",
        description: "Toggle memory and edit notices",
        arguments: None,
    },
    Builtin {
        action: Pause,
        name: "pause",
        description: "Pause the current run",
        arguments: None,
    },
    Builtin {
        action: Resume,
        name: "resume",
        description: "Resume the current run",
        arguments: None,
    },
    Builtin {
        action: Memory,
        name: "memory",
        description: "Search workspace memory",
        arguments: None,
    },
    Builtin {
        action: Remember,
        name: "remember",
        description: "Save workspace memory",
        arguments: Some("KEY TEXT"),
    },
    Builtin {
        action: Forget,
        name: "forget",
        description: "Remove workspace memory",
        arguments: Some("KEY"),
    },
    Builtin {
        action: ShareMemory,
        name: "share-memory",
        description: "Share a memory with a workspace",
        arguments: Some("KEY ABSOLUTE_DIRECTORY"),
    },
    Builtin {
        action: UnshareMemory,
        name: "unshare-memory",
        description: "Revoke a workspace memory grant",
        arguments: Some("KEY ABSOLUTE_DIRECTORY"),
    },
    Builtin {
        action: LuaMessages,
        name: "lua-messages",
        description: "Show messages and errors from ui.lua",
        arguments: None,
    },
    Builtin {
        action: Action::Theme,
        name: "theme",
        description: "Preview and save a terminal theme",
        arguments: None,
    },
    Builtin {
        action: ReloadUi,
        name: "reload-ui",
        description: "Load ui.lua again without restarting",
        arguments: None,
    },
];

pub(crate) fn find(name: &str) -> Option<&'static Builtin> {
    let name = match name {
        "children" => "sub-agents",
        "cancel-child" => "cancel-sub-agent",
        name => name,
    };
    BUILTINS.iter().find(|command| command.name == name)
}

pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) takes_arguments: bool,
    pub(crate) title: String,
    pub(crate) group: &'static str,
    pub(crate) shortcut: Option<String>,
    pub(crate) search_terms: &'static [&'static str],
}

impl From<&Builtin> for Entry {
    fn from(builtin: &Builtin) -> Self {
        let (title, group, shortcut) = match builtin.action {
            Action::Help => ("Command help", "Help", Some("Ctrl+P")),
            Action::Mode => ("Switch mode", "Session", Some("Shift+Tab")),
            Action::Theme => ("Change theme", "Appearance", None),
            Action::Models => ("Switch model", "Session", Some("Ctrl+L")),
            Sessions => ("Open session", "Session", Some("Ctrl+S")),
            Action::DraftImprovement => ("Draft improvement", "Review", None),
            Action::Improvements => ("Improvements", "Review", None),
            Action::Train => ("Train", "Review", None),
            Action::VerifyFile => ("Verify workspace file", "Review", None),
            Action::FileChecks => ("File checks", "Review", None),
            Action::TaskResult => ("Task details", "Review", None),
            Action::VerifyTask => ("Verify Work requests", "Review", None),
            Action::NewSession => ("New session", "Session", Some("Ctrl+N")),
            Action::RenameSession => ("Rename session", "Session", None),
            Action::CopySessionInfo => ("Copy session info", "Session", None),
            Action::CopyReply => ("Copy latest reply", "Session", None),
            Action::RecallPrompt => ("Recall latest prompt", "Session", None),
            Action::RevertEdit => ("Reverse applied edit", "Review", None),
            Action::History => ("Find in conversation", "Session", Some("Ctrl+F")),
            Action::WorkspaceHistory => ("Search workspace history", "Workspace", None),
            Action::Delegation => ("Sub-agent permissions", "Review", None),
            Action::Children => ("List sub-agents", "Session", None),
            Action::InspectSubAgent => ("Inspect a sub-agent", "Session", None),
            Action::InspectSubAgentProposal => ("Inspect a sub-agent proposal", "Session", None),
            Action::CancelChild => ("Cancel a sub-agent", "Session", None),
            Action::OpenFinding => ("Open history result", "Workspace", None),
            Action::SendFinding => ("Send finding to this session", "Workspace", None),
            Action::Context => ("Inspect model context", "Session", None),
            Action::Roadmap => ("Current task", "Session", Some("F8")),
            Action::Usage => ("Inspect session usage", "Session", None),
            Action::Queue => ("Manage queued prompts", "Session", Some("Ctrl+G")),
            Action::Steer => ("Steer current work", "Session", None),
            Action::QueueNext => ("Queue after current work", "Session", None),
            Pause => ("Pause response", "Session", Some("Ctrl+C")),
            Resume => ("Resume response", "Session", Some("Ctrl+R")),
            Tag => ("Add session tag", "Session", None),
            Untag => ("Remove session tag", "Session", None),
            Commands => ("Review commands", "Review", Some("F2")),
            Edits => ("Review edits", "Review", Some("F3")),
            Action::Activity => ("View activity", "Session", Some("Ctrl+T")),
            Action::ToolActivity => ("Cycle tool visibility", "Session", None),
            Action::ExtraActivity => ("Toggle activity notices", "Session", None),
            Action::LuaMessages => ("Lua messages", "Lua", None),
            Action::ReloadUi => ("Reload ui.lua", "Lua", None),
            Workspace => ("Workspace details", "Workspace", Some("F1")),
            Action::Knowledge => ("Initialize workspace knowledge", "Workspace", None),
            SwitchWorkspace => ("Switch workspace", "Workspace", None),
            Attach => ("Attach to server", "Workspace", None),
            Action::Extensions => ("Browse extensions", "Workspace", None),
            Action::Permissions => ("Command permissions", "Review", None),
            Action::ShareSession => ("Share session", "Sharing", None),
            Action::UnshareSession => ("Revoke session share", "Sharing", None),
            Action::SharedCatalog => ("Browse shared sessions", "Sharing", None),
            Action::SharedRead => ("Open shared transcript", "Sharing", None),
            Memory => ("Search memory", "Memory", None),
            Remember => ("Save memory", "Memory", None),
            Forget => ("Remove memory", "Memory", None),
            ShareMemory => ("Share memory", "Memory", None),
            UnshareMemory => ("Revoke memory share", "Memory", None),
        };
        Self {
            title: title.into(),
            group,
            shortcut: shortcut.map(str::to_owned),
            search_terms: builtin.action.search_terms(),
            name: builtin.name.into(),
            description: builtin.description.into(),
            takes_arguments: builtin.arguments.is_some()
                && !matches!(
                    builtin.action,
                    Action::VerifyTask
                        | Action::VerifyFile
                        | Action::InspectSubAgent
                        | Action::InspectSubAgentProposal
                        | Action::CancelChild
                ),
        }
    }
}

impl Action {
    fn search_terms(self) -> &'static [&'static str] {
        match self {
            Action::Help => &["keyboard shortcuts", "command reference"],
            Action::RevertEdit => &["undo", "rollback"],
            Action::Roadmap => &["goal", "milestones", "tasks", "progress"],
            Action::Usage => &["tokens", "cost", "spend"],
            Action::VerifyTask => &["test", "verification"],
            Action::TaskResult => &["verification results"],
            Workspace => &["diagnostics", "sandbox status", "project"],
            SwitchWorkspace => &["switch project", "change project"],
            Commands | Edits => &["approve", "approval", "pending review"],
            Action::Permissions => &["permission settings", "access policy"],
            Sessions => &["previous session", "resume conversation"],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) enum Priority {
    #[default]
    Regular,
    Pending,
    Pause,
    Resume,
    Commands,
    Edits,
}

impl Priority {
    pub(crate) fn order(self, entries: &mut [Entry]) {
        let suggested = match self {
            Self::Regular | Self::Pending => "",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Commands => "commands",
            Self::Edits => "edits",
        };
        entries.sort_by_key(|entry| match entry.name.as_str() {
            name if name == suggested => 0,
            "models" | "sessions" | "new-session" => 1,
            "workspace" | "extensions" | "memory" | "activity" | "history" | "context"
            | "queue" => 2,
            "pause" | "resume" => 4,
            _ => 3,
        });
    }
}

#[derive(Default)]
pub(crate) struct Palette {
    pub(crate) priority: Priority,
    pub(crate) query: String,
    pub(crate) position: usize,
}

pub(crate) fn slash_prefix(text: &str) -> Option<&str> {
    let prefix = text.strip_prefix('/')?;
    prefix
        .bytes()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
        .then_some(prefix)
}

pub(crate) fn slash_matches<'a>(prefix: &str, entries: &'a [Entry]) -> Vec<&'a Entry> {
    let prefix = prefix.to_ascii_lowercase();
    let mut matches: Vec<_> = entries
        .iter()
        .filter(|entry| entry.name.starts_with(&prefix))
        .collect();
    matches.sort_by_key(|entry| entry.name != prefix);
    matches
}

pub(crate) fn filter_text(target: &mut String, text: &str, limit: usize) {
    for ch in text.chars().filter(|ch| !ch.is_control()) {
        if target.len() + ch.len_utf8() > limit {
            break;
        }
        target.push(ch);
    }
}

impl Palette {
    pub(crate) fn matches<'a>(&self, entries: &'a [Entry]) -> Vec<&'a Entry> {
        let query = self.query.trim().trim_start_matches('/').to_lowercase();
        if query.is_empty() {
            return entries.iter().collect();
        }
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut matches: Vec<_> = entries
            .iter()
            .filter_map(|entry| {
                let title = entry.title.to_lowercase();
                let rank = if entry.name == query || title == query {
                    0
                } else if entry.name.starts_with(&query) || title.starts_with(&query) {
                    1
                } else if entry.search_terms.contains(&query.as_str()) {
                    2
                } else if terms
                    .iter()
                    .all(|term| title.contains(term) || entry.name.contains(term))
                {
                    3
                } else {
                    let description = entry.description.to_lowercase();
                    let group = entry.group.to_lowercase();
                    if !terms.iter().all(|term| {
                        title.contains(term)
                            || entry.name.contains(term)
                            || description.contains(term)
                            || group.contains(term)
                            || entry.search_terms.iter().any(|alias| alias.contains(term))
                    }) {
                        return None;
                    }
                    4
                };
                Some((rank, entry))
            })
            .collect();
        matches.sort_by_key(|(rank, _)| *rank);
        matches.into_iter().map(|(_, entry)| entry).collect()
    }

    pub(crate) fn key(&mut self, key: KeyCode, entries: &[Entry]) {
        match key {
            KeyCode::Up => self.position = self.position.saturating_sub(1),
            KeyCode::Down => {
                let last = self.matches(entries).len().saturating_sub(1);
                self.position = (self.position + 1).min(last);
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.position = 0;
            }
            KeyCode::Char(ch) => {
                filter_text(&mut self.query, ch.encode_utf8(&mut [0; 4]), 128);
                self.position = 0;
            }
            _ => {}
        }
    }
}

impl Builtin {
    pub(crate) fn memory_call(&self, arguments: &str) -> Result<Call, String> {
        let usage = || format!("Use /{} {}", self.name, self.arguments.unwrap_or_default());
        let pair = || {
            arguments
                .split_once(char::is_whitespace)
                .map(|(key, value)| (key.to_owned(), value.trim().to_owned()))
                .filter(|(_, value)| !value.is_empty())
                .ok_or_else(usage)
        };
        match self.action {
            Memory => Ok(Call::MemorySearch {
                query: arguments.to_owned(),
            }),
            Remember => {
                let (key, text) = pair()?;
                Ok(Call::MemorySave { key, text })
            }
            Forget if !arguments.is_empty() && !arguments.contains(char::is_whitespace) => {
                Ok(Call::MemoryForget {
                    key: arguments.to_owned(),
                })
            }
            ShareMemory | UnshareMemory => {
                let (key, workspace) = pair()?;
                Ok(Call::MemoryShare {
                    key,
                    workspace,
                    enabled: matches!(self.action, ShareMemory),
                })
            }
            _ => Err(usage()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_delegation_aliases_resolve_to_sub_agent_commands() {
        for (alias, canonical) in [
            ("children", "sub-agents"),
            ("cancel-child", "cancel-sub-agent"),
        ] {
            assert_eq!(find(alias).map(|command| command.name), Some(canonical));
            assert!(!BUILTINS.iter().any(|command| command.name == alias));
        }
    }

    #[test]
    fn palette_finds_actions_by_intent() {
        let entries: Vec<_> = BUILTINS.iter().map(Entry::from).collect();
        for (query, expected) in [
            (" undo ", "revert-edit"),
            ("Cost", "usage"),
            ("switch project", "switch"),
            ("sandbox status", "workspace"),
            ("verify test", "verify-task"),
        ] {
            let palette = Palette {
                query: query.into(),
                ..Palette::default()
            };
            let matches = palette.matches(&entries);
            assert_eq!(
                matches.first().map(|entry| entry.name.as_str()),
                Some(expected),
                "query: {query}"
            );
        }
    }

    #[test]
    fn palette_keeps_command_prefixes_above_search_terms() {
        let entries: Vec<_> = BUILTINS.iter().map(Entry::from).collect();
        let palette = Palette {
            query: "/verif".into(),
            ..Palette::default()
        };
        let matches = palette.matches(&entries);
        assert!(matches[0].name.starts_with("verify-"));
        assert!(matches[1].name.starts_with("verify-"));
        assert!(slash_matches("undo", &entries).is_empty());
    }

    #[test]
    fn palette_prioritizes_the_current_task_and_exact_search_matches() {
        let mut entries: Vec<_> = BUILTINS.iter().map(Entry::from).collect();
        Priority::Regular.order(&mut entries);
        assert_eq!(
            entries.first().map(|entry| entry.name.as_str()),
            Some("models")
        );
        Priority::Resume.order(&mut entries);
        assert_eq!(
            entries.first().map(|entry| entry.name.as_str()),
            Some("resume")
        );
        let palette = Palette {
            query: "switch model".into(),
            ..Palette::default()
        };
        assert_eq!(
            palette
                .matches(&entries)
                .first()
                .map(|entry| entry.name.as_str()),
            Some("models")
        );
    }
}
