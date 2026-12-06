use super::{catalog, wire, Content, Error, Provider, Request, Response, Selection, Usage, SCHEMA};
use serde::Deserialize;
use serde_json::json;
use std::{io::Read, time::Duration};

const ENDPOINT: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";
const PROVIDER: &str = "anthropic-messages-v1";

/// Adapter for Anthropic's native Messages API.
pub struct Anthropic {
    selection: Selection,
    credential: String,
    endpoint: String,
    prompt: String,
    agent: ureq::Agent,
}

impl Anthropic {
    /// Selects a model and optional Messages endpoint for the authorized account.
    /// # Errors
    /// Rejects missing credentials, an empty model name, or an invalid endpoint.
    pub fn configured(
        model: impl Into<String>,
        credential: impl Into<String>,
        endpoint: Option<&str>,
        instructions: &str,
    ) -> Result<Self, Error> {
        let model = model.into();
        let credential = credential.into();
        if model.trim().is_empty() || !wire::valid_credential(&credential) {
            return Err(wire::invalid_configuration());
        }
        let endpoint = wire::endpoint(endpoint.unwrap_or(ENDPOINT))?;
        let prompt = wire::prompt(instructions);
        let selection = Selection {
            provider: wire::revision(PROVIDER, &endpoint, &prompt),
            model,
        };
        let agent = ureq::AgentBuilder::new().redirects(0).build();
        Ok(Self {
            selection,
            credential,
            endpoint,
            prompt,
            agent,
        })
    }

    fn send(
        &self,
        request: &Request,
        timeout: Duration,
        stream: bool,
    ) -> Result<ureq::Response, Error> {
        if request.schema != SCHEMA || request.selection != self.selection {
            return Err(Error {
                code: "provider_request_mismatch",
            });
        }
        let context = serde_json::to_string(request).map_err(|_| Error {
            code: "provider_request_encoding",
        })?;
        let payload = json!({
            "model": self.selection.model,
            "system": wire::instructions(&self.prompt, request),
            "messages": [{"role": "user", "content": context}],
            "max_tokens": request.max_output_tokens,
            "stream": stream,
        });
        let bytes = serde_json::to_vec(&payload).map_err(|_| Error {
            code: "provider_request_encoding",
        })?;
        let response = self
            .agent
            .post(&self.endpoint)
            .timeout(timeout)
            .set("x-api-key", &self.credential)
            .set("anthropic-version", API_VERSION)
            .set("content-type", "application/json")
            .send_bytes(&bytes)
            .map_err(wire::http_error)?;
        if response.status() != 200 {
            return Err(Error {
                code: "provider_http_status",
            });
        }
        Ok(response)
    }
}

impl Provider for Anthropic {
    fn selection(&self) -> Selection {
        self.selection.clone()
    }

    fn estimate_input_tokens(&self, request: &Request) -> Option<u32> {
        wire::estimate_input(&self.prompt, request)
    }

    fn context_window(&self) -> Option<u32> {
        catalog::limits(&self.selection.model).map(|known| known.context_window)
    }

    fn max_output_tokens(&self) -> Option<u32> {
        catalog::limits(&self.selection.model).map(|known| known.max_output_tokens)
    }

    fn complete(&mut self, request: &Request, timeout: Duration) -> Result<Response, Error> {
        let response = self.send(request, timeout, false)?;
        let bytes = wire::response_bytes(response.into_reader())?;
        let message: Message = serde_json::from_slice(&bytes).map_err(|_| invalid_response())?;
        let mut text = String::new();
        for block in message.content {
            block.append(&mut text)?;
        }
        finalize(
            message.id,
            message.model,
            message
                .stop_reason
                .as_deref()
                .ok_or_else(invalid_response)?,
            message.usage.into(),
            &text,
        )
    }

    fn complete_with_progress(
        &mut self,
        request: &Request,
        timeout: Duration,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        let response = self.send(request, timeout, true)?;
        read_stream(response.into_reader(), on_draft)
    }
}

#[derive(Deserialize)]
struct Message {
    id: String,
    model: String,
    content: Vec<Block>,
    stop_reason: Option<String>,
    usage: TokenUsage,
}

#[derive(Deserialize)]
struct TokenUsage {
    #[serde(rename = "input_tokens")]
    input: u32,
    #[serde(rename = "output_tokens")]
    output: u32,
    #[serde(default, rename = "cache_creation_input_tokens")]
    cache_creation: Option<u32>,
    #[serde(default, rename = "cache_read_input_tokens")]
    cache_read: Option<u32>,
}

