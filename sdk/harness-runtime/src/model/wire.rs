use super::{Error, Request};
use sha2::{Digest, Sha256};
use std::{
    error::Error as _,
    io::{self, BufRead, BufReader, Read},
    time::Duration,
};
use url::Url;

pub(super) const MAX_RESPONSE_BYTES: u64 = 1_048_576;

/// Parses the host's `work_state` record from a request, when present.
pub(super) fn work_state(request: &Request) -> Option<serde_json::Value> {
    request
        .messages
        .iter()
        .rev()
        .find(|item| item.kind == "work_state")
        .and_then(|state| serde_json::from_str(&state.text).ok())
}

/// Estimates input tokens for a natively rendered request.
pub(super) fn estimate_native(prompt: &str, request: &Request) -> Option<u32> {
    let context = serde_json::to_vec(request).ok()?;
    let bytes = context
        .len()
        .saturating_add(super::native::prompt::system(prompt, request).len());
    Some(super::estimate_tokens(bytes))
}

/// The native system prompt's base: authority rules plus the host-assigned instructions.
pub(super) fn native_prompt(extra: &str) -> String {
    let base = super::native::prompt::BASE;
    if extra.is_empty() {
        base.to_owned()
    } else {
        format!("{base}\n\n## Assignment instructions\n{extra}")
    }
}

/// Pins the composition template manifest and configured instructions.
pub(super) fn native_revision(backend: &str, endpoint: &str, instructions: &str) -> String {
    let manifest = super::native::prompt::manifest().join("\0");
    revision(backend, endpoint, &format!("{instructions}\0{manifest}"))
}

/// Exact system/developer text digest for completed native calls, without storing
/// the prompt itself.
pub(super) fn prompt_revision(base: &str, request: &Request) -> String {
    let composed = super::native::prompt::system(base, request);
    format!("{:x}", Sha256::digest(composed.as_bytes()))
}

pub(super) fn revision(backend: &str, endpoint: &str, instructions: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(endpoint.as_bytes());
    hash.update([0]);
    hash.update(instructions.as_bytes());
    format!("{backend}:{:x}", hash.finalize())
}

/// Bind a provider revision to a stable, non-secret host connection identity.
pub(super) fn scoped_revision(provider: &str, scope: &str) -> String {
    let backend = provider
        .split_once(':')
        .map_or(provider, |(backend, _)| backend);
    revision(backend, provider, scope)
}

pub(super) fn endpoint(address: &str) -> Result<String, Error> {
    let url = Url::parse(address).map_err(|_| invalid_configuration())?;
    let local = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        Some(url::Host::Domain(name)) => name == "localhost",
        None => return Err(invalid_configuration()),
    };
    if !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err(invalid_configuration());
    }
    Ok(url.into())
}

/// Whether a `reasoning_effort` value is safe to pass through to a provider.
pub(super) fn valid_effort(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 16
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub(super) fn valid_credential(credential: &str) -> bool {
    !credential.is_empty()
        && credential
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
}

pub(super) fn invalid_configuration() -> Error {
    Error::new("provider_configuration")
}

const MAX_DETAIL_CHARS: usize = 300;

/// Longest wait a provider's `Retry-After` header can ask for.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(300);

pub(super) fn http_error(error: ureq::Error) -> Error {
    match error {
        ureq::Error::Status(status, response) => status_error(status, response),
        ureq::Error::Transport(transport) => {
            let mut cause = transport.source();
            while let Some(error) = cause {
                if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|error| error.kind() == io::ErrorKind::TimedOut)
                {
                    return Error::new("provider_deadline");
                }
                cause = error.source();
            }
            Error::new("provider_transport")
        }
    }
}

/// Classifies a rejected request and keeps the status and the provider's own message.
fn status_error(status: u16, response: ureq::Response) -> Error {
    let retry_after = matches!(status, 429 | 503)
        .then(|| response.header("retry-after").and_then(parse_retry_after))
        .flatten();
    let body = error_body(response);
    Error {
        code: status_code(status, body.as_ref()),
        detail: Some(error_detail(status, body.as_ref())),
        retry_after,
    }
}

