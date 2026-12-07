//! Bounded lexical search of saved public web pages in one session.

use crate::{Error, Store};
use rusqlite::{params, Connection};
use serde_json::Value;

const MAX_SOURCES: u16 = 64;
const CHUNK_BYTES: usize = 1_500;

/// An exact excerpt of the decoded text of a saved fetch.
#[derive(Debug, serde::Serialize)]
pub struct ContextMatch {
    /// Immutable result reference within the session.
    pub sequence: i64,
    /// Byte offset in the decoded source text.
    pub start_byte: u32,
    /// Exact source text, not a generated summary.
    pub text: String,
    /// The fetch itself did not acquire the complete source.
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
    /// Search successful saved web fetches, without fetching or accessing another session.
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
            "SELECT r.sequence, p.bytes FROM (SELECT e.sequence, e.payload_digest {} AND a.tool = 'web.fetch' AND a.state = 'succeeded'
             AND (?3 IS NULL OR e.sequence = ?3) ORDER BY e.sequence DESC LIMIT ?4) r JOIN payloads p ON p.digest = r.payload_digest ORDER BY r.sequence DESC",
            crate::tool_history::RESULTS,
        ))?;
        let rows = statement.query_map(
            params![session, "session.search_context", sequence, MAX_SOURCES + 1],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
        )?;
        let sources = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        search_sources(&sources, query, limit)
    }
}

fn search_sources(
    sources: &[(i64, Vec<u8>)],
    query: &str,
    limit: u32,
) -> Result<ContextSearch, Error> {
    let index = Connection::open_in_memory()?;
    index.execute_batch(
        "CREATE VIRTUAL TABLE excerpts USING fts5(text, sequence UNINDEXED,
         start_byte UNINDEXED, source_truncated UNINDEXED);",
    )?;
    let mut partial = sources.len() > usize::from(MAX_SOURCES);
    let mut examined = 0;
    for (sequence, bytes) in sources.iter().take(usize::from(MAX_SOURCES)) {
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
            partial = true;
            continue;
        };
        let Some(text) = value["text"].as_str() else {
            partial = true;
            continue;
        };
        examined += 1;
        let truncated = value["truncated"] != false;
        partial |= truncated;
        for (start, chunk) in chunks(text) {
            index.execute(
                "INSERT INTO excerpts VALUES (?1, ?2, ?3, ?4)",
                params![
                    chunk,
                    sequence,
                    u32::try_from(start).map_err(|_| Error::InvalidInput("source offset"))?,
                    truncated
                ],
            )?;
        }
    }
    let expression = query
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(16)
        .map(|word| format!("\"{word}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    let matches = if expression.is_empty() {
        Vec::new()
    } else {
        let mut statement = index.prepare(
            "SELECT sequence, start_byte, text, source_truncated FROM excerpts
             WHERE excerpts MATCH ?1 ORDER BY bm25(excerpts), sequence DESC, start_byte LIMIT ?2",
        )?;
        let rows = statement.query_map(params![expression, limit.clamp(1, 6)], |row| {
            Ok(ContextMatch {
                sequence: row.get(0)?,
                start_byte: row.get(1)?,
                text: row.get(2)?,
                source_truncated: row.get(3)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(ContextSearch {
        matches,
        sources_examined: examined,
        partial,
    })
}

/// Prefer paragraph and line boundaries but preserve exact byte positions.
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

    #[test]
    fn finds_late_exact_excerpts_and_reports_incomplete_acquisition() -> Result<(), Error> {
        let text = format!(
            "{}\n# Cache\nUse --offline to avoid network access.",
            "é\n".repeat(2500)
        );
        let sources = vec![(
            42,
            json!({"text":text,"truncated":true})
                .to_string()
                .into_bytes(),
        )];
        let result = search_sources(&sources, "--offline", 2)?;
        assert!(result.partial);
        assert_eq!(result.sources_examined, 1);
        assert_eq!(result.matches.len(), 1);
        let found = &result.matches[0];
        assert_eq!(found.sequence, 42);
        assert!(found.text.contains("--offline"));
        assert_eq!(
            found.text,
            text[found.start_byte as usize..found.start_byte as usize + found.text.len()]
        );
        Ok(())
    }
}
