use crate::{decision::Decider, Result};
use clap::Args;
use std::{
    env, fs,
    io::{self, Read},
    path::Path,
};
use url::Url;

const KEY: &str = "OPENAI_API_KEY";
const BASE_URL: &str = "OPENAI_BASE_URL";
const DECISIONS_URL: &str = "OPENAI_DECISIONS_URL";
const CHAT_MODEL: &str = "gpt-6.2-sol";
const DECISION_MODEL: &str = "gpt-6-luna";
const ENV_LIMIT: u64 = 262_144;

#[derive(Args)]
pub struct Options {
    /// Enable the default development models when an `OpenAI` key is available.
    #[arg(long)]
    dev: bool,
    /// Run with local models even when an `OpenAI` key is available.
    #[arg(long, conflicts_with_all = ["chat_model", "decision_model", "remote_drafts"])]
    offline: bool,
    /// Select the `OpenAI` model for chat and investigations.
    #[arg(long)]
    chat_model: Option<String>,
    /// Select the `OpenAI` model for Decisions.
    #[arg(long)]
    decision_model: Option<String>,
    /// Send typed drafts to the configured Decisions service for card selection.
    #[arg(long)]
    remote_drafts: bool,
}

#[derive(Clone)]
pub struct ChatSettings {
    pub model: String,
    pub key: String,
    pub endpoint: Option<String>,
}

pub struct Configured {
    pub chat: Option<ChatSettings>,
    pub decision: Option<Decider>,
}

impl Configured {
    pub fn offline() -> Self {
        Self {
            chat: None,
            decision: None,
        }
    }
}

impl Options {
    pub fn configure(self) -> Result<Configured> {
        let explicit =
            self.chat_model.is_some() || self.decision_model.is_some() || self.remote_drafts;
        let enabled = !self.offline && (self.dev || explicit);
        if !enabled {
            return Ok(Configured::offline());
        }
        let dotenv = read_dotenv(Path::new(".env"))?;
        let endpoints = Endpoints::load(&dotenv)?;
        let (chat_model, decision_model) = self.models(&endpoints)?;
        let key = setting(&dotenv, KEY)?
            .map(|value| token(&value))
            .transpose()?;
        match key {
            Some(key) => Ok(Configured {
                chat: chat_model.map(|model| ChatSettings {
                    model,
                    key: key.clone(),
                    endpoint: endpoints.responses,
                }),
                decision: decision_model.map(|model| {
                    Decider::configured(model, key, self.remote_drafts, endpoints.decisions)
                }),
            }),
            None if self.dev && !explicit && !endpoints.custom() => {
                println!("OpenAI key unavailable in the environment or .env. Running offline.");
                Ok(Configured::offline())
            }
            None => Err("Set OPENAI_API_KEY in the environment or the repo-root .env file.".into()),
        }
    }

    fn models(&self, endpoints: &Endpoints) -> Result<(Option<String>, Option<String>)> {
        if endpoints.custom() {
            if endpoints.responses.is_none() && self.chat_model.is_some() {
                return Err(
                    "Set OPENAI_BASE_URL to use --chat-model with a custom Decisions endpoint."
                        .into(),
                );
            }
            if endpoints.decisions.is_none()
                && (self.remote_drafts || self.decision_model.is_some())
            {
                return Err("Set OPENAI_DECISIONS_URL to enable --remote-drafts or --decision-model with a custom gateway.".into());
            }
            let chat = endpoints.responses.as_ref().map(|_| {
                self.chat_model
                    .clone()
                    .unwrap_or_else(|| CHAT_MODEL.to_owned())
            });
            let decision = endpoints.decisions.as_ref().map(|_| {
                self.decision_model
                    .clone()
                    .unwrap_or_else(|| DECISION_MODEL.to_owned())
            });
            return Ok((chat, decision));
        }

        let chat_model = self
            .chat_model
            .clone()
            .or_else(|| self.dev.then(|| CHAT_MODEL.to_owned()));
        let decision_model = self.decision_model.clone().or_else(|| {
            (self.dev || self.remote_drafts || chat_model.is_some())
                .then(|| DECISION_MODEL.to_owned())
        });
        Ok((chat_model, decision_model))
    }
}

struct Endpoints {
    responses: Option<String>,
    decisions: Option<String>,
}

