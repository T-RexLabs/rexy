//! Named `ui.lua` handlers for client events.

use super::State;
use rexy_lua::mlua::{self, Function, Table, Value};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Hook {
    Submit,
    TurnStart,
    TurnEnd,
    Session,
    Tool,
    Edit,
}

impl Hook {
    const ALL: [Self; 6] = [
        Self::Submit,
        Self::TurnStart,
        Self::TurnEnd,
        Self::Session,
        Self::Tool,
        Self::Edit,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Submit => "submit",
            Self::TurnStart => "turn_start",
            Self::TurnEnd => "turn_end",
            Self::Session => "session",
            Self::Tool => "tool",
            Self::Edit => "edit",
        }
    }
}

/// Reads the `on` table, which maps event names to handler functions.
pub(crate) fn parse(table: Option<Table>) -> mlua::Result<BTreeMap<Hook, Function>> {
    let mut handlers = BTreeMap::new();
    let Some(table) = table else {
        return Ok(handlers);
    };
    for item in table.pairs::<String, Function>() {
        let (name, handler) = item?;
        let hook = Hook::ALL
            .into_iter()
            .find(|hook| hook.name() == name)
            .ok_or_else(|| mlua::Error::runtime(format!("Unknown event on.{name}")))?;
        handlers.insert(hook, handler);
    }
    Ok(handlers)
}

/// What a submit handler decided for a prompt.
#[derive(Debug, PartialEq)]
pub(crate) enum Submit {
    Keep,
    Replace(String),
    Block,
}

pub(crate) fn submit_decision(value: Value) -> mlua::Result<Submit> {
    match value {
        Value::Nil | Value::Boolean(true) => Ok(Submit::Keep),
        Value::Boolean(false) => Ok(Submit::Block),
        Value::String(text) => {
            let text = text.to_str()?.to_owned();
            if text.trim().is_empty() || text.len() > rexy_protocol::MAX_MESSAGE_BYTES {
                return Err(mlua::Error::runtime(
                    "on.submit must return 1 byte to 4 KiB of message text",
                ));
            }
            Ok(Submit::Replace(text))
        }
        _ => Err(mlua::Error::runtime(
            "on.submit must return nil, false, or replacement text",
        )),
    }
}

/// Lists the events implied by a change between two view states.
pub(crate) fn transitions(state: &State, previous: Option<&State>) -> Vec<Hook> {
    let mut hooks = Vec::new();
    let was_working = previous.is_some_and(|previous| previous.working);
    if previous.map(|previous| &previous.session) != Some(&state.session) && state.session.is_some()
    {
        hooks.push(Hook::Session);
    }
    if state.working && !was_working {
        hooks.push(Hook::TurnStart);
    }
    if was_working && !state.working {
        hooks.push(Hook::TurnEnd);
    }
    hooks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(session: Option<&str>, working: bool) -> State {
        State {
            workspace: None,
            session: session.map(str::to_owned),
            model: None,
            mode: None,
            phase: String::new(),
            working,
            transcript_lines: 0,
            columns: 80,
            rows: 24,
        }
    }

    #[test]
    fn derives_session_and_turn_events_from_view_changes() {
        let idle = state(Some("a"), false);
        let busy = state(Some("a"), true);
        assert_eq!(transitions(&idle, None), vec![Hook::Session]);
        assert_eq!(transitions(&state(None, false), None), vec![]);
        assert_eq!(transitions(&busy, Some(&idle)), vec![Hook::TurnStart]);
        assert_eq!(transitions(&idle, Some(&busy)), vec![Hook::TurnEnd]);
        assert_eq!(
            transitions(&state(Some("b"), false), Some(&busy)),
            vec![Hook::Session, Hook::TurnEnd]
        );
        assert_eq!(transitions(&idle, Some(&idle)), vec![]);
    }
}
