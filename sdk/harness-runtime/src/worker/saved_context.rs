//! Project large saved records before delivery to the model.
//! The authoritative event and its payload are not changed.

use crate::{gateway::SEARCH_CONTEXT, model::TurnToolDefinition};
use harness_store::{ContextRecord, Error, Store};
use serde_json::{json, Value};

const LARGE_PATCH_BYTES: usize = 6 * 1024;
const INLINE_FETCH_BYTES: usize = 12 * 1024;
const INLINE_SEARCH_BYTES: usize = 6 * 1024;
const EXCERPT_BYTES: usize = 1_800;
const SEARCH_HIGHLIGHT_BYTES: usize = 600;
const MAX_SAVED_BYTES: u32 = 65_536;

/// Large patch arguments already survive in the authoritative intent/result pair.
/// Drop only the redundant assistant envelope, which can include a second native
/// copy of the arguments. The provider can reconstruct the call from the pair.
pub(super) fn compact_patch_calls(session: &str, records: &mut Vec<ContextRecord>) {
    let redundant: Vec<_> = records
        .windows(3)
        .filter_map(|window| {
            let [output, intent, result] = window else {
                return None;
            };
            if output.kind != "model_output"
                || intent.kind != "tool_intent"
                || result.kind != "tool_result"
                || intent.bytes.len() <= LARGE_PATCH_BYTES
                || intent.truncated
                || result.truncated
                || result.action_state.as_deref() != Some("succeeded")
                || intent.action_id != result.action_id
                || intent.action_id.as_deref()? != format!("model:{session}:{}:0", output.sequence)
            {
                return None;
            }
            let response: crate::model::Response = serde_json::from_slice(&output.bytes).ok()?;
            let crate::model::Content::TurnTools { calls } = response.content else {
                return None;
            };
            let [call] = calls.as_slice() else {
                return None;
            };
            (call.name == "subagent.patch").then_some(output.sequence)
        })
        .collect();
    records.retain(|record| !redundant.contains(&record.sequence));
}

pub(super) fn project(
    store: &Store,
    session: &str,
    tools: &[TurnToolDefinition],
    record: &mut ContextRecord,
) -> Result<(), Error> {
    if record.kind != "tool_result"
        || (!record.truncated && record.bytes.len() <= INLINE_SEARCH_BYTES)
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
    if saved.state != "succeeded" || saved.size > MAX_SAVED_BYTES {
        return Ok(());
    }
    if let Some(card) = source_card(record.sequence, &saved.tool, &saved.bytes) {
        record.bytes = card;
        // This is a complete source card, not a clipped JSON record.
        record.truncated = false;
    }
    Ok(())
}

fn source_card(sequence: i64, tool: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    let threshold = match tool {
        "web.fetch" => INLINE_FETCH_BYTES,
        "web.search" => INLINE_SEARCH_BYTES,
        _ => return None,
    };
    if bytes.len() <= threshold {
        return None;
    }

    let value: Value = serde_json::from_slice(bytes).ok()?;
    let text = value["text"].as_str()?;
    let mut card = match tool {
        "web.fetch" => fetched_page(text),
        "web.search" => search_results(text, SEARCH_HIGHLIGHT_BYTES)?,
        _ => return None,
    };
    card["source"] = json!("web");
    card["sequence"] = json!(sequence);
    card["projection"] = json!("saved_context");
    card["source_text_bytes"] = json!(text.len());
    card["truncated"] = json!(value["truncated"] != false);
    card["retrieval"] = json!("Use session.search_context with the sequence and specific keywords for missing details, or session.tool_result for the original saved output. Omitted text is not evidence of absence.");

    let encoded = serde_json::to_vec(&card).ok()?;
    (encoded.len() < bytes.len()).then_some(encoded)
}

fn fetched_page(text: &str) -> Value {
    let headings: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with('#'))
        .filter(|line| line.len() <= 180)
        .take(16)
        .collect();
    json!({"excerpt":prefix(text, EXCERPT_BYTES), "headings":headings})
}

/// Preserve the identity of every search hit before shortening its highlights.
/// Do not shorten an unrecognized provider format; it may hide source links.
fn search_results(text: &str, highlight_limit: usize) -> Option<Value> {
    let mut starts = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with("Title: ") {
            starts.push(offset);
        }
        offset += line.len();
    }
    if starts.first() != Some(&0) || starts.len() > 8 {
        return None;
    }
    starts.push(text.len());

    let mut hits = Vec::new();
    for range in starts.windows(2) {
        let hit = &text[range[0]..range[1]];
        let harness_store::WebSearchHit {
            title,
            url,
            highlights,
        } = harness_store::WebSearchHit::parse(hit)?;
        let mut hit = json!({"title":title,"url":url});
        if highlight_limit > 0 {
            hit["highlight_excerpt"] = json!(prefix(highlights, highlight_limit));
            hit["highlights_omitted"] = json!(highlights.len() > highlight_limit);
        }
        hits.push(hit);
    }
    Some(json!({"results":hits}))
}

