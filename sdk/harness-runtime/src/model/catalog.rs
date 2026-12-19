//! Lists the models an API key can use, which also proves the key works.

use super::{wire, Error};
use serde::Deserialize;
use std::time::Duration;
use url::Url;

const OPENAI_ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";
const ANTHROPIC_ENDPOINT: &str = "https://api.anthropic.com/v1/messages";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const MAX_MODEL_ID: usize = 256;
/// Families that `/v1/models` lists but that cannot answer chat requests.
const NOT_CHAT: [&str; 8] = [
    "embedding",
    "whisper",
    "tts",
    "dall-e",
    "moderation",
    "transcribe",
    "davinci",
    "babbage",
];

/// A model the provider offers to the key's account.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Listed {
    /// Exact identifier to send in requests.
    pub id: String,
    /// Name to show in a picker.
    pub label: String,
}

/// Lists chat models from an `OpenAI`-compatible endpoint, newest first.
///
/// `endpoint` is the Responses or Chat Completions URL in use, or the official one when
/// absent. Returns `None` when that endpoint has no model list.
///
/// # Errors
///
/// Returns `provider_unauthorized` for a rejected key, and the usual provider
/// codes for configuration, transport and response failures.
pub fn openai_models(
    credential: &str,
    endpoint: Option<&str>,
    timeout: Duration,
) -> Result<Option<Vec<Listed>>, Error> {
    let endpoint = endpoint.unwrap_or(OPENAI_ENDPOINT);
    let address = match models_address(endpoint, &["chat", "completions"])? {
        Some(address) => Some(address),
        None => models_address(endpoint, &["responses"])?,
    };
    let Some(address) = address else {
        return Ok(None);
    };
    let request = agent()
        .get(address.as_str())
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Authorization", &format!("Bearer {}", checked(credential)?));
    let Some(mut page) = fetch(request)? else {
        return Ok(None);
    };
    page.data.sort_by(|left, right| {
        right
            .created
            .cmp(&left.created)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(Some(listed(page, |entry| entry.id.clone())))
}

/// Lists models from an Anthropic Messages endpoint in the provider's order.
///
/// # Errors
///
/// Returns `provider_unauthorized` for a rejected key, and the usual provider
/// codes for configuration, transport and response failures.
pub fn anthropic_models(
    credential: &str,
    endpoint: Option<&str>,
    timeout: Duration,
) -> Result<Option<Vec<Listed>>, Error> {
    let Some(address) = models_address(endpoint.unwrap_or(ANTHROPIC_ENDPOINT), &["messages"])?
    else {
        return Ok(None);
    };
    let request = agent()
        .get(address.as_str())
        .query("limit", "1000")
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("x-api-key", checked(credential)?)
        .header("anthropic-version", ANTHROPIC_VERSION);
    let Some(page) = fetch(request)? else {
        return Ok(None);
    };
    Ok(Some(listed(page, |entry| {
        entry
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
            .map_or_else(|| entry.id.clone(), str::to_owned)
    })))
}

#[derive(Deserialize)]
struct Page {
    data: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    #[serde(default)]
    created: i64,
    #[serde(default)]
    display_name: Option<String>,
}

fn agent() -> ureq::Agent {
    wire::agent()
}

fn checked(credential: &str) -> Result<&str, Error> {
    if wire::valid_credential(credential) {
        Ok(credential)
    } else {
        Err(wire::invalid_configuration())
    }
}

/// Replaces the request path suffix with `models`, so a gateway's prefix is
/// kept. An endpoint with a different path has no known model list.
fn models_address(endpoint: &str, suffix: &[&str]) -> Result<Option<String>, Error> {
    let mut url =
        Url::parse(&wire::endpoint(endpoint)?).map_err(|_| wire::invalid_configuration())?;
    let mut segments: Vec<String> = url
        .path_segments()
        .ok_or_else(wire::invalid_configuration)?
        .map(str::to_owned)
        .collect();
    if segments.len() < suffix.len() || segments[segments.len() - suffix.len()..] != *suffix {
        return Ok(None);
    }
    segments.truncate(segments.len() - suffix.len());
    segments.push("models".to_owned());
    url.path_segments_mut()
        .map_err(|()| wire::invalid_configuration())?
        .clear()
        .extend(&segments);
    Ok(Some(url.into()))
}

/// Reads one page of models; `None` when the endpoint does not list models.
fn fetch(
    request: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
) -> Result<Option<Page>, Error> {
    let response = match request.call() {
        Ok(response) if matches!(response.status().as_u16(), 404 | 405) => return Ok(None),
        Ok(response) => wire::checked_response(response)?,
        Err(error) => return Err(wire::http_error(error)),
    };
    let body = wire::response_bytes(response.into_body().into_reader())?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|_| Error::new("provider_output_shape"))
}

fn listed(page: Page, label: impl Fn(&Entry) -> String) -> Vec<Listed> {
    page.data
        .into_iter()
        .filter(|entry| usable(&entry.id))
        .map(|entry| Listed {
            label: label(&entry),
            id: entry.id,
        })
        .collect()
}

fn usable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_MODEL_ID
        && !id.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        && !NOT_CHAT.iter().any(|family| id.contains(family))
}

