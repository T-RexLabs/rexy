use crate::{decision::Decider, Result};
use clap::Args;
use std::{
    env, fs,
    io::{self, Read},
    path::Path,
};

const KEY: &str = "OPENAI_API_KEY";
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
    /// Send typed drafts to `OpenAI` Decisions for card selection.
    #[arg(long)]
    remote_drafts: bool,
}

#[derive(Clone)]
pub struct ChatSettings {
    pub model: String,
    pub key: String,
}

pub struct Configured {
    pub chat: Option<ChatSettings>,
    pub decision: Option<Decider>,
}

impl Options {
    pub fn configure(self) -> Result<Configured> {
        let explicit =
            self.chat_model.is_some() || self.decision_model.is_some() || self.remote_drafts;
        let enabled = !self.offline && (self.dev || explicit);
        if !enabled {
            return Ok(Configured {
                chat: None,
                decision: None,
            });
        }
        let chat_model = self
            .chat_model
            .or_else(|| self.dev.then(|| CHAT_MODEL.to_owned()));
        let decision_model = self.decision_model.or_else(|| {
            (self.dev || self.remote_drafts || chat_model.is_some())
                .then(|| DECISION_MODEL.to_owned())
        });
        match credential(Path::new(".env"))? {
            Some(key) => Ok(Configured {
                chat: chat_model.map(|model| ChatSettings {
                    model,
                    key: key.clone(),
                }),
                decision: decision_model
                    .map(|model| Decider::configured(model, key, self.remote_drafts)),
            }),
            None if self.dev && !explicit => {
                println!("OpenAI key unavailable in the environment or .env. Running offline.");
                Ok(Configured {
                    chat: None,
                    decision: None,
                })
            }
            None => Err("Set OPENAI_API_KEY in the environment or the repo-root .env file.".into()),
        }
    }
}

fn credential(path: &Path) -> Result<Option<String>> {
    match env::var(KEY) {
        Ok(value) if !value.trim().is_empty() => return token(value.trim()).map(Some),
        Err(env::VarError::NotUnicode(_)) => {
            return Err("OPENAI_API_KEY has an invalid format.".into())
        }
        _ => {}
    }

    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err("Expected a regular .env file.".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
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
    dotenv_key(&text)
}

fn dotenv_key(text: &str) -> Result<Option<String>> {
    let mut values = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (name, value) = line.split_once('=')?;
            (name.trim() == KEY).then_some(value.trim())
        });
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err("The .env file defines OPENAI_API_KEY more than once.".into());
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
    token(value.unwrap_or_default()).map(Some)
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
    use super::dotenv_key;

    #[test]
    fn reads_only_the_literal_openai_key() -> crate::Result<()> {
        let input =
            "\u{feff}OTHER=$(unexpected)\r\nexport OPENAI_API_KEY='synthetic-token' # comment\r\n";
        assert_eq!(dotenv_key(input)?.as_deref(), Some("synthetic-token"));
        assert_eq!(dotenv_key("OTHER=unrelated")?, None);
        assert!(dotenv_key("OPENAI_API_KEY=\"$OTHER\"").is_err());
        assert!(dotenv_key("OPENAI_API_KEY=one\nOPENAI_API_KEY=two").is_err());
        Ok(())
    }
}
