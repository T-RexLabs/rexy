//! Read-only views of the conversation: `rexy.messages`, `rexy.last_reply`,
//! and `rexy.edits`.
//!
//! The client copies what scripts may read into this snapshot when the
//! transcript or the edit list changes, because callbacks cannot borrow the
//! client while it runs them.

use rexy_lua::mlua::{self, Lua, Table};
use std::{cell::RefCell, rc::Rc};

/// Messages a script can read, newest last.
const MAX_MESSAGES: usize = 50;
/// Longest message text a script receives, in bytes.
const MAX_MESSAGE_TEXT: usize = 8 * 1024;
const DEFAULT_LIMIT: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Role {
    User,
    Assistant,
    Tool,
    Edit,
}

impl Role {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
            Self::Edit => "edit",
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Message {
    pub(crate) role: Role,
    pub(crate) text: String,
    pub(crate) at_ms: Option<i64>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Edit {
    pub(crate) id: i64,
    pub(crate) path: String,
    pub(crate) state: &'static str,
    pub(crate) detail: Option<String>,
}

impl Edit {
    pub(crate) fn from_summary(summary: &rexy_protocol::EditSummary) -> Self {
        use rexy_protocol::EditState;
        Self {
            id: summary.id,
            path: summary.path.clone(),
            state: match summary.state {
                EditState::Pending => "pending",
                EditState::Applying => "applying",
                EditState::Applied => "applied",
                EditState::Rejected => "rejected",
                EditState::Stale => "stale",
                EditState::Interrupted => "interrupted",
            },
            detail: summary.detail.clone(),
        }
    }
}

/// Identifies a transcript without copying it: its length and the sequence
/// and text length of its newest line.
pub(crate) type TranscriptKey = (usize, i64, usize);

#[derive(Default)]
pub(crate) struct Conversation {
    messages: Vec<Message>,
    messages_key: Option<TranscriptKey>,
    edits: Vec<Edit>,
    edits_revision: Option<u64>,
}

pub(crate) type SharedConversation = Rc<RefCell<Conversation>>;

impl Conversation {
    /// Replaces the messages when `key` differs from the last one. `newest`
    /// yields messages from newest to oldest and is read only on a change.
    pub(crate) fn observe_messages<I>(&mut self, key: TranscriptKey, newest: impl FnOnce() -> I)
    where
        I: Iterator<Item = Message>,
    {
        if self.messages_key == Some(key) {
            return;
        }
        self.messages_key = Some(key);
        let mut messages: Vec<Message> = newest()
            .take(MAX_MESSAGES)
            .map(|mut message| {
                shorten(&mut message.text);
                message
            })
            .collect();
        messages.reverse();
        self.messages = messages;
    }

    /// Replaces the edits when `revision` differs from the last one.
    pub(crate) fn observe_edits(&mut self, revision: u64, edits: impl FnOnce() -> Vec<Edit>) {
        if self.edits_revision != Some(revision) {
            self.edits_revision = Some(revision);
            self.edits = edits();
        }
    }
}

fn shorten(text: &mut String) {
    if text.len() > MAX_MESSAGE_TEXT {
        let end = (0..=MAX_MESSAGE_TEXT)
            .rev()
            .find(|index| text.is_char_boundary(*index))
            .unwrap_or_default();
        text.truncate(end);
        text.push('…');
    }
}

pub(crate) fn install(lua: &Lua, rexy: &Table, shared: &SharedConversation) -> mlua::Result<()> {
    let reader = Rc::clone(shared);
    rexy.set(
        "messages",
        lua.create_function(move |lua, limit: Option<i64>| {
            let limit = match limit {
                None => DEFAULT_LIMIT,
                Some(limit) => usize::try_from(limit)
                    .ok()
                    .filter(|limit| (1..=MAX_MESSAGES).contains(limit))
                    .ok_or_else(|| {
                        mlua::Error::runtime("rexy.messages takes a limit from 1 to 50")
                    })?,
            };
            let conversation = reader.borrow();
            let start = conversation.messages.len().saturating_sub(limit);
            let list = lua.create_table()?;
            for message in &conversation.messages[start..] {
                let row = lua.create_table()?;
                row.set("role", message.role.name())?;
                row.set("text", message.text.as_str())?;
                row.set("at_ms", message.at_ms)?;
                list.push(row)?;
            }
            Ok(list)
        })?,
    )?;

    let reader = Rc::clone(shared);
    rexy.set(
        "last_reply",
        lua.create_function(move |_, ()| {
            Ok(reader
                .borrow()
                .messages
                .iter()
                .rev()
                .find(|message| message.role == Role::Assistant)
                .map(|message| message.text.clone()))
        })?,
    )?;

    let reader = Rc::clone(shared);
    rexy.set(
        "edits",
        lua.create_function(move |lua, ()| {
            let list = lua.create_table()?;
            for edit in &reader.borrow().edits {
                let row = lua.create_table()?;
                row.set("id", edit.id)?;
                row.set("path", edit.path.as_str())?;
                row.set("state", edit.state)?;
                row.set("detail", edit.detail.as_deref())?;
                list.push(row)?;
            }
            Ok(list)
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::Engine;
    use std::path::Path;

    fn message(role: Role, text: &str) -> Message {
        Message {
            role,
            text: text.into(),
            at_ms: None,
        }
    }

    fn engine(shared: &SharedConversation) -> mlua::Result<Engine> {
        let engine = Engine::new()?;
        let rexy = engine.lua().create_table()?;
        install(engine.lua(), &rexy, shared)?;
        engine.lua().globals().set("rexy", rexy)?;
        Ok(engine)
    }

    #[test]
    fn scripts_read_recent_messages_the_last_reply_and_edits() -> mlua::Result<()> {
        let shared = SharedConversation::default();
        shared.borrow_mut().observe_messages((3, 3, 2), || {
            [
                message(Role::Assistant, "hi"),
                message(Role::Tool, "ls"),
                message(Role::User, "hello"),
            ]
            .into_iter()
        });
        shared.borrow_mut().observe_edits(1, || {
            vec![Edit {
                id: 7,
                path: "src/lib.rs".into(),
                state: "pending",
                detail: None,
            }]
        });
        let engine = engine(&shared)?;
        let summary: String = engine.evaluate(
            br"
                local parts = {}
                for _, message in ipairs(rexy.messages()) do
                    parts[#parts + 1] = message.role .. ':' .. message.text
                end
                local last = rexy.messages(1)
                local edit = rexy.edits()[1]
                return table.concat(parts, ',') .. '|' .. #last .. '|' .. rexy.last_reply()
                    .. '|' .. edit.id .. ' ' .. edit.path .. ' ' .. edit.state
            ",
            Path::new("fixture.lua"),
        )?;
        assert_eq!(
            summary,
            "user:hello,tool:ls,assistant:hi|1|hi|7 src/lib.rs pending"
        );
        assert!(engine
            .evaluate_value(b"return rexy.messages(0)", Path::new("fixture.lua"))
            .is_err());
        Ok(())
    }

    #[test]
    fn snapshots_change_only_with_their_key_and_stay_bounded() {
        let mut conversation = Conversation::default();
        conversation.observe_messages((1, 1, 1), || [message(Role::User, "a")].into_iter());
        conversation.observe_messages((1, 1, 1), || -> std::vec::IntoIter<Message> {
            unreachable!("an unchanged transcript is not read again")
        });
        assert_eq!(conversation.messages, vec![message(Role::User, "a")]);
        let long = "é".repeat(MAX_MESSAGE_TEXT);
        conversation.observe_messages((80, 80, 1), || {
            (0..80).map(|_| message(Role::Assistant, &long))
        });
        assert_eq!(conversation.messages.len(), MAX_MESSAGES);
        assert!(conversation.messages[0].text.len() <= MAX_MESSAGE_TEXT + '…'.len_utf8());
        assert!(conversation.messages[0].text.ends_with('…'));
    }
}
