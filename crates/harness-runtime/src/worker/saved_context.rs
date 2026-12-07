//! Project large saved fetches before their first delivery to the model.
//! The authoritative event and its payload are not changed.

use crate::{gateway::SEARCH_CONTEXT, model::TurnToolDefinition};
use harness_store::{ContextRecord, Error, Store};
use serde_json::{json, Value};

const INLINE_BYTES: usize = 4_096;
const EXCERPT_BYTES: usize = 1_800;
const MAX_SAVED_BYTES: u32 = 65_536;

pub(super) fn project(
    store: &Store,
    session: &str,
    tools: &[TurnToolDefinition],
    record: &mut ContextRecord,
) -> Result<(), Error> {
    if record.kind != "tool_result"
        || (!record.truncated && record.bytes.len() <= INLINE_BYTES)
        || !tools
            .iter()
            .any(|tool| tool.name == SEARCH_CONTEXT.name && tool.version == SEARCH_CONTEXT.version)
    {
        return Ok(());
    }
    let Some(saved) = store.tool_result_page(
        session,
        SEARCH_CONTEXT.name,
        record.sequence,
        0,
        MAX_SAVED_BYTES,
    )?
    else {
        return Ok(());
    };
    if saved.tool != "web.fetch" || saved.state != "succeeded" || saved.size > MAX_SAVED_BYTES {
        return Ok(());
    }
    if let Some(card) = source_card(record.sequence, &saved.bytes) {
        record.bytes = card;
        // This is a complete source card, not a clipped JSON record.
        record.truncated = false;
    }
    Ok(())
}

fn source_card(sequence: i64, bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() <= INLINE_BYTES {
        return None;
    }
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let text = value["text"].as_str()?;
    let mut end = text.len().min(EXCERPT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let headings: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with('#'))
        .filter(|line| line.len() <= 180)
        .take(16)
        .collect();
    let card = json!({
        "source": "web",
        "sequence": sequence,
        "projection": "saved_context",
        "source_text_bytes": text.len(),
        "truncated": value["truncated"] != false,
        "excerpt": &text[..end],
        "headings": headings,
        "retrieval": "Use session.search_context with this sequence and specific keywords for exact excerpts, or session.tool_result for the original saved output. Omitted text is not evidence of absence."
    });
    let encoded = serde_json::to_vec(&card).ok()?;
    (encoded.len() < bytes.len()).then_some(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_is_stable_and_distinguishes_projection_from_source_truncation(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let raw = json!({"source":"web","text":format!("# Page\n{}\n# Late section\nNEEDLE", "é".repeat(2500)), "truncated":false});
        let bytes = raw.to_string().into_bytes();
        let card = source_card(7, &bytes).ok_or("large page")?;
        assert_eq!(Some(card.clone()), source_card(7, &bytes));
        let value: Value = serde_json::from_slice(&card)?;
        assert_eq!(value["sequence"], 7);
        assert_eq!(value["truncated"], false);
        assert!(value["headings"]
            .as_array()
            .ok_or("headings")?
            .contains(&json!("# Late section")));
        assert!(!value["excerpt"]
            .as_str()
            .ok_or("excerpt")?
            .contains("NEEDLE"));
        assert!(card.len() < bytes.len());
        assert!(source_card(7, b"{\"text\":\"small\"}").is_none());
        Ok(())
    }
}
