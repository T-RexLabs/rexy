use super::{catalog, wire, Error, Provider, Request, Response, Selection, Usage, SCHEMA};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::Read,
    time::{Duration, Instant},
};

const ENDPOINT: &str = "https://api.openai.com/v1/responses";
const PLAN_PROVIDER: &str = "chatgpt-responses-v1";
const API_PROVIDER: &str = "openai-responses-v1";
const MAX_TEXT_BYTES: usize = 262_144;

type AccessToken = Box<dyn FnMut(Duration) -> Result<String, Error> + Send>;

/// Streams model output from the Responses API using a key or a renewable token.
pub struct Responses {
    selection: Selection,
    endpoint: String,
    prompt: String,
    access_token: AccessToken,
    agent: ureq::Agent,
    enforce_output_limit: bool,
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
        let prompt = wire::prompt(instructions);
        let provider = wire::revision(
            PLAN_PROVIDER,
            ENDPOINT,
            &format!("{registration}\0{prompt}"),
        );
        Ok(Self {
            selection: Selection { provider, model },
            endpoint: ENDPOINT.to_owned(),
            prompt,
            access_token: Box::new(access_token),
            agent: ureq::AgentBuilder::new().redirects(0).build(),
            enforce_output_limit: false,
        })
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
        let prompt = wire::prompt(instructions);
        let provider = wire::revision(API_PROVIDER, &endpoint, &prompt);
        Ok(Self {
            selection: Selection { provider, model },
            endpoint,
            prompt,
            access_token: Box::new(move |_| Ok(credential.clone())),
            agent: ureq::AgentBuilder::new().redirects(0).build(),
            enforce_output_limit: true,
        })
    }

    fn stream(
        &mut self,
        request: &Request,
        timeout: Duration,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        if request.schema != SCHEMA || request.selection != self.selection {
            return Err(Error {
                code: "provider_request_mismatch",
            });
        }
        let started = Instant::now();
        let token = (self.access_token)(timeout)?;
        if !wire::valid_credential(&token) {
            return Err(Error {
                code: "provider_unauthorized",
            });
        }
        let duration = timeout.saturating_sub(started.elapsed());
        if duration.is_zero() {
            return Err(Error {
                code: "provider_deadline",
            });
        }
        let context = serde_json::to_string(request).map_err(|_| Error {
            code: "provider_request_encoding",
        })?;
        // JSON mode checks the input messages for "JSON" separately from instructions.
        let input = format!("Request JSON:\n{context}");
        let mut body = json!({
            "model": self.selection.model,
            "instructions": wire::instructions(&self.prompt, request),
            "input": [{
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": input}],
            }],
            "store": false,
            "stream": true,
            "text": {"format":{"type":"json_object"}},
        });
        if self.enforce_output_limit {
            body["max_output_tokens"] = json!(request.max_output_tokens);
        }
        let response = self
            .agent
            .post(&self.endpoint)
            .timeout(duration)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json")
            .set("Accept", "text/event-stream")
            .send_string(&body.to_string())
            .map_err(wire::http_error)?;
        if response.status() != 200 {
            return Err(Error {
                code: "provider_http_status",
            });
        }
        // ChatGPT plan responses can omit this header. The stream parser still
        // requires a well-formed response.completed event and valid reply data.
        if response.header("Content-Type").is_some()
            && !response
                .content_type()
                .trim()
                .eq_ignore_ascii_case("text/event-stream")
        {
            return Err(Error {
                code: "provider_response_format",
            });
        }
        read_stream(response.into_reader(), on_draft)
    }
}

impl Provider for Responses {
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

    fn enforces_output_limit(&self) -> bool {
        self.enforce_output_limit
    }

    fn complete(&mut self, request: &Request, timeout: Duration) -> Result<Response, Error> {
        self.stream(request, timeout, &mut |_| {})
    }

