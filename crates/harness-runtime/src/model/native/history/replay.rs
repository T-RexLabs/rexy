//! Replays only complete native turns from the same provider selection.
//! The durable action ledger remains the authority for every tool result.

use super::{pair_of, Catalog, Message, NativeCall, NativeMessage, Request};
use crate::model::{Content, Response};
use serde_json::Value;
use std::collections::HashSet;

/// Correlates the original provider call IDs with the saved actions. When a call
/// was rejected, clipped, or cannot be paired, the caller reconstructs history
/// from the ordinary records instead of sending an incomplete native turn.
pub(super) fn completed_turn(
    request: &Request,
    output: &Message,
    records: &[&Message],
    catalog: &Catalog,
) -> Option<Vec<NativeMessage>> {
    if output.truncated {
        return None;
    }
    let response: Response = serde_json::from_str(&output.text).ok()?;
    let native = response.native_output?;
    if native.selection.as_ref() != Some(&request.selection) || native.items.is_empty() {
        return None;
    }
    let mut calls = Vec::new();
    let mut results = Vec::new();
    let mut ids = HashSet::new();
    let mut covered = HashSet::new();
    let mut plan = false;
    let mut action_index = 0;
    for item in &native.items {
        match item["type"].as_str()? {
            "message" if item["role"] == "assistant" => {}
            "reasoning" if item["encrypted_content"].is_string() => {}
            "function_call" => {
                let call = native_call(item)?;
                if !ids.insert(call.id.clone()) {
                    return None;
                }
                let text = if call.name == "update_plan"
                    && matches!(response.content, Content::Work { .. })
                    && !plan
                {
                    plan = true;
                    "Working notes recorded.".to_owned()
                } else {
                    let action = format!(
                        "model:{}:{}:{action_index}",
                        request.session, output.sequence
                    );
                    action_index += 1;
                    let intent = records.iter().find(|item| {
                        item.kind == "tool_intent" && item.action_id.as_deref() == Some(&action)
                    })?;
                    let pair = pair_of(intent, records, catalog)?;
                    if call.name != pair.call.name || !same_arguments(&call, &pair.call) {
                        return None;
                    }
                    covered.insert(action);
                    pair.result
                };
                results.push(NativeMessage::ToolResult {
                    call_id: call.id.clone(),
                    text,
                });
                calls.push(call);
            }
            _ => return None,
        }
    }
    if records.iter().any(|item| {
        item.action_id
            .as_ref()
            .is_none_or(|id| !covered.contains(id))
    }) {
        return None;
    }
    if !matches!(
        response.content,
        Content::Reply { .. }
            | Content::Commentary
            | Content::TurnTools { .. }
            | Content::Tools { .. }
            | Content::Work { .. }
    ) {
        return None;
    }
    let mut messages = vec![NativeMessage::Assistant {
        text: super::assistant_text(&output.text),
        calls,
        response_items: Some(native.items),
    }];
    messages.extend(results);
    Some(messages)
}

fn native_call(item: &Value) -> Option<NativeCall> {
    Some(NativeCall {
        id: item["call_id"].as_str()?.to_owned(),
        name: item["name"].as_str()?.to_owned(),
        arguments: item["arguments"].as_str()?.to_owned(),
    })
}

fn same_arguments(original: &NativeCall, reconstructed: &NativeCall) -> bool {
    let original = serde_json::from_str::<Value>(&original.arguments);
    let reconstructed = serde_json::from_str::<Value>(&reconstructed.arguments);
    matches!((original, reconstructed), (Ok(left), Ok(right)) if left == right)
}