/// Token limits the vendor publishes for one model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelLimits {
    /// Total tokens one request can use for input and output together.
    pub context_window: u32,
    /// Most tokens one reply can contain.
    pub max_output_tokens: u32,
}

const fn limits_of(context_window: u32, max_output_tokens: u32) -> ModelLimits {
    ModelLimits {
        context_window,
        max_output_tokens,
    }
}

/// Published limits by model-id prefix; the longest matching prefix wins, so a
/// variant such as `gpt-5.4-mini` overrides its family.
const KNOWN_LIMITS: [(&str, ModelLimits); 34] = [
    ("gpt-6.3-astra", limits_of(1_050_000, 128_000)),
    ("gpt-6.2-astra", limits_of(1_050_000, 128_000)),
    ("gpt-6.2-sol", limits_of(1_050_000, 128_000)),
    ("gpt-6.1-terra", limits_of(1_050_000, 128_000)),
    ("gpt-6.1-sol", limits_of(1_050_000, 128_000)),
    ("gpt-6-astra", limits_of(1_050_000, 128_000)),
    ("gpt-6-sol", limits_of(1_050_000, 128_000)),
    ("gpt-6-luna", limits_of(1_050_000, 128_000)),
    ("gpt-5.6-luna", limits_of(1_050_000, 128_000)),
    ("gpt-5", limits_of(400_000, 128_000)),
    ("gpt-5-chat", limits_of(128_000, 16_384)),
    ("gpt-5.4", limits_of(1_050_000, 128_000)),
    ("gpt-5.4-mini", limits_of(400_000, 128_000)),
    ("gpt-5.4-nano", limits_of(400_000, 128_000)),
    ("gpt-4.1", limits_of(1_047_576, 32_768)),
    ("gpt-4o", limits_of(128_000, 16_384)),
    ("o1", limits_of(200_000, 100_000)),
    ("o3", limits_of(200_000, 100_000)),
    ("o4-mini", limits_of(200_000, 100_000)),
    ("claude-fable-5", limits_of(1_000_000, 128_000)),
    ("claude-mythos-5", limits_of(1_000_000, 128_000)),
    ("claude-opus-5", limits_of(1_000_000, 128_000)),
    ("claude-sonnet-5", limits_of(1_000_000, 128_000)),
    ("claude-haiku-5", limits_of(1_000_000, 128_000)),
    ("claude-opus-4-8", limits_of(1_000_000, 128_000)),
    ("claude-opus-4-7", limits_of(1_000_000, 128_000)),
    ("claude-opus-4-6", limits_of(1_000_000, 128_000)),
    ("claude-sonnet-4-6", limits_of(1_000_000, 64_000)),
    ("claude-opus-4-5", limits_of(200_000, 64_000)),
    ("claude-sonnet-4-5", limits_of(200_000, 64_000)),
    ("claude-haiku-4-5", limits_of(200_000, 64_000)),
    ("claude-opus-4", limits_of(200_000, 32_000)),
    ("claude-sonnet-4", limits_of(200_000, 64_000)),
    ("claude-3-7-sonnet", limits_of(200_000, 64_000)),
];

