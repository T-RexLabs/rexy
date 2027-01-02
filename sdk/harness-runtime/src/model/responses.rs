use super::{
    catalog,
    native::{self, Catalog, NativeCall, NativeMessage, NativeReply, NativeTool},
    routing::ClassifierEffort,
    wire, Content, Error, ModelUpdate, NativeOutput, Provider, Request, Response, ResponseCache,
    Selection, Usage, SCHEMA,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

mod continuation;
mod deadline;
use deadline::StreamDeadline;
mod websocket;

const ENDPOINT: &str = "https://api.openai.com/v1/responses";
pub(super) const PLAN_PROVIDER: &str = "chatgpt-responses-v2";
pub(super) const API_PROVIDER: &str = "openai-responses-v2";
const MAX_TEXT_BYTES: usize = 262_144;
/// Retaining opaque response history must not turn an otherwise valid response
/// into an oversized durable model record.
const MAX_NATIVE_BYTES: usize = 256 * 1024;
/// Most distinct tool calls one reply may carry.
const MAX_CALLS: usize = 64;

type AccessToken = Box<dyn FnMut(Duration) -> Result<String, Error> + Send>;

#[derive(Clone, Copy, Eq, PartialEq)]
enum ConnectionKind {
    Plan,
    OfficialApi,
    Gateway,
}

/// Streams model output from the Responses API using a key or a renewable token.
///
/// Requests use native function tools and `function_call` items, never JSON mode.
pub struct Responses {
    selection: Selection,
    endpoint: String,
    prompt: String,
    access_token: AccessToken,
    agent: ureq::Agent,
    session_connections: Vec<String>,
    kind: ConnectionKind,
    account_context_window: Option<u32>,
    reasoning_effort: Option<String>,
    reasoning_summaries: bool,
    last_wire: Option<continuation::Snapshot>,
    websocket_preferred: bool,
    websocket_disabled: bool,
    websocket: Option<websocket::Connection>,
}

impl Responses {
    /// Configures a model, verified registration identity, and renewable token source.
    ///
    /// # Errors
    ///
    /// Rejects an empty model or registration identity.
    pub fn configured(
        model: String,
        registration: &str,
        instructions: &str,
        access_token: impl FnMut(Duration) -> Result<String, Error> + Send + 'static,
    ) -> Result<Self, Error> {
        if model.trim().is_empty() || registration.is_empty() {
            return Err(wire::invalid_configuration());
        }
        let prompt = wire::native_prompt(instructions);
        let provider = wire::native_revision(
            PLAN_PROVIDER,
            ENDPOINT,
            &format!("{registration}\0{prompt}"),
        );
        Ok(Self {
            selection: Selection {
                provider,
                model,
                reasoning_effort: None,
            },
            session_connections: wire::session_connections(
                PLAN_PROVIDER,
                ENDPOINT,
                Some(registration),
                instructions,
            ),
            endpoint: ENDPOINT.to_owned(),
            prompt,
            access_token: Box::new(access_token),
            agent: wire::agent(),
            kind: ConnectionKind::Plan,
            account_context_window: None,
            reasoning_effort: None,
            reasoning_summaries: false,
            last_wire: None,
            websocket_preferred: false,
            websocket_disabled: false,
            websocket: None,
        })
    }

    /// Enables the documented API-key WebSocket transport on the official
    /// Responses endpoint. A plan token or custom gateway cannot opt in.
    /// # Errors
    /// Rejects unsupported connection types.
    pub fn with_websocket(mut self) -> Result<Self, Error> {
        if self.kind != ConnectionKind::OfficialApi || self.endpoint != ENDPOINT {
            return Err(wire::invalid_configuration());
        }
        self.websocket_preferred = true;
        Ok(self)
    }

    /// Sets the context capacity reported by the signed-in account. The API
    /// capacity is not a substitute for missing plan metadata.
    #[must_use]
    pub fn with_account_context_window(mut self, tokens: Option<u32>) -> Self {
        self.account_context_window = tokens.filter(|tokens| *tokens > 0);
        self
    }

    /// Configures the API-key Responses endpoint with a bounded output budget.
    ///
    /// # Errors
    /// Rejects a missing model or malformed API key.
    pub fn with_api_key(
        model: impl Into<String>,
        credential: impl Into<String>,
        instructions: &str,
    ) -> Result<Self, Error> {
        Self::with_api_key_at(model, credential, ENDPOINT, instructions)
    }

    /// Configures API-key authentication for a full Responses endpoint URL.
    ///
    /// The endpoint is part of the provider identity used when resuming requests.
    ///
    /// # Errors
    /// Rejects invalid model, credential, or endpoint configuration. Plain HTTP
    /// is permitted only on loopback or a private-network IP address.
    pub fn with_api_key_at(
        model: impl Into<String>,
        credential: impl Into<String>,
        endpoint: &str,
        instructions: &str,
    ) -> Result<Self, Error> {
        let model = model.into();
        let credential = credential.into();
        if model.trim().is_empty() || !wire::valid_credential(&credential) {
            return Err(wire::invalid_configuration());
        }
        let endpoint = wire::endpoint(endpoint)?;
        let prompt = wire::native_prompt(instructions);
        let provider = wire::native_revision(API_PROVIDER, &endpoint, &prompt);
        Ok(Self {
            selection: Selection {
                provider,
                model,
                reasoning_effort: None,
            },
            session_connections: wire::session_connections(
                API_PROVIDER,
                &endpoint,
                None,
                instructions,
            ),
            kind: if endpoint == ENDPOINT {
                ConnectionKind::OfficialApi
            } else {
                ConnectionKind::Gateway
            },
            endpoint,
            prompt,
            access_token: Box::new(move |_| Ok(credential.clone())),
            agent: wire::agent(),
            account_context_window: None,
            reasoning_effort: None,
            reasoning_summaries: false,
            last_wire: None,
            websocket_preferred: false,
            websocket_disabled: false,
            websocket: None,
        })
    }

    /// Bind an API-key adapter to a stable, non-secret credential source.
    ///
    /// # Errors
    /// The plan adapter already has an account registration identity.
    pub fn with_api_key_scope(mut self, scope: &str) -> Result<Self, Error> {
        if self.kind == ConnectionKind::Plan {
            return Err(wire::invalid_configuration());
        }
        wire::scope_connections(&mut self.session_connections, scope);
        self.selection.provider = wire::scoped_revision(&self.selection.provider, scope);
        Ok(self)
    }

    /// Enables public reasoning summaries for a connection that advertises support.
    #[must_use]
    pub fn with_reasoning_summaries(mut self, supported: bool) -> Self {
        self.reasoning_summaries = supported && self.kind != ConnectionKind::Gateway;
        self
    }

    /// Sets the `reasoning.effort` sent with each request, or leaves the model's default.
    ///
    /// The value is passed through, so it must be one the model accepts, such as `low`,
    /// `medium` or `high`.
    ///
    /// # Errors
    ///
    /// Rejects an empty value or one with characters other than lowercase letters,
    /// digits and hyphens.
    pub fn with_reasoning_effort(mut self, effort: Option<&str>) -> Result<Self, Error> {
        self.reasoning_effort = match effort {
            None => None,
            Some(value) if wire::valid_effort(value) => Some(value.to_owned()),
            Some(_) => return Err(wire::invalid_configuration()),
        };
        Ok(self)
    }

    fn request_effort(&self, classifier: Option<ClassifierEffort>) -> Result<Option<&str>, Error> {
        match classifier {
            None => Ok(self
                .selection
                .reasoning_effort
                .as_deref()
                .or(self.reasoning_effort.as_deref())),
            Some(ClassifierEffort::ProviderDefault) => Ok(None),
            Some(ClassifierEffort::NoReasoning)
                if self.classifier_effort() == ClassifierEffort::NoReasoning =>
            {
                Ok(Some("none"))
            }
            Some(ClassifierEffort::NoReasoning) => Err(Error::new("router_selection_changed")),
        }
    }

    /// Builds the Responses body: the stable instructions, sorted function tools and
    /// the conversation items with per-turn state last.
    ///
    /// `store` stays false: the `ChatGPT` plan endpoint requires it, and the host keeps
    /// the history itself.
    fn body(&self, request: &Request, catalog: &Catalog, reasoning_effort: Option<&str>) -> Value {
        let conversation = native::conversation(request, catalog);
        let instructions = native::prompt::system(&self.prompt, request);
        let mut input: Vec<Value> = conversation.stable.iter().flat_map(items).collect();
        let top_level = if request.response_cache.is_some() {
            input.insert(0, developer_item(&instructions));
            // The plan endpoint expects an instructions field. The reusable
            // authority text now lives in a developer message, not the tail.
            "Follow the developer instructions in the input."
        } else {
            &instructions
        };
        match request.response_cache {
            Some(ResponseCache::ExplicitPrefix) => explicit_boundaries(&mut input, false),
            Some(ResponseCache::ExplicitAppendOnly) => explicit_boundaries(&mut input, true),
            _ => {}
        }
        if !conversation.tail.is_empty() {
            input.push(user_item(&conversation.tail.join("\n\n")));
        }
        let mut body = json!({
            "model": self.selection.model,
            "instructions": top_level,
            "input": input,
            "store": false,
            "stream": true,
            "prompt_cache_key": cache_key(&request.session),
        });
        if request
            .response_cache
            .is_some_and(ResponseCache::retains_native_history)
        {
            body["include"] = json!(["reasoning.encrypted_content"]);
        }
        if matches!(
            request.response_cache,
            Some(ResponseCache::ExplicitPrefix | ResponseCache::ExplicitAppendOnly)
        ) {
            body["prompt_cache_options"] = json!({"mode": "explicit"});
        }
        if !catalog.definitions().is_empty() {
            body["tools"] = catalog.definitions().iter().map(function_tool).collect();
            body["tool_choice"] = json!("auto");
            body["parallel_tool_calls"] = json!(true);
        }
        if let Some(effort) = reasoning_effort {
            body["reasoning"] = json!({"effort": effort});
        }
        if self.reasoning_summaries
            && reasoning_effort != Some("none")
            && !request.turn_tools.is_empty()
            && !native::prompt::is_summary(request)
        {
            body["reasoning"]["summary"] = json!("auto");
        }
        if self.kind != ConnectionKind::Plan {
            body["max_output_tokens"] = json!(request.max_output_tokens);
        }
        body
    }

    fn stream(
        &mut self,
        request: &Request,
        classifier: Option<ClassifierEffort>,
        mut budget: StreamDeadline<'_>,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        if request.schema != SCHEMA || request.selection != self.selection {
            return Err(Error::new("provider_request_mismatch"));
        }
        let token = (self.access_token)(budget.remaining()?)?;
        if !wire::valid_credential(&token) {
            return Err(Error::new("provider_unauthorized"));
        }
        budget.check()?;
        let catalog = Catalog::of(request);
        let effort = self.request_effort(classifier)?;
        let body = self.body(request, &catalog, effort);
        let (mut reply, trace) = if let Some(result) =
            self.try_websocket(&body, &catalog, &token, &mut budget, on_draft)?
        {
            result
        } else {
            let mut trace = continuation::Snapshot::trace(self.last_wire.as_ref(), &body);
            let reply = self.http(&body, &catalog, &token, &mut budget, on_draft, &mut trace)?;
            (reply, trace)
        };
        reply.prompt_revision = Some(wire::prompt_revision(&self.prompt, request));
        reply.cache_trace = Some(trace);
        self.last_wire = continuation::Snapshot::of(&body, &reply);
        if request
            .response_cache
            .is_some_and(ResponseCache::retains_native_history)
        {
            if let Some(native) = &mut reply.native_output {
                native.selection = Some(self.selection.clone());
            }
        } else {
            reply.native_output = None;
        }
        Ok(reply)
    }
    fn try_websocket(
        &mut self,
        body: &Value,
        catalog: &Catalog,
        token: &str,
        budget: &mut StreamDeadline<'_>,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Option<(Response, super::CacheTrace)>, Error> {
        if !self.websocket_preferred || self.websocket_disabled || body.get("include").is_none() {
            return Ok(None);
        }
        let key = body["prompt_cache_key"].as_str().ok_or_else(shape)?;
        let mut connection = self
            .websocket
            .take()
            .filter(|connection| connection.matches(key));
        if connection.is_none() {
            if let Ok(opened) = websocket::Connection::open(
                &self.endpoint,
                token,
                key,
                budget.until().min(Instant::now() + wire::CONNECT),
            ) {
                connection = Some(opened);
            } else {
                // No request was submitted. Only then may HTTP take over.
                self.websocket_disabled = true;
                return Ok(None);
            }
        }
        let mut connection = connection.ok_or_else(shape)?;
        let result = connection.complete(body, catalog, budget, on_draft)?;
        self.websocket = Some(connection);
        Ok(Some(result))
    }

    fn http(
        &self,
        body: &Value,
        catalog: &Catalog,
        token: &str,
        budget: &mut StreamDeadline<'_>,
        on_draft: &mut dyn FnMut(&str),
        trace: &mut super::CacheTrace,
    ) -> Result<Response, Error> {
        let started = Instant::now();
        let response = self
            .agent
            .post(self.endpoint.as_str())
            .config()
            .timeout_global(Some(budget.overall_remaining()?))
            .build()
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .send(&body.to_string())
            .map_err(wire::http_error)?;
        let response = wire::checked_response(response)?;
        // ChatGPT plan responses can omit this header. The stream parser still
        // requires a well-formed response.completed event and valid reply data.
        if response.headers().contains_key("Content-Type")
            && response
                .body()
                .mime_type()
                .is_none_or(|mime| !mime.trim().eq_ignore_ascii_case("text/event-stream"))
        {
            return Err(Error::new("provider_response_format"));
        }
        let mut events = wire::Events::new(response.into_body().into_reader());
        measured_stream(
            |budget| {
                serde_json::from_slice(events.next_checked(|| budget.check())?).map_err(|_| shape())
            },
            budget,
            catalog,
            on_draft,
            started,
            trace,
        )
    }
}

