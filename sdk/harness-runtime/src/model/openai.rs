use super::{
    catalog,
    native::{self, Catalog, NativeCall, NativeMessage, NativeReply, NativeTool},
    wire::{self, MAX_RESPONSE_BYTES},
    Content, Error, Provider, Request, Response, Selection, Usage, SCHEMA,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

mod stream;

const ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";
pub(super) const PROVIDER: &str = "openai-chat-v4";
/// An authenticated adapter for `OpenAI` Chat Completions with native tool calling.
pub struct OpenAi {
    model: String,
    credential: String,
    provider_revision: String,
    system_prompt: String,
    endpoint: String,
    reasoning_effort: Option<String>,
    session_effort: Option<String>,
    agent: ureq::Agent,
    session_connections: Vec<String>,
}

impl OpenAi {
    /// Configures the requested model and bearer credential.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty model or invalid bearer credential.
    pub fn new(model: impl Into<String>, credential: impl Into<String>) -> Result<Self, Error> {
        Self::configured(model, credential, None, "")
    }

    /// Uses instructions selected by the trusted host.
    ///
    /// Assign a distinct provider revision to each policy. The worker compares
    /// that revision before retrying a saved request.
    ///
    /// # Errors
    ///
    /// Rejects a missing model, credential, provider revision, or prompt.
    pub fn with_system_prompt(
        model: impl Into<String>,
        credential: impl Into<String>,
        provider_revision: impl Into<String>,
        system_prompt: impl Into<String>,
    ) -> Result<Self, Error> {
        let model = model.into();
        let credential = credential.into();
        let provider_revision = provider_revision.into();
        let system_prompt = system_prompt.into();
        if model.trim().is_empty()
            || provider_revision.trim().is_empty()
            || system_prompt.trim().is_empty()
            || !wire::valid_credential(&credential)
        {
            return Err(Error::new("provider_configuration"));
        }
        let agent = wire::agent();
        Ok(Self {
            model,
            credential,
            provider_revision,
            session_connections: Vec::new(),
            system_prompt,
            endpoint: ENDPOINT.to_owned(),
            reasoning_effort: None,
            session_effort: None,
            agent,
        })
    }

    /// Selects a Chat Completions endpoint and workspace instructions.
    /// # Errors
    /// Rejects invalid credentials, configuration, or endpoint URLs.
    pub fn configured(
        model: impl Into<String>,
        credential: impl Into<String>,
        endpoint: Option<&str>,
        instructions: &str,
    ) -> Result<Self, Error> {
        let endpoint = wire::endpoint(endpoint.unwrap_or(ENDPOINT))?;
        let prompt = wire::native_prompt(instructions);
        let revision = wire::native_revision(PROVIDER, &endpoint, &prompt);
        let mut provider = Self::with_system_prompt(model, credential, revision, prompt)?;
        provider.session_connections =
            wire::session_connections(PROVIDER, &endpoint, None, instructions);
        provider.endpoint = endpoint;
        Ok(provider)
    }

    /// Bind the adapter to a stable, non-secret credential source.
    #[must_use]
    pub fn with_connection_scope(mut self, scope: &str) -> Self {
        wire::scope_connections(&mut self.session_connections, scope);
        self.provider_revision = wire::scoped_revision(&self.provider_revision, scope);
        self
    }

    /// Sets the `reasoning_effort` sent with each request, or leaves the model's default.
    ///
    /// The value is passed through, so it must be one the endpoint's model accepts, such
    /// as `low`, `medium` or `high`.
    ///
    /// # Errors
    ///
    /// Rejects an empty value or one with characters other than lowercase letters,
    /// digits and hyphens.
    pub fn with_reasoning_effort(mut self, effort: Option<&str>) -> Result<Self, Error> {
        self.reasoning_effort = match effort {
            None => None,
            Some(value) if wire::valid_effort(value) => Some(value.to_owned()),
            Some(_) => return Err(Error::new("provider_configuration")),
        };
        Ok(self)
    }

    fn complete_at(
        &self,
        endpoint: &str,
        request: &Request,
        timeout: Duration,
    ) -> Result<Response, Error> {
        let catalog = Catalog::of(request);
        let response = self.send(endpoint, request, &catalog, timeout, false)?;
        let mut reply = parse_response(
            &wire::response_bytes(response.into_body().into_reader())?,
            &catalog,
        )?;
        reply.prompt_revision = Some(wire::prompt_revision(&self.system_prompt, request));
        Ok(reply)
    }

    fn complete_stream_at(
        &self,
        endpoint: &str,
        request: &Request,
        timeout: Duration,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        let catalog = Catalog::of(request);
        let response = self.send(endpoint, request, &catalog, timeout, true)?;
        let mut reply = stream::read(response.into_body().into_reader(), &catalog, on_draft)?;
        reply.prompt_revision = Some(wire::prompt_revision(&self.system_prompt, request));
        Ok(reply)
    }

    /// Builds the Chat Completions body: stable system prompt, sorted native tools and
    /// the conversation with per-turn state last.
    fn body(&self, request: &Request, catalog: &Catalog, streaming: bool) -> Value {
        let system = native::prompt::system(&self.system_prompt, request);
        let mut messages = vec![json!({"role": "system", "content": system})];
        let conversation = native::conversation(request, catalog);
        messages.extend(conversation.stable.iter().map(chat_message));
        if !conversation.tail.is_empty() {
            messages.push(json!({"role": "user", "content": conversation.tail.join("\n\n")}));
        }
        let mut body = json!({
            "model": self.model,
            "store": false,
            "messages": messages,
            "max_completion_tokens": request.max_output_tokens,
            "prompt_cache_key": cache_key(&request.session),
        });
        if !catalog.definitions().is_empty() {
            body["tools"] = catalog.definitions().iter().map(chat_tool).collect();
            body["tool_choice"] = json!("auto");
            body["parallel_tool_calls"] = json!(true);
        }
        if let Some(effort) = self
            .session_effort
            .as_ref()
            .or(self.reasoning_effort.as_ref())
        {
            body["reasoning_effort"] = json!(effort);
        }
        if streaming {
            body["stream"] = json!(true);
            body["stream_options"] = json!({"include_usage": true});
        }
        body
    }

    fn send(
        &self,
        endpoint: &str,
        request: &Request,
        catalog: &Catalog,
        timeout: Duration,
        streaming: bool,
    ) -> Result<wire::HttpResponse, Error> {
        if request.schema != SCHEMA || request.selection != self.selection() {
            return Err(Error::new("provider_request_mismatch"));
        }
        let payload = serde_json::to_vec(&self.body(request, catalog, streaming))
            .map_err(|_| Error::new("provider_request_encoding"))?;
        let authorization = format!("Bearer {}", self.credential);
        let response = self
            .agent
            .post(endpoint)
            .config()
            .timeout_global(Some(timeout))
            .build()
            .header("Content-Type", "application/json")
            .header("Authorization", &authorization)
            .send(&payload)
            .map_err(wire::http_error)?;
        let response = wire::checked_response(response)?;
        Ok(response)
    }
}

/// A cache routing key that groups one session's requests without exposing its ID.
fn cache_key(session: &str) -> String {
    let mut hash = format!("{:x}", Sha256::digest(session.as_bytes()));
    hash.truncate(32);
    format!("rexy-{hash}")
}

fn chat_tool(tool: &NativeTool) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": tool.name,
            "description": tool.description,
            "parameters": tool.parameters,
        }
    })
}

