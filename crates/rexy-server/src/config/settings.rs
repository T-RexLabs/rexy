use crate::Failure;
use harness_runtime::model::{triage::Classifier, Anthropic, OpenAi, Provider};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::File,
    io::{self, Read},
    num::NonZeroU32,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    conversation: Option<ModelSettings>,
    #[serde(skip)]
    manual_conversation: bool,
    instructions: Option<String>,
    triage: Option<TriageSettings>,
    memory: Option<MemoryPolicy>,
    extensions: Option<crate::extensions::Settings>,
    worker: Option<WorkerSettings>,
    checks: Option<crate::commands::ProjectChecks>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkerSettings {
    pub(crate) tool_calls: Option<NonZeroU32>,
    pub(crate) tokens: Option<NonZeroU32>,
    pub(crate) context_tokens: Option<NonZeroU32>,
    pub(crate) model_timeout_ms: Option<NonZeroU32>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct MemoryPolicy {
    pub(crate) retrieve: u32,
    pub(crate) capture: bool,
}

impl Default for MemoryPolicy {
    fn default() -> Self {
        Self {
            retrieve: 4,
            capture: false,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModelSettings {
    provider: Backend,
    model: String,
    endpoint: Option<String>,
    credential_env: Option<String>,
    account: Option<String>,
    #[serde(skip)]
    env_file: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TriageSettings {
    mode: TriageMode,
    provider: Backend,
    model: String,
    endpoint: Option<String>,
    credential_env: Option<String>,
    account: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TriageMode {
    Decisions,
    Structured,
}

#[derive(Clone, Copy, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(super) enum Backend {
    Openai,
    Anthropic,
    Chatgpt,
}

impl Settings {
    pub(super) fn load(
        user: Option<&Path>,
        workspace: &Path,
        use_workspace: bool,
    ) -> Result<Self, Failure> {
        let user_path = default_path();
        let mut settings = if let Some(path) = user {
            read(path)?
        } else {
            user_path
                .as_deref()
                .map(read_optional)
                .transpose()?
                .flatten()
                .unwrap_or_default()
        };
        let project = if use_workspace {
            read_optional(&workspace.join(".rexy").join("config.lua"))?
        } else {
            None
        };
        if let Some(project) = project {
            if project.conversation.is_some() {
                settings.conversation = project.conversation;
            }
            if project.instructions.is_some() {
                settings.instructions = project.instructions;
            }
            if project.triage.is_some() {
                settings.triage = project.triage;
            }
            if project.memory.is_some() {
                settings.memory = project.memory;
            }
            if project.worker.is_some() {
                settings.worker = project.worker;
            }
            if project.extensions.is_some() {
                settings.extensions = project.extensions;
            }
            if project.checks.is_some() {
                settings.checks = project.checks;
            }
        }
        settings.manual_conversation = settings.conversation.is_some();
        if user.is_none() && settings.conversation.is_none() {
            if let Some(path) = user_path {
                settings.conversation =
                    super::setup::read_choice(&path.with_file_name("provider.json"))?;
            }
        }
        if use_workspace {
            use std::fmt::Write as _;
            let workspace = crate::workspace::Workspace::open(workspace)?;
            if let Some(file) = workspace.image("AGENTS.md")? {
                let revision = crate::workspace::text_revision(&file.text);
                let instructions = settings.instructions.get_or_insert_with(String::new);
                write!(
                    instructions,
                    "\n\nProject guidance from AGENTS.md ({revision})\n{}",
                    file.text
                )?;
            }
        }
        if let Some(checks) = &settings.checks {
            crate::commands::validate_project_checks(checks)?;
        }
        Ok(settings)
    }

    pub(super) fn worker(&self) -> WorkerSettings {
        self.worker.unwrap_or_default()
    }

    pub(super) fn checks(&mut self) -> crate::commands::ProjectChecks {
        self.checks.take().unwrap_or_default()
    }

    pub(super) fn has_conversation(&self) -> bool {
        self.conversation.is_some()
    }

    pub(super) fn has_manual_conversation(&self) -> bool {
        self.manual_conversation
    }

    pub(super) fn extensions(&mut self) -> crate::extensions::Settings {
        self.extensions.take().unwrap_or_default()
    }

    pub(super) fn memory(&self) -> Result<MemoryPolicy, Failure> {
        let policy = self.memory.unwrap_or_default();
        if policy.retrieve > 8 {
            return Err("Set memory.retrieve to a value between 0 and 8.".into());
        }
        Ok(policy)
    }

    pub(super) fn model_profile(
        self,
        override_model: Option<String>,
    ) -> Result<ModelProfile, Failure> {
        let instructions = self.instructions.unwrap_or_default();
        let settings = match self.conversation {
            Some(mut settings) => {
                if let Some(model) = override_model {
                    settings.model = model;
                }
                settings
            }
            None => ModelSettings {
                model: override_model
                    .or_else(|| env::var("REXY_OPENAI_MODEL").ok())
                    .ok_or("No conversation model is configured.")?,
                provider: Backend::Openai,
                endpoint: None,
                credential_env: None,
                account: None,
                env_file: None,
            },
        };
        Ok(ModelProfile {
            settings,
            instructions,
        })
    }

    pub(super) fn triage(&mut self) -> Result<Option<Classifier>, Failure> {
        self.triage.take().map(TriageSettings::connect).transpose()
    }
}

#[derive(Clone)]
pub(crate) struct ModelProfile {
    settings: ModelSettings,
    instructions: String,
}

impl ModelProfile {
    pub(crate) fn runtime_fingerprint(&self) -> Result<String, Failure> {
        Ok(crate::improvements::digest(&serde_json::to_vec(
            &self.settings,
        )?))
    }

    pub(crate) fn instructions(&self) -> &str {
        &self.instructions
    }

    pub(crate) fn with_instructions(&self, instructions: String) -> Self {
        Self {
            settings: self.settings.clone(),
            instructions,
        }
    }

    pub(crate) fn evaluation(path: &Path) -> Result<Self, Failure> {
        Settings::load(Some(path), Path::new("."), false)?.model_profile(None)
    }

    pub(crate) fn default_model(&self) -> &str {
        &self.settings.model
    }

    pub(crate) fn connect(&self, model: Option<&str>) -> Result<Box<dyn Provider + Send>, Failure> {
        let mut settings = self.settings.clone();
        if let Some(model) = model {
            model.clone_into(&mut settings.model);
        }
        settings.connect(&self.instructions)
    }

    pub(crate) fn provider_name(&self) -> &'static str {
        match self.settings.provider {
            Backend::Openai => "OpenAI",
            Backend::Anthropic => "Anthropic",
            Backend::Chatgpt => "ChatGPT",
        }
    }

    pub(crate) fn chatgpt_account(&self) -> Option<&str> {
        matches!(self.settings.provider, Backend::Chatgpt)
            .then(|| self.settings.account.as_deref().unwrap_or("default"))
    }
}

impl TriageSettings {
    fn connect(self) -> Result<Classifier, Failure> {
        let model = ModelSettings {
            provider: self.provider,
            model: self.model,
            endpoint: self.endpoint,
            credential_env: self.credential_env,
            account: self.account,
            env_file: None,
        };
        match self.mode {
            TriageMode::Decisions => {
                if !matches!(model.provider, Backend::Openai) {
                    return Err("The decisions triage mode requires the OpenAI adapter.".into());
                }
                let access = model.access()?;
                Ok(Classifier::decisions(
                    model.model,
                    access.credential,
                    access.endpoint.as_deref(),
                )?)
            }
            TriageMode::Structured => Ok(Classifier::structured(
                model.connect(&Classifier::structured_instructions())?,
            )),
        }
    }
}

impl ModelSettings {
    pub(super) fn for_setup(provider: Backend, model: String, env_file: Option<PathBuf>) -> Self {
        Self {
            provider,
            model,
            endpoint: None,
            credential_env: None,
            account: None,
            env_file,
        }
    }

    pub(super) fn connect(self, instructions: &str) -> Result<Box<dyn Provider + Send>, Failure> {
        if matches!(self.provider, Backend::Chatgpt) {
            if self.endpoint.is_some() || self.credential_env.is_some() || self.env_file.is_some() {
                return Err("ChatGPT plan usage requires the official Responses endpoint and a signed-in account.".into());
            }
            return crate::auth::provider(self.model, self.account.as_deref(), instructions);
        }
        if self.account.is_some() {
            return Err("Select a ChatGPT provider to set an account label.".into());
        }
        let Access {
            credential,
            endpoint,
        } = self.access()?;
        let provider: Box<dyn Provider + Send> = match self.provider {
            Backend::Openai => Box::new(OpenAi::configured(
                self.model,
                credential,
                endpoint.as_deref(),
                instructions,
            )?),
            Backend::Chatgpt => return Err("ChatGPT account configuration is unavailable.".into()),
            Backend::Anthropic => Box::new(Anthropic::configured(
                self.model,
                credential,
                endpoint.as_deref(),
                instructions,
            )?),
        };
        Ok(provider)
    }

    /// Resolves the key and endpoint from one source, so a base URL can only
    /// come from where the key itself came from.
    fn access(&self) -> Result<Access, Failure> {
        if let Some(path) = &self.env_file {
            if self.endpoint.is_some() || self.credential_env.is_some() {
                return Err(
                    "A .env file can supply a key for an official provider endpoint.".into(),
                );
            }
            let (key, base_url) = match self.provider {
                Backend::Openai => ("OPENAI_API_KEY", Some(BASE_URL)),
                Backend::Anthropic => ("ANTHROPIC_API_KEY", None),
                Backend::Chatgpt => return Err("ChatGPT uses browser sign-in.".into()),
            };
            let file = super::setup::file_access(path, key, base_url)?;
            return Ok(Access {
                credential: file.credential,
                endpoint: file.base_url.as_deref().map(chat_endpoint).transpose()?,
            });
        }
        let credential = self.credential()?;
        let endpoint = match (&self.endpoint, self.provider) {
            (Some(endpoint), _) => Some(endpoint.clone()),
            (None, Backend::Openai) => env::var(BASE_URL)
                .ok()
                .filter(|value| !value.is_empty())
                .as_deref()
                .map(chat_endpoint)
                .transpose()?,
            (None, Backend::Anthropic | Backend::Chatgpt) => None,
        };
        Ok(Access {
            credential,
            endpoint,
        })
    }

    fn credential(&self) -> Result<String, Failure> {
        if let Some(name) = &self.credential_env {
            if name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                return Err("Invalid credential environment variable name.".into());
            }
            return Ok(
                env::var(name).map_err(|_| format!("Set {name} in the server environment."))?
            );
        }
        match self.provider {
            Backend::Chatgpt => Err("ChatGPT plan usage requires an account.".into()),
            Backend::Openai if self.endpoint.is_some() => {
                Err("Set credential_env for a custom OpenAI endpoint.".into())
            }
            Backend::Openai => Ok(env::var("OPENAI_API_KEY")
                .or_else(|_| env::var("HARNESS_OPENAI_API_KEY"))
                .map_err(|_| "Set OPENAI_API_KEY in the server environment.")?),
            Backend::Anthropic if self.endpoint.is_some() => {
                Err("Set credential_env for a custom Anthropic endpoint.".into())
            }
            Backend::Anthropic => Ok(env::var("ANTHROPIC_API_KEY")
                .map_err(|_| "Set ANTHROPIC_API_KEY in the server environment.")?),
        }
    }
}

struct Access {
    credential: String,
    endpoint: Option<String>,
}

const BASE_URL: &str = "OPENAI_BASE_URL";

/// Maps an OpenAI-compatible base URL such as `https://gateway/v1` to its
/// Chat Completions endpoint. The provider validates the scheme and host.
fn chat_endpoint(base_url: &str) -> Result<String, Failure> {
    let invalid = || format!("Set {BASE_URL} to an absolute HTTPS URL.");
    let mut url = url::Url::parse(base_url).map_err(|_| invalid())?;
    url.path_segments_mut()
        .map_err(|()| invalid())?
        .pop_if_empty()
        .extend(["chat", "completions"]);
    Ok(url.into())
}

fn read(path: &Path) -> Result<Settings, Failure> {
    let mut source = Vec::new();
    File::open(path)?
        .take(256 * 1024 + 1)
        .read_to_end(&mut source)?;
    // Do not copy Lua diagnostics into the server protocol. A script can put its
    // own source values in an error message.
    rexy_lua::Engine::new()?
        .evaluate(&source, path)
        .map_err(|_| format!("Invalid Rexy configuration in {}.", path.display()).into())
}

pub(super) fn read_optional(path: &Path) -> Result<Option<Settings>, Failure> {
    match read(path) {
        Ok(settings) => Ok(Some(settings)),
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

pub(super) fn default_path() -> Option<PathBuf> {
    let directory = if cfg!(windows) {
        PathBuf::from(env::var_os("APPDATA")?)
    } else {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?
    };
    Some(directory.join("rexy").join("init.lua"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_settings(dotenv: &str) -> Result<(tempfile::TempDir, ModelSettings), Failure> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(".env");
        std::fs::write(&path, dotenv)?;
        let settings = ModelSettings::for_setup(Backend::Openai, "model".to_owned(), Some(path));
        Ok((directory, settings))
    }

    #[test]
    fn a_dotenv_base_url_routes_its_own_key_to_the_gateway() -> Result<(), Failure> {
        let (_directory, settings) = file_settings(
            "OPENAI_API_KEY=synthetic-token\nOPENAI_BASE_URL=https://gateway.example/v1/\n",
        )?;
        let access = settings.access()?;
        assert_eq!(access.credential, "synthetic-token");
        assert_eq!(
            access.endpoint.as_deref(),
            Some("https://gateway.example/v1/chat/completions")
        );

        let (_directory, official) = file_settings("OPENAI_API_KEY=synthetic-token\n")?;
        assert_eq!(official.access()?.endpoint, None);
        Ok(())
    }

    #[test]
    fn a_base_url_must_be_an_absolute_url() {
        assert!(chat_endpoint("gateway.example/v1").is_err());
        assert!(chat_endpoint("mailto:gateway@example").is_err());
        assert!(matches!(
            chat_endpoint("http://127.0.0.1:8080").as_deref(),
            Ok("http://127.0.0.1:8080/chat/completions")
        ));
    }
}
