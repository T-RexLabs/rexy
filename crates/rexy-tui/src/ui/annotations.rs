//! Lines that `ui.lua`'s `annotate` callback adds under transcript messages.
//!
//! The transcript redraws often, so each message is annotated once and the
//! result is kept until the message's text changes or the session changes.

use super::{conversation::Role, style::StyledLine};
use std::collections::BTreeMap;

/// Most callback runs in one update, so a long history fills in over a few
/// frames instead of delaying one.
pub(crate) const CALLS_PER_UPDATE: usize = 16;
pub(crate) const MAX_LINES: usize = 8;

/// A message the client asks the script to annotate.
pub(crate) struct Message<'a> {
    pub(crate) sequence: i64,
    pub(crate) role: Role,
    pub(crate) text: &'a str,
}

#[derive(Default)]
pub(crate) struct Annotations {
    /// Lines by message sequence, with the text length they were made for.
    lines: BTreeMap<i64, (usize, Vec<StyledLine>)>,
}

impl Annotations {
    pub(crate) fn get(&self, sequence: i64) -> &[StyledLine] {
        self.lines
            .get(&sequence)
            .map_or(&[], |(_, lines)| lines.as_slice())
    }

    pub(crate) fn is_current(&self, message: &Message<'_>) -> bool {
        self.lines
            .get(&message.sequence)
            .is_some_and(|(length, _)| *length == message.text.len())
    }

    pub(crate) fn store(&mut self, message: &Message<'_>, lines: Vec<StyledLine>) {
        self.lines
            .insert(message.sequence, (message.text.len(), lines));
    }

    pub(crate) fn clear(&mut self) {
        self.lines.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_annotation_is_current_until_the_text_changes() {
        let mut annotations = Annotations::default();
        let first = Message {
            sequence: 4,
            role: Role::Assistant,
            text: "Done",
        };
        assert!(!annotations.is_current(&first));
        annotations.store(&first, vec![StyledLine::Plain("note".into())]);
        assert!(annotations.is_current(&first));
        assert_eq!(annotations.get(4), [StyledLine::Plain("note".into())]);
        let grown = Message {
            text: "Done, and more",
            ..first
        };
        assert!(!annotations.is_current(&grown));
        annotations.clear();
        assert!(annotations.get(4).is_empty());
    }
}
