use super::wire::Events;
use super::{
    finalize, Catalog, Choice, Completion, Error, Reply, Response, TokenUsage, WireCall,
    WireFunction, MAX_RESPONSE_BYTES,
};
use serde::Deserialize;
use std::{collections::BTreeMap, io::Read};

/// Most distinct tool calls one streamed reply may carry.
const MAX_CALLS: usize = 64;

#[derive(Deserialize)]
struct Chunk {
    id: String,
    model: String,
    choices: Vec<StreamChoice>,
    usage: Option<TokenUsage>,
}

#[derive(Deserialize)]
struct StreamChoice {
    index: u32,
    delta: Delta,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Delta {
    content: Option<String>,
    refusal: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<CallFragment>>,
}

/// A piece of one tool call. Only the first piece carries the identifier and name.
#[derive(Deserialize)]
struct CallFragment {
    #[serde(default)]
    index: u32,
    id: Option<String>,
    function: Option<FunctionFragment>,
}

#[derive(Deserialize)]
struct FunctionFragment {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct Stream {
    identity: Option<(String, String)>,
    content: String,
    calls: BTreeMap<u32, PartialCall>,
    refusal: Option<String>,
    finish_reason: Option<String>,
    usage: Option<TokenUsage>,
    draft_shown: bool,
    received: usize,
}

pub(super) fn read(
    reader: impl Read,
    catalog: &Catalog,
    on_draft: &mut dyn FnMut(&str),
) -> Result<Response, Error> {
    let mut events = Events::new(reader);
    let mut stream = Stream::default();
    loop {
        let data = events.next()?;
        if data == b"[DONE]" {
            return stream.finish(catalog);
        }
        let chunk = serde_json::from_slice(data).map_err(|_| invalid_stream())?;
        stream.update(chunk, on_draft)?;
    }
}

impl Stream {
    fn update(&mut self, chunk: Chunk, on_draft: &mut dyn FnMut(&str)) -> Result<(), Error> {
        let identity = (chunk.id, chunk.model);
        if self.identity.get_or_insert_with(|| identity.clone()) != &identity {
            return Err(invalid_stream());
        }
        match chunk.choices.as_slice() {
            [] => {}
            [choice] if choice.index == 0 && self.finish_reason.is_none() => {
                self.take_choice(choice, on_draft)?;
            }
            _ => return Err(invalid_stream()),
        }
        if let Some(usage) = chunk.usage {
            // OpenAI sends usage in a final chunk without choices. Compatible
            // gateways attach it to the chunk that finishes the only choice.
            let finished = chunk.choices.is_empty() || self.finish_reason.is_some();
            if self.usage.replace(usage).is_some() || !finished {
                return Err(invalid_stream());
            }
        }
        Ok(())
    }