impl From<TokenUsage> for Usage {
    fn from(usage: TokenUsage) -> Self {
        Self {
            input_tokens: usage
                .input
                .saturating_add(usage.cache_creation.unwrap_or_default())
                .saturating_add(usage.cache_read.unwrap_or_default()),
            output_tokens: usage.output,
            cached_input_tokens: usage.cache_read.unwrap_or_default(),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Text {
        text: String,
    },
    #[serde(other)]
    Unsupported,
}

impl Block {
    fn append(self, output: &mut String) -> Result<(), Error> {
        match self {
            Self::Text { text } => {
                output.push_str(&text);
                if output.len() as u64 > wire::MAX_RESPONSE_BYTES {
                    return Err(Error {
                        code: "provider_response_size",
                    });
                }
                Ok(())
            }
            Self::Unsupported => Err(invalid_response()),
        }
    }
}

fn finalize(
    id: String,
    model: String,
    reason: &str,
    usage: Usage,
    text: &str,
) -> Result<Response, Error> {
    let content = match reason {
        "max_tokens" => Content::Limit,
        "model_context_window_exceeded" => {
            return Err(Error {
                code: "provider_context_overflow",
            })
        }
        "refusal" => Content::Blocked,
        "end_turn" | "stop_sequence" => wire::content(text)?,
        _ => {
            return Err(Error {
                code: "provider_finish_reason",
            })
        }
    };
    Ok(Response {
        schema: SCHEMA,
        request_id: id,
        model,
        content,
        usage,
    })
}

fn invalid_response() -> Error {
    Error {
        code: "provider_response_shape",
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    MessageStart {
        message: Message,
    },
    ContentBlockStart {
        index: usize,
        content_block: Block,
    },
    ContentBlockDelta {
        index: usize,
        delta: Delta,
    },
    ContentBlockStop {
        index: usize,
    },
    MessageDelta {
        delta: Finish,
        usage: OutputUsage,
    },
    MessageStop,
    Ping,
    Error,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Delta {
    TextDelta {
        text: String,
    },
    #[serde(other)]
    Unsupported,
}

#[derive(Deserialize)]
struct Finish {
    stop_reason: String,
}

#[derive(Deserialize)]
struct OutputUsage {
    output_tokens: u32,
}

#[derive(Default)]
struct Stream {
    message: Option<Message>,
    active_block: Option<usize>,
    next_block: usize,
    text: String,
    previous_draft: String,
}

impl Stream {
    fn accept(&mut self, event: Event, on_draft: &mut dyn FnMut(&str)) -> Result<bool, Error> {
        match event {
            Event::MessageStart { message }
                if self.message.is_none()
                    && message.content.is_empty()
                    && message.stop_reason.is_none() =>
            {
                self.message = Some(message);
            }
            Event::ContentBlockStart {
                index,
                content_block,
            } if self.can_receive() && self.active_block.is_none() && index == self.next_block => {
                content_block.append(&mut self.text)?;
                self.active_block = Some(index);
            }
            Event::ContentBlockDelta {
                index,
                delta: Delta::TextDelta { text },
            } if self.active_block == Some(index) => {
                Block::Text { text }.append(&mut self.text)?;
                if let Some(draft) = wire::reply_prefix(&self.text) {
                    if draft != self.previous_draft {
                        on_draft(&draft);
                        self.previous_draft = draft;
                    }
                }
            }
            Event::ContentBlockStop { index } if self.active_block == Some(index) => {
                self.active_block = None;
                self.next_block += 1;
            }
            Event::MessageDelta { delta, usage } if self.active_block.is_none() => {
                let message = self.message.as_mut().ok_or_else(invalid_response)?;
                if message.stop_reason.replace(delta.stop_reason).is_some() {
                    return Err(invalid_response());
                }
                message.usage.output = usage.output_tokens;
            }
            Event::MessageStop => return Ok(true),
            Event::Ping | Event::Unknown => {}
            Event::Error => {
                return Err(Error {
                    code: "provider_stream_error",
                })
            }
            _ => return Err(invalid_response()),
        }
        Ok(false)
    }

    fn can_receive(&self) -> bool {
        self.message
            .as_ref()
            .is_some_and(|message| message.stop_reason.is_none())
    }

    fn finish(self) -> Result<Response, Error> {
        if self.active_block.is_some() {
            return Err(invalid_response());
        }
        let message = self.message.ok_or_else(invalid_response)?;
        finalize(
            message.id,
            message.model,
            message
                .stop_reason
                .as_deref()
                .ok_or_else(invalid_response)?,
            message.usage.into(),
            &self.text,
        )
    }
}

fn read_stream(reader: impl Read, on_draft: &mut dyn FnMut(&str)) -> Result<Response, Error> {
    let mut events = wire::Events::new(reader);
    let mut stream = Stream::default();
    loop {
        let event = serde_json::from_slice(events.next()?).map_err(|_| invalid_response())?;
        if stream.accept(event, on_draft)? {
            return stream.finish();
        }
    }
}
