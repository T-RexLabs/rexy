use harness_runtime::gateway::escaped_prefix;
use pulldown_cmark::{Event, Options, Parser, Tag};
use serde::{Deserialize, Serialize};
use std::mem::size_of;
use std::num::NonZeroU32;
use std::ops::Range;

const MAX_HEADING_LABEL: usize = 128;
const STOP_POLL_INTERVAL: usize = 256;
const ENTRIES_PER_CHUNK: usize = 1024;
const UNAVAILABLE: &str = "knowledge_source_unavailable";
pub(super) const MAX_FRONTMATTER_BYTES: usize = 8 * 1024;

#[derive(Default)]
pub(super) struct Document {
    chunks: Vec<Vec<Entry>>,
    len: usize,
    titles: String,
}

struct Entry {
    start: u32,
    end: u32,
    parent: Option<NonZeroU32>,
    title_start: u32,
    title_len: u8,
    level: u8,
    kind: Kind,
}

#[derive(Clone, Copy, Serialize)]
#[repr(u8)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Frontmatter,
    Section,
    Paragraph,
    List,
    Table,
    Code,
    Quote,
    Html,
    Footnote,
    Rule,
    Block,
}

impl Kind {
    fn selector(self, index: usize) -> String {
        if matches!(self, Self::Section) {
            format!("section:{index}")
        } else {
            format!("block:{index}")
        }
    }
}

#[derive(Serialize)]
pub(super) struct Item<'a> {
    selector: String,
    parent: Option<String>,
    kind: Kind,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    heading: Option<HeadingLabel<'a>>,
    start: u32,
    end: u32,
}

#[derive(Serialize)]
struct HeadingLabel<'a> {
    level: u8,
    title: &'a str,
}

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
        let mut outline = Outline::default();
        if start != 0 {
            outline.push(Kind::Frontmatter, None, 0..start)?;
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
                            outline.push(block.kind, block.heading, block.range.start..end)?;
                        }
                    }
                }
                Event::Rule if depth == 0 => {
                    let begin = block_start(text, range.start);
                    outline.push(Kind::Rule, None, begin..range.end)?;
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
        outline.close_sections(0, compact_offset(text.len())?);
        Ok(outline.document)
    }

    pub(super) fn page(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<Item<'_>>, Option<usize>), &'static str> {
        if offset > self.len {
            return Err("knowledge_invalid_offset");
        }
        let end = offset + (self.len - offset).min(limit);
        let (chunk, slot) = entry_slot(offset);
        let items = self.chunks[chunk..]
            .iter()
            .flatten()
            .skip(slot)
            .take(end - offset)
            .enumerate()
            .map(|(index, entry)| self.item(offset + index, entry))
            .collect();
        Ok((items, (end < self.len).then_some(end)))
    }

    pub(super) fn entries_at(&self, byte: usize) -> Vec<Item<'_>> {
        // Entries are already in source order, with each section before its descendants.
        self.chunks
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, entry)| entry.range().contains(&byte))
            .map(|(index, entry)| self.item(index, entry))
            .collect()
    }

    pub(super) fn range(&self, selector: &str) -> Result<Range<usize>, &'static str> {
        let invalid = "knowledge_invalid_selector";
        let (_, number) = selector.split_once(':').ok_or(invalid)?;
        let index = number.parse::<usize>().map_err(|_| invalid)?;
        let (chunk, slot) = entry_slot(index);
        let entry = self
            .chunks
            .get(chunk)
            .and_then(|entries| entries.get(slot))
            .ok_or(invalid)?;
        if entry.kind.selector(index) != selector {
            return Err(invalid);
        }
        Ok(entry.range())
    }

    pub(super) fn retained_bytes(&self) -> usize {
        let entry_capacity: usize = self.chunks.iter().map(Vec::capacity).sum();
        size_of::<Self>()
            + self.chunks.capacity() * size_of::<Vec<Entry>>()
            + entry_capacity * size_of::<Entry>()
            + self.titles.capacity()
    }

    fn item(&self, index: usize, entry: &Entry) -> Item<'_> {
        let heading = (entry.level != 0).then(|| {
            let start = entry.title_start as usize;
            let end = start + usize::from(entry.title_len);
            HeadingLabel {
                level: entry.level,
                title: &self.titles[start..end],
            }
        });
        Item {
            selector: entry.kind.selector(index),
            parent: entry
                .parent
                .map(|parent| Kind::Section.selector(parent.get() as usize - 1)),
            kind: entry.kind,
            heading,
            start: entry.start,
            end: entry.end,
        }
    }

    fn push(&mut self, entry: Entry) {
        // Fixed-size chunks avoid reallocating and copying the full outline of a dense note.
        let (chunk, slot) = entry_slot(self.len);
        if slot == 0 {
            self.chunks.push(Vec::with_capacity(ENTRIES_PER_CHUNK));
        }
        self.chunks[chunk].push(entry);
        self.len += 1;
    }
}

