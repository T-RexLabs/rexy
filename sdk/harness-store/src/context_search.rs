//! Bounded lexical search of saved web observations in one session.

use crate::{Error, Store};
use rusqlite::{params, Connection};
use serde_json::Value;
use unicode_segmentation::UnicodeSegmentation;

const MAX_SOURCES: u16 = 64;
const CHUNK_BYTES: usize = 1_500;

struct Source {
    sequence: i64,
    tool: String,
    bytes: Vec<u8>,
}

/// A provider-formatted search hit within a saved web observation.
pub struct WebSearchHit<'a> {
    /// Title supplied with this hit.
    pub title: &'a str,
    /// Public page named in the hit header.
    pub url: &'a str,
    /// Highlight text following the header.
    pub highlights: &'a str,
}

impl<'a> WebSearchHit<'a> {
    /// Read the citation from the header before the highlights begin.
    #[must_use]
    pub fn parse(text: &'a str) -> Option<Self> {
        let (header, highlights) = text.split_once("\nHighlights:")?;
        let mut lines = header.lines();
        let title = lines.next()?.strip_prefix("Title: ")?;
        let url = lines.find_map(|line| line.strip_prefix("URL: "))?;
        if title.is_empty()
            || title.len() > 512
            || url.len() > 2_048
            || !(url.starts_with("https://") || url.starts_with("http://"))
        {
            return None;
        }
        Some(Self {
            title,
            url,
            highlights: highlights.trim(),
        })
    }
}

/// An exact excerpt of the decoded text of a saved web observation.
#[derive(Debug, serde::Serialize)]
pub struct ContextMatch {
    /// Immutable result reference within the session.
    pub sequence: i64,
    /// Source capability; a search result is not a full page.
    pub tool: String,
    /// Parent title for a recognized web search hit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Parent URL for a recognized web search hit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Byte offset in the decoded source text.
    pub start_byte: u32,
    /// Exact source text, not a generated summary.
    pub text: String,
    /// The original operation reported incomplete acquisition.
    pub source_truncated: bool,
}

/// Search results and their coverage limits.
#[derive(Debug, serde::Serialize)]
pub struct ContextSearch {
    /// Ranked matching excerpts.
    pub matches: Vec<ContextMatch>,
    /// Number of saved sources examined.
    pub sources_examined: usize,
    /// Older sources were not searched or at least one source was incomplete.
    pub partial: bool,
}

impl Store {
    /// Search successful saved web results, without fetching or accessing another session.
    ///
    /// # Errors
    /// Returns a storage error if the recorded results or index cannot be read.
    pub fn search_saved_context(
        &self,
        session: &str,
        query: &str,
        sequence: Option<i64>,
        limit: u32,
    ) -> Result<ContextSearch, Error> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT r.sequence, r.tool, p.bytes FROM (
               SELECT e.sequence, a.tool, e.payload_digest {} AND a.tool IN ('web.fetch', 'web.search')
               AND a.state = 'succeeded' AND (?3 IS NULL OR e.sequence = ?3)
               ORDER BY e.sequence DESC LIMIT ?4
             ) r JOIN payloads p ON p.digest = r.payload_digest ORDER BY r.sequence DESC",
            crate::tool_history::RESULTS,
        ))?;
        let rows = statement.query_map(
            params![session, "session.search_context", sequence, MAX_SOURCES + 1],
            |row| {
                Ok(Source {
                    sequence: row.get(0)?,
                    tool: row.get(1)?,
                    bytes: row.get(2)?,
                })
            },
        )?;
        let sources = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        search_sources(&sources, query, limit)
    }
}

fn search_sources(sources: &[Source], query: &str, limit: u32) -> Result<ContextSearch, Error> {
    let index = Connection::open_in_memory()?;
    index.execute_batch(
        "CREATE VIRTUAL TABLE excerpts USING fts5(text, sequence UNINDEXED,
         start_byte UNINDEXED, source_truncated UNINDEXED, tool UNINDEXED,
         title UNINDEXED, url UNINDEXED);",
    )?;
    let mut partial = sources.len() > usize::from(MAX_SOURCES);
    let mut examined = 0;
    for source in sources.iter().take(usize::from(MAX_SOURCES)) {
        if let Some(truncated) = index_source(&index, source)? {
            examined += 1;
            partial |= truncated;
        } else {
            partial = true;
        }
    }
    let matches = rank(&index, query, limit.clamp(1, 6))?;
    Ok(ContextSearch {
        matches,
        sources_examined: examined,
        partial,
    })
}