/// A routing key that groups one session's requests without exposing its ID.
fn cache_key(session: &str) -> String {
    let mut hash = format!("{:x}", Sha256::digest(session.as_bytes()));
    hash.truncate(32);
    format!("rexy-{hash}")
}

fn function_tool(tool: &NativeTool) -> Value {
    json!({
        "type": "function",
        "name": tool.name,
        "description": tool.description,
        "parameters": tool.parameters,
        "strict": false,
    })
}

fn user_item(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
    })
}

fn developer_item(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "developer",
        "content": [{"type": "input_text", "text": text}],
    })
}

/// Mark complete native tool batches and user message boundaries.
/// The legacy layout marks only the most recent three ends. Append-only
/// requests keep all previous markers stable; `OpenAI` limits writes and lookup
/// to the supported subset, not by rewriting earlier input.
fn explicit_boundaries(input: &mut [Value], append_only: bool) {
    let mut eligible = Vec::new();
    for index in 0..input.len() {
        if input[index]["type"] == "function_call_output" {
            let text = input[index]["output"].take();
            input[index]["output"] = json!([{"type": "input_text", "text": text}]);
            if input
                .get(index + 1)
                .is_none_or(|next| next["type"] != "function_call_output")
            {
                eligible.push((index, "output"));
            }
        } else if input[index]["role"] == "user" {
            eligible.push((index, "content"));
        }
    }
    let count = if append_only { eligible.len() } else { 3 };
    for (index, field) in eligible
        .into_iter()
        .rev()
        .take(count)
        .chain([(0, "content")])
    {
        input[index][field][0]["prompt_cache_breakpoint"] = json!({"mode": "explicit"});
    }
}

