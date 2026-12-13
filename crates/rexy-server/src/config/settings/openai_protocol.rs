//! Select the `OpenAI` wire protocol without changing the credential's endpoint.

use crate::Failure;
use serde::{Deserialize, Serialize};
use url::Url;

const OFFICIAL_BASE: &str = "https://api.openai.com/v1";
pub(super) const OFFICIAL_RESPONSES: &str = "https://api.openai.com/v1/responses";
pub(super) const OFFICIAL_CHAT: &str = "https://api.openai.com/v1/chat/completions";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Protocol {
    Responses,
    ChatCompletions,
}

impl Protocol {
    pub(crate) fn gateway_default(model: &str) -> Self {
        let name = model
            .rsplit('/')
            .next()
            .unwrap_or(model)
            .to_ascii_lowercase();
        let major = name
            .strip_prefix("gpt-")
            .and_then(|version| version.split(['.', '-']).next())
            .and_then(|major| major.parse::<u32>().ok());
        if major.is_some_and(|major| major >= 5) {
            Self::Responses
        } else {
            Self::ChatCompletions
        }
    }

    pub(super) fn other(self) -> Self {
        match self {
            Self::Responses => Self::ChatCompletions,
            Self::ChatCompletions => Self::Responses,
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self, Failure> {
        match value {
            "responses" => Ok(Self::Responses),
            "chat_completions" => Ok(Self::ChatCompletions),
            _ => Err("Set OPENAI_API_PROTOCOL to responses or chat_completions.".into()),
        }
    }

    pub(super) fn suffix(self) -> &'static [&'static str] {
        match self {
            Self::Responses => &["responses"],
            Self::ChatCompletions => &["chat", "completions"],
        }
    }
}

/// Select a full endpoint and wire shape together. The model determines the
/// default only when the gateway supplied a base URL and left the protocol open.
pub(super) fn resolve(
    endpoint: Option<&str>,
    base: Option<&str>,
    requested: Option<Protocol>,
    websocket: bool,
    model: &str,
) -> Result<(Protocol, Option<String>), Failure> {
    if let Some(endpoint) = endpoint {
        let recognized = protocol_of(endpoint);
        let protocol = requested
            .or(recognized)
            .unwrap_or(Protocol::ChatCompletions);
        if recognized.is_some_and(|kind| kind != protocol) {
            return Err("The OpenAI protocol does not match the configured endpoint.".into());
        }
        return validate_websocket(protocol, Some(endpoint.to_owned()), websocket);
    }

    let protocol = requested.unwrap_or_else(|| {
        if is_official_base(base) || websocket {
            Protocol::Responses
        } else {
            Protocol::gateway_default(model)
        }
    });
    let endpoint = base
        .map(|base| append_suffix(base, protocol.suffix()))
        .transpose()?;
    validate_websocket(protocol, endpoint, websocket)
}

pub(super) fn is_official_base(base: Option<&str>) -> bool {
    base.is_none_or(|base| base.trim_end_matches('/') == OFFICIAL_BASE)
}

fn protocol_of(endpoint: &str) -> Option<Protocol> {
    let url = Url::parse(endpoint).ok()?;
    let path = url.path().trim_end_matches('/');
    if path.ends_with("/responses") {
        Some(Protocol::Responses)
    } else if path.ends_with("/chat/completions") {
        Some(Protocol::ChatCompletions)
    } else {
        None
    }
}

pub(super) fn append_suffix(base: &str, suffix: &[&str]) -> Result<String, Failure> {
    let invalid = || "Set OPENAI_BASE_URL to an absolute provider base URL.";
    let mut url = Url::parse(base).map_err(|_| invalid())?;
    url.path_segments_mut()
        .map_err(|()| invalid())?
        .pop_if_empty()
        .extend(suffix);
    Ok(url.into())
}

fn validate_websocket(
    protocol: Protocol,
    endpoint: Option<String>,
    websocket: bool,
) -> Result<(Protocol, Option<String>), Failure> {
    if websocket
        && (protocol != Protocol::Responses
            || endpoint
                .as_deref()
                .is_some_and(|endpoint| endpoint != OFFICIAL_RESPONSES))
    {
        return Err("responses_websocket requires the official OpenAI Responses endpoint.".into());
    }
    Ok((protocol, endpoint))
}
