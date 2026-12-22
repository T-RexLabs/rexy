use super::{
    catalog,
    native::{self, Catalog, NativeCall, NativeMessage, NativeReply, NativeTool},
    wire, Content, Error, Provider, Request, Response, Selection, Usage, SCHEMA,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{io::Read, time::Duration};

const ENDPOINT: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";
const PROVIDER: &str = "anthropic-messages-v2";
/// Most distinct tool calls one reply may carry.
const MAX_CALLS: usize = 64;

/// Adapter for Anthropic's native Messages API with native tool use.
///
/// `reasoning_effort` does not apply: extended thinking needs each earlier thinking
/// block replayed alongside its tool calls, and Rexy does not store reasoning content.
pub struct Anthropic {
    selection: Selection,
    credential: String,
    endpoint: String,
    prompt: String,
    agent: ureq::Agent,
    session_connections: Vec<String>,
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
        let prompt = wire::native_prompt(instructions);
        let selection = Selection {
            provider: wire::native_revision(PROVIDER, &endpoint, &prompt),
            model,
            reasoning_effort: None,
        };
        let agent = wire::agent();
        Ok(Self {
            selection,
            session_connections: wire::session_connections(PROVIDER, &endpoint, None, instructions),
            credential,
            endpoint,
            prompt,
            agent,
        })
    }

    /// Bind the adapter to a stable, non-secret credential source.
    #[must_use]
    pub fn with_connection_scope(mut self, scope: &str) -> Self {
        wire::scope_connections(&mut self.session_connections, scope);
        self.selection.provider = wire::scoped_revision(&self.selection.provider, scope);
        self
    }

    /// Builds the Messages body: the stable system block, sorted native tools and the
    /// conversation with per-turn state last. Cache breakpoints end the tools, the
    /// system block and the stable conversation, so the volatile tail stays outside.
    fn body(&self, request: &Request, catalog: &Catalog, stream: bool) -> Value {
        let system = native::prompt::system(&self.prompt, request);
        let conversation = native::conversation(request, catalog);
        let mut body = json!({
            "model": self.selection.model,
            "max_tokens": request.max_output_tokens,
            "stream": stream,
            "system": [{"type": "text", "text": system, "cache_control": ephemeral()}],
            "messages": messages(&conversation),
        });
        if !catalog.definitions().is_empty() {
            body["tools"] = tools(catalog.definitions());
            body["tool_choice"] = json!({"type": "auto"});
        }
        body
    }

    fn send(
        &self,
        request: &Request,
        catalog: &Catalog,
        timeout: Duration,
        stream: bool,
    ) -> Result<wire::HttpResponse, Error> {
        if !request.images.is_empty() {
            return Err(Error::new("image_input_unsupported"));
        }
        if request.schema != SCHEMA || request.selection != self.selection {
            return Err(Error::new("provider_request_mismatch"));
        }
        let bytes = serde_json::to_vec(&self.body(request, catalog, stream))
            .map_err(|_| Error::new("provider_request_encoding"))?;
        let response = self
            .agent
            .post(self.endpoint.as_str())
            .config()
            .timeout_global(Some(timeout))
            .build()
            .header("x-api-key", &self.credential)
            .header("anthropic-version", API_VERSION)
            .header("content-type", "application/json")
            .send(&bytes)
            .map_err(wire::http_error)?;
        let response = wire::checked_response(response)?;
        Ok(response)
    }
}

fn ephemeral() -> Value {
    json!({"type": "ephemeral"})
}

fn tools(definitions: &[NativeTool]) -> Value {
    let mut rendered: Vec<Value> = definitions
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "input_schema": tool.parameters,
            })
        })
        .collect();
    if let Some(last) = rendered.last_mut() {
        last["cache_control"] = ephemeral();
    }
    Value::Array(rendered)
}

/// One message of the request before it is serialized.
struct Turn {
    role: &'static str,
    content: Vec<Value>,
}

/// Renders the conversation as alternating user and assistant messages.
///
/// Anthropic rejects consecutive messages of one role and wants each `tool_result`
/// in the user message that follows its `tool_use`, so same-role content is merged.
/// The last stable block carries a cache breakpoint before the tail joins it.
fn messages(conversation: &native::Conversation) -> Vec<Value> {
    let mut turns: Vec<Turn> = Vec::new();
    for message in &conversation.stable {
        let (role, blocks) = blocks(message);
        append(&mut turns, role, blocks);
    }
    if let Some(block) = turns.last_mut().and_then(|turn| turn.content.last_mut()) {
        block["cache_control"] = ephemeral();
    }
    if !conversation.tail.is_empty() {
        append(
            &mut turns,
            "user",
            text_block(&conversation.tail.join("\n\n")),
        );
    }
    turns
        .into_iter()
        .map(|turn| json!({"role": turn.role, "content": turn.content}))
        .collect()
}

