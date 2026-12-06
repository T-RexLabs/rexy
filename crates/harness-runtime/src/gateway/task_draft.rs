//! Read-only retrieval of the current model-authored proposal while qualifying or retrying.

use super::{escaped_prefix, Capability, Outcome, TurnContext, TurnTool};
use harness_store::Store;
use serde::Deserialize;
use serde_json::{json, Value};

/// The current proposal retrieval capability.
pub const SAVED_TASK_DRAFT: Capability<'static> = Capability {
    name: "session.task_draft",
    version: "1",
};

/// Reads a saved draft without admitting it or executing its rules.
pub struct SavedTaskDraft;

const PAGE_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    sequence: i64,
    #[serde(default)]
    offset: usize,
}

fn parse(arguments: &Value) -> Result<Input, &'static str> {
    let input: Input =
        serde_json::from_value(arguments.clone()).map_err(|_| "invalid_task_draft_reference")?;
    if input.sequence <= 0 {
        return Err("invalid_task_draft_reference");
    }
    Ok(input)
}

fn pending(store: &Store, session: &str) -> Result<Option<(i64, Vec<u8>)>, harness_store::Error> {
    let Some((source, _)) = store.latest_user_message(session)? else {
        return Ok(None);
    };
    if let Some(qualification) = store.pending_task_qualification(session, source)? {
        if qualification.host_owned {
            return Ok(None);
        }
        return Ok(Some((
            qualification.proposal_sequence,
            store.event_payload(session, qualification.proposal_sequence)?,
        )));
    }
    Ok(store
        .pending_task_draft(session, source)?
        .map(|draft| (draft.sequence, draft.response)))
}

impl TurnTool for SavedTaskDraft {
    fn capability(&self) -> Capability<'_> {
        SAVED_TASK_DRAFT
    }

    fn available_for(&self, store: &Store, session: &str) -> bool {
        pending(store, session).is_ok_and(|draft| draft.is_some())
    }

    fn description(&self) -> &'static str {
        "Read the current pending or rejected model-authored task draft by its advertised response sequence and byte offset. Each page holds up to 16 KiB; continue with next_offset. This is the exact saved proposal, not an accepted contract or an executable action."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object","additionalProperties":false,"required":["sequence"],
            "properties":{"sequence":{"type":"integer","minimum":1},"offset":{"type":"integer","minimum":0,"default":0}}
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        match read(context.store, context.session, arguments) {
            Ok(value) => Outcome::Succeeded(value),
            Err(code) => Outcome::Failed(code),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("task_draft_read_interrupted"))
    }
}

fn read(store: &Store, session: &str, arguments: &Value) -> Result<Value, &'static str> {
    let input = parse(arguments)?;
    let draft = pending(store, session)
        .map_err(|_| "task_draft_unavailable")?
        .filter(|(sequence, _)| *sequence == input.sequence)
        .ok_or("task_draft_unavailable")?;
    page(&draft.1, input.sequence, input.offset)
}

fn page(bytes: &[u8], sequence: i64, offset: usize) -> Result<Value, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "task_draft_unavailable")?;
    if offset > text.len() || !text.is_char_boundary(offset) {
        return Err("invalid_task_draft_offset");
    }
    let end = offset + escaped_prefix(&text[offset..], PAGE_BYTES);
    Ok(json!({
        "sequence":sequence,"text":&text[offset..end],"offset":offset,
        "next_offset":(end < text.len()).then_some(end),
        "provisional":true
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_preserve_every_byte_and_reject_invalid_offsets() -> Result<(), &'static str> {
        let text = format!("{{\"draft\":\"{}\"}}", "xé".repeat(10_000));
        let mut recovered = String::new();
        let mut offset = 0;
        let mut pages = 0;
        loop {
            let value = page(text.as_bytes(), 4, offset)?;
            pages += 1;
            recovered.push_str(value["text"].as_str().ok_or("missing page")?);
            let Some(next) = value["next_offset"].as_u64() else {
                break;
            };
            offset = usize::try_from(next).map_err(|_| "invalid offset")?;
        }
        assert_eq!(recovered, text);
        assert_eq!(pages, 2);
        assert_eq!(
            page(text.as_bytes(), 4, text.len() + 1),
            Err("invalid_task_draft_offset")
        );
        Ok(())
    }
}