    fn take_choice(
        &mut self,
        choice: &StreamChoice,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<(), Error> {
        if choice.delta.refusal.is_some() && self.refusal.is_none() {
            self.refusal = Some(String::new());
            self.clear_draft(on_draft);
        }
        if let Some(piece) = &choice.delta.content {
            self.count(piece.len())?;
            self.content.push_str(piece);
            // Text before a tool call is commentary the worker discards, so it is
            // only shown as a draft while no call has begun.
            if self.refusal.is_none() && self.calls.is_empty() {
                on_draft(&self.content);
                self.draft_shown = true;
            }
        }
        if let Some(fragments) = &choice.delta.tool_calls {
            self.clear_draft(on_draft);
            for fragment in fragments {
                self.take_fragment(fragment)?;
            }
        }
        self.finish_reason.clone_from(&choice.finish_reason);
        Ok(())
    }

    fn take_fragment(&mut self, fragment: &CallFragment) -> Result<(), Error> {
        if !self.calls.contains_key(&fragment.index) && self.calls.len() >= MAX_CALLS {
            return Err(Error::new("provider_response_size"));
        }
        let call = self.calls.entry(fragment.index).or_default();
        if let Some(id) = &fragment.id {
            call.id.clone_from(id);
        }
        let mut added = 0;
        if let Some(function) = &fragment.function {
            if let Some(name) = &function.name {
                call.name.push_str(name);
                added += name.len();
            }
            if let Some(arguments) = &function.arguments {
                call.arguments.push_str(arguments);
                added += arguments.len();
            }
        }
        self.count(added)
    }

    /// Bounds everything one reply may accumulate.
    fn count(&mut self, bytes: usize) -> Result<(), Error> {
        self.received = self.received.saturating_add(bytes);
        if self.received as u64 > MAX_RESPONSE_BYTES {
            return Err(Error::new("provider_response_size"));
        }
        Ok(())
    }

    fn clear_draft(&mut self, on_draft: &mut dyn FnMut(&str)) {
        if self.draft_shown {
            on_draft("");
            self.draft_shown = false;
        }
    }

    fn finish(self, catalog: &Catalog) -> Result<Response, Error> {
        let (id, model) = self.identity.ok_or_else(invalid_stream)?;
        let finish_reason = self.finish_reason.ok_or_else(invalid_stream)?;
        let usage = self.usage.ok_or_else(invalid_stream)?;
        let tool_calls = self
            .calls
            .into_values()
            .map(|call| WireCall {
                id: call.id,
                function: WireFunction {
                    name: call.name,
                    arguments: call.arguments,
                },
            })
            .collect::<Vec<_>>();
        finalize(
            Completion {
                id,
                model,
                choices: [Choice {
                    finish_reason,
                    message: Reply {
                        content: Some(self.content),
                        refusal: self.refusal,
                        tool_calls: Some(tool_calls),
                    },
                }],
                usage,
            },
            catalog,
        )
    }
}

fn invalid_stream() -> Error {
    Error::new("provider_stream_shape")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Content, Message, Request, Selection, TurnProposal, TurnToolDefinition, SCHEMA,
    };
    use serde_json::json;
    use std::fmt::Write as _;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn request(work_state: Option<&str>) -> Request {
        let messages = work_state
            .map(|text| Message {
                sequence: 0,
                kind: "work_state".to_owned(),
                goal_id: None,
                text: text.to_owned(),
                truncated: false,
                action_id: None,
                action_state: None,
            })
            .into_iter()
            .collect();
        Request {
            schema: SCHEMA,
            session: "s".to_owned(),
            selection: Selection {
                provider: "p".to_owned(),
                model: "m".to_owned(),
                reasoning_effort: None,
            },
            messages,
            tools: Vec::new(),
            turn_tools: vec![TurnToolDefinition {
                name: "workspace.read".to_owned(),
                version: "1".to_owned(),
                description: "Read a file.".to_owned(),
                arguments: json!({"type": "object"}),
                deferred: false,
            }],
            memory: Vec::new(),
            max_output_tokens: 1,
            response_cache: None,
        }
    }

    fn chunk(delta: &serde_json::Value, finish: Option<&str>) -> serde_json::Value {
        json!({
            "id": "completion", "model": "fixture",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]
        })
    }

    fn usage_chunk() -> serde_json::Value {
        json!({
            "id": "completion", "model": "fixture", "choices": [],
            "usage": {"prompt_tokens": 12, "completion_tokens": 7}
        })
    }

    fn events(chunks: &[serde_json::Value]) -> Result<String, std::fmt::Error> {
        let mut stream = String::new();
        for chunk in chunks {
            write!(stream, "data: {chunk}\n\n")?;
        }
        stream.push_str("data: [DONE]\n\n");
        Ok(stream)
    }

    #[test]
    fn drafts_start_at_the_first_text_delta_and_preserve_final_usage() -> TestResult {
        let stream = events(&[
            chunk(&json!({"content": "first"}), None),
            chunk(&json!({"content": " 😊!"}), None),
            chunk(&json!({}), Some("stop")),
            usage_chunk(),
        ])?;
        let catalog = Catalog::of(&request(None));
        let mut drafts = Vec::new();
        let response = read(stream.as_bytes(), &catalog, &mut |draft| {
            drafts.push(draft.to_owned());
        })?;
        assert_eq!(drafts, ["first", "first 😊!"]);
        assert_eq!(
            response.content,
            Content::Reply {
                text: "first 😊!".into()
            }
        );
        assert_eq!(response.usage.output_tokens, 7);
        Ok(())
    }

    #[test]
    fn an_unfinished_stream_is_incomplete() {
        let stream = "data: {\"id\":\"c\",\"model\":\"m\",\"choices\":[]}\n\n";
        let catalog = Catalog::of(&request(None));
        let error = read(stream.as_bytes(), &catalog, &mut |_| {}).err();
        assert_eq!(
            error.map(|error| error.code),
            Some("provider_stream_incomplete")
        );
    }