/// Renders one conversation message as input items. A blank assistant text renders
/// no item, since the endpoint rejects empty text parts.
fn items(message: &NativeMessage) -> Vec<Value> {
    match message {
        NativeMessage::User(text) => vec![user_item(text)],
        NativeMessage::Illustrated { text, images } => {
            let mut content = vec![json!({"type": "input_text", "text": text})];
            content.extend(
                images
                    .iter()
                    .map(|url| json!({"type":"input_image", "image_url":url})),
            );
            vec![json!({"type":"message", "role":"user", "content":content})]
        }
        NativeMessage::Assistant {
            response_items: Some(items),
            ..
        } => items.clone(),
        NativeMessage::Assistant { text, calls, .. } => {
            let text = text.as_deref().filter(|text| !text.trim().is_empty());
            text.map(|text| {
                json!({
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": text}],
                })
            })
            .into_iter()
            .chain(calls.iter().map(function_call))
            .collect()
        }
        NativeMessage::ToolResult { call_id, text } => vec![json!({
            "type": "function_call_output",
            "call_id": call_id,
            "output": text,
        })],
    }
}

fn function_call(call: &NativeCall) -> Value {
    json!({
        "type": "function_call",
        "call_id": call.id,
        "name": call.name,
        "arguments": call.arguments,
    })
}