fn append(turns: &mut Vec<Turn>, role: &'static str, content: Vec<Value>) {
    if content.is_empty() {
        return;
    }
    match turns.last_mut() {
        Some(turn) if turn.role == role => turn.content.extend(content),
        _ => turns.push(Turn { role, content }),
    }
}

/// Anthropic rejects empty text blocks, so a blank text renders no block.
fn text_block(text: &str) -> Vec<Value> {
    if text.trim().is_empty() {
        Vec::new()
    } else {
        vec![json!({"type": "text", "text": text})]
    }
}

fn blocks(message: &NativeMessage) -> (&'static str, Vec<Value>) {
    match message {
        NativeMessage::User(text) | NativeMessage::Illustrated { text, .. } => {
            ("user", text_block(text))
        }
        NativeMessage::Assistant { text, calls, .. } => {
            let mut content = text_block(text.as_deref().unwrap_or_default());
            content.extend(calls.iter().map(tool_use));
            ("assistant", content)
        }
        NativeMessage::ToolResult { call_id, text } => (
            "user",
            vec![json!({"type": "tool_result", "tool_use_id": call_id, "content": text})],
        ),
    }
}

fn tool_use(call: &NativeCall) -> Value {
    let input = serde_json::from_str::<Value>(&call.arguments)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    json!({"type": "tool_use", "id": call.id, "name": call.name, "input": input})
}

impl Provider for Anthropic {
    fn session_connections(&self) -> &[String] {
        &self.session_connections
    }

    fn bind_session_connection(&mut self, identity: &str) -> bool {
        wire::bind_session(
            &mut self.selection.provider,
            &self.session_connections,
            identity,
        )
    }

    fn selection(&self) -> Selection {
        self.selection.clone()
    }

    fn estimate_input_tokens(&self, request: &Request) -> Option<u32> {
        wire::estimate_native(&self.prompt, request)
    }

    fn context_window(&self) -> Option<u32> {
        catalog::limits(&self.selection.model).map(|known| known.context_window)
    }

    fn max_output_tokens(&self) -> Option<u32> {
        catalog::limits(&self.selection.model).map(|known| known.max_output_tokens)
    }

    fn complete(&mut self, request: &Request, timeout: Duration) -> Result<Response, Error> {
        let catalog = Catalog::of(request);
        let response = self.send(request, &catalog, timeout, false)?;
        let mut reply = parse_response(
            &wire::response_bytes(response.into_body().into_reader())?,
            &catalog,
        )?;
        reply.prompt_revision = Some(wire::prompt_revision(&self.prompt, request));
        Ok(reply)
    }