/// Add exact source sections to the transient index.
fn index_source(index: &Connection, source: &Source) -> Result<Option<bool>, Error> {
    let Ok(value) = serde_json::from_slice::<Value>(&source.bytes) else {
        return Ok(None);
    };
    let Some(text) = value["text"].as_str() else {
        return Ok(None);
    };
    let truncated = value["truncated"] != false;
    let search = source.tool == "web.search";
    let mut insert = index.prepare("INSERT INTO excerpts VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
    let mut hit = None;
    for (start, section) in sections(text, search) {
        if search && section.starts_with("Title: ") {
            hit = WebSearchHit::parse(section);
        }
        for (local, chunk) in chunks(section) {
            let offset =
                u32::try_from(start + local).map_err(|_| Error::InvalidInput("source offset"))?;
            insert.execute(params![
                chunk,
                source.sequence,
                offset,
                truncated,
                source.tool,
                hit.as_ref().map(|hit| hit.title),
                hit.as_ref().map(|hit| hit.url)
            ])?;
        }
    }
    Ok(Some(truncated))
}

fn rank(index: &Connection, query: &str, limit: u32) -> Result<Vec<ContextMatch>, Error> {
    let words: Vec<_> = query
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(16)
        .collect();
    if words.is_empty() {
        return Ok(Vec::new());
    }

    // A heading or exact phrase is stronger evidence of relevance than isolated words.
    let phrase = format!("\"{}\"", words.join(" "));
    let matched = matching(index, &phrase, limit)?;
    if !matched.is_empty() || words.len() == 1 {
        return Ok(matched);
    }

    let terms: Vec<_> = words.iter().map(|word| format!("\"{word}\"")).collect();
    let matched = matching(index, &terms.join(" AND "), limit)?;
    if !matched.is_empty() {
        return Ok(matched);
    }
    // Broad matches are useful for recovery, but do not fill the entire result
    // budget with weak matches that merely contain a common word.
    matching(index, &terms.join(" OR "), limit.min(2))
}

fn matching(index: &Connection, expression: &str, limit: u32) -> Result<Vec<ContextMatch>, Error> {
    let mut statement = index.prepare(
        "SELECT sequence, start_byte, text, source_truncated, tool, title, url FROM excerpts
         WHERE excerpts MATCH ?1 ORDER BY bm25(excerpts), sequence DESC, start_byte LIMIT ?2",
    )?;
    let rows = statement.query_map(params![expression, limit], |row| {
        Ok(ContextMatch {
            sequence: row.get(0)?,
            start_byte: row.get(1)?,
            text: row.get(2)?,
            source_truncated: row.get(3)?,
            tool: row.get(4)?,
            title: row.get(5)?,
            url: row.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Preserve heading boundaries, including the result boundaries of web search.
fn sections(text: &str, search: bool) -> impl Iterator<Item = (usize, &str)> {
    let mut ends = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let heading = line.trim_start_matches('#');
        let markdown = heading.len() != line.len() && heading.starts_with(' ');
        if offset > 0 && (markdown || (search && line.starts_with("Title: "))) {
            ends.push(offset);
        }
        offset += line.len();
    }
    ends.push(text.len());
    let mut start = 0;
    ends.into_iter().map(move |end| {
        let section = (start, &text[start..end]);
        start = end;
        section
    })
}

/// Prefer lines, then Unicode word boundaries. A single oversized word still
/// needs a UTF-8-safe cut to keep the returned excerpt within its byte limit.
fn chunks(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    std::iter::from_fn(move || {
        let remaining = text.get(start..)?;
        if remaining.is_empty() {
            return None;
        }
        let mut end = remaining.len().min(CHUNK_BYTES);
        while !remaining.is_char_boundary(end) {
            end -= 1;
        }
        if end < remaining.len() {
            let prefix = &remaining[..end];
            if let Some(line) = prefix.rfind('\n').filter(|line| *line >= CHUNK_BYTES / 2) {
                end = line + 1;
            } else if let Some((boundary, _)) = prefix
                .split_word_bound_indices()
                .next_back()
                .filter(|(pos, _)| *pos > 0)
            {
                end = boundary;
            }
        }
        let result = (start, &remaining[..end]);
        start += end;
        Some(result)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn source(tool: &str, text: &str, truncated: bool) -> Source {
        Source {
            sequence: 42,
            tool: tool.into(),
            bytes: json!({"text":text,"truncated":truncated})
                .to_string()
                .into_bytes(),
        }
    }

    #[test]
    fn precise_section_recovers_tail_without_common_word_matches() -> Result<(), Error> {
        let text = format!(
            "# Overview\n{}\n## Cache and recovery\nUse --offline to avoid network access.\n## Other\nOther record.",
            "Archive and review record. é\n".repeat(250)
        );
        let result = search_sources(&[source("web.fetch", &text, true)], "Cache and recovery", 4)?;
        assert!(result.partial);
        assert_eq!(result.sources_examined, 1);
        assert_eq!(result.matches.len(), 1);
        let found = &result.matches[0];
        assert_eq!(found.sequence, 42);
        assert!(found.text.contains("--offline"));
        assert!(!found.text.contains("Archive"));
        assert_eq!(
            found.text,
            text[found.start_byte as usize..found.start_byte as usize + found.text.len()]
        );
        Ok(())
    }

    #[test]
    fn a_keyword_crossing_the_byte_limit_stays_searchable() -> Result<(), Error> {
        for padding in [" ".repeat(2_995), "é—".repeat(599)] {
            let text = format!("{padding}frobnicator {}", "é ".repeat(4_000));
            let result = search_sources(&[source("web.fetch", &text, false)], "frobnicator", 3)?;
            assert!(!result.partial);
            assert_eq!(result.matches.len(), 1);
            let found = &result.matches[0];
            let start = found.start_byte as usize;
            assert_eq!(found.text, text[start..start + found.text.len()]);
            assert!(found.text.len() <= CHUNK_BYTES);
            assert!(found.text.contains("frobnicator"));
            assert!(found.url.is_none());
        }
        Ok(())
    }

    #[test]
    fn oversized_unbroken_text_keeps_exact_offsets_and_bounded_excerpts() {
        let text = "é".repeat(2_251);
        let mut next = 0;
        for (start, chunk) in chunks(&text) {
            assert_eq!(start, next);
            assert!((1..=CHUNK_BYTES).contains(&chunk.len()));
            next += chunk.len();
            assert_eq!(&text[start..next], chunk);
        }
        assert_eq!(next, text.len());
    }

    #[test]
    fn late_highlights_keep_their_own_citation() -> Result<(), Error> {
        let text = format!(
            "Title: First\nURL: https://example.com/a\nHighlights: other\nTitle: Second\nURL: https://example.com/b\nHighlights: text\n# Notes\n{} exactneedle\nTitle: Third\nHighlights: missing citation\nURL: https://example.com/untrusted\nuncitedneedle",
            "word ".repeat(800)
        );
        let sources = [source("web.search", &text, false)];
        let result = search_sources(&sources, "exactneedle", 3)?;
        assert_eq!(result.matches.len(), 1);
        let found = &result.matches[0];
        assert_eq!(found.title.as_deref(), Some("Second"));
        assert_eq!(found.url.as_deref(), Some("https://example.com/b"));
        assert!(!found.text.contains("URL:"));
        let start = found.start_byte as usize;
        assert_eq!(found.text, text[start..start + found.text.len()]);

        let uncited = search_sources(&sources, "uncitedneedle", 3)?;
        assert_eq!(uncited.matches.len(), 1);
        assert!(uncited.matches[0].url.is_none());
        Ok(())
    }

    #[test]
    fn search_highlights_are_distinguished_from_fetched_pages() -> Result<(), Error> {
        let text = "Title: First\nURL: https://example.com/first\nHighlights: other\nTitle: Second\nURL: https://example.com/second\nHighlights: exact unique answer";
        let result = search_sources(&[source("web.search", text, false)], "unique answer", 4)?;
        assert_eq!(result.matches.len(), 1);
        assert_eq!(result.matches[0].tool, "web.search");
        assert!(result.matches[0]
            .text
            .contains("https://example.com/second"));
        Ok(())
    }
}
