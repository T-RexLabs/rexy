use crate::Failure;
use harness_runtime::model::{triage::Classifier, Anthropic, OpenAi, Provider};
use serde::Deserialize;
use std::{
    env,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    conversation: Option<ModelSettings>,
    instructions: Option<String>,
    triage: Option<TriageSettings>,
    memory: Option<MemoryPolicy>,
    extensions: Option<crate::extensions::Settings>,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelSettings {
    provider: Backend,
    model: String,
    endpoint: Option<String>,
    credential_env: Option<String>,
    account: Option<String>,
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

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Backend {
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
        let mut settings = match user {
            Some(path) => read(path)?,
            None => match default_path().map(|path| read(&path)).transpose() {
                Ok(settings) => settings.unwrap_or_default(),
                Err(error)
                    if error
                        .downcast_ref::<io::Error>()
                        .is_some_and(|error| error.kind() == io::ErrorKind::NotFound) =>
                {
                    Self::default()
                }
                Err(error) => return Err(error),
            },
        };
        if use_workspace {
            let project = read(&workspace.join(".rexy").join("config.lua"))?;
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
            if project.extensions.is_some() {
                settings.extensions = project.extensions;
            }
        }
        Ok(settings)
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

    pub(super) fn chatgpt_label(&self) -> Option<String> {
        self.conversation
            .as_ref()
            .filter(|model| matches!(model.provider, Backend::Chatgpt))
            .map(|model| model.account.clone().unwrap_or_else(|| "default".into()))
    }

    pub(super) fn provider(
        self,
        override_model: Option<String>,
    ) -> Result<(Box<dyn Provider + Send>, Option<Classifier>), Failure> {
        let instructions = self.instructions.as_deref().unwrap_or_default();
        let settings = match self.conversation {
            Some(mut settings) => {
                if let Some(model) = override_model {
                    settings.model = model;
                }
                settings
            }
            None => ModelSettings {
                model: override_model.or_else(|| env::var("REXY_OPENAI_MODEL").ok())
                    .ok_or("Configure a conversation model in Lua, or choose an OpenAI model with --model or REXY_OPENAI_MODEL.")?,
                provider: Backend::Openai,
                endpoint: None,
                credential_env: None,
                account: None,
            },
        };
        let triage = self.triage.map(TriageSettings::connect).transpose()?;
        Ok((settings.connect(instructions)?, triage))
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
        };
        match self.mode {
            TriageMode::Decisions => {
                if !matches!(model.provider, Backend::Openai) {
                    return Err("The decisions triage mode requires the OpenAI adapter.".into());
                }
                let credential = model.credential()?;
                Ok(Classifier::decisions(
                    model.model,
                    credential,
                    model.endpoint.as_deref(),
                )?)
            }
            TriageMode::Structured => Ok(Classifier::structured(
                model.connect(&Classifier::structured_instructions())?,
            )),
        }
    }
}

impl ModelSettings {
    fn connect(self, instructions: &str) -> Result<Box<dyn Provider + Send>, Failure> {
        if matches!(self.provider, Backend::Chatgpt) {
            if self.endpoint.is_some() || self.credential_env.is_some() {
                return Err("ChatGPT plan usage requires the official Responses endpoint and a signed-in account.".into());
            }
            return crate::auth::provider(self.model, self.account.as_deref(), instructions);
        }
        if self.account.is_some() {
            return Err("Select a ChatGPT provider to set an account label.".into());
        }
        let credential = self.credential()?;
        let provider: Box<dyn Provider + Send> = match self.provider {
            Backend::Openai => Box::new(OpenAi::configured(
                self.model,
                credential,
                self.endpoint.as_deref(),
                instructions,
            )?),
            Backend::Chatgpt => return Err("ChatGPT account configuration is unavailable.".into()),
            Backend::Anthropic => Box::new(Anthropic::configured(
                self.model,
                credential,
                self.endpoint.as_deref(),
                instructions,
            )?),
        };
        Ok(provider)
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

fn default_path() -> Option<PathBuf> {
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