    fn complete_with_progress(
        &mut self,
        request: &Request,
        timeout: Duration,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        let catalog = Catalog::of(request);
        let response = self.send(request, &catalog, timeout, true)?;
        let mut reply = read_stream(response.into_body().into_reader(), &catalog, on_draft)?;
        reply.prompt_revision = Some(wire::prompt_revision(&self.prompt, request));
        Ok(reply)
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
            cache_write_tokens: usage.cache_creation,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    #[serde(other)]
    Unsupported,
}

fn parse_response(bytes: &[u8], catalog: &Catalog) -> Result<Response, Error> {
    let message: Message = serde_json::from_slice(bytes).map_err(|_| invalid_response())?;
    let mut reply = NativeReply::default();
    for block in message.content {
        match block {
            Block::Text { text } => reply.text.push_str(&text),
            Block::ToolUse { id, name, input } => reply.calls.push(NativeCall {
                id,
                name,
                arguments: input.to_string(),
            }),
            Block::Unsupported => return Err(invalid_response()),
        }
    }
    finalize(
        message.id,
        message.model,
        message
            .stop_reason
            .as_deref()
            .ok_or_else(invalid_response)?,
        message.usage.into(),
        reply,
        catalog,
    )
}

fn finalize(
    id: String,
    model: String,
    reason: &str,
    usage: Usage,
    reply: NativeReply,
    catalog: &Catalog,
) -> Result<Response, Error> {
    let mut update = super::ModelUpdate::default();
    let content = match reason {
        "max_tokens" => Content::Limit,
        "model_context_window_exceeded" => return Err(Error::new("provider_context_overflow")),
        "refusal" => Content::Blocked,
        "end_turn" | "stop_sequence" | "tool_use" => {
            catalog.parse_with_update(reply, &mut update)?
        }
        _ => return Err(Error::new("provider_finish_reason")),
    };
    Ok(Response {
        prompt_revision: None,
        cache_trace: None,
        update,
        native_output: None,
        schema: SCHEMA,
        request_id: id,
        model,
        content,
        usage,
    })
}

fn invalid_response() -> Error {
    Error::new("provider_response_shape")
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
    #[serde(rename = "text_delta")]
    Text { text: String },
    #[serde(rename = "input_json_delta")]
    InputJson { partial_json: String },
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

/// The kind of content block a stream is currently inside.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Active {
    Text,
    Tool,
}

#[derive(Default)]
struct Stream {
    message: Option<Message>,
    active: Option<(usize, Active)>,
    next_block: usize,
    reply: NativeReply,
    received: usize,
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
            } if self.can_receive() && self.active.is_none() && index == self.next_block => {
                self.start_block(index, content_block, on_draft)?;
            }
            Event::ContentBlockDelta { index, delta } => {
                self.take_delta(index, delta, on_draft)?;
            }
            Event::ContentBlockStop { index }
                if self.active.is_some_and(|(active, _)| active == index) =>
            {
                self.stop_block();
            }
            Event::MessageDelta { delta, usage } if self.active.is_none() => {
                let message = self.message.as_mut().ok_or_else(invalid_response)?;
                if message.stop_reason.replace(delta.stop_reason).is_some() {
                    return Err(invalid_response());
                }
                message.usage.output = usage.output_tokens;
            }
            Event::MessageStop => return Ok(true),
            Event::Ping | Event::Unknown => {}
            Event::Error => return Err(Error::new("provider_stream_error")),
            _ => return Err(invalid_response()),
        }
        Ok(false)
    }

    fn start_block(
        &mut self,
        index: usize,
        block: Block,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<(), Error> {
        let kind = match block {
            Block::Text { text } => {
                self.push_text(&text, on_draft)?;
                Active::Text
            }
            Block::ToolUse { id, name, .. } => {
                if self.reply.calls.len() >= MAX_CALLS {
                    return Err(Error::new("provider_response_size"));
                }
                self.count(id.len() + name.len())?;
                self.reply.calls.push(NativeCall {
                    id,
                    name,
                    arguments: String::new(),
                });
                Active::Tool
            }
            Block::Unsupported => return Err(invalid_response()),
        };
        self.active = Some((index, kind));
        Ok(())
    }

    fn take_delta(
        &mut self,
        index: usize,
        delta: Delta,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<(), Error> {
        match (self.active, delta) {
            (Some((active, Active::Text)), Delta::Text { text }) if active == index => {
                self.push_text(&text, on_draft)
            }
            (Some((active, Active::Tool)), Delta::InputJson { partial_json })
                if active == index =>
            {
                self.count(partial_json.len())?;
                let call = self.reply.calls.last_mut().ok_or_else(invalid_response)?;
                call.arguments.push_str(&partial_json);
                Ok(())
            }
            _ => Err(invalid_response()),
        }
    }

    fn stop_block(&mut self) {
        if let (Some((_, Active::Tool)), Some(call)) = (self.active, self.reply.calls.last_mut()) {
            if call.arguments.trim().is_empty() {
                "{}".clone_into(&mut call.arguments);
            }
        }
        self.active = None;
        self.next_block += 1;
    }

    fn push_text(&mut self, text: &str, on_draft: &mut dyn FnMut(&str)) -> Result<(), Error> {
        self.count(text.len())?;
        self.reply.text.push_str(text);
        if !text.is_empty() && self.reply.calls.is_empty() {
            on_draft(&self.reply.text);
        }
        Ok(())
    }

    /// Bounds everything one reply may accumulate.
    fn count(&mut self, bytes: usize) -> Result<(), Error> {
        self.received = self.received.saturating_add(bytes);
        if self.received as u64 > wire::MAX_RESPONSE_BYTES {
            return Err(Error::new("provider_response_size"));
        }
        Ok(())
    }

    fn can_receive(&self) -> bool {
        self.message
            .as_ref()
            .is_some_and(|message| message.stop_reason.is_none())
    }

    fn finish(self, catalog: &Catalog) -> Result<Response, Error> {
        if self.active.is_some() {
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
            self.reply,
            catalog,
        )
    }
}

fn read_stream(
    reader: impl Read,
    catalog: &Catalog,
    on_draft: &mut dyn FnMut(&str),
) -> Result<Response, Error> {
    let mut events = wire::Events::new(reader);
    let mut stream = Stream::default();
    loop {
        let event = serde_json::from_slice(events.next()?).map_err(|_| invalid_response())?;
        if stream.accept(event, on_draft)? {
            return stream.finish(catalog);
        }
    }
}

#[cfg(test)]
mod tests;
