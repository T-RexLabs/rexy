use crate::{actions, composer::Composer};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rexy_protocol::{Call, SessionSummary};
use std::collections::BTreeSet;

pub(crate) fn title<'a>(saved: Option<&'a str>, fallback: Option<&'a str>) -> &'a str {
    saved.or(fallback).unwrap_or("Untitled session")
}

pub(crate) fn display_title(item: &SessionSummary) -> &str {
    title(item.title.as_deref(), item.fallback_title.as_deref())
}

#[derive(Default)]
pub(crate) struct Picker {
    pub(crate) sessions: Vec<SessionSummary>,
    pub(crate) position: usize,
    pub(crate) query: String,
}

impl Picker {
    pub(crate) fn matches(&self) -> Vec<&SessionSummary> {
        let query = self.query.trim().to_lowercase();
        let (tags, text): (Vec<_>, Vec<_>) = query
            .split_whitespace()
            .partition(|word| word.starts_with("tag:"));
        let text = text.join(" ");
        self.sessions
            .iter()
            .filter(|item| {
                tags.iter().all(|tag| {
                    item.tags
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&tag[4..]))
                })
            })
            .filter(|item| {
                [
                    Some(item.session.as_str()),
                    Some(display_title(item)),
                    item.preview.as_deref(),
                ]
                .into_iter()
                .flatten()
                .chain(item.tags.iter().map(String::as_str))
                .any(|value| value.to_lowercase().contains(&text))
            })
            .collect()
    }

    pub(crate) fn insert(&mut self, text: &str) {
        actions::filter_text(&mut self.query, text, 160);
        self.position = 0;
    }

    pub(crate) fn update(&mut self, session: &str, edit: impl FnOnce(&mut SessionSummary)) {
        let Some(item) = self
            .sessions
            .iter_mut()
            .find(|item| item.session == session)
        else {
            return;
        };
        edit(item);
        let matches = self.matches();
        self.position = matches
            .iter()
            .position(|item| item.session == session)
            .unwrap_or_else(|| self.position.min(matches.len().saturating_sub(1)));
    }

    pub(crate) fn tag_editor(&self, item: &SessionSummary) -> Editor {
        let available: BTreeSet<_> = self
            .sessions
            .iter()
            .flat_map(|session| session.tags.iter())
            .cloned()
            .collect();
        Editor {
            session: item.session.clone(),
            input: Composer::default(),
            tags: Some(Tags {
                assigned: item.tags.clone(),
                available: available.into_iter().collect(),
                position: 0,
            }),
        }
    }
}

pub(crate) struct Editor {
    pub(crate) session: String,
    pub(crate) input: Composer,
    pub(crate) tags: Option<Tags>,
}

pub(crate) struct Tags {
    pub(crate) assigned: Vec<String>,
    available: Vec<String>,
    pub(crate) position: usize,
}

impl Tags {
    pub(crate) fn choices(&self, input: &str) -> Vec<&str> {
        let prefix = input.trim().to_ascii_lowercase();
        self.available
            .iter()
            .filter(|tag| tag.to_ascii_lowercase().starts_with(&prefix))
            .map(String::as_str)
            .collect()
    }
}

impl Editor {
    pub(crate) fn rename(session: String, text: String) -> Self {
        Self {
            session,
            input: Composer::at_end(text),
            tags: None,
        }
    }

    pub(crate) fn insert(&mut self, text: &str) {
        let limit: usize = if self.tags.is_some() { 48 } else { 160 };
        let mut input = String::new();
        actions::filter_text(
            &mut input,
            text,
            limit.saturating_sub(self.input.text.len()),
        );
        self.input.insert(&input);
        self.reset_selection();
    }

    pub(crate) fn erase_word(&mut self) {
        self.input.erase_word();
        self.reset_selection();
    }

    pub(crate) fn key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Backspace => {
                self.input.backspace();
                self.reset_selection();
            }
            KeyCode::Delete => {
                self.input.delete();
                self.reset_selection();
            }
            KeyCode::Home => self.input.home(),
            KeyCode::End => self.input.end(),
            KeyCode::Left => self.input.left(),
            KeyCode::Right => self.input.right(),
            KeyCode::Up | KeyCode::Down | KeyCode::Tab => self.select_tag(key.code),
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert(ch.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
    }

    pub(crate) fn request(&self) -> Option<Call> {
        let text = self.input.text.trim();
        let Some(tags) = &self.tags else {
            return (!text.is_empty()).then(|| Call::SessionRename {
                session: self.session.clone(),
                title: text.into(),
            });
        };
        if text.is_empty() {
            return None;
        }
        let canonical = tags
            .available
            .iter()
            .find(|tag| tag.as_str() == text)
            .or_else(|| {
                tags.assigned
                    .iter()
                    .find(|tag| tag.eq_ignore_ascii_case(text))
            })
            .or_else(|| {
                tags.available
                    .iter()
                    .find(|tag| tag.eq_ignore_ascii_case(text))
            });
        let selected = canonical.map_or(text, String::as_str);
        Some(Call::SessionTag {
            session: self.session.clone(),
            tag: selected.into(),
            enabled: !tags.assigned.iter().any(|tag| tag == selected),
        })
    }

    pub(crate) fn tag_saved(&mut self, tag: &str, enabled: bool) {
        if let Some(tags) = &mut self.tags {
            update_tags(&mut tags.assigned, tag, enabled);
            update_tags(&mut tags.available, tag, true);
            tags.position = 0;
            self.input = Composer::default();
        }
    }

    fn reset_selection(&mut self) {
        if let Some(tags) = &mut self.tags {
            tags.position = 0;
        }
    }

    fn select_tag(&mut self, key: KeyCode) {
        let Some(tags) = &mut self.tags else {
            return;
        };
        let choices = tags.choices(&self.input.text);
        match key {
            KeyCode::Up => tags.position = tags.position.saturating_sub(1),
            KeyCode::Down => {
                tags.position = (tags.position + 1).min(choices.len().saturating_sub(1));
            }
            KeyCode::Tab => {
                if let Some(tag) = choices.get(tags.position) {
                    self.input = Composer::at_end((*tag).into());
                    tags.position = 0;
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn update_tags(tags: &mut Vec<String>, tag: &str, enabled: bool) {
    match (
        tags.binary_search_by(|name| name.as_str().cmp(tag)),
        enabled,
    ) {
        (Ok(position), false) => {
            tags.remove(position);
        }
        (Err(position), true) => tags.insert(position, tag.into()),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_tag_search_combines_with_fallback_titles() {
        let item = |id: &str, tag: &str| SessionSummary {
            session: id.into(),
            title: None,
            fallback_title: Some("Fix scrolling".into()),
            preview: None,
            activity_ms: None,
            tags: vec![tag.into()],
        };
        let picker = Picker {
            sessions: vec![item("a", "ux-tools"), item("b", "ux")],
            query: "tag:UX scroll".into(),
            ..Picker::default()
        };
        let matches = picker.matches();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].session, "b");
    }
}