fn chat_message(message: &NativeMessage) -> Value {
    match message {
        NativeMessage::User(text) => json!({"role": "user", "content": text}),
        NativeMessage::Illustrated { text, images } => {
            let mut content = vec![json!({"type": "text", "text": text})];
            content.extend(
                images
                    .iter()
                    .map(|url| json!({"type":"image_url", "image_url":{"url":url}})),
            );
            json!({"role":"user", "content":content})
        }
        NativeMessage::Assistant { text, calls, .. } if calls.is_empty() => {
            json!({"role": "assistant", "content": text})
        }
        NativeMessage::Assistant { text, calls, .. } => json!({
            "role": "assistant",
            "content": text,
            "tool_calls": calls.iter().map(chat_call).collect::<Vec<_>>(),
        }),
        NativeMessage::ToolResult { call_id, text } => {
            json!({"role": "tool", "tool_call_id": call_id, "content": text})
        }
    }
}

fn chat_call(call: &NativeCall) -> Value {
    json!({
        "id": call.id,
        "type": "function",
        "function": {"name": call.name, "arguments": call.arguments},
    })
}

impl Provider for OpenAi {
    fn set_session_effort(&mut self, effort: &str) -> Result<(), Error> {
        if !wire::valid_effort(effort) {
            return Err(wire::invalid_configuration());
        }
        self.session_effort = Some(effort.to_owned());
        Ok(())
    }