    fn complete_with_progress(
        &mut self,
        request: &Request,
        timeout: Duration,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<Response, Error> {
        self.stream(request, timeout, on_draft)
    }
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Event {
    #[serde(rename = "response.output_text.delta")]
    Delta { delta: String },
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
    output: Vec<Output>,
    status: String,
    usage: TokenUsage,
}

#[derive(Deserialize)]
struct TokenUsage {
    input_tokens: u32,
    output_tokens: u32,
    #[serde(default)]
    input_tokens_details: InputDetails,
}

#[derive(Default, Deserialize)]
struct InputDetails {
    #[serde(default)]
    cached_tokens: u32,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Output {
    #[serde(rename = "message")]
    Message {
        role: String,
        content: Vec<MessagePart>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum MessagePart {
    #[serde(rename = "output_text")]
    Text { text: String },
    #[serde(other)]
    Other,
}

fn read_stream(reader: impl Read, on_draft: &mut dyn FnMut(&str)) -> Result<Response, Error> {
    let mut events = wire::Events::new(reader);
    let mut text = String::new();
    let mut shown = String::new();
    loop {
        match serde_json::from_slice(events.next()?).map_err(|_| shape())? {
            Event::Delta { delta } => {
                if text.len() + delta.len() > MAX_TEXT_BYTES {
                    return Err(Error {
                        code: "provider_response_size",
                    });
                }
                text.push_str(&delta);
                if let Some(draft) = wire::reply_prefix(&text) {
                    if draft != shown {
                        on_draft(&draft);
                        shown = draft;
                    }
                }
            }
            Event::Completed { response } => return response.finish(&text),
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
    Error {
        code: if wire::is_context_overflow(code) {
            "provider_context_overflow"
        } else {
            "provider_response_failed"
        },
    }
}

impl Completed {
    fn finish(self, streamed: &str) -> Result<Response, Error> {
        let mut messages = self.output.into_iter().filter_map(|output| match output {
            Output::Message { role, content } if role == "assistant" => Some(content),
            _ => None,
        });
        let parts = messages.next().ok_or_else(shape)?;
        let [MessagePart::Text { text }] = parts.as_slice() else {
            return Err(shape());
        };
        if self.status != "completed"
            || messages.next().is_some()
            || text.len() > MAX_TEXT_BYTES
            || !text.starts_with(streamed)
        {
            return Err(shape());
        }
        Ok(Response {
            schema: SCHEMA,
            request_id: self.id,
            model: self.model,
            content: wire::content(text)?,
            usage: Usage {
                input_tokens: self.usage.input_tokens,
                output_tokens: self.usage.output_tokens,
                cached_input_tokens: self.usage.input_tokens_details.cached_tokens,
            },
        })
    }
}

fn shape() -> Error {
    Error {
        code: "provider_output_shape",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Content;

    #[test]
    fn chatgpt_plan_returns_a_deadline_when_the_provider_does_not_start_streaming(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::{net::TcpListener, sync::mpsc, thread};

        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let endpoint = format!("http://{}/v1/responses", listener.local_addr()?);
        let (release, hold) = mpsc::channel();
        let fixture = thread::spawn(move || {
            let _connection = listener.accept()?;
            hold.recv_timeout(Duration::from_secs(3))
                .map_err(std::io::Error::other)
        });
        let mut provider =
            Responses::configured("fixture-model".into(), "registration", "", |_| {
                Ok("synthetic-access".into())
            })?;
        provider.endpoint = endpoint;
        let request = Request {
            schema: SCHEMA,
            session: "fixture".into(),
            selection: provider.selection(),
            messages: Vec::new(),
            tools: Vec::new(),
            turn_tools: Vec::new(),
            memory: Vec::new(),
            max_output_tokens: 48,
        };
        let response = provider.complete(&request, Duration::from_millis(200));
        release.send(())?;
        fixture
            .join()
            .map_err(|_| "Response deadline fixture panicked")??;
        assert!(response.is_err_and(|error| error.code == "provider_deadline"));
        Ok(())
    }

    #[test]
    fn chatgpt_plan_completes_without_api_key_or_response_content_type(
    ) -> Result<(), Box<dyn std::error::Error>> {
        responses_fixture(false)
    }

    #[test]
    fn api_key_responses_sends_max_output_tokens() -> Result<(), Box<dyn std::error::Error>> {
        responses_fixture(true)
    }

    fn responses_fixture(api_key: bool) -> Result<(), Box<dyn std::error::Error>> {
        use std::{io::Write, net::TcpListener, thread};

        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let endpoint = format!("http://{}/v1/responses", listener.local_addr()?);
        let worker = thread::spawn(move || -> std::io::Result<()> {
            let deadline = Instant::now() + Duration::from_secs(4);
            let mut connection = loop {
                match listener.accept() {
                    Ok((connection, _)) => {
                        // macOS hands out accepted sockets in the listener's non-blocking mode.
                        connection.set_nonblocking(false)?;
                        break connection;
                    }
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => return Err(error),
                }
            };
            let (headers, body) = read_responses_request(&connection)?;
            assert!(headers.starts_with("post /v1/responses "));
            assert!(headers.contains("authorization: bearer synthetic-access"));
            assert_eq!(body["model"], "fixture-model");
            assert_eq!(body["store"], false);
            assert_eq!(body["stream"], true);
            assert_eq!(body["input"][0]["type"], "message");
            assert_eq!(body["input"][0]["role"], "user");
            assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
            let context = body["input"][0]["content"][0]["text"]
                .as_str()
                .and_then(|text| text.strip_prefix("Request JSON:\n"))
                .ok_or_else(|| std::io::Error::other("Missing JSON input"))?;
            let context: serde_json::Value = serde_json::from_str(context)?;
            assert_eq!(context["session"], "fixture");
            assert!(body["instructions"].is_string());
            if api_key {
                assert_eq!(body["max_output_tokens"], 48);
            } else {
                assert!(body.get("max_output_tokens").is_none());
            }
            let output = json!({"finish": "reply", "text": "fixture"});
            let event = json!({"type":"response.completed","response": {
                "id":"fixture-id","model":"fixture-model","status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":output.to_string()}]}],
                "usage":{"input_tokens":4,"output_tokens":2}
            }});
            let body = format!("data: {event}\n\n");
            write!(
                connection,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        });
        let mut provider = if api_key {
            Responses::with_api_key_at("fixture-model", "synthetic-access", &endpoint, "")?
        } else {
            let mut provider =
                Responses::configured("fixture-model".into(), "registration", "", |_| {
                    Ok("synthetic-access".into())
                })?;
            provider.endpoint = endpoint;
            provider
        };
        assert_eq!(provider.enforces_output_limit(), api_key);
        let request = Request {
            schema: SCHEMA,
            session: "fixture".into(),
            selection: provider.selection(),
            messages: Vec::new(),
            tools: Vec::new(),
            turn_tools: Vec::new(),
            memory: Vec::new(),
            max_output_tokens: 48,
        };
        let result =
            provider.complete_with_progress(&request, Duration::from_secs(3), &mut |_| {})?;
        worker.join().map_err(|_| "Response fixture panicked")??;
        assert_eq!(
            result.content,
            Content::Reply {
                text: "fixture".into()
            }
        );
        Ok(())
    }

    #[test]
    fn api_key_gateway_has_a_distinct_provider_identity() -> Result<(), Error> {
        let direct = Responses::with_api_key("fixture-model", "synthetic-access", "")?;
        let gateway = |endpoint| {
            Responses::with_api_key_at("fixture-model", "synthetic-access", endpoint, "")
        };
        assert_eq!(direct.selection(), gateway(ENDPOINT)?.selection());
        assert_ne!(
            direct.selection(),
            gateway("https://gateway.example/v1/responses")?.selection()
        );
        assert!(gateway("http://gateway.example/v1/responses").is_err());
        assert!(gateway("https://gateway.example/v1/responses?key=synthetic").is_err());
        Ok(())
    }

    fn read_responses_request(
        connection: &std::net::TcpStream,
    ) -> std::io::Result<(String, serde_json::Value)> {
        use std::io::{BufRead, BufReader};
        connection.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut reader = BufReader::new(connection);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                return Err(std::io::Error::other("Incomplete HTTP request"));
            }
            if line == "\r\n" {
                break;
            }
            headers.push_str(&line.to_ascii_lowercase());
        }
        let size: usize = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .ok_or_else(|| std::io::Error::other("Missing request body"))?
            .parse()
            .map_err(std::io::Error::other)?;
        let mut bytes = vec![0; size];
        reader.read_exact(&mut bytes)?;
        let body: serde_json::Value = serde_json::from_slice(&bytes)?;
        Ok((headers, body))
    }

    #[test]
    fn reports_drafts_and_rejects_incomplete_or_inconsistent_streams() -> Result<(), Error> {
        let text = r#"{"finish":"reply","text":"done"}"#;
        let delta = json!({"type":"response.output_text.delta","delta":text});
        let event = |final_text| {
            json!({"type":"response.completed","response": {
                "id":"synthetic-id","model":"synthetic","status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":final_text}]}],
                "usage":{"input_tokens":4,"output_tokens":2,"total_tokens":6,"output_tokens_details":{"reasoning_tokens":0}}
            }})
        };
        let first = format!("data: {delta}\n\n");
        let good = format!("{first}data: {}\n\n", event(text));
        let mut seen = vec![];
        let result = read_stream(good.as_bytes(), &mut |draft| seen.push(draft.to_owned()))?;
        assert_eq!(seen, ["done"]);
        assert_eq!(
            result.content,
            Content::Reply {
                text: "done".into()
            }
        );
        assert_eq!(result.usage.input_tokens, 4);
        let bad = format!("{first}data: {}\n\n", event("other"));
        assert!(read_stream(first.as_bytes(), &mut |_| {}).is_err());
        assert!(read_stream(bad.as_bytes(), &mut |_| {}).is_err());
        Ok(())
    }
}
