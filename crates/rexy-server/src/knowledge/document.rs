use harness_runtime::gateway::escaped_prefix;
use pulldown_cmark::{Event, Options, Parser, Tag};
use serde::{Deserialize, Serialize};
use std::ops::Range;

const MAX_HEADING_LABEL: usize = 128;
const STOP_POLL_INTERVAL: usize = 256;
pub(super) const MAX_FRONTMATTER_BYTES: usize = 8 * 1024;

pub(super) struct Document {
    entries: Vec<Entry>,
}

#[derive(Serialize)]
pub(super) struct Entry {
    selector: String,
    parent: Option<String>,
    kind: &'static str,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    heading: Option<Heading>,
    start: usize,
    end: usize,
}

#[derive(Serialize)]
struct Heading {
    level: u8,
    title: String,
}

impl Document {
    pub(super) fn parse(text: &str, stop: &impl Fn() -> bool) -> Result<Self, &'static str> {
        if stop() {
            return Err(super::INTERRUPTED);
        }
        let frontmatter = frontmatter(text);
        let start = frontmatter.as_ref().map_or(0, |(_, end)| *end);
        let mut outline = Outline {
            entries: Vec::new(),
            sections: Vec::new(),
        };
        if start != 0 {
            outline.push("frontmatter", None, 0..start);
        }

        let options = Options::ENABLE_TABLES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_FOOTNOTES;
        let events = Parser::new_ext(&text[start..], options).into_offset_iter();
        let mut depth = 0;
        let mut block: Option<Block> = None;
        for (index, (event, range)) in events.enumerate() {
            // Write-side polling can query the session store, so amortize it over inline events.
            if (index + 1).is_multiple_of(STOP_POLL_INTERVAL) && stop() {
                return Err(super::INTERRUPTED);
            }
            let range = start + range.start..start + range.end;
            match event {
                Event::Start(tag) => {
                    if depth == 0 {
                        block = Some(Block::new(&tag, text, range));
                    }
                    depth += 1;
                }
                Event::End(_) => {
                    depth -= 1;
                    if depth == 0 {
                        if let Some(block) = block.take() {
                            let end = block.range.end.max(range.end);
                            outline.push(block.kind, block.heading, block.range.start..end);
                        }
                    }
                }
                Event::Rule if depth == 0 => {
                    let begin = block_start(text, range.start);
                    outline.push("rule", None, begin..range.end);
                }
                Event::Text(value) | Event::Code(value) => {
                    if let Some(heading) = block.as_mut().and_then(|block| block.heading.as_mut()) {
                        append_label(&mut heading.title, &value);
                    }
                }
                Event::SoftBreak | Event::HardBreak => {
                    if let Some(heading) = block.as_mut().and_then(|block| block.heading.as_mut()) {
                        append_label(&mut heading.title, " ");
                    }
                }
                _ => {}
            }
        }
        if stop() {
            return Err(super::INTERRUPTED);
        }
        outline.close_sections(0, text.len());
        Ok(Self {
            entries: outline.entries,
        })
    }

    pub(super) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(super) fn entries_at(&self, byte: usize) -> Vec<&Entry> {
        // Entries are already in source order, with each section before its descendants.
        self.entries
            .iter()
            .filter(|entry| (entry.start..entry.end).contains(&byte))
            .collect()
    }

    pub(super) fn range(&self, selector: &str) -> Result<Range<usize>, &'static str> {
        self.entries
            .iter()
            .find(|entry| entry.selector == selector)
            .map(|entry| entry.start..entry.end)
            .ok_or("knowledge_invalid_selector")
    }
}

struct Outline {
    entries: Vec<Entry>,
    sections: Vec<(u8, usize)>,
}

impl Outline {
    fn push(&mut self, kind: &'static str, mut heading: Option<Heading>, range: Range<usize>) {
        let index = self.entries.len();
        if let Some(heading) = &mut heading {
            heading
                .title
                .truncate(escaped_prefix(&heading.title, MAX_HEADING_LABEL));
            self.close_sections(heading.level, range.start);
        }
        let parent = self
            .sections
            .last()
            .map(|&(_, index)| self.entries[index].selector.clone());
        let selector = if let Some(heading) = &heading {
            self.sections.push((heading.level, index));
            format!("section:{index}")
        } else {
            format!("block:{index}")
        };
        self.entries.push(Entry {
            selector,
            parent,
            kind,
            heading,
            start: range.start,
            end: range.end,
        });
    }

    fn close_sections(&mut self, minimum_level: u8, end: usize) {
        while let Some(&(level, index)) = self.sections.last() {
            if level < minimum_level {
                break;
            }
            self.sections.pop();
            self.entries[index].end = end;
        }
    }
}

