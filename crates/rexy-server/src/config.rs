use clap::Parser;
use harness_runtime::model::{self, OpenAi, Provider};
use rexy_protocol::{ServerInfo, VERSION};
use sha2::{Digest, Sha256};
use std::{env, fs, io, path::PathBuf, time::Duration};

#[derive(Parser)]
#[command(about = "Serve a local Rexy workspace over standard input and output")]
pub(crate) struct Args {
    /// Workspace directory to open.
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    /// Directory for Rexy's databases.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// `OpenAI` model name. Can also be supplied as `REXY_OPENAI_MODEL`.
    #[arg(long, conflicts_with = "offline")]
    model: Option<String>,
    /// Use a deterministic local provider.
    #[arg(long)]
    offline: bool,
    /// Delay the offline provider for boundary checks.
    #[arg(long, requires = "offline", hide = true)]
    offline_delay_ms: Option<u64>,
    /// Shorten the offline run budget for crash recovery checks.
    #[arg(long, requires = "offline", hide = true)]
    offline_run_budget_ms: Option<u32>,
}

pub(crate) struct Config {
    pub(crate) database: PathBuf,
    pub(crate) info: ServerInfo,
    pub(crate) run_budget_ms: Option<u32>,
    pub(crate) provider: Box<dyn Provider + Send>,
}

impl Args {
    pub(crate) fn resolve(self) -> Result<Config, super::Failure> {
        let workspace = self.workspace.canonicalize()?;
        if !workspace.is_dir() {
            return Err("workspace must be a directory".into());
        }
        let provider: Box<dyn Provider + Send> = if self.offline {
            Box::new(Offline(Duration::from_millis(
                self.offline_delay_ms.unwrap_or_default(),
            )))
        } else {
            let model = self
                .model
                .or_else(|| env::var("REXY_OPENAI_MODEL").ok())
                .ok_or("choose an OpenAI model with --model or set REXY_OPENAI_MODEL")?;
            let key = env::var("OPENAI_API_KEY")
                .or_else(|_| env::var("HARNESS_OPENAI_API_KEY"))
                .map_err(|_| "set OPENAI_API_KEY in the server environment")?;
            Box::new(OpenAi::new(model, key)?)
        };
        let model = provider.selection().model;
        let state_dir = self.state_dir.map_or_else(default_state_dir, Ok)?;
        create_state_dir(&state_dir)?;
        let digest = Sha256::digest(workspace.as_os_str().as_encoded_bytes());
        let mode = if self.offline { "offline" } else { "workspace" };
        let database = state_dir.join(format!("{mode}-{digest:x}.sqlite3"));
        let info = ServerInfo {
            version: VERSION,
            workspace: workspace.to_string_lossy().into_owned(),
            model,
            commands_unavailable: Some("No native sandbox is available".into()),
        };
        Ok(Config {
            database,
            info,
            run_budget_ms: self.offline_run_budget_ms,
            provider,
        })
    }
}

fn default_state_dir() -> Result<PathBuf, super::Failure> {
    if cfg!(windows) {
        return env::var_os("LOCALAPPDATA")
            .map(|path| PathBuf::from(path).join("Rexy"))
            .ok_or_else(|| "set LOCALAPPDATA or pass --state-dir".into());
    }
    if let Some(state) = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Ok(state.join("rexy"));
    }
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("set HOME or pass --state-dir")?;
    let subdir = if cfg!(target_os = "macos") {
        "Library/Application Support/Rexy"
    } else {
        ".local/state/rexy"
    };
    Ok(home.join(subdir))
}

fn create_state_dir(path: &std::path::Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

struct Offline(Duration);

impl Provider for Offline {
    fn selection(&self) -> model::Selection {
        model::Selection {
            provider: "offline".into(),
            model: "Offline".into(),
        }
    }

    fn complete(
        &mut self,
        request: &model::Request,
        timeout: Duration,
    ) -> Result<model::Response, model::Error> {
        let Some(message) = request
            .messages
            .iter()
            .rev()
            .find(|message| message.kind == "message")
        else {
            return Err(model::Error {
                code: "offline_message_missing",
            });
        };
        std::thread::sleep(self.0.min(timeout));
        if self.0 >= timeout {
            return Err(model::Error {
                code: "offline_timeout",
            });
        }
        Ok(model::Response {
            schema: model::SCHEMA,
            request_id: format!("offline-{}", message.sequence),
            model: self.selection().model,
            content: model::Content::Reply {
                text: format!("Received: {}", message.text),
            },
            usage: model::Usage {
                input_tokens: 0,
                output_tokens: 0,
            },
        })
    }
}