impl Provider for Responses {
    fn set_session_effort(&mut self, effort: &str) -> Result<(), Error> {
        if !wire::valid_effort(effort) {
            return Err(wire::invalid_configuration());
        }
        self.selection.reasoning_effort = Some(effort.to_owned());
        Ok(())
    }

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

    fn response_cache(&self) -> Option<ResponseCache> {
        let model = self.selection.model.as_str();
        let modern = ["gpt-6.3-", "gpt-6.2-", "gpt-6.1-", "gpt-6-", "gpt-5.6-"]
            .iter()
            .any(|prefix| model.starts_with(prefix));
        if self.kind != ConnectionKind::Plan {
            // A custom gateway's support for OpenAI-specific cache extensions
            // and encrypted reasoning cannot be inferred from its model IDs.
            if self.kind != ConnectionKind::OfficialApi {
                return None;
            }
            return Some(if modern && !self.websocket_preferred {
                ResponseCache::ExplicitAppendOnly
            } else {
                ResponseCache::AppendOnly
            });
        }
        // The plan connection rejects explicit API cache controls.
        modern.then_some(ResponseCache::AppendOnly)
    }

    fn context_window(&self) -> Option<u32> {
        if self.kind == ConnectionKind::Plan {
            self.account_context_window
        } else {
            catalog::limits(&self.selection.model).map(|known| known.context_window)
        }
    }