/// Returns the published limits for a model, or `None` for an unknown one.
///
/// Gateway and cloud prefixes such as `openai/gpt-5.4`,
/// `bedrock/claude-opus-5-5` or `us.anthropic.claude-opus-5-5` are ignored.
#[must_use]
pub fn limits(model: &str) -> Option<ModelLimits> {
    let name = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase();
    let name = name.rsplit("anthropic.").next().unwrap_or(&name);
    KNOWN_LIMITS
        .iter()
        .filter(|(prefix, _)| name.starts_with(prefix))
        .max_by_key(|(prefix, _)| prefix.len())
        .map(|(_, limits)| *limits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

    /// Answers one request and returns its request line and headers.
    fn serve(
        status: &'static str,
        body: &'static str,
    ) -> TestResult<(String, thread::JoinHandle<TestResult<Vec<String>>>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = format!("http://{}", listener.local_addr()?);
        let server = thread::spawn(move || -> TestResult<Vec<String>> {
            let (mut socket, _) = listener.accept()?;
            let mut lines = Vec::new();
            for line in BufReader::new(socket.try_clone()?).lines() {
                let line = line?;
                if line.is_empty() {
                    break;
                }
                lines.push(line);
            }
            write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )?;
            Ok(lines)
        });
        Ok((address, server))
    }

    #[test]
    fn a_gateway_lists_chat_models_newest_first_under_its_prefix() -> TestResult {
        let (address, server) = serve(
            "200 OK",
            r#"{"data":[{"id":"gpt-5.3-codex","created":3},{"id":"text-embedding-3-small","created":9},{"id":"gpt-5.4","created":5},{"id":"bad id","created":7}]}"#,
        )?;
        let models = openai_models(
            "fixture-key",
            Some(&format!("{address}/gateway/v1/chat/completions")),
            Duration::from_secs(2),
        )?;
        let lines = server.join().map_err(|_| "fixture failed")??;
        assert_eq!(lines[0], "GET /gateway/v1/models HTTP/1.1");
        assert!(lines.iter().any(|line| line
            .split_once(": ")
            .is_some_and(|(key, value)| key.eq_ignore_ascii_case("authorization")
                && value == "Bearer fixture-key")));
        let ids: Vec<_> = models
            .ok_or("no list")?
            .into_iter()
            .map(|model| model.id)
            .collect();
        assert_eq!(ids, ["gpt-5.4", "gpt-5.3-codex"]);
        Ok(())
    }

    #[test]
    fn a_rejected_key_is_reported_as_unauthorized() -> TestResult {
        let (address, server) = serve("401 Unauthorized", r#"{"error":{"message":"bad key"}}"#)?;
        let result = openai_models(
            "wrong-key",
            Some(&format!("{address}/v1/chat/completions")),
            Duration::from_secs(2),
        );
        server.join().map_err(|_| "fixture failed")??;
        assert_eq!(
            result.err().map(|error| error.code),
            Some("provider_unauthorized")
        );
        Ok(())
    }

    #[test]
    fn an_endpoint_without_a_model_list_yields_none() -> TestResult {
        let (address, server) = serve("404 Not Found", "{}")?;
        let result = anthropic_models(
            "fixture-key",
            Some(&format!("{address}/v1/messages")),
            Duration::from_secs(2),
        )?;
        let lines = server.join().map_err(|_| "fixture failed")??;
        assert_eq!(lines[0], "GET /v1/models?limit=1000 HTTP/1.1");
        assert!(lines.iter().any(|line| line == "x-api-key: fixture-key"));
        assert!(lines
            .iter()
            .any(|line| line == "anthropic-version: 2023-06-01"));
        assert_eq!(result, None);
        assert_eq!(
            models_address("https://gateway.example/v1/other", &["messages"])?,
            None
        );
        Ok(())
    }

    #[test]
    fn anthropic_models_show_their_display_names() -> TestResult {
        let (address, server) = serve(
            "200 OK",
            r#"{"data":[{"id":"claude-opus-5-5","display_name":"Claude Opus 5.5"},{"id":"claude-haiku-5-5","display_name":""}],"has_more":false}"#,
        )?;
        let models = anthropic_models(
            "fixture-key",
            Some(&format!("{address}/v1/messages")),
            Duration::from_secs(2),
        )?;
        server.join().map_err(|_| "fixture failed")??;
        assert_eq!(
            models,
            Some(vec![
                Listed {
                    id: "claude-opus-5-5".into(),
                    label: "Claude Opus 5.5".into()
                },
                Listed {
                    id: "claude-haiku-5-5".into(),
                    label: "claude-haiku-5-5".into()
                },
            ])
        );
        Ok(())
    }

    #[test]
    fn a_known_model_reports_its_published_window_and_output_limit() {
        assert_eq!(
            limits("gpt-5.4"),
            Some(ModelLimits {
                context_window: 1_050_000,
                max_output_tokens: 128_000
            })
        );
        assert_eq!(
            limits("gpt-5.4-mini").map(|found| found.context_window),
            Some(400_000)
        );
        assert_eq!(
            limits("claude-haiku-4-5").map(|found| found.max_output_tokens),
            Some(64_000)
        );
    }

    #[test]
    fn current_gpt_models_use_published_api_limits() {
        for id in [
            "gpt-6.3-astra",
            "gpt-6.2-astra",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-6.1-sol",
            "gpt-6-astra",
            "gpt-6-sol",
            "gpt-6-luna",
            "gpt-5.6-luna",
        ] {
            assert_eq!(limits(id), Some(limits_of(1_050_000, 128_000)), "{id}");
        }
    }

    #[test]
    fn a_gateway_prefixed_id_resolves_to_the_same_limits() {
        for id in ["openai/gpt-5.4", "OpenAI/GPT-5.4", "azure/openai/gpt-5.4"] {
            assert_eq!(limits(id), limits("gpt-5.4"), "{id}");
        }
        for id in [
            "bedrock/claude-opus-5-5",
            "anthropic/claude-opus-5-5",
            "us.anthropic.claude-opus-5-5-v1:0",
        ] {
            assert_eq!(limits(id), limits("claude-opus-5-5"), "{id}");
            assert!(limits(id).is_some(), "{id}");
        }
    }

    #[test]
    fn an_unknown_model_has_no_limits() {
        assert_eq!(limits("claude-x"), None);
        assert_eq!(limits("openai/gpt-7"), None);
    }
}
