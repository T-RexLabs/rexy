use super::settings::{self, Backend, ModelSettings};
use crate::Failure;
#[cfg(unix)]
use cap_fs_ext::OpenOptionsSyncExt;
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use clap::Args;
use rexy_protocol::{
    read_frame, write_frame, RemoteError, Reply, ReplyBody, Request, JSON_RPC, SETUP_REPAIR,
    SETUP_REQUIRED, VERSION,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub(super) struct Issue {
    pub(super) code: i32,
    message: String,
}

impl Issue {
    pub(super) fn repair(error: &dyn std::error::Error) -> Self {
        Self::provider(error, false)
    }

    pub(super) fn provider(error: &dyn std::error::Error, can_configure: bool) -> Self {
        let code = if can_configure {
            SETUP_REQUIRED
        } else {
            SETUP_REPAIR
        };
        Self {
            code,
            message: error.to_string(),
        }
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Issue {}

pub(crate) fn startup_failure(error: Failure, setup_client: bool) -> Result<(), Failure> {
    let Some(issue) = error.downcast_ref::<Issue>().filter(|_| setup_client) else {
        return Err(error);
    };
    let Some(line) = read_frame(&mut io::stdin().lock())? else {
        return Ok(());
    };
    let request: Request = serde_json::from_slice(&line)?;
    let error = if request.jsonrpc == JSON_RPC
        && request.method == "initialize"
        && request.params["version"] == VERSION
    {
        RemoteError {
            code: issue.code,
            message: issue.message.clone(),
        }
    } else {
        RemoteError {
            code: -32001,
            message: "Initialize the Rexy protocol first.".into(),
        }
    };
    write_frame(
        &mut io::stdout().lock(),
        &Reply {
            jsonrpc: JSON_RPC.into(),
            id: Some(request.id),
            body: ReplyBody::Failure { error },
        },
    )?;
    Ok(())
}

#[derive(Args)]
pub(crate) struct Options {
    #[arg(long, value_enum)]
    provider: Backend,
    #[arg(long)]
    model: String,
    #[arg(long)]
    env_file: Option<PathBuf>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedProvider {
    provider: Backend,
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    env_file: Option<PathBuf>,
}

impl SavedProvider {
    fn settings(self) -> ModelSettings {
        ModelSettings::for_setup(self.provider, self.model, self.env_file)
    }

    fn validate(&self) -> Result<(), Failure> {
        ModelSettings::for_setup(self.provider, self.model.clone(), self.env_file.clone())
            .connect("")?;
        Ok(())
    }
}

pub(crate) fn configure(options: &Options) -> Result<(), Failure> {
    let user =
        settings::default_path().ok_or("The user configuration directory is unavailable.")?;
    if settings::read_optional(&user)?.is_some_and(|settings| settings.has_conversation()) {
        return Err(format!("Edit the provider in {}, then retry.", user.display()).into());
    }
    let model = options.model.trim().to_owned();
    if model.is_empty()
        || model.len() > 256
        || model
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err("Enter a model ID of up to 256 bytes with no spaces.".into());
    }
    if matches!(options.provider, Backend::Chatgpt) && options.env_file.is_some() {
        return Err("ChatGPT uses browser sign-in.".into());
    }
    let source = options.env_file.as_deref().map(env_path).transpose()?;
    let config = SavedProvider {
        provider: options.provider,
        model,
        env_file: source,
    };
    config.validate()?;

    let directory = user
        .parent()
        .ok_or("The user configuration directory is unavailable.")?;
    fs::create_dir_all(directory)?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(temp.as_file_mut(), &config)?;
    writeln!(temp)?;
    temp.as_file().sync_all()?;
    temp.persist(directory.join("provider.json"))
        .map_err(|error| error.error)?;
    Ok(())
}

pub(super) fn read_choice(path: &Path) -> Result<Option<ModelSettings>, Failure> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut source = Vec::new();
    file.take(16_385).read_to_end(&mut source)?;
    if source.len() > 16_384 {
        return Err(format!(
            "Rexy provider settings exceed their size limit in {}.",
            path.display()
        )
        .into());
    }
    let config = serde_json::from_slice::<SavedProvider>(&source)
        .map_err(|_| format!("Invalid Rexy provider settings in {}.", path.display()))?;
    Ok(Some(config.settings()))
}

pub(crate) fn setup_models() -> Result<(), Failure> {
    let models = crate::auth::setup_model_ids()?;
    serde_json::to_writer(io::stdout().lock(), &models)?;
    Ok(())
}

fn env_path(path: &Path) -> Result<PathBuf, Failure> {
    if path.file_name().is_none_or(|name| name != ".env")
        || !path.symlink_metadata().is_ok_and(|info| info.is_file())
    {
        return Err("Choose a regular .env file in the workspace.".into());
    }
    Ok(path.canonicalize()?)
}

pub(super) fn file_credential(path: &Path, name: &str) -> Result<String, Failure> {
    let path = env_path(path)?;
    let mut text = String::new();
    let parent = path
        .parent()
        .ok_or("Choose a regular .env file in the workspace.")?;
    let directory = Dir::open_ambient_dir(parent, ambient_authority())?;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    options.nonblock(true);
    let file = directory.open_with(".env", &options)?;
    if !file.metadata()?.is_file() {
        return Err("Choose a regular .env file in the workspace.".into());
    }
    file.take(262_145).read_to_string(&mut text).map_err(|_| {
        format!(
            "Could not read the selected .env file at {}.",
            path.display()
        )
    })?;
    if text.len() > 262_144 {
        return Err("The selected .env file exceeds its size limit.".into());
    }
    extract_key(&text, name).map_err(Into::into)
}

fn extract_key(text: &str, name: &str) -> Result<String, &'static str> {
    let lines = text.trim_start_matches('\u{feff}').lines();
    let mut values = lines.filter_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").map_or(line, str::trim_start);
        let (key, value) = line.split_once('=')?;
        (key.trim() == name).then_some(value.trim())
    });
    let value = values
        .next()
        .ok_or("The selected .env file does not contain the provider key.")?;
    if values.next().is_some() {
        return Err("The selected .env file defines the provider key more than once.");
    }
    // Token values need no interpolation or escapes. Other lines remain data.
    let value = if let Some(quote @ ('"' | '\'')) = value.chars().next() {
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
    value
        .filter(|key| {
            !key.is_empty()
                && key.len() <= 32_768
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
        })
        .map(str::to_owned)
        .ok_or("The provider key in the selected .env file has an invalid format.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotenv_reads_only_the_selected_literal_credential() -> Result<(), Failure> {
        let text =
            "\u{feff}OTHER=$(unexpected)\r\nexport OPENAI_API_KEY='synthetic-token' # selected\r\n";
        assert_eq!(extract_key(text, "OPENAI_API_KEY")?, "synthetic-token");
        assert!(extract_key(text, "ANTHROPIC_API_KEY").is_err());
        assert!(extract_key("OPENAI_API_KEY=\"$OTHER\"", "OPENAI_API_KEY").is_err());
        assert!(extract_key("OPENAI_API_KEY=one\nOPENAI_API_KEY=two", "OPENAI_API_KEY").is_err());
        Ok(())
    }
}