impl Entry {
    fn range(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

fn compact_offset(value: usize) -> Result<u32, &'static str> {
    u32::try_from(value).map_err(|_| UNAVAILABLE)
}

fn entry_slot(index: usize) -> (usize, usize) {
    (index / ENTRIES_PER_CHUNK, index % ENTRIES_PER_CHUNK)
}

#[derive(Default)]
struct Outline {
    document: Document,
    sections: Vec<(u8, usize)>,
}

impl Outline {
    fn push(
        &mut self,
        kind: Kind,
        heading: Option<Heading>,
        range: Range<usize>,
    ) -> Result<(), &'static str> {
        let start = compact_offset(range.start)?;
        let end = compact_offset(range.end)?;
        if let Some(heading) = &heading {
            self.close_sections(heading.level, start);
        }
        let parent = self
            .sections
            .last()
            .map(|&(_, index)| compact_offset(index + 1))
            .transpose()?
            .and_then(NonZeroU32::new);
        let mut entry = Entry {
            start,
            end,
            parent,
            kind,
            level: 0,
            title_start: 0,
            title_len: 0,
        };
        if let Some(heading) = heading {
            let length = escaped_prefix(&heading.title, MAX_HEADING_LABEL);
            entry.title_len = u8::try_from(length).map_err(|_| UNAVAILABLE)?;
            entry.title_start = compact_offset(self.document.titles.len())?;
            entry.level = heading.level;
            self.document.titles.push_str(&heading.title[..length]);
            self.sections.push((heading.level, self.document.len));
        }
        self.document.push(entry);
        Ok(())
    }

    fn close_sections(&mut self, minimum_level: u8, end: u32) {
        while let Some(&(level, index)) = self.sections.last() {
            if level < minimum_level {
                break;
            }
            self.sections.pop();
            let (chunk, slot) = entry_slot(index);
            self.document.chunks[chunk][slot].end = end;
        }
    }
}

struct Block {
    kind: Kind,
    heading: Option<Heading>,
    range: Range<usize>,
}

impl Block {
    fn new(tag: &Tag<'_>, source: &str, mut range: Range<usize>) -> Self {
        let (kind, heading) = match tag {
            Tag::Heading { level, .. } => (
                Kind::Section,
                Some(Heading {
                    level: *level as u8,
                    title: String::new(),
                }),
            ),
            Tag::Paragraph => (Kind::Paragraph, None),
            Tag::List(_) => (Kind::List, None),
            Tag::Table(_) => (Kind::Table, None),
            Tag::CodeBlock(_) => (Kind::Code, None),
            Tag::BlockQuote(_) => (Kind::Quote, None),
            Tag::HtmlBlock => (Kind::Html, None),
            Tag::FootnoteDefinition(_) => (Kind::Footnote, None),
            _ => (Kind::Block, None),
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
    use super::{Document, ENTRIES_PER_CHUNK};
    use crate::knowledge::INTERRUPTED;
    use std::cell::Cell;

    #[test]
    fn outline_pages_preserve_selectors_across_chunks() -> Result<(), &'static str> {
        let headings = 2 * ENTRIES_PER_CHUNK;
        let text = "#\n".repeat(headings);
        let document = Document::parse(&text, &|| false)?;

        let (items, next) = document.page(ENTRIES_PER_CHUNK - 1, 2)?;
        let selectors: Vec<_> = items.iter().map(|item| item.selector.as_str()).collect();
        let first = format!("section:{}", ENTRIES_PER_CHUNK - 1);
        let second = format!("section:{ENTRIES_PER_CHUNK}");
        assert_eq!(selectors, [first.as_str(), second.as_str()]);
        assert_eq!(next, Some(ENTRIES_PER_CHUNK + 1));

        let (items, next) = document.page(headings, 2)?;
        assert!(items.is_empty());
        assert_eq!(next, None);
        Ok(())
    }

    #[test]
    fn dense_inline_events_use_bounded_cancellation_polling() -> Result<(), &'static str> {
        let text = "**x** ".repeat(1024);
        let event_count = pulldown_cmark::Parser::new(&text).count();
        let polls = Cell::new(0);
        let document = Document::parse(&text, &|| {
            polls.set(polls.get() + 1);
            false
        })?;

        assert_eq!(document.len, 1);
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
