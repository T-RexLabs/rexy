//! Compare actual request items without logging their contents.

use crate::model::{CacheTrace, Response};
use serde_json::Value;
use sha2::{Digest, Sha256};

type ItemDigest = [u8; 32];

/// The completed input and output on one provider connection.
pub(super) struct Snapshot {
    key: String,
    configuration: ItemDigest,
    items: Vec<ItemDigest>,
    response_id: String,
}

fn digest(item: &Value) -> ItemDigest {
    Sha256::digest(item.to_string().as_bytes()).into()
}

fn configuration(body: &Value) -> ItemDigest {
    let mut fields = body.clone();
    if let Some(fields) = fields.as_object_mut() {
        fields.remove("input");
    }
    digest(&fields)
}

fn input_digests(body: &Value) -> Vec<ItemDigest> {
    body["input"]
        .as_array()
        .into_iter()
        .flatten()
        .map(digest)
        .collect()
}

impl Snapshot {
    /// Captures only digests of the actual prior input and returned provider items.
    pub(super) fn of(body: &Value, response: &Response) -> Option<Self> {
        let native = response.native_output.as_ref()?;
        let key = body["prompt_cache_key"].as_str()?.to_owned();
        let mut items = input_digests(body);
        items.extend(native.items.iter().map(digest));
        Some(Self {
            key,
            configuration: configuration(body),
            items,
            response_id: response.request_id.clone(),
        })
    }

    /// Reports the exact item prefix and unchanged settings for this request.
    pub(super) fn trace(previous: Option<&Self>, body: &Value) -> CacheTrace {
        let input = input_digests(body);
        let key = body["prompt_cache_key"].as_str().unwrap_or_default();
        let previous = previous.filter(|snapshot| snapshot.key == key);
        CacheTrace {
            key: key.to_owned(),
            transport: "http".to_owned(),
            incremental: false,
            first_event_ms: None,
            first_delta_ms: None,
            reasoning_tokens: None,
            cache_read_reported: false,
            stream_events: 0,
            input_items: input.len(),
            wire_bytes: body.to_string().len(),
            previous_response_id: previous.map(|snapshot| snapshot.response_id.clone()),
            previous_items: previous.map_or(0, |snapshot| snapshot.items.len()),
            matching_items: previous.map_or(0, |snapshot| {
                snapshot
                    .items
                    .iter()
                    .zip(&input)
                    .take_while(|(left, right)| left == right)
                    .count()
            }),
            same_configuration: previous
                .is_some_and(|snapshot| snapshot.configuration == configuration(body)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn traces_distinguish_full_prefix_from_affinity_key() {
        let previous = Snapshot {
            key: "session-key".to_owned(),
            configuration: configuration(&json!({"prompt_cache_key":"session-key","tools":[]})),
            items: vec![digest(&json!("input")), digest(&json!("native response"))],
            response_id: "response".to_owned(),
        };
        let exact = json!({"prompt_cache_key":"session-key","tools":[],
            "input":["input","native response","result"]});
        let trace = Snapshot::trace(Some(&previous), &exact);
        assert_eq!(trace.matching_items, 2);
        assert!(trace.same_configuration);
        let changed = json!({"prompt_cache_key":"session-key","tools":[],
            "input":["input","different response","result"]});
        assert_eq!(Snapshot::trace(Some(&previous), &changed).matching_items, 1);
        let other = json!({"prompt_cache_key":"other-session","tools":[],
            "input":["input","native response","result"]});
        assert!(Snapshot::trace(Some(&previous), &other)
            .previous_response_id
            .is_none());
    }
}
