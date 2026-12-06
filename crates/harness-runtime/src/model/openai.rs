use super::wire::{self, MAX_RESPONSE_BYTES, SYSTEM};
use super::{catalog, Content, Error, Provider, Request, Response, Selection, Usage, SCHEMA};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

mod stream;

const ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";
const PROVIDER: &str = "openai-chat-v3";
/// An authenticated adapter for `OpenAI` Chat Completions with JSON mode.
pub struct OpenAi {
    model: String,
    credential: String,
    provider_revision: String,
    system_prompt: String,
    endpoint: String,
    agent: ureq::Agent,
}

impl OpenAi {
    /// Configures the requested model and bearer credential.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty model or invalid bearer credential.
    pub fn new(model: impl Into<String>, credential: impl Into<String>) -> Result<Self, Error> {
        Self::with_system_prompt(model, credential, PROVIDER, SYSTEM)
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
            return Err(Error {
                code: "provider_configuration",
            });
        }
        let agent = ureq::AgentBuilder::new().redirects(0).build();
        Ok(Self {
            model,
            credential,
            provider_revision,
            system_prompt,
            endpoint: ENDPOINT.to_owned(),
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
        if endpoint.is_none() && instructions.is_empty() {
            return Self::new(model, credential);
        }
        let endpoint = wire::endpoint(endpoint.unwrap_or(ENDPOINT))?;
        let prompt = wire::prompt(instructions);
        let revision = wire::revision(PROVIDER, &endpoint, &prompt);
        let mut provider = Self::with_system_prompt(model, credential, revision, prompt)?;
        provider.endpoint = endpoint;
        Ok(provider)
    }

    fn complete_at(
        &self,
        endpoint: &str,
        request: &Request,
        timeout: Duration,
    ) -> Result<Response, Error> {
        let response = self.send(endpoint, request, timeout, false)?;
        parse_response(&wire::response_bytes(response.into_reader())?)
    }

    fn complete_stream_at(
        &self,
        endpoint: &str,
        request: &Request,
        timeout: Duration,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        let response = self.send(endpoint, request, timeout, true)?;
        stream::read(response.into_reader(), on_draft)
    }

    fn send(
        &self,
        endpoint: &str,
        request: &Request,
        timeout: Duration,
        streaming: bool,
    ) -> Result<ureq::Response, Error> {
        if request.schema != SCHEMA || request.selection != self.selection() {
            return Err(Error {
                code: "provider_request_mismatch",
            });
        }
        let context = serde_json::to_string(request).map_err(|_| Error {
            code: "provider_request_encoding",
        })?;
        let system = wire::instructions(&self.system_prompt, request);
        let mut body = json!({
            "model": self.model,
            "store": false,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": context},
            ],
            "response_format": {"type": "json_object"},
            "max_completion_tokens": request.max_output_tokens,
        });
        if streaming {
            body["stream"] = json!(true);
            body["stream_options"] = json!({"include_usage": true});
        }
        let payload = serde_json::to_vec(&body).map_err(|_| Error {
            code: "provider_request_encoding",
        })?;
        let authorization = format!("Bearer {}", self.credential);
        let response = self
            .agent
            .post(endpoint)
            .timeout(timeout)
            .set("Content-Type", "application/json")
            .set("Authorization", &authorization)
            .send_bytes(&payload)
            .map_err(wire::http_error)?;
        if response.status() != 200 {
            return Err(Error {
                code: "provider_http_status",
            });
        }
        Ok(response)
    }
}

impl Provider for OpenAi {
    fn selection(&self) -> Selection {
        Selection {
            provider: self.provider_revision.clone(),
            model: self.model.clone(),
        }
    }

