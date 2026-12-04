//! Key maps from `ui.lua`, including multi-key sequences.
//!
//! A key is written as optional `Ctrl+` and `Alt+` prefixes followed by a
//! lowercase letter, a digit, or `F1`–`F12`. A sequence separates keys with
//! spaces, such as `"Ctrl+x s"`. Its first key needs a modifier or a function
//! key, so ordinary typing never starts a sequence.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rexy_lua::mlua::{self, Table, Value};
use std::collections::BTreeMap;

const MAX_BINDINGS: usize = 64;
const MAX_SEQUENCE: usize = 3;

/// Keys that keep their built-in meaning. Terminals send some Ctrl letters
/// as Tab, Enter, Backspace, or a line break, and the review keys guard
/// approvals.
const RESERVED: &[&str] = &[
    "Ctrl+c", "Ctrl+q", "Ctrl+z", "Ctrl+r", "Ctrl+j", "Ctrl+m", "Ctrl+i", "Ctrl+h", "Ctrl+w", "F1",
    "F2", "F3", "F6", "F7",
];

#[derive(Clone, Debug, PartialEq)]
enum Binding {
    Command(String),
    Disabled,
}

/// What a key press did to the key map.
#[derive(Debug, PartialEq)]
pub(crate) enum KeyOutcome {
    Run(String),
    Disabled,
    Pending(String),
    Cancelled,
}

#[derive(Default)]
pub(crate) struct Keymap {
    bindings: BTreeMap<String, Binding>,
    pending: Vec<String>,
}

impl Keymap {
    /// Reads `keymaps`. `accepts` reports whether a command can run from a key.
    pub(crate) fn parse(
        table: Option<Table>,
        accepts: impl Fn(&str) -> bool,
    ) -> mlua::Result<Self> {
        let mut bindings = BTreeMap::new();
        let Some(table) = table else {
            return Ok(Self::default());
        };
        for item in table.pairs::<String, Value>() {
            let (keys, value) = item?;
            let binding = match value {
                Value::Boolean(false) => Binding::Disabled,
                Value::String(name) if accepts(&name.to_str()?) => {
                    Binding::Command(name.to_str()?.to_owned())
                }
                _ => {
                    return Err(mlua::Error::runtime(format!(
                        "keymaps['{keys}'] needs a command without arguments or false"
                    )))
                }
            };
            let keys = normalize(&keys)?;
            if bindings.len() >= MAX_BINDINGS {
                return Err(mlua::Error::runtime("Define at most 64 key maps"));
            }
            bindings.insert(keys, binding);
        }
        check_prefixes(&bindings)?;
        Ok(Self {
            bindings,
            pending: Vec::new(),
        })
    }

    /// Matches a key press, continuing any sequence in progress.
    pub(crate) fn key(&mut self, event: KeyEvent) -> Option<KeyOutcome> {
        let Some(token) = key_token(event) else {
            return self.cancel();
        };
        let mut sequence = std::mem::take(&mut self.pending);
        let continuing = !sequence.is_empty();
        sequence.push(token);
        let typed = sequence.join(" ");
        match self.bindings.get(&typed) {
            Some(Binding::Command(name)) => return Some(KeyOutcome::Run(name.clone())),
            Some(Binding::Disabled) => return Some(KeyOutcome::Disabled),
            None => {}
        }
        let prefix = format!("{typed} ");
        if self.bindings.keys().any(|keys| keys.starts_with(&prefix)) {
            self.pending = sequence;
            return Some(KeyOutcome::Pending(typed));
        }
        continuing.then_some(KeyOutcome::Cancelled)
    }

    fn cancel(&mut self) -> Option<KeyOutcome> {
        if self.pending.is_empty() {
            return None;
        }
        self.pending.clear();
        Some(KeyOutcome::Cancelled)
    }

