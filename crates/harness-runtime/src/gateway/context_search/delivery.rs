//! Detect exact excerpts already supplied to the current model input or batch.

use super::super::TurnContext;
use harness_store::{ContextMatch, ContextSearch};
use serde_json::{json, Value};
use std::collections::HashMap;

const MAX_BATCH_RESULTS: u32 = 32;
const MAX_RESULT_BYTES: u32 = 65_536;

#[derive(Default)]
pub(super) struct Delivered {
    excerpts: HashMap<(i64, u32), (String, i64)>,
    inline: HashMap<i64, String>,
}

impl Delivered {
    pub(super) fn read(context: &TurnContext<'_>) -> Self {
        let mut delivered = Self::default();
        if let Ok(payload) = context
            .store
            .event_payload(context.session, context.input_sequence)
        {
            if let Ok(input) = serde_json::from_slice::<Value>(&payload) {
                if let Some(messages) = input["messages"].as_array() {
                    for message in messages {
                        delivered.record_message(message);
                    }
                }
            }
        }

        // Earlier calls in the same batch will be delivered with this one.
        // Never infer visibility from older saved history alone.
        if let Ok(recent) = context.store.recent_tool_outputs(
            context.session,
            "session.search_context",
            MAX_BATCH_RESULTS,
            MAX_RESULT_BYTES,
        ) {
            for result in recent
                .iter()
                .filter(|result| result.sequence > context.input_sequence)
            {
                if let Ok(value) = serde_json::from_slice::<Value>(&result.output) {
                    delivered.record_result(result.sequence, &value);
                }
            }
        }
        delivered
    }

    fn record_message(&mut self, message: &Value) {
        if message["kind"] != "tool_result" || message["truncated"] != false {
            return;
        }
        let (Some(sequence), Some(text)) = (message["sequence"].as_i64(), message["text"].as_str())
        else {
            return;
        };
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            self.record_result(sequence, &value);
        }
    }

    fn record_result(&mut self, sequence: i64, result: &Value) {
        if result["source"] == "web" && result["projection"].is_null() {
            if let Some(text) = result["text"].as_str() {
                self.inline.insert(sequence, text.to_owned());
            }
        }
        for excerpt in result["matches"].as_array().into_iter().flatten() {
            let (Some(source), Some(offset), Some(text)) = (
                excerpt["sequence"].as_i64(),
                excerpt["start_byte"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok()),
                excerpt["text"].as_str(),
            ) else {
                continue;
            };
            self.excerpts
                .insert((source, offset), (text.to_owned(), sequence));
        }
    }

    fn previous(&self, found: &ContextMatch) -> Option<i64> {
        if let Some((text, result)) = self.excerpts.get(&(found.sequence, found.start_byte)) {
            if text == &found.text {
                return Some(*result);
            }
        }
        let source = self.inline.get(&found.sequence)?;
        let start = usize::try_from(found.start_byte).ok()?;
        let end = start.checked_add(found.text.len())?;
        (source.get(start..end) == Some(found.text.as_str())).then_some(found.sequence)
    }
}

pub(super) fn render(result: &ContextSearch, delivered: &Delivered) -> Value {
    let matches: Vec<_> = result
        .matches
        .iter()
        .map(|found| {
            if let Some(previous) = delivered.previous(found) {
                json!({
                    "sequence":found.sequence, "tool":found.tool, "start_byte":found.start_byte,
                    "source_truncated":found.source_truncated, "already_delivered_result":previous
                })
            } else {
                json!(found)
            }
        })
        .collect();
    json!({"matches":matches,"sources_examined":result.sources_examined,"partial":result.partial})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> ContextMatch {
        ContextMatch {
            sequence: 7,
            tool: "web.fetch".into(),
            start_byte: 4,
            text: "answer".into(),
            source_truncated: false,
        }
    }

    #[test]
    fn only_exact_visible_text_is_replaced_with_a_reference() {
        let mut delivered = Delivered::default();
        delivered.record_result(
            12,
            &json!({"matches":[{"sequence":7,"start_byte":4,"text":"different"}]}),
        );
        assert_eq!(delivered.previous(&found()), None);
        delivered.record_result(
            13,
            &json!({"matches":[{"sequence":7,"start_byte":4,"already_delivered_result":12}]}),
        );
        assert_eq!(delivered.previous(&found()), None);
        delivered.record_message(&json!({"sequence":14,"kind":"tool_result","truncated":true,
            "text":json!({"matches":[{"sequence":7,"start_byte":4,"text":"answer"}]}).to_string()}));
        assert_eq!(delivered.previous(&found()), None);
        delivered.record_message(
            &json!({"sequence":15,"kind":"tool_result","truncated":false,
            "text":json!({"matches":[{"sequence":7,"start_byte":4,"text":"answer"}]}).to_string()}),
        );
        assert_eq!(delivered.previous(&found()), Some(15));
        let result = ContextSearch {
            matches: vec![found()],
            sources_examined: 1,
            partial: false,
        };
        let output = render(&result, &delivered);
        assert_eq!(output["matches"][0]["already_delivered_result"], 15);
        assert!(output["matches"][0]["text"].is_null());
        assert_eq!(
            render(&result, &Delivered::default())["matches"][0]["text"],
            "answer"
        );
    }

    #[test]
    fn searches_of_inline_sources_do_not_repeat_text() {
        let mut delivered = Delivered::default();
        delivered.record_result(
            7,
            &json!({"source":"web","text":"abc answer","truncated":false}),
        );
        assert_eq!(delivered.previous(&found()), Some(7));
    }
}