impl Endpoints {
    fn load(dotenv: &str) -> Result<Self> {
        let responses = setting(dotenv, BASE_URL)?
            .map(|value| responses_endpoint(&value))
            .transpose()?;
        let decisions = setting(dotenv, DECISIONS_URL)?
            .map(|value| endpoint(&value, DECISIONS_URL).map(String::from))
            .transpose()?;
        Ok(Self {
            responses,
            decisions,
        })
    }

    fn custom(&self) -> bool {
        self.responses.is_some() || self.decisions.is_some()
    }
}

fn responses_endpoint(value: &str) -> Result<String> {
    let mut url = endpoint(value, BASE_URL)?;
    url.path_segments_mut()
        .map_err(|()| "OPENAI_BASE_URL does not support a Responses path.")?
        .pop_if_empty()
        .push("responses");
    Ok(url.into())
}

fn endpoint(value: &str, name: &str) -> Result<Url> {
    let invalid = || {
        format!("Set {name} to an HTTPS URL (HTTP is allowed on loopback only), without user info, a query, or a fragment.")
    };
    let url = Url::parse(value).map_err(|_| invalid())?;
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(name)) => name == "localhost",
        None => return Err(invalid().into()),
    };
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid().into());
    }
    Ok(url)
}

fn setting(dotenv: &str, name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) if name != KEY || !value.trim().is_empty() => Ok(Some(value.trim().to_owned())),
        Err(env::VarError::NotUnicode(_)) => Err(format!("{name} has an invalid format.").into()),
        _ => dotenv_value(dotenv, name),
    }
}

fn read_dotenv(path: &Path) -> Result<String> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err("Expected a regular .env file.".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(_) => return Err("Could not read the .env file.".into()),
    }
    let mut text = String::new();
    fs::File::open(path)?
        .take(ENV_LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|_| "Could not read the .env file.")?;
    if text.len() as u64 > ENV_LIMIT {
        return Err("The .env file exceeds its size limit.".into());
    }
    Ok(text)
}

fn dotenv_value(text: &str, setting: &str) -> Result<Option<String>> {
    let mut values = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (name, value) = line.split_once('=')?;
            (name.trim() == setting).then_some(value.trim())
        });
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(format!("The .env file defines {setting} more than once.").into());
    }
    let value = if let Some(quote @ ('\'' | '"')) = value.chars().next() {
        value[1..]
            .split_once(quote)
            .filter(|(_, rest)| rest.trim().is_empty() || rest.trim_start().starts_with('#'))
            .map(|(key, _)| key)
    } else {
        value
            .split_once(char::is_whitespace)
            .map_or(Some(value), |(key, rest)| {
                rest.trim_start().starts_with('#').then_some(key)
            })
    };
    Ok(Some(
        value
            .ok_or_else(|| format!("{setting} in .env must be a literal value."))?
            .to_owned(),
    ))
}

fn token(value: &str) -> Result<String> {
    if !value.is_empty()
        && value.len() <= 32_768
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
    {
        Ok(value.to_owned())
    } else {
        Err("OPENAI_API_KEY must be a literal token.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_literal_openai_key() -> crate::Result<()> {
        let input =
            "\u{feff}OTHER=$(unexpected)\r\nexport OPENAI_API_KEY='synthetic-token' # comment\r\n";
        assert_eq!(
            dotenv_value(input, KEY)?.as_deref(),
            Some("synthetic-token")
        );
        assert_eq!(dotenv_value("OTHER=unrelated", KEY)?, None);
        assert!(
            token(&dotenv_value("OPENAI_API_KEY=\"$OTHER\"", KEY)?.ok_or("Missing test key")?)
                .is_err()
        );
        assert!(dotenv_value("OPENAI_API_KEY=one\nOPENAI_API_KEY=two", KEY).is_err());
        Ok(())
    }

    #[test]
    fn appends_responses_without_losing_the_gateway_path() -> Result<()> {
        for base in [
            "https://gateway.example/openai/v1",
            "https://gateway.example/openai/v1/",
        ] {
            assert_eq!(
                responses_endpoint(base)?,
                "https://gateway.example/openai/v1/responses"
            );
        }
        assert!(responses_endpoint("").is_err());
        assert!(responses_endpoint("http://gateway.example/v1").is_err());
        assert!(responses_endpoint("https://gateway.example/v1?key=synthetic").is_err());
        assert!(endpoint(
            "https://user:example@gateway.example/v1/decisions",
            DECISIONS_URL
        )
        .is_err());
        assert!(endpoint(
            "https://gateway.example/v1/decisions#synthetic",
            DECISIONS_URL
        )
        .is_err());
        Ok(())
    }
}
