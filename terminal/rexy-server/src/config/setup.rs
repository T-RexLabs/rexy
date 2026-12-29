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
    time::Duration,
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

/// Reports a setup issue to the supervisor that started this server.
pub(crate) fn report_failure(error: Failure) -> Result<(), Failure> {
    let Some(issue) = error.downcast_ref::<Issue>() else {
        return Err(error);
    };
    crate::startup::report(&crate::startup::Report::Issue(RemoteError {
        code: issue.code,
        message: issue.message.clone(),
    }))?;
    Ok(())
}

pub(crate) fn startup_failure(error: Failure, setup_client: bool) -> Result<(), Failure> {
    let Some(issue) = error.downcast_ref::<Issue>().filter(|_| setup_client) else {
        return Err(error);
    };
    initialization_error(issue.code, &issue.message)
}

pub(crate) fn initialization_error(code: i32, message: &str) -> Result<(), Failure> {
    let Some(line) = read_frame(&mut io::stdin().lock())? else {
        return Ok(());
    };
    let request: Request = serde_json::from_slice(&line)?;
    let error = if request.jsonrpc == JSON_RPC
        && request.method == "initialize"
        && request.params["version"] == VERSION
    {
        RemoteError {
            code,
            message: message.to_owned(),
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

/// Which models to list while setting up a provider.
#[derive(Args)]
pub(crate) struct ModelOptions {
    /// An API-key provider; without it, lists the models of the signed-in account.
    #[arg(long, value_enum)]
    provider: Option<Backend>,
    #[arg(long, requires = "provider")]
    env_file: Option<PathBuf>,
}

/// How long setup waits for a provider's model list.
const LISTING_TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) fn setup_models(options: &ModelOptions) -> Result<(), Failure> {
    let models = match options.provider {
        None | Some(Backend::Chatgpt) if options.env_file.is_some() => {
            return Err("ChatGPT uses browser sign-in.".into())
        }
        None | Some(Backend::Chatgpt) => crate::auth::setup_models()?,
        Some(provider) => {
            let source = options.env_file.as_deref().map(env_path).transpose()?;
            ModelSettings::for_setup(provider, String::new(), source).models(LISTING_TIMEOUT)?
        }
    };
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

/// What a selected `.env` file supplies for an API-key provider.
pub(super) struct FileAccess {
    pub(super) credential: String,
    pub(super) base_url: Option<String>,
    pub(super) protocol: Option<String>,
}

/// Reads the provider key and, when the provider has one, its base URL setting.
pub(super) fn file_access(
    path: &Path,
    key: &str,
    base_url: Option<&str>,
) -> Result<FileAccess, Failure> {
    let text = read_env(path)?;
    let credential = extract_key(&text, key)?;
    let base_url = base_url
        .map(|name| literal(&text, name))
        .transpose()?
        .flatten()
        .map(str::to_owned);
    let protocol = if key == "OPENAI_API_KEY" {
        literal(&text, "OPENAI_API_PROTOCOL")?.map(str::to_owned)
    } else {
        None
    };
    Ok(FileAccess {
        credential,
        base_url,
        protocol,
    })
}

/// An existing workspace source takes precedence even when its values need repair.
pub(super) fn file_mentions_provider(path: &Path, key: &str, base: &str) -> Result<bool, Failure> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let text = read_env(path)?;
    Ok(!matches!(literal(&text, key), Ok(None))
        || !matches!(literal(&text, base), Ok(None))
        || (key == "OPENAI_API_KEY" && !matches!(literal(&text, "OPENAI_API_PROTOCOL"), Ok(None))))
}

fn read_env(path: &Path) -> Result<String, Failure> {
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
    Ok(text)
}

fn extract_key(text: &str, name: &str) -> Result<String, String> {
    literal(text, name)?
        .filter(|key| {
            key.len() <= 32_768
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
        })
        .map(str::to_owned)
        .ok_or_else(|| {
            "The provider key in the selected .env file is missing or has an invalid format."
                .to_owned()
        })
}

/// Returns the single literal value assigned to `name`, if any.
fn literal<'a>(text: &'a str, name: &str) -> Result<Option<&'a str>, String> {
    let lines = text.trim_start_matches('\u{feff}').lines();
    let mut values = lines.filter_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").map_or(line, str::trim_start);
        let (key, value) = line.split_once('=')?;
        (key.trim() == name).then_some(value.trim())
    });
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(format!(
            "The selected .env file defines {name} more than once."
        ));
    }
    // Values need no interpolation or escapes. Other lines remain data.
    let value = if let Some(quote @ ('"' | '\'')) = value.chars().next() {
        value[1..]
            .split_once(quote)
            .filter(|(_, rest)| rest.trim().is_empty() || rest.trim_start().starts_with('#'))
            .map(|(value, _)| value)
    } else {
        value
            .split_once(char::is_whitespace)
            .map_or(Some(value), |(value, rest)| {
                rest.trim_start().starts_with('#').then_some(value)
            })
    };
    value
        .filter(|value| !value.is_empty() && !value.contains('$'))
        .map(Some)
        .ok_or_else(|| format!("{name} in the selected .env file has an invalid format."))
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

    #[test]
    fn dotenv_base_url_is_optional_and_literal() -> Result<(), Failure> {
        let text = "OPENAI_API_KEY=synthetic-token\nOPENAI_BASE_URL=\"https://proxy.example/v1\" # gateway\n";
        assert_eq!(
            literal(text, "OPENAI_BASE_URL")?,
            Some("https://proxy.example/v1")
        );
        assert_eq!(
            literal("OPENAI_API_KEY=synthetic-token", "OPENAI_BASE_URL")?,
            None
        );
        assert!(literal("OPENAI_BASE_URL=$GATEWAY", "OPENAI_BASE_URL").is_err());
        assert!(literal("OPENAI_BASE_URL=\nOPENAI_BASE_URL=x", "OPENAI_BASE_URL").is_err());
        Ok(())
    }
}
