//! Bounded lexical search of saved web observations in one session.

use crate::{Error, Store};
use rusqlite::{params, Connection};
use serde_json::Value;

const MAX_SOURCES: u16 = 64;
const CHUNK_BYTES: usize = 1_500;

struct Source {
    sequence: i64,
    tool: String,
    bytes: Vec<u8>,
}

/// An exact excerpt of the decoded text of a saved web observation.
#[derive(Debug, serde::Serialize)]
pub struct ContextMatch {
    /// Immutable result reference within the session.
    pub sequence: i64,
    /// Source capability; a search result is not a full page.
    pub tool: String,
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
         start_byte UNINDEXED, source_truncated UNINDEXED, tool UNINDEXED);",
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
    let mut insert = index.prepare("INSERT INTO excerpts VALUES (?1, ?2, ?3, ?4, ?5)")?;
    for (start, chunk) in sections(text, source.tool == "web.search") {
        let offset = u32::try_from(start).map_err(|_| Error::InvalidInput("source offset"))?;
        insert.execute(params![
            chunk,
            source.sequence,
            offset,
            truncated,
            source.tool
        ])?;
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
        "SELECT sequence, start_byte, text, source_truncated, tool FROM excerpts
         WHERE excerpts MATCH ?1 ORDER BY bm25(excerpts), sequence DESC, start_byte LIMIT ?2",
    )?;
    let rows = statement.query_map(params![expression, limit], |row| {
        Ok(ContextMatch {
            sequence: row.get(0)?,
            start_byte: row.get(1)?,
            text: row.get(2)?,
            source_truncated: row.get(3)?,
            tool: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Preserve heading boundaries, including the result boundaries of web search.
fn sections(text: &str, search: bool) -> impl Iterator<Item = (usize, &str)> {
    let mut starts = vec![0];
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let heading = line.trim_start_matches('#');
        let markdown = heading.len() != line.len() && heading.starts_with(' ');
        if offset > 0 && (markdown || (search && line.starts_with("Title: "))) {
            starts.push(offset);
        }
        offset += line.len();
    }
    starts.push(text.len());
    let ranges: Vec<_> = starts
        .windows(2)
        .map(|range| (range[0], range[1]))
        .collect();
    ranges.into_iter().flat_map(move |(start, end)| {
        chunks(&text[start..end]).map(move |(offset, chunk)| (start + offset, chunk))
    })
}

/// Split long sections on a line boundary where possible, preserving byte positions.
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
            if let Some(boundary) = remaining[..end].rfind('\n') {
                if boundary >= CHUNK_BYTES / 2 {
                    end = boundary + 1;
                }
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