struct Block {
    kind: &'static str,
    heading: Option<Heading>,
    range: Range<usize>,
}

impl Block {
    fn new(tag: &Tag<'_>, source: &str, mut range: Range<usize>) -> Self {
        let (kind, heading) = match tag {
            Tag::Heading { level, .. } => (
                "section",
                Some(Heading {
                    level: *level as u8,
                    title: String::new(),
                }),
            ),
            Tag::Paragraph => ("paragraph", None),
            Tag::List(_) => ("list", None),
            Tag::Table(_) => ("table", None),
            Tag::CodeBlock(_) => ("code", None),
            Tag::BlockQuote(_) => ("quote", None),
            Tag::HtmlBlock => ("html", None),
            Tag::FootnoteDefinition(_) => ("footnote", None),
            _ => ("block", None),
        };
        range.start = block_start(source, range.start);
        Self {
            kind,
            heading,
            range,
        }
    }
}

fn block_start(text: &str, at: usize) -> usize {
    let prefix = &text[..at];
    let trimmed = prefix.trim_end_matches([' ', '\t']);
    // Include source indentation without claiming any preceding blank lines.
    if trimmed.is_empty() || trimmed.ends_with(['\r', '\n']) {
        trimmed.len()
    } else {
        at
    }
}

fn append_label(title: &mut String, text: &str) {
    let length = escaped_prefix(text, MAX_HEADING_LABEL - title.len());
    title.push_str(&text[..length]);
}

fn frontmatter(text: &str) -> Option<(&str, usize)> {
    let mut lines = text.split_inclusive('\n');
    let first = lines.next()?;
    if line_body(first)
        .strip_prefix('\u{feff}')
        .unwrap_or(line_body(first))
        != "---"
    {
        return None;
    }
    let mut end = first.len();
    for line in lines {
        let start = end;
        end += line.len();
        if matches!(line_body(line), "---" | "...") {
            return Some((&text[first.len()..start], end));
        }
    }
    None
}

fn line_body(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Metadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
}

impl Metadata {
    pub(super) fn from_prefix(bytes: &[u8]) -> Option<Self> {
        let bytes = if bytes.len() > MAX_FRONTMATTER_BYTES {
            // A clipped marker is not a closing delimiter, even if it looks like one.
            let end = bytes[..MAX_FRONTMATTER_BYTES]
                .iter()
                .rposition(|&byte| byte == b'\n')?;
            &bytes[..=end]
        } else {
            bytes
        };
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?,
        };
        let (yaml, end) = frontmatter(text)?;
        if end == text.len() && text.len() != bytes.len() && !text.ends_with('\n') {
            return None;
        }
        let mut metadata: Self = yaml_serde::from_str(yaml).ok()?;
        for field in [&mut metadata.title, &mut metadata.description]
            .into_iter()
            .flatten()
        {
            field.truncate(escaped_prefix(field, 128));
        }
        metadata.tags.truncate(8);
        for tag in &mut metadata.tags {
            tag.truncate(escaped_prefix(tag, 48));
        }
        let has_fields =
            metadata.title.is_some() || metadata.description.is_some() || !metadata.tags.is_empty();
        has_fields.then_some(metadata)
    }
}

#[cfg(test)]
mod tests {
    use super::Document;
    use crate::knowledge::INTERRUPTED;
    use std::cell::Cell;

    #[test]
    fn dense_inline_events_use_bounded_cancellation_polling() -> Result<(), &'static str> {
        let text = "**x** ".repeat(1024);
        let event_count = pulldown_cmark::Parser::new(&text).count();
        let polls = Cell::new(0);
        let document = Document::parse(&text, &|| {
            polls.set(polls.get() + 1);
            false
        })?;

        assert_eq!(document.entries().len(), 1);
        assert!(event_count >= 1024);
        assert_eq!(polls.get(), 2 + event_count / 256);
        Ok(())
    }

    #[test]
    fn parse_can_be_interrupted_at_a_periodic_poll() {
        let text = "**x** ".repeat(1024);
        let polls = Cell::new(0);
        let result = Document::parse(&text, &|| {
            polls.set(polls.get() + 1);
            polls.get() == 2
        });

        assert!(matches!(result, Err(INTERRUPTED)));
        assert_eq!(polls.get(), 2);
    }

    #[test]
    fn empty_document_checks_cancellation_before_and_after_parsing() {
        for interrupt_at in [1, 2] {
            let polls = Cell::new(0);
            let result = Document::parse("", &|| {
                polls.set(polls.get() + 1);
                polls.get() == interrupt_at
            });

            assert!(matches!(result, Err(INTERRUPTED)));
            assert_eq!(polls.get(), interrupt_at);
        }
    }
}