    fn estimate_input_tokens(&self, request: &Request) -> Option<u32> {
        wire::estimate_input(&self.system_prompt, request)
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

fn parse_response(bytes: &[u8]) -> Result<Response, Error> {
    let record: Completion = serde_json::from_slice(bytes).map_err(|_| Error {
        code: "provider_response_shape",
    })?;
    finalize(record)
}

fn finalize(record: Completion) -> Result<Response, Error> {
    let [choice] = record.choices;
    let content = match choice.finish_reason.as_str() {
        "length" => Content::Limit,
        "content_filter" => Content::Blocked,
        "stop" if choice.message.refusal.is_some() => Content::Blocked,
        "stop" => {
            let body = choice.message.content.ok_or(Error {
                code: "provider_response_shape",
            })?;
            wire::content(&body)?
        }
        _ => {
            return Err(Error {
                code: "provider_finish_reason",
            })
        }
    };
    Ok(Response {
        schema: SCHEMA,
        request_id: record.id,
        model: record.model,
        content,
        usage: Usage {
            input_tokens: record.usage.prompt_tokens,
            output_tokens: record.usage.completion_tokens,
            cached_input_tokens: record.usage.prompt_tokens_details.cached_tokens,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn sends_a_bounded_authenticated_request_to_an_http_fixture() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let server = thread::spawn(move || answer_fixture(accept(&listener)?));

        let provider = OpenAi::new("configured-model", "fixture-key")?;
        let request = fixture_request(&provider);
        let response = provider.complete_at(
            &format!("http://{address}/v1/chat/completions"),
            &request,
            Duration::from_secs(2),
        );
        server.join().map_err(|_| "HTTP fixture failed")??;
        assert_response(&response?);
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
                    json!([{
                        "index": 0, "delta": {"content": "{\"finish\":\"reply\",\"text\":\"rea"}
                    }]),
                    json!(null)
                )
            )?;
            socket.flush()?;
            assert_eq!(notice.recv_timeout(Duration::from_secs(2))?, "rea");
            write!(
                socket,
                "data: {}\n\n",
                chunk(
                    json!([{
                        "index": 0, "delta": {"content": "dy\"}"}, "finish_reason": "stop"
                    }]),
                    json!(null)
                )
            )?;
            write!(
                socket,
                "data: {}\n\ndata: [DONE]\n\n",
                chunk(
                    json!([]),
                    json!({
                        "prompt_tokens": 15, "completion_tokens": 5,
                    })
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
        assert_response(&response?);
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
        }
    }

    fn assert_response(response: &Response) {
        assert_eq!(response.request_id, "chatcmpl-test");
        assert_eq!(response.model, "returned-model-revision");
        assert_eq!(
            response.content,
            Content::Reply {
                text: "ready".to_owned()
            }
        );
        assert_eq!(response.usage.output_tokens, 5);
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
        let content = json!({"finish": "reply", "text": "ready"}).to_string();
        let response = json!({
            "id": "chatcmpl-test", "model": "returned-model-revision",
            "choices": [{"finish_reason": "stop", "message": {"content": content}}],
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

    #[test]
    fn reports_cached_prompt_tokens_when_the_provider_includes_them() -> Result<(), Error> {
        let content = json!({"finish": "reply", "text": "ready"}).to_string();
        let completion = |usage| {
            json!({
                "id": "test", "model": "test",
                "choices": [{"finish_reason": "stop", "message": {"content": content}}],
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
        )?;
        let uncached = parse_response(
            completion(json!({"prompt_tokens": 900, "completion_tokens": 5})).as_bytes(),
        )?;
        assert_eq!(
            (cached.usage.input_tokens, cached.usage.cached_input_tokens),
            (900, 640)
        );
        assert_eq!(uncached.usage.cached_input_tokens, 0);
        Ok(())
    }

    #[test]
    fn rejects_extra_fields_in_a_proposed_tool_call() {
        let content = json!({"finish": "tools", "calls": [
            {"goal_id": 1, "name": "fixture.read", "arguments": {}, "actor": "forged"}
        ]})
        .to_string();
        let response = json!({
            "id": "test", "model": "test", "choices": [{"finish_reason": "stop", "message": {"content": content}}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1},
        }).to_string();
        assert!(matches!(
            parse_response(response.as_bytes()),
            Err(Error {
                code: "provider_output_shape"
            })
        ));
    }
}