/// Reads a delay in whole seconds. HTTP dates are ignored.
fn parse_retry_after(value: &str) -> Option<Duration> {
    let seconds = value.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

/// Reads a bounded JSON error body. Only the classification and a cropped message survive.
fn error_body(response: ureq::Response) -> Option<serde_json::Value> {
    let mut body = Vec::new();
    response
        .into_reader()
        .take(16 * 1024)
        .read_to_end(&mut body)
        .ok()?;
    serde_json::from_slice(&body).ok()
}

/// Describes a rejection as its status and the provider's message, type and code.
fn error_detail(status: u16, body: Option<&serde_json::Value>) -> String {
    let mut detail = format!("HTTP {status}");
    let Some(body) = body else {
        return detail;
    };
    let error = &body["error"];
    let message = error["message"]
        .as_str()
        .or_else(|| error.as_str())
        .or_else(|| body["message"].as_str());
    if let Some(message) = message {
        detail.push_str(": ");
        detail.push_str(message);
    }
    let labels = [error["type"].as_str(), error["code"].as_str()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    if !labels.is_empty() {
        detail.push_str(" (");
        detail.push_str(&labels.join(", "));
        detail.push(')');
    }
    crop_detail(&detail)
}

/// Flattens whitespace, hides credential-shaped words and keeps the first characters.
fn crop_detail(text: &str) -> String {
    let words = text
        .split_whitespace()
        .map(|word| {
            if credential_shaped(word) {
                "[redacted]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    words.chars().take(MAX_DETAIL_CHARS).collect()
}

fn credential_shaped(word: &str) -> bool {
    let token = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    token.starts_with("sk-")
        || (token.len() >= 32
            && token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)))
}

/// Maps a rejected request to a reason code from its status and JSON error body.
fn status_code(status: u16, body: Option<&serde_json::Value>) -> &'static str {
    let error = body.map(|body| &body["error"]);
    let message = error.and_then(|error| error["message"].as_str());
    match status {
        401 | 403 => "provider_unauthorized",
        429 => "provider_rate_limit",
        400 | 413
            if error.is_some_and(|error| is_context_overflow(error["code"].as_str()))
                || (error.is_some_and(|error| error["type"] == "invalid_request_error")
                    && message
                        .is_some_and(|message| message.starts_with("prompt is too long:"))) =>
        {
            "provider_context_overflow"
        }
        400 | 404 | 422 if error.is_some_and(rejects_model) => "provider_model_unavailable",
        404 => "provider_endpoint_not_found",
        500..=599 => "provider_unavailable",
        _ => "provider_http_status",
    }
}

/// Recognizes the answers of `OpenAI`, Anthropic, and `LiteLLM` gateways for a model the
/// endpoint does not serve.
fn rejects_model(error: &serde_json::Value) -> bool {
    let message = error["message"].as_str().unwrap_or_default();
    error["code"] == "model_not_found"
        || error["param"] == "model"
        || (error["type"] == "not_found_error" && message.starts_with("model:"))
        || message.contains("Invalid model name")
        || (message.contains("model") && message.contains("does not exist"))
}

pub(super) fn is_context_overflow(code: Option<&str>) -> bool {
    matches!(
        code,
        Some(
            "context_length_exceeded" | "context_window_exceeded" | "model_context_window_exceeded"
        )
    )
}

pub(super) fn response_bytes(reader: impl Read) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| transport_read_error(error.kind()))?;
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(Error::new("provider_response_size"));
    }
    Ok(bytes)
}

fn transport_read_error(kind: io::ErrorKind) -> Error {
    Error::new(if kind == io::ErrorKind::TimedOut {
        "provider_deadline"
    } else {
        "provider_transport"
    })
}

const MAX_STREAM_BYTES: u64 = 8 * 1024 * 1024;

pub(super) struct Events<R> {
    reader: BufReader<std::io::Take<R>>,
    line: Vec<u8>,
    data: Vec<u8>,
    total: u64,
}