/// Desktop has no session history lookup tool. Keep the source identity and
/// original coverage flags, and let an explicit citation select the full record.
pub(super) fn desktop_card(tool: &str, text: &str, question: &str) -> Option<String> {
    let output: Value = serde_json::from_str(text).ok()?;
    let mut card = match tool {
        "web.fetch" | "web.search" if output["source"] == "web" => {
            let body = output["text"].as_str()?;
            let truncated = output["truncated"].as_bool()?;
            let mut web = if tool == "web.search" {
                search_results(body, 0)?
            } else {
                let header = body.split_once("\n\n")?.0;
                let url = header.lines().last()?.strip_prefix("URL: ")?;
                if !(url.starts_with("https://") || url.starts_with("http://"))
                    || question.contains(url)
                {
                    return None;
                }
                // Do not cut through a long title or URL.
                json!({"excerpt": prefix(body, 480.max(header.len()))})
            };
            web["source"] = json!("web");
            web["truncated"] = json!(truncated);
            web
        }
        "tools.execute" => program_card(&output)?,
        _ => return None,
    };
    card["omitted"] = json!("Historical content shortened. A user citation by #result restores the original. Do not infer missing details.");
    let encoded = card.to_string();
    (encoded.len() < text.len()).then_some(encoded)
}

/// Never drop a diagnostic, pending cursor or reuse provenance. Preserve
/// the child IDs, but never expand their private intermediate results.
fn program_card(output: &Value) -> Option<Value> {
    if output.as_object()?.len() != 2 {
        return None;
    }
    let reads = output["reads"].as_array()?;
    if reads.iter().any(|id| !id.is_i64()) {
        return None;
    }
    let mut card = match &output["result"] {
        Value::Array(values) => json!({"type":"array","items":values.len()}),
        Value::String(value) => json!({"type":"string","bytes":value.len()}),
        Value::Object(fields) => {
            // Keep status-bearing objects intact. Unknown structured results
            // can carry nested diagnostics or links required for attribution.
            if fields.values().any(|v| !v.is_string() && !v.is_number())
                || fields.keys().any(|key| {
                    matches!(
                        key.as_str(),
                        "warning"
                            | "error"
                            | "pending_pages"
                            | "truncated"
                            | "incomplete"
                            | "next"
                            | "status"
                    )
                })
            {
                return None;
            }
            json!({"type":"object","keys":fields.keys().collect::<Vec<_>>()})
        }
        _ => return None,
    };
    card["reads"] = json!(reads);
    Some(card)
}

fn prefix(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_program_cards_preserve_coverage_and_reuse_information() {
        let payload = "雪".repeat(900);
        let mut output = json!({"reads":[8], "result":{"data":payload}});
        let card = program_card(&output);
        assert_eq!(
            card,
            Some(json!({"type":"object","keys":["data"],"reads":[8]}))
        );
        output["result"]["status"] = json!("partial");
        assert!(program_card(&output).is_none());
        output["result"] = json!({"data":payload, "nested":{"next":1}});
        assert!(program_card(&output).is_none());
        output["result"] = json!(payload);
        assert_eq!(
            program_card(&output),
            Some(json!({"type":"string","bytes":2700,"reads":[8]}))
        );
        output["reused"] = json!(7);
        assert!(program_card(&output).is_none());
    }

    #[test]
    fn card_is_stable_and_distinguishes_projection_from_source_truncation(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let raw = json!({"source":"web","text":format!("# Page\n{}\n# Late section\nNEEDLE", "é".repeat(7500)), "truncated":false});
        let bytes = raw.to_string().into_bytes();
        let card = source_card(7, "web.fetch", &bytes).ok_or("large page")?;
        assert_eq!(Some(card.clone()), source_card(7, "web.fetch", &bytes));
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
        let medium = json!({"text":"a".repeat(7500)}).to_string();
        assert!(source_card(7, "web.fetch", medium.as_bytes()).is_none());
        Ok(())
    }

    #[test]
    fn search_card_keeps_every_link_and_bounds_highlights() -> Result<(), Box<dyn std::error::Error>>
    {
        let text = format!("Title: First\nURL: https://example.com/one\nHighlights: {}\nTitle: Second\nURL: https://example.com/two\nHighlights: late answer", "x".repeat(8000));
        let raw = json!({"source":"web","text":text,"truncated":false}).to_string();
        let card = source_card(9, "web.search", raw.as_bytes()).ok_or("search card")?;
        let value: Value = serde_json::from_slice(&card)?;
        assert_eq!(value["results"][0]["url"], "https://example.com/one");
        assert_eq!(value["results"][1]["url"], "https://example.com/two");
        assert_eq!(value["results"][0]["highlights_omitted"], true);
        assert_eq!(value["results"][1]["highlight_excerpt"], "late answer");
        assert!(search_results("unrecognized", SEARCH_HIGHLIGHT_BYTES).is_none());
        Ok(())
    }
}