    fn max_output_tokens(&self) -> Option<u32> {
        catalog::limits(&self.selection.model).map(|known| known.max_output_tokens)
    }

    fn enforces_output_limit(&self) -> bool {
        self.kind != ConnectionKind::Plan
    }

    fn complete(&mut self, request: &Request, timeout: Duration) -> Result<Response, Error> {
        self.complete_with_progress(request, timeout, &mut |_| {})
    }

    fn classifier_effort(&self) -> ClassifierEffort {
        if self.kind == ConnectionKind::OfficialApi && self.selection.model == "gpt-6-luna" {
            ClassifierEffort::NoReasoning
        } else {
            ClassifierEffort::ProviderDefault
        }
    }

    fn complete_classifier(
        &mut self,
        request: &Request,
        effort: ClassifierEffort,
        timeout: Duration,
    ) -> Result<Response, Error> {
        self.stream(
            request,
            Some(effort),
            StreamDeadline::fixed(timeout),
            &mut |_| {},
        )
    }

    fn complete_with_progress(
        &mut self,
        request: &Request,
        timeout: Duration,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        self.stream(request, None, StreamDeadline::fixed(timeout), on_draft)
            .map_err(conversation_error)
    }

    fn monitors_stream_progress(&self) -> bool {
        true
    }

    fn complete_streaming(
        &mut self,
        request: &Request,
        timeout: Duration,
        ceiling: Duration,
        on_draft: &mut dyn FnMut(&str),
        check: &mut dyn FnMut() -> Result<(), Error>,
    ) -> Result<Response, Error> {
        let budget = StreamDeadline::monitored(timeout, ceiling, check);
        self.stream(request, None, budget, on_draft)
            .map_err(conversation_error)
    }
}

