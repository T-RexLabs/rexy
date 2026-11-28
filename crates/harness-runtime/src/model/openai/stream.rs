use super::wire::{reply_prefix, Events};
use super::{finalize, Choice, Completion, Error, Reply, Response, TokenUsage, MAX_RESPONSE_BYTES};
use serde::Deserialize;
use std::io::Read;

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
}

#[derive(Default)]
struct Stream {
    identity: Option<(String, String)>,
    content: String,
    refusal: Option<String>,
    finish_reason: Option<String>,
    usage: Option<TokenUsage>,
    previous_draft: String,
}

pub(super) fn read(reader: impl Read, on_draft: &mut dyn FnMut(&str)) -> Result<Response, Error> {
    let mut events = Events::new(reader);
    let mut stream = Stream::default();
    loop {
        let data = events.next()?;
        if data == b"[DONE]" {
            return stream.finish();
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
                if choice.delta.refusal.is_some() && self.refusal.is_none() {
                    self.refusal = Some(String::new());
                    if !self.previous_draft.is_empty() {
                        on_draft("");
                    }
                }
                if let Some(piece) = &choice.delta.content {
                    self.content.push_str(piece);
                    if self.content.len() as u64 > MAX_RESPONSE_BYTES {
                        return Err(Error {
                            code: "provider_response_size",
                        });
                    }
                    if self.refusal.is_none() {
                        self.report(on_draft);
                    }
                }
                self.finish_reason.clone_from(&choice.finish_reason);
            }
            _ => return Err(invalid_stream()),
        }
        if let Some(usage) = chunk.usage {
            if self.usage.replace(usage).is_some() || !chunk.choices.is_empty() {
                return Err(invalid_stream());
            }
        }
        Ok(())
    }

    fn report(&mut self, on_draft: &mut dyn FnMut(&str)) {
        if let Some(text) = reply_prefix(&self.content) {
            if self.previous_draft != text {
                on_draft(&text);
                self.previous_draft = text;
            }
        }
    }

    fn finish(self) -> Result<Response, Error> {
        let (id, model) = self.identity.ok_or_else(invalid_stream)?;
        let finish_reason = self.finish_reason.ok_or_else(invalid_stream)?;
        let usage = self.usage.ok_or_else(invalid_stream)?;
        finalize(Completion {
            id,
            model,
            choices: [Choice {
                finish_reason,
                message: Reply {
                    content: Some(self.content),
                    refusal: self.refusal,
                },
            }],
            usage,
        })
    }
}

fn invalid_stream() -> Error {
    Error {
        code: "provider_stream_shape",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Content;
    use serde_json::json;
    use std::fmt::Write as _;

    #[test]
    fn emits_reply_drafts_and_preserves_final_usage() -> Result<(), Box<dyn std::error::Error>> {
        let mut stream = String::new();
        for delta in [
            "{\"finish\":\"reply\",\"text\":\"first",
            "\\uD83D",
            "\\uDE0A!\"}",
        ] {
            writeln!(
                stream,
                "data: {}\n",
                json!({
                    "id": "completion", "model": "fixture",
                    "choices": [{"index": 0, "delta": {"content": delta}}]
                })
            )?;
        }
        writeln!(
            stream,
            "data: {}\n",
            json!({
                "id": "completion", "model": "fixture",
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]
            })
        )?;
        writeln!(
            stream,
            "data: {}\n",
            json!({
                "id": "completion", "model": "fixture", "choices": [],
                "usage": {"prompt_tokens": 12, "completion_tokens": 7}
            })
        )?;
        assert_eq!(
            read(stream.as_bytes(), &mut |_| {})
                .err()
                .map(|error| error.code),
            Some("provider_stream_incomplete")
        );
        stream.push_str("data: [DONE]\r\n\r\n");
        let mut drafts = Vec::new();
        let final_response = read(stream.as_bytes(), &mut |draft| {
            drafts.push(draft.to_owned());
        })?;
        assert_eq!(drafts, ["first", "first😊!"]);
        assert_eq!(
            final_response.content,
            Content::Reply {
                text: "first😊!".into()
            }
        );
        assert_eq!(final_response.usage.output_tokens, 7);
        Ok(())
    }

    #[test]
    fn never_previews_tool_arguments() {
        assert_eq!(
            reply_prefix(r#"{"finish":"turn_tools","calls":[{"text":"hidden""#),
            None
        );
        assert_eq!(
            reply_prefix(r#"{"finish":"reply","text":"say \"yes\""#).as_deref(),
            Some("say \"yes\"")
        );
    }
}