impl<R: Read> Events<R> {
    pub(super) fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader.take(MAX_STREAM_BYTES + 1)),
            line: Vec::new(),
            data: Vec::new(),
            total: 0,
        }
    }

    pub(super) fn next(&mut self) -> Result<&[u8], Error> {
        self.data.clear();
        loop {
            self.line.clear();
            let used = self
                .reader
                .read_until(b'\n', &mut self.line)
                .map_err(|error| transport_read_error(error.kind()))?;
            if used == 0 {
                return Err(Error::new("provider_stream_incomplete"));
            }
            self.total += used as u64;
            if self.total > MAX_STREAM_BYTES {
                return Err(Error::new("provider_response_size"));
            }
            let field = self.line.strip_suffix(b"\n").unwrap_or(&self.line);
            let field = field.strip_suffix(b"\r").unwrap_or(field);
            if field.is_empty() && !self.data.is_empty() {
                self.data.pop();
                return Ok(&self.data);
            }
            if let Some(value) = field.strip_prefix(b"data:") {
                self.data
                    .extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
                self.data.push(b'\n');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{error_detail, parse_retry_after, status_code, MAX_DETAIL_CHARS};
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn plaintext_endpoints_require_a_local_ip_or_loopback() {
        for address in [
            "http://10.0.0.1:8080/v1",
            "http://172.16.0.1/v1",
            "http://192.168.0.1/v1",
            "http://[fd00::1]/v1",
            "http://localhost/v1",
        ] {
            assert!(super::endpoint(address).is_ok(), "{address}");
        }
        for address in [
            "http://8.8.8.8/v1",
            "http://example.com/v1",
            "http://172.32.0.1/v1",
            "http://10.0.0.1/v1?secret=fixture",
            "http://user@10.0.0.1/v1",
        ] {
            assert!(super::endpoint(address).is_err(), "{address}");
        }
    }

    #[test]
    fn an_unknown_model_is_told_apart_from_other_rejections() {
        let openai = json!({"error": {"message": "The model `gpt-6.2-sol` does not exist or you do not have access to it.", "type": "invalid_request_error", "param": null, "code": "model_not_found"}});
        let anthropic = json!({"type": "error", "error": {"type": "not_found_error", "message": "model: claude-x"}});
        let gateway = json!({"error": {"message": "/chat/completions: Invalid model name passed in model=gpt-6.2-sol.", "type": "invalid_request_error", "param": "model", "code": "400"}});
        let other = json!({"error": {"message": "temperature is out of range", "type": "invalid_request_error", "param": "temperature"}});

        assert_eq!(
            status_code(404, Some(&openai)),
            "provider_model_unavailable"
        );
        assert_eq!(
            status_code(404, Some(&anthropic)),
            "provider_model_unavailable"
        );
        assert_eq!(
            status_code(400, Some(&gateway)),
            "provider_model_unavailable"
        );
        assert_eq!(status_code(400, Some(&other)), "provider_http_status");
        assert_eq!(status_code(404, None), "provider_endpoint_not_found");
        assert_eq!(status_code(503, None), "provider_unavailable");
        assert_eq!(status_code(401, None), "provider_unauthorized");
        assert_eq!(
            status_code(
                400,
                Some(&json!({"error": {"code": "context_length_exceeded"}}))
            ),
            "provider_context_overflow"
        );
    }

    #[test]
    fn details_carry_the_status_message_type_and_code() {
        let body = json!({"error": {"message": "Rate limit\nreached", "type": "tokens", "code": "rate_limit_exceeded"}});

        assert_eq!(
            error_detail(429, Some(&body)),
            "HTTP 429: Rate limit reached (tokens, rate_limit_exceeded)"
        );
        assert_eq!(
            error_detail(400, Some(&json!({"error": "plain text"}))),
            "HTTP 400: plain text"
        );
        assert_eq!(error_detail(502, None), "HTTP 502");
    }

    #[test]
    fn details_are_cropped_and_hide_credential_shaped_words() {
        let long = "x ".repeat(400);
        let body =
            json!({"error": {"message": format!("Incorrect key sk-proj-abcdef123456 {long}")}});

        let detail = error_detail(401, Some(&body));

        assert!(detail.chars().count() <= MAX_DETAIL_CHARS);
        assert!(detail.contains("Incorrect key [redacted]"));
        assert!(!detail.contains("abcdef"));
    }

    #[test]
    fn retry_after_reads_seconds_and_ignores_dates() {
        assert_eq!(parse_retry_after(" 7 "), Some(Duration::from_secs(7)));
        assert_eq!(parse_retry_after("86400"), Some(Duration::from_secs(300)));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
    }
}