    fn session_connections(&self) -> &[String] {
        &self.session_connections
    }

    fn bind_session_connection(&mut self, identity: &str) -> bool {
        wire::bind_session(
            &mut self.provider_revision,
            &self.session_connections,
            identity,
        )
    }

    fn selection(&self) -> Selection {
        Selection {
            provider: self.provider_revision.clone(),
            model: self.model.clone(),
            reasoning_effort: self.session_effort.clone(),
        }
    }

    fn estimate_input_tokens(&self, request: &Request) -> Option<u32> {
        wire::estimate_native(&self.system_prompt, request)
    }

    fn context_window(&self) -> Option<u32> {
        catalog::limits(&self.model).map(|known| known.context_window)
    }

    fn max_output_tokens(&self) -> Option<u32> {
        catalog::limits(&self.model).map(|known| known.max_output_tokens)
    }

    fn complete(&mut self, request: &Request, timeout: Duration) -> Result<Response, Error> {
        self.complete_at(&self.endpoint, request, timeout)
    }

    fn complete_with_progress(
        &mut self,
        request: &Request,
        timeout: Duration,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        self.complete_stream_at(&self.endpoint, request, timeout, on_draft)
    }
}

#[derive(Deserialize)]
struct Completion {
    id: String,
    model: String,
    choices: [Choice; 1],
    usage: TokenUsage,
}

#[derive(Deserialize)]
struct Choice {
    finish_reason: String,
    message: Reply,
}

#[derive(Deserialize)]
struct Reply {
    content: Option<String>,
    refusal: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<WireCall>>,
}

#[derive(Deserialize)]
struct WireCall {
    #[serde(default)]
    id: String,
    function: WireFunction,
}

#[derive(Deserialize)]
struct WireFunction {
    name: String,
    #[serde(default)]
    arguments: String,
}

#[derive(Deserialize)]
struct TokenUsage {
    prompt_tokens: u32,
    completion_tokens: u32,
    #[serde(default)]
    prompt_tokens_details: PromptDetails,
}

#[derive(Default, Deserialize)]
struct PromptDetails {
    #[serde(default)]
    cached_tokens: u32,
}

fn parse_response(bytes: &[u8], catalog: &Catalog) -> Result<Response, Error> {
    let record: Completion =
        serde_json::from_slice(bytes).map_err(|_| Error::new("provider_response_shape"))?;
    finalize(record, catalog)
}

/// Converts the provider's message to the neutral reply the catalog parses.
fn native_reply(message: Reply) -> NativeReply {
    let calls = message
        .tool_calls
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(index, call)| NativeCall {
            id: if call.id.is_empty() {
                format!("call_{index}")
            } else {
                call.id
            },
            name: call.function.name,
            arguments: call.function.arguments,
        })
        .collect();
    NativeReply {
        text: message.content.unwrap_or_default(),
        calls,
    }
}