// Keep the existing transient failure behavior for conversation turns.
fn conversation_error(error: Error) -> Error {
    if error.code == "provider_max_output_tokens" {
        Error::new("provider_response_failed")
    } else {
        error
    }
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Event {
    #[serde(rename = "response.output_text.delta")]
    Delta { delta: String },
    #[serde(rename = "response.reasoning_summary_text.delta")]
    SummaryDelta { delta: String },
    #[serde(rename = "response.output_item.added")]
    ItemAdded { output_index: u32, item: Output },
    #[serde(rename = "response.function_call_arguments.delta")]
    ArgumentsDelta { output_index: u32, delta: String },
    #[serde(rename = "response.output_item.done")]
    ItemDone { output_index: u32, item: Output },
    #[serde(rename = "response.completed")]
    Completed { response: Completed },
    #[serde(rename = "response.failed")]
    Failed { response: Option<FailureDetails> },
    #[serde(rename = "response.incomplete")]
    Incomplete { response: Option<FailureDetails> },
    #[serde(rename = "error")]
    Error { code: Option<String> },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct FailureDetails {
    error: Option<FailureCode>,
    incomplete_details: Option<FailureCode>,
}

#[derive(Deserialize)]
struct FailureCode {
    code: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct Completed {
    id: String,
    model: String,
    #[serde(default)]
    output: Vec<Value>,
    status: String,
    usage: TokenUsage,
}

#[derive(Deserialize)]
struct TokenUsage {
    input_tokens: u32,
    output_tokens: u32,
    #[serde(default)]
    input_tokens_details: InputDetails,
    #[serde(default)]
    output_tokens_details: Option<Value>,
}

#[derive(Default, Deserialize)]
struct InputDetails {
    #[serde(default)]
    cached_tokens: Option<u32>,
    #[serde(default)]
    cache_write_tokens: Option<u32>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Output {
    #[serde(rename = "message")]
    Message {
        role: String,
        phase: Option<String>,
        #[serde(default)]
        content: Vec<MessagePart>,
    },
    #[serde(rename = "reasoning")]
    Reasoning {
        #[serde(default)]
        summary: Vec<Value>,
    },
    #[serde(rename = "function_call")]
    FunctionCall {
        call_id: String,
        name: String,
        #[serde(default)]
        arguments: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum MessagePart {
    #[serde(rename = "output_text")]
    Text { text: String },
    #[serde(rename = "refusal")]
    Refusal,
    #[serde(other)]
    Other,
}

/// What a streamed reply has accumulated so far.
#[derive(Default)]
struct Stream {
    text: String,
    /// Calls by output index, so argument fragments reach the right call.
    calls: BTreeMap<u32, NativeCall>,
    summary: String,
    messages: BTreeMap<u32, Output>,
    received: usize,
}

impl Stream {
    fn push_text(&mut self, delta: &str, on_draft: &mut dyn FnMut(&str)) -> Result<(), Error> {
        self.count(delta.len())?;
        self.text.push_str(delta);
        if !delta.is_empty() && self.calls.is_empty() {
            on_draft(&self.text);
        }
        Ok(())
    }

    fn open_call(&mut self, index: u32, item: Output) -> Result<(), Error> {
        let Output::FunctionCall {
            call_id,
            name,
            arguments,
        } = item
        else {
            return Ok(());
        };
        if !self.calls.contains_key(&index) && self.calls.len() >= MAX_CALLS {
            return Err(Error::new("provider_response_size"));
        }
        self.count(call_id.len() + name.len() + arguments.len())?;
        self.calls.insert(
            index,
            NativeCall {
                id: call_id,
                name,
                arguments,
            },
        );
        Ok(())
    }

    fn push_arguments(&mut self, index: u32, delta: &str) -> Result<(), Error> {
        self.count(delta.len())?;
        let call = self.calls.get_mut(&index).ok_or_else(shape)?;
        call.arguments.push_str(delta);
        Ok(())
    }

    /// A finished call item carries the complete arguments and replaces the fragments.
    fn close_call(&mut self, index: u32, item: Output) {
        if let (
            Output::FunctionCall {
                call_id,
                name,
                arguments,
            },
            Some(call),
        ) = (item, self.calls.get_mut(&index))
        {
            if !arguments.is_empty() {
                call.arguments = arguments;
            }
            if !call_id.is_empty() {
                call.id = call_id;
            }
            if !name.is_empty() {
                call.name = name;
            }
        }
    }

    /// Bounds everything one reply may accumulate.
    fn count(&mut self, bytes: usize) -> Result<(), Error> {
        self.received = self.received.saturating_add(bytes);
        if self.received > MAX_TEXT_BYTES {
            return Err(Error::new("provider_response_size"));
        }
        Ok(())
    }
}

/// Keep only timings and counts. Event data can contain untrusted text and opaque items.
fn measured_stream(
    mut next: impl FnMut(&mut StreamDeadline<'_>) -> Result<Event, Error>,
    budget: &mut StreamDeadline<'_>,
    catalog: &Catalog,
    on_draft: &mut dyn FnMut(&str),
    started: Instant,
    trace: &mut super::CacheTrace,
) -> Result<Response, Error> {
    let mut last = started;
    consume_events(
        || {
            let event = next(budget)
                .and_then(|event| {
                    budget.observe(&event)?;
                    Ok(event)
                })
                .map_err(|mut error| {
                    if matches!(
                        error.code,
                        "provider_deadline" | "provider_transport" | "provider_stream_incomplete"
                    ) {
                        let reason = error.detail.as_deref().unwrap_or("Stream interrupted.");
                        error.detail = Some(format!(
                            "{reason} Events received {}. Last activity {} ms ago. {}",
                            trace.stream_events,
                            last.elapsed().as_millis(),
                            budget.diagnostic()
                        ));
                    }
                    error
                })?;
            last = Instant::now();
            if trace.stream_events == 0 {
                trace.first_event_ms = u64::try_from(last.duration_since(started).as_millis()).ok();
            }
            match &event {
                Event::Delta { delta } | Event::ArgumentsDelta { delta, .. }
                    if trace.first_delta_ms.is_none() && !delta.is_empty() =>
                {
                    trace.first_delta_ms =
                        u64::try_from(last.duration_since(started).as_millis()).ok();
                }
                Event::Completed { response } => {
                    trace.cache_read_reported =
                        response.usage.input_tokens_details.cached_tokens.is_some();
                    trace.reasoning_tokens = response
                        .usage
                        .output_tokens_details
                        .as_ref()
                        .and_then(|details| details.get("reasoning_tokens"))
                        .and_then(Value::as_u64)
                        .filter(|&n| n <= u64::from(response.usage.output_tokens));
                }
                _ => {}
            }
            trace.stream_events += 1;
            Ok(event)
        },
        catalog,
        on_draft,
    )
}

#[cfg(test)]
fn read_stream(
    reader: impl std::io::Read,
    catalog: &Catalog,
    on_draft: &mut dyn FnMut(&str),
) -> Result<Response, Error> {
    let mut events = wire::Events::new(reader);
    consume_events(
        || serde_json::from_slice(events.next()?).map_err(|_| shape()),
        catalog,
        on_draft,
    )
}

fn consume_events(
    mut next: impl FnMut() -> Result<Event, Error>,
    catalog: &Catalog,
    on_draft: &mut dyn FnMut(&str),
) -> Result<Response, Error> {
    let mut stream = Stream::default();
    loop {
        match next()? {
            Event::Delta { delta } => stream.push_text(&delta, on_draft)?,
            Event::SummaryDelta { delta } => {
                let mut end = delta
                    .len()
                    .min(ModelUpdate::MAX_BYTES - stream.summary.len());
                while !delta.is_char_boundary(end) {
                    end -= 1;
                }
                stream.summary.push_str(&delta[..end]);
            }
            Event::ItemAdded { output_index, item } => {
                stream.open_call(output_index, item)?;
            }
            Event::ArgumentsDelta {
                output_index,
                delta,
            } => stream.push_arguments(output_index, &delta)?,
            Event::ItemDone { output_index, item } => match item {
                Output::Message { .. } | Output::Reasoning { .. } => {
                    stream.messages.insert(output_index, item);
                }
                _ => stream.close_call(output_index, item),
            },
            Event::Completed { response } => return response.finish(stream, catalog),
            Event::Incomplete {
                response: Some(ref details),
            } if details
                .incomplete_details
                .as_ref()
                .and_then(|details| details.reason.as_deref())
                == Some("max_output_tokens") =>
            {
                return Err(Error::new("provider_max_output_tokens"));
            }
            Event::Failed { response } | Event::Incomplete { response } => {
                let details =
                    response.and_then(|details| details.error.or(details.incomplete_details));
                return Err(stream_failure(details.as_ref().and_then(|details| {
                    details.code.as_deref().or(details.reason.as_deref())
                })));
            }
            Event::Error { code } => return Err(stream_failure(code.as_deref())),
            Event::Other => {}
        }
    }
}

fn stream_failure(code: Option<&str>) -> Error {
    Error::new(if code == Some("previous_response_not_found") {
        "provider_previous_response_missing"
    } else if wire::is_context_overflow(code) {
        "provider_context_overflow"
    } else {
        "provider_response_failed"
    })
}

/// What a completed response resolves to.
enum Outcome {
    Reply(NativeReply),
    Refused,
}

/// Prefers the response's final output list. The `ChatGPT` plan endpoint can send an
/// empty list, in which case the streamed items are the reply.
fn outcome(
    mut output: Vec<Output>,
    streamed: Stream,
    update: &mut ModelUpdate,
) -> Result<Outcome, Error> {
    let mut reply = NativeReply::default();
    let fallback = output.is_empty();
    if fallback {
        output.extend(streamed.messages.into_values());
    }
    let mut listed = false;
    for item in output {
        match item {
            Output::Reasoning { summary } => {
                for part in summary {
                    if part["type"] == "summary_text" {
                        if let Some(text) = part["text"].as_str() {
                            ModelUpdate::append(&mut update.summary, text);
                        }
                    }
                }
            }
            Output::Message {
                role,
                phase,
                content,
            } if role == "assistant" => {
                listed = true;
                let mut message = String::new();
                for part in content {
                    match part {
                        MessagePart::Text { text } => message.push_str(&text),
                        MessagePart::Refusal => return Ok(Outcome::Refused),
                        MessagePart::Other => return Err(shape()),
                    }
                }
                if phase.as_deref() == Some("commentary") {
                    ModelUpdate::append(&mut update.commentary, &message);
                } else {
                    reply.text.push_str(&message);
                }
            }
            Output::FunctionCall {
                call_id,
                name,
                arguments,
            } => {
                listed = true;
                reply.calls.push(NativeCall {
                    id: call_id,
                    name,
                    arguments,
                });
            }
            Output::Message { .. } | Output::Other => {}
        }
    }
    if update.summary.is_empty() {
        ModelUpdate::append(&mut update.summary, &streamed.summary);
    }
    if !listed {
        reply.text = streamed.text;
    }
    if fallback || !listed {
        reply.calls = streamed.calls.into_values().collect();
    }
    Ok(Outcome::Reply(reply))
}

impl Completed {
    fn native_output(items: Vec<Value>, content: &Content) -> Option<NativeOutput> {
        if items.is_empty()
            || matches!(content, Content::Blocked)
            || serde_json::to_vec(&items).ok()?.len() > MAX_NATIVE_BYTES
        {
            return None;
        }
        Some(NativeOutput {
            selection: None,
            items,
        })
    }

    fn finish(self, streamed: Stream, catalog: &Catalog) -> Result<Response, Error> {
        if self.status != "completed" {
            return Err(shape());
        }
        let parsed = self
            .output
            .iter()
            .cloned()
            .map(serde_json::from_value)
            .collect::<Result<Vec<Output>, _>>()
            .map_err(|_| shape())?;
        let mut update = ModelUpdate::default();
        let content = match outcome(parsed, streamed, &mut update)? {
            Outcome::Refused => {
                update = ModelUpdate::default();
                Content::Blocked
            }
            Outcome::Reply(ref reply)
                if reply.calls.is_empty()
                    && reply.text.trim().is_empty()
                    && !update.commentary.is_empty() =>
            {
                Content::Commentary
            }
            Outcome::Reply(reply) => {
                if reply.text.len() > MAX_TEXT_BYTES {
                    return Err(shape());
                }
                catalog.parse_with_update(reply, &mut update)?
            }
        };
        Ok(Response {
            prompt_revision: None,
            cache_trace: None,
            update,
            native_output: Self::native_output(self.output, &content),
            schema: SCHEMA,
            request_id: self.id,
            model: self.model,
            content,
            usage: Usage {
                input_tokens: self.usage.input_tokens,
                output_tokens: self.usage.output_tokens,
                cached_input_tokens: self
                    .usage
                    .input_tokens_details
                    .cached_tokens
                    .unwrap_or_default(),
                cache_write_tokens: self.usage.input_tokens_details.cache_write_tokens,
            },
        })
    }
}

fn shape() -> Error {
    Error::new("provider_output_shape")
}

#[cfg(test)]
mod tests;