    #[test]
    fn accumulates_tool_call_fragments_into_turn_tools() -> TestResult {
        let call = |delta: serde_json::Value| chunk(&json!({"tool_calls": [delta]}), None);
        let stream = events(&[
            chunk(&json!({"content": "Looking"}), None),
            call(json!({
                "index": 0, "id": "call_a", "type": "function",
                "function": {"name": "workspace_read", "arguments": ""}
            })),
            call(json!({"index": 0, "function": {"arguments": "{\"path\":"}})),
            call(json!({
                "index": 1, "id": "call_b", "type": "function",
                "function": {"name": "workspace_read", "arguments": "{\"path\":\"b.rs\"}"}
            })),
            call(json!({"index": 0, "function": {"arguments": "\"a.rs\"}"}})),
            chunk(&json!({}), Some("tool_calls")),
            usage_chunk(),
        ])?;
        let catalog = Catalog::of(&request(None));
        let mut drafts = Vec::new();
        let response = read(stream.as_bytes(), &catalog, &mut |draft| {
            drafts.push(draft.to_owned());
        })?;
        assert_eq!(drafts, ["Looking", ""]);
        assert_eq!(
            response.content,
            Content::TurnTools {
                calls: vec![
                    TurnProposal {
                        name: "workspace.read".into(),
                        arguments: json!({"path": "a.rs"}),
                    },
                    TurnProposal {
                        name: "workspace.read".into(),
                        arguments: json!({"path": "b.rs"}),
                    },
                ]
            }
        );
        Ok(())
    }

    #[test]
    fn update_plan_with_a_tool_call_streams_into_work() -> TestResult {
        let call = |delta: serde_json::Value| chunk(&json!({"tool_calls": [delta]}), None);
        let plan = json!({"objective": "o", "findings": [], "next_step": "read"}).to_string();
        let stream = events(&[
            call(json!({
                "index": 0, "id": "call_p", "function": {"name": "update_plan", "arguments": plan}
            })),
            call(json!({
                "index": 1, "id": "call_r",
                "function": {"name": "workspace_read", "arguments": "{}"}
            })),
            chunk(&json!({}), Some("tool_calls")),
            usage_chunk(),
        ])?;
        let catalog = Catalog::of(&request(Some(r#"{"goal_proposals_available":false}"#)));
        let response = read(stream.as_bytes(), &catalog, &mut |_| {})?;
        let Content::Work { progress, calls } = response.content else {
            return Err("expected a work response".into());
        };
        assert_eq!(progress.objective, "o");
        assert_eq!(calls.len(), 1);
        Ok(())
    }

    #[test]
    fn accepts_usage_on_the_finishing_chunk_only() -> TestResult {
        let finishing = |usage: bool| {
            let mut value = chunk(&json!({}), Some("stop"));
            if usage {
                value["usage"] = json!({"prompt_tokens": 11, "completion_tokens": 4});
            }
            value
        };
        let text = chunk(&json!({"content": "pong"}), None);
        let catalog = Catalog::of(&request(None));

        let gateway = events(&[text.clone(), finishing(true)])?;
        let response = read(gateway.as_bytes(), &catalog, &mut |_| {})?;
        assert_eq!(
            response.content,
            Content::Reply {
                text: "pong".into()
            }
        );
        assert_eq!(response.usage.output_tokens, 4);

        let mut early_text = text;
        early_text["usage"] = json!({"prompt_tokens": 11, "completion_tokens": 4});
        let early = events(&[early_text, finishing(false)])?;
        assert_eq!(
            read(early.as_bytes(), &catalog, &mut |_| {})
                .err()
                .map(|error| error.code),
            Some("provider_stream_shape")
        );
        Ok(())
    }

    #[test]
    fn a_refusal_clears_the_draft_and_blocks() -> TestResult {
        let stream = events(&[
            chunk(&json!({"content": "I"}), None),
            chunk(&json!({"refusal": "cannot"}), None),
            chunk(&json!({}), Some("stop")),
            usage_chunk(),
        ])?;
        let catalog = Catalog::of(&request(None));
        let mut drafts = Vec::new();
        let response = read(stream.as_bytes(), &catalog, &mut |draft| {
            drafts.push(draft.to_owned());
        })?;
        assert_eq!(drafts, ["I", ""]);
        assert_eq!(response.content, Content::Blocked);
        Ok(())
    }
}