fn finalize(record: Completion, catalog: &Catalog) -> Result<Response, Error> {
    let [choice] = record.choices;
    let mut update = super::ModelUpdate::default();
    let content = match choice.finish_reason.as_str() {
        "length" => Content::Limit,
        "content_filter" => Content::Blocked,
        // Some gateways report "stop" for a reply that carries tool calls.
        "stop" | "tool_calls" if choice.message.refusal.is_some() => Content::Blocked,
        "stop" | "tool_calls" => {
            catalog.parse_with_update(native_reply(choice.message), &mut update)?
        }
        _ => return Err(Error::new("provider_finish_reason")),
    };
    Ok(Response {
        prompt_revision: None,
        cache_trace: None,
        update,
        native_output: None,
        schema: SCHEMA,
        request_id: record.id,
        model: record.model,
        content,
        usage: Usage {
            input_tokens: record.usage.prompt_tokens,
            output_tokens: record.usage.completion_tokens,
            cached_input_tokens: record.usage.prompt_tokens_details.cached_tokens,
            cache_write_tokens: None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Message, TurnProposal, TurnToolDefinition};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        sync::mpsc,
        thread,
    };

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

    fn accept(listener: &TcpListener) -> TestResult<TcpStream> {
        listener.set_nonblocking(true)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    // macOS hands out accepted sockets in the listener's non-blocking mode.
                    stream.set_nonblocking(false)?;
                    return Ok(stream);
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    #[test]
    fn a_known_model_reports_its_real_window_and_output_limit() -> TestResult {
        let gateway_model = OpenAi::new("openai/gpt-5.4", "fixture-key")?;
        assert_eq!(gateway_model.context_window(), Some(1_050_000));
        assert_eq!(gateway_model.max_output_tokens(), Some(128_000));
        let unknown = OpenAi::new("configured-model", "fixture-key")?;
        assert_eq!(unknown.context_window(), None);
        assert_eq!(unknown.max_output_tokens(), None);
        Ok(())
    }

    #[test]
    fn the_provider_revision_names_the_native_wire_format() -> TestResult {
        let provider = OpenAi::new("configured-model", "fixture-key")?;
        assert!(provider.selection().provider.starts_with("openai-chat-v4:"));
        Ok(())
    }

    #[test]
    fn sends_native_tools_and_reads_a_native_tool_call_from_an_http_fixture() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let server = thread::spawn(move || answer_fixture(accept(&listener)?));

        let provider = OpenAi::new("configured-model", "fixture-key")?;
        let response = provider.complete_at(
            &format!("http://{address}/v1/chat/completions"),
            &tool_request(&provider),
            Duration::from_secs(2),
        );
        server.join().map_err(|_| "HTTP fixture failed")??;
        let response = response?;
        assert_eq!(
            response.content,
            Content::TurnTools {
                calls: vec![TurnProposal {
                    name: "workspace.read".to_owned(),
                    arguments: json!({"path": "README.md"}),
                }]
            }
        );
        assert_eq!(response.usage.output_tokens, 5);
        Ok(())
    }

    #[test]
    fn a_text_reply_without_tools_reads_as_a_reply() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let server = thread::spawn(move || -> TestResult {
            let mut socket = accept(&listener)?;
            let request = read_fixture_request(&socket)?;
            assert!(request.get("tools").is_none());
            assert!(request.get("tool_choice").is_none());
            assert!(request.get("parallel_tool_calls").is_none());
            let response = json!({
                "id": "chatcmpl-test", "model": "returned-model-revision",
                "choices": [{"finish_reason": "stop", "message": {"content": "ready"}}],
                "usage": {"prompt_tokens": 15, "completion_tokens": 5}
            })
            .to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            )?;
            socket.flush()?;
            Ok(())
        });
        let provider = OpenAi::new("configured-model", "fixture-key")?;
        let response = provider.complete_at(
            &format!("http://{address}/v1/chat/completions"),
            &fixture_request(&provider),
            Duration::from_secs(2),
        );
        server.join().map_err(|_| "HTTP fixture failed")??;
        assert_eq!(
            response?.content,
            Content::Reply {
                text: "ready".to_owned()
            }
        );
        Ok(())
    }

    #[test]
    fn reports_text_before_the_http_fixture_finishes() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let (seen, notice) = mpsc::channel();
        let server = thread::spawn(move || -> TestResult {
            let mut socket = accept(&listener)?;
            let request = read_fixture_request(&socket)?;
            assert_eq!(request["stream"], true);
            assert_eq!(request["stream_options"]["include_usage"], true);
            socket.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )?;
            let chunk = |choices, usage| {
                json!({
                    "id": "chatcmpl-test", "model": "returned-model-revision", "choices": choices, "usage": usage,
                })
            };
            write!(
                socket,
                "data: {}\n\n",
                chunk(
                    json!([{"index": 0, "delta": {"content": "rea"}}]),
                    json!(null)
                )
            )?;
            socket.flush()?;
            assert_eq!(notice.recv_timeout(Duration::from_secs(2))?, "rea");
            write!(
                socket,
                "data: {}\n\n",
                chunk(
                    json!([{"index": 0, "delta": {"content": "dy"}, "finish_reason": "stop"}]),
                    json!(null)
                )
            )?;
            write!(
                socket,
                "data: {}\n\ndata: [DONE]\n\n",
                chunk(
                    json!([]),
                    json!({"prompt_tokens": 15, "completion_tokens": 5})
                )
            )?;
            socket.flush()?;
            Ok(())
        });
        let provider = OpenAi::new("configured-model", "fixture-key")?;
        let response = provider.complete_stream_at(
            &format!("http://{address}/v1/chat/completions"),
            &fixture_request(&provider),
            Duration::from_secs(3),
            &mut |draft| {
                let _ = seen.send(draft.to_owned());
            },
        );
        server
            .join()
            .map_err(|_| "streaming HTTP fixture failed")??;
        let response = response?;
        assert_eq!(
            response.content,
            Content::Reply {
                text: "ready".to_owned()
            }
        );
        assert_eq!(response.usage.output_tokens, 5);
        Ok(())
    }

    #[test]
    fn distinguishes_header_and_stream_deadlines_from_transport_errors() -> TestResult {
        for stream_started in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let address = listener.local_addr()?;
            let (release, hold) = mpsc::channel();
            let fixture = thread::spawn(move || -> TestResult {
                let mut socket = accept(&listener)?;
                read_fixture_request(&socket)?;
                if stream_started {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")?;
                    socket.flush()?;
                }
                hold.recv_timeout(Duration::from_secs(3))?;
                Ok(())
            });
            let provider = OpenAi::new("fixture-model", "fixture-key")?;
            let response = provider.complete_stream_at(
                &format!("http://{address}/v1/chat/completions"),
                &fixture_request(&provider),
                Duration::from_millis(200),
                &mut |_| {},
            );
            release.send(())?;
            fixture.join().map_err(|_| "deadline fixture failed")??;
            assert!(response.is_err_and(|error| error.code == "provider_deadline"));
        }
        Ok(())
    }

    #[test]
    fn the_body_has_native_tools_a_hashed_cache_key_and_no_json_mode() -> TestResult {
        let provider = OpenAi::new("configured-model", "fixture-key")?;
        let request = tool_request(&provider);
        let body = provider.body(&request, &Catalog::of(&request), false);
        assert!(body.get("response_format").is_none());
        assert_eq!(body["tool_choice"], "auto");
        assert_eq!(body["parallel_tool_calls"], true);
        let names: Vec<_> = body["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tool| tool["function"]["name"].as_str())
            .collect();
        assert!(names.contains(&"workspace_read"));
        let key = body["prompt_cache_key"].as_str().unwrap_or_default();
        assert!(key.starts_with("rexy-") && !key.contains("local"));
        assert!(body.get("reasoning_effort").is_none());
        assert_eq!(body["messages"][0]["role"], "system");
        Ok(())
    }

    #[test]
    fn a_configured_reasoning_effort_is_sent_and_a_malformed_one_is_rejected() -> TestResult {
        let provider =
            OpenAi::new("configured-model", "fixture-key")?.with_reasoning_effort(Some("high"))?;
        let request = fixture_request(&provider);
        let body = provider.body(&request, &Catalog::of(&request), false);
        assert_eq!(body["reasoning_effort"], "high");
        let rejected = OpenAi::new("configured-model", "fixture-key")?
            .with_reasoning_effort(Some("High; drop table"))
            .map(|_| ());
        assert_eq!(
            rejected.map_err(|error| error.code),
            Err("provider_configuration")
        );
        Ok(())
    }

    #[test]
    fn chat_completions_encodes_user_images() -> TestResult {
        let provider = OpenAi::new("configured-model", "fixture-key")?;
        let mut request = tool_request(&provider);
        assert!(request.selection.supports_images());
        let url = "data:image/png;base64,AAAA";
        request.images.insert(1, vec![url.into()]);
        let body = provider.body(&request, &Catalog::of(&request), false);
        assert_eq!(
            body["messages"][1]["content"][1],
            json!({"type":"image_url","image_url":{"url":url}})
        );
        Ok(())
    }

    fn fixture_request(provider: &OpenAi) -> Request {
        Request {
            schema: SCHEMA,
            session: "local".to_owned(),
            selection: provider.selection(),
            messages: Vec::new(),
            tools: Vec::new(),
            turn_tools: Vec::new(),
            memory: Vec::new(),
            max_output_tokens: 17,
            images: std::collections::BTreeMap::new(),
            response_cache: None,
        }
    }

    fn tool_request(provider: &OpenAi) -> Request {
        let mut request = fixture_request(provider);
        request.messages.push(Message {
            sequence: 1,
            kind: "message".to_owned(),
            goal_id: None,
            text: "Read the README".to_owned(),
            truncated: false,
            action_id: None,
            action_state: None,
        });
        request.turn_tools.push(TurnToolDefinition {
            name: "workspace.read".to_owned(),
            version: "1".to_owned(),
            description: "Read a file.".to_owned(),
            arguments: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            deferred: false,
            program_deferred: false,
        });
        request
    }

    fn read_fixture_request(stream: &TcpStream) -> TestResult<serde_json::Value> {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut reader = BufReader::new(stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                break;
            }
            headers.push_str(&line);
        }
        assert!(headers.starts_with("POST /v1/chat/completions HTTP/1.1"));
        let headers = headers.to_ascii_lowercase();
        assert!(headers.contains("authorization: bearer fixture-key"));
        let length: usize = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .ok_or("missing content-length")?
            .parse()?;
        let mut request = vec![0; length];
        reader.read_exact(&mut request)?;
        let request: serde_json::Value = serde_json::from_slice(&request)?;
        assert_eq!(request["max_completion_tokens"], 17);
        assert_eq!(request["store"], false);
        assert!(!request.to_string().contains("fixture-key"));
        Ok(request)
    }

    fn answer_fixture(mut stream: TcpStream) -> TestResult {
        let request = read_fixture_request(&stream)?;
        assert!(request.get("stream").is_none());
        assert!(request.get("response_format").is_none());
        assert_eq!(request["tool_choice"], "auto");
        assert_eq!(request["parallel_tool_calls"], true);
        assert_eq!(request["tools"][0]["type"], "function");
        assert_eq!(request["tools"][0]["function"]["name"], "workspace_read");
        let response = json!({
            "id": "chatcmpl-test", "model": "returned-model-revision",
            "choices": [{"finish_reason": "tool_calls", "message": {
                "content": null,
                "tool_calls": [{
                    "id": "call_1", "type": "function",
                    "function": {"name": "workspace_read", "arguments": "{\"path\":\"README.md\"}"}
                }]
            }}],
            "usage": {"prompt_tokens": 15, "completion_tokens": 5}
        })
        .to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response.len(),
            response
        )?;
        stream.flush()?;
        Ok(())
    }

    fn catalog() -> Catalog {
        Catalog::of(&Request {
            schema: SCHEMA,
            session: "s".to_owned(),
            selection: Selection {
                provider: "p".to_owned(),
                model: "m".to_owned(),
                reasoning_effort: None,
            },
            messages: Vec::new(),
            tools: Vec::new(),
            turn_tools: Vec::new(),
            memory: Vec::new(),
            max_output_tokens: 1,
            images: std::collections::BTreeMap::new(),
            response_cache: None,
        })
    }

    #[test]
    fn reports_cached_prompt_tokens_when_the_provider_includes_them() -> Result<(), Error> {
        let completion = |usage| {
            json!({
                "id": "test", "model": "test",
                "choices": [{"finish_reason": "stop", "message": {"content": "ready"}}],
                "usage": usage,
            })
            .to_string()
        };
        let cached = parse_response(
            completion(json!({
                "prompt_tokens": 900, "completion_tokens": 5,
                "prompt_tokens_details": {"cached_tokens": 640}
            }))
            .as_bytes(),
            &catalog(),
        )?;
        let uncached = parse_response(
            completion(json!({"prompt_tokens": 900, "completion_tokens": 5})).as_bytes(),
            &catalog(),
        )?;
        assert_eq!(
            (cached.usage.input_tokens, cached.usage.cached_input_tokens),
            (900, 640)
        );
        assert_eq!(uncached.usage.cached_input_tokens, 0);
        Ok(())
    }

    #[test]
    fn finish_reasons_map_to_limit_and_blocked() {
        let response = |reason: &str, message: serde_json::Value| {
            json!({
                "id": "test", "model": "test",
                "choices": [{"finish_reason": reason, "message": message}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1},
            })
            .to_string()
        };
        let content = |reason: &str, message| {
            parse_response(response(reason, message).as_bytes(), &catalog())
                .map(|response| response.content)
                .map_err(|error| error.code)
        };
        assert_eq!(
            content("length", json!({"content": "cut"})),
            Ok(Content::Limit)
        );
        assert_eq!(
            content("content_filter", json!({"content": null})),
            Ok(Content::Blocked)
        );
        assert_eq!(
            content("stop", json!({"content": null, "refusal": "no"})),
            Ok(Content::Blocked)
        );
        assert_eq!(
            content("surprise", json!({"content": "x"})),
            Err("provider_finish_reason")
        );
    }

    #[test]
    fn rejects_a_call_to_a_tool_the_request_did_not_offer() {
        let response = json!({
            "id": "test", "model": "test",
            "choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "fixture_read", "arguments": "{}"}}
            ]}}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1},
        })
        .to_string();
        assert_eq!(
            parse_response(response.as_bytes(), &catalog()).map_err(|error| error.code),
            Err("provider_output_shape")
        );
    }
}