    /// Returns the first key sequence bound to a command.
    pub(crate) fn shortcut(&self, name: &str) -> Option<String> {
        self.bindings.iter().find_map(|(keys, binding)| {
            (binding == &Binding::Command(name.to_owned())).then(|| keys.clone())
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.bindings.len()
    }

    /// Reports whether the script changed what a single key does.
    pub(crate) fn binds(&self, keys: &str) -> bool {
        self.bindings.contains_key(keys)
    }
}

/// Converts a key map name to its canonical spelling and checks its keys.
fn normalize(keys: &str) -> mlua::Result<String> {
    let invalid = |reason: &str| mlua::Error::runtime(format!("keymaps['{keys}']: {reason}"));
    let tokens: Vec<_> = keys.split(' ').collect();
    if tokens.is_empty() || tokens.len() > MAX_SEQUENCE {
        return Err(invalid("use one to three keys"));
    }
    let mut normalized = Vec::with_capacity(tokens.len());
    for (index, token) in tokens.iter().enumerate() {
        let (modifiers, key) = split_modifiers(token).ok_or_else(|| invalid("unknown key"))?;
        let function = key.starts_with('F') && key.len() > 1;
        if index == 0 && modifiers.is_empty() && !function {
            return Err(invalid("start with Ctrl, Alt, or a function key"));
        }
        let canonical = format!("{modifiers}{key}");
        if index == 0 && RESERVED.contains(&canonical.as_str()) {
            return Err(invalid("this key keeps its built-in meaning"));
        }
        normalized.push(canonical);
    }
    Ok(normalized.join(" "))
}

fn split_modifiers(token: &str) -> Option<(&'static str, &str)> {
    let (modifiers, key) = if let Some(key) = token.strip_prefix("Ctrl+Alt+") {
        ("Ctrl+Alt+", key)
    } else if let Some(key) = token.strip_prefix("Ctrl+") {
        ("Ctrl+", key)
    } else if let Some(key) = token.strip_prefix("Alt+") {
        ("Alt+", key)
    } else {
        ("", token)
    };
    let letter = key.len() == 1
        && key
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    let function = key
        .strip_prefix('F')
        .and_then(|number| number.parse::<u8>().ok())
        .is_some_and(|number| (1..=12).contains(&number))
        && modifiers.is_empty();
    (letter || function).then_some((modifiers, key))
}

/// A sequence cannot also be the start of a longer sequence, which would make
/// the shorter one impossible to finish.
fn check_prefixes(bindings: &BTreeMap<String, Binding>) -> mlua::Result<()> {
    for keys in bindings.keys() {
        let prefix = format!("{keys} ");
        if let Some(longer) = bindings.keys().find(|other| other.starts_with(&prefix)) {
            return Err(mlua::Error::runtime(format!(
                "keymaps['{keys}'] is also the start of '{longer}'"
            )));
        }
    }
    Ok(())
}

fn key_token(key: KeyEvent) -> Option<String> {
    let modifiers = match key.modifiers {
        KeyModifiers::NONE => "",
        KeyModifiers::CONTROL => "Ctrl+",
        KeyModifiers::ALT => "Alt+",
        modifiers if modifiers == KeyModifiers::CONTROL | KeyModifiers::ALT => "Ctrl+Alt+",
        _ => return None,
    };
    match key.code {
        KeyCode::Char(letter) if letter.is_ascii_lowercase() || letter.is_ascii_digit() => {
            Some(format!("{modifiers}{letter}"))
        }
        KeyCode::F(number) if modifiers.is_empty() && (1..=12).contains(&number) => {
            Some(format!("F{number}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::Engine;
    use std::path::Path;

    fn keymap(source: &str) -> mlua::Result<Keymap> {
        let engine = Engine::new()?;
        let table: Table = engine
            .evaluate_value(source.as_bytes(), Path::new("fixture.lua"))?
            .as_table()
            .cloned()
            .ok_or_else(|| mlua::Error::runtime("fixture must return a table"))?;
        Keymap::parse(Some(table), |name| name != "rename-session")
    }

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn runs_chords_sequences_and_disabled_keys() -> mlua::Result<()> {
        let mut keys = keymap(
            "return { ['Ctrl+k'] = 'history', ['Ctrl+x s'] = 'sessions', \
             ['Ctrl+Alt+1'] = 'mode', ['Ctrl+l'] = false, F4 = 'queue' }",
        )?;
        let ctrl = KeyModifiers::CONTROL;
        assert_eq!(
            keys.key(press(KeyCode::Char('k'), ctrl)),
            Some(KeyOutcome::Run("history".into()))
        );
        assert_eq!(
            keys.key(press(KeyCode::Char('l'), ctrl)),
            Some(KeyOutcome::Disabled)
        );
        assert_eq!(
            keys.key(press(KeyCode::Char('1'), ctrl | KeyModifiers::ALT)),
            Some(KeyOutcome::Run("mode".into()))
        );
        assert_eq!(
            keys.key(press(KeyCode::Char('x'), ctrl)),
            Some(KeyOutcome::Pending("Ctrl+x".into()))
        );
        assert_eq!(
            keys.key(press(KeyCode::Char('s'), KeyModifiers::NONE)),
            Some(KeyOutcome::Run("sessions".into()))
        );
        assert_eq!(
            keys.key(press(KeyCode::Char('x'), ctrl)),
            Some(KeyOutcome::Pending("Ctrl+x".into()))
        );
        assert_eq!(
            keys.key(press(KeyCode::Esc, KeyModifiers::NONE)),
            Some(KeyOutcome::Cancelled)
        );
        assert_eq!(
            keys.key(press(KeyCode::Char('s'), KeyModifiers::NONE)),
            None
        );
        assert_eq!(keys.key(press(KeyCode::Char('e'), ctrl)), None);
        assert_eq!(keys.shortcut("sessions").as_deref(), Some("Ctrl+x s"));
        assert!(keys.binds("Ctrl+l"));
        Ok(())
    }

    #[test]
    fn rejects_reserved_ambiguous_and_unreachable_maps() {
        for source in [
            "return { ['Ctrl+c'] = 'history' }",
            "return { ['Ctrl+j'] = 'history' }",
            "return { F7 = 'history' }",
            "return { x = 'history' }",
            "return { ['Ctrl+X'] = 'history' }",
            "return { ['Ctrl+F4'] = 'history' }",
            "return { ['Ctrl+x a b c'] = 'history' }",
            "return { ['Ctrl+k'] = 'rename-session' }",
            "return { ['Ctrl+k'] = true }",
            "return { ['Ctrl+x'] = 'history', ['Ctrl+x s'] = 'sessions' }",
        ] {
            assert!(keymap(source).is_err(), "{source}");
        }
    }
}
