use crossterm::event::KeyCode;
use rexy_protocol::Call;

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Models,
    Sessions,
    Extensions,
    Workspace,
    SwitchWorkspace,
    Attach,
    Tag,
    Untag,
    Commands,
    Edits,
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
}

pub(crate) struct Builtin {
    pub(crate) action: Action,
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) arguments: Option<&'static str>,
}

use Action::{
    Attach, Commands, Edits, Forget, Memory, Pause, Remember, Resume, Sessions, ShareMemory,
    SwitchWorkspace, Tag, UnshareMemory, Untag, Workspace,
};

pub(crate) const BUILTINS: &[Builtin] = &[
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
        action: Sessions,
        name: "sessions",
        description: "Open the session picker",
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
];

pub(crate) fn find(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|command| command.name == name)
}

pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) takes_arguments: bool,
    pub(crate) title: String,
    pub(crate) group: &'static str,
    pub(crate) shortcut: Option<String>,
}

impl From<&Builtin> for Entry {
    fn from(builtin: &Builtin) -> Self {
        let (title, group, shortcut) = match builtin.action {
            Action::Models => ("Switch model", "Session", None),
            Sessions => ("Open session", "Session", Some("Ctrl+S")),
            Pause => ("Pause response", "Session", Some("Ctrl+C")),
            Resume => ("Resume response", "Session", Some("Ctrl+R")),
            Tag => ("Add session tag", "Session", None),
            Untag => ("Remove session tag", "Session", None),
            Commands => ("Review commands", "Review", Some("F2")),
            Edits => ("Review edits", "Review", Some("F3")),
            Workspace => ("Workspace details", "Workspace", Some("F1")),
            SwitchWorkspace => ("Switch workspace", "Workspace", None),
            Attach => ("Attach to server", "Workspace", None),
            Action::Extensions => ("Browse extensions", "Workspace", None),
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
            name: builtin.name.into(),
            description: builtin.description.into(),
            takes_arguments: builtin.arguments.is_some(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Palette {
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
    pub(crate) fn matches<'a>(&self, entries: &'a [Entry]) -> impl Iterator<Item = &'a Entry> {
        let query = self
            .query
            .trim()
            .trim_start_matches('/')
            .to_ascii_lowercase();
        entries.iter().filter(move |entry| {
            entry.name.contains(&query)
                || entry.title.to_ascii_lowercase().contains(&query)
                || entry.description.to_ascii_lowercase().contains(&query)
                || entry.group.to_ascii_lowercase().contains(&query)
        })
    }

    pub(crate) fn key(&mut self, key: KeyCode, entries: &[Entry]) {
        match key {
            KeyCode::Up => self.position = self.position.saturating_sub(1),
            KeyCode::Down => {
                let last = self.matches(entries).count().saturating_sub(1);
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
