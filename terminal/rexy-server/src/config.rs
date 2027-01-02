mod instructions;
mod settings;
mod setup;

use crate::workspace::Workspace;
use clap::{Parser, Subcommand};
use harness_runtime::model::{self, triage::Classifier, Provider};
use rexy_protocol::{ServerInfo, VERSION};
pub(crate) use settings::{MemoryPolicy, ModelProfile, OpenAiProtocol, WorkerSettings};
use setup::Issue;
pub(crate) use setup::{
    configure, initialization_error, report_failure, setup_models, startup_failure,
};
use sha2::{Digest, Sha256};
use std::{env, fs, io, path::PathBuf, sync::Arc, time::Duration};

#[derive(Parser)]
#[command(about = "Serve a local Rexy workspace over standard input and output")]
#[allow(clippy::struct_excessive_bools)] // Independent command-line switches, not runtime states.
pub(crate) struct Args {
    #[command(subcommand)]
    pub(crate) account: Option<Command>,
    /// Run native sandbox checks without opening a session or contacting a provider.
    #[arg(long, exclusive = true)]
    pub(crate) sandbox_check: bool,
    /// Keep serving clients at this local socket or Windows named pipe.
    #[arg(long)]
    listen: Option<PathBuf>,
    /// Workspace directory to open.
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    /// Directory for Rexy's databases.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Override the configured conversation model.
    #[arg(long, conflicts_with = "offline")]
    model: Option<String>,
    /// Load user settings from a Lua file.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Load project configuration and discover repository skills.
    #[arg(long)]
    workspace_config: bool,
    /// Use a deterministic local provider.
    #[arg(long)]
    offline: bool,
    /// Delay the offline provider for boundary checks.
    #[arg(long, requires = "offline", hide = true)]
    offline_delay_ms: Option<u64>,
    /// Resume previous sub-agent assignments and select roles explicitly.
    #[arg(long)]
    sub_agents: bool,
    /// Maximum number of sub-agents that can run concurrently (default: 5).
    #[arg(long, requires = "sub_agents", value_parser = clap::value_parser!(u8).range(1..=16))]
    sub_agent_workers: Option<u8>,
    /// Allow read-only sub-agents in this one workspace-relative directory.
    #[arg(long, requires = "sub_agents")]
    explorer_scope: Option<String>,
    /// Use this model for Explorers on the configured connection.
    #[arg(long, requires = "explorer_scope", conflicts_with = "offline")]
    explorer_model: Option<String>,
    /// Add a named Explorer context and tool policy (`NAME:CONTEXT_BYTES:TOOLS`, repeatable).
    #[arg(long, requires = "explorer_scope", value_parser = crate::workspace_tools::ExplorerProfile::parse)]
    explorer_profile: Vec<crate::workspace_tools::ExplorerProfile>,
    /// Allow implementation sub-agents to propose changes to this workspace.
    #[arg(long, requires = "sub_agents")]
    implementation_sub_agents: bool,
    /// Shorten the offline run budget for crash recovery checks.
    #[arg(long, requires = "offline", hide = true)]
    offline_run_budget_ms: Option<u32>,
    #[command(flatten)]
    supervision: Supervision,
}

/// How a server started by the supervisor reports startup and stops itself.
#[derive(clap::Args)]
pub(crate) struct Supervision {
    /// Print one JSON line once the socket accepts clients or setup blocks startup.
    #[arg(long, requires = "listen", hide = true)]
    pub(crate) startup_report: bool,
    /// Stop after this many seconds with no clients and no work.
    #[arg(long, requires = "listen", hide = true)]
    pub(crate) idle_exit_secs: Option<u64>,
    /// Stop when the process that started this server exits.
    #[arg(long, requires = "listen", hide = true)]
    pub(crate) supervised: bool,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    #[command(flatten)]
    Account(crate::auth::Command),
    #[command(hide = true)]
    Configure(setup::Options),
    #[command(hide = true)]
    SetupModels(setup::ModelOptions),
    #[command(hide = true)]
    Supervise(crate::supervise::Options),
    #[command(hide = true)]
    DesktopImage,
    /// Delete the supplied desktop conversation without loading a provider.
    #[command(hide = true)]
    DesktopDelete {
        #[arg(long)]
        state: PathBuf,
        #[arg(long)]
        offline: bool,
    },
    /// Read one page of desktop chat text without starting a workspace.
    #[command(hide = true)]
    DesktopMessages {
        #[arg(long)]
        project: PathBuf,
        #[arg(long)]
        state: PathBuf,
        #[arg(long)]
        session: String,
        #[arg(long)]
        after: i64,
        #[arg(long)]
        library: bool,
        #[arg(long, conflicts_with = "library")]
        images_at: Option<i64>,
        #[arg(long)]
        offline: bool,
    },
    /// Check the desktop session directories without loading any provider.
    #[command(hide = true)]
    DesktopPending {
        #[arg(long)]
        worktree: PathBuf,
        #[arg(long)]
        sessions: PathBuf,
    },
    /// Create a Lua plugin directory from a working template.
    #[command(hide = true)]
    PluginNew(crate::lua_check::NewOptions),
    /// Validate a Lua plugin, print its approval entry, and optionally run it.
    #[command(hide = true)]
    PluginCheck(crate::lua_check::PluginOptions),
    /// Show what the configured hooks decide about one tool call.
    #[command(hide = true)]
    HooksCheck(crate::lua_check::HookOptions),
}

pub(crate) struct Config {
    pub(crate) database: PathBuf,
    pub(crate) workspace: Workspace,
    pub(crate) info: ServerInfo,
    pub(crate) readiness: Arc<crate::sandbox::Readiness>,
    pub(crate) run_budget_ms: Option<u32>,
    pub(crate) worker: WorkerSettings,
    /// Project checks and host command permissions.
    pub(crate) commands: crate::commands::Settings,
    /// Operator hooks that can refuse tool calls.
    pub(crate) hooks: crate::policy::Hooks,
    pub(crate) provider: Box<dyn Provider + Send>,
    pub(crate) resume_children: bool,
    pub(crate) delegation: crate::delegation::Policy,
    pub(crate) sub_agent_providers: Vec<SubAgentProviders>,
    pub(crate) explorer_scope: Option<String>,
    pub(crate) explorer_profiles: Vec<crate::workspace_tools::ExplorerProfile>,
    pub(crate) model_profile: Option<ModelProfile>,
    pub(crate) triage: Option<Classifier>,
    pub(crate) memory_path: PathBuf,
    pub(crate) memory_scope: String,
    pub(crate) shares_path: PathBuf,
    pub(crate) memory_policy: MemoryPolicy,
    pub(crate) extension_settings: crate::extensions::Settings,
    pub(crate) knowledge_roots: crate::knowledge::Roots,
    pub(crate) workspace_path: PathBuf,
    pub(crate) offline: bool,
    pub(crate) listen: Option<PathBuf>,
    pub(crate) supervision: Supervision,
}

impl Args {
    pub(crate) fn startup_report(&self) -> bool {
        self.supervision.startup_report
    }

    pub(crate) fn setup_client(&self) -> bool {
        !self.offline
            && self.listen.is_none()
            && env::var_os("REXY_EMBEDDED_SETUP").is_some_and(|value| value == "1")
    }

    /// Reads the configuration files this launch selected, or none for a bare offline run.
    fn settings(&self, workspace: &std::path::Path) -> Result<settings::Settings, super::Failure> {
        if self.offline && self.config.is_none() && !self.workspace_config {
            return Ok(settings::Settings::default());
        }
        settings::Settings::load(self.config.as_deref(), workspace, self.workspace_config)
            .map_err(|error| Issue::repair(error.as_ref()).into())
    }

    fn delegation_settings(
        &self,
        settings: &settings::Settings,
    ) -> (crate::delegation::Policy, u8) {
        let defaults = settings.delegation.unwrap_or_default();
        let policy = crate::delegation::Policy {
            default_mode: defaults.mode,
            project: settings.project_delegation,
            review_patches: defaults.review_patches,
        };
        let workers = self.sub_agent_workers.or(defaults.max_workers).unwrap_or(5);
        (policy, workers)
    }

    pub(crate) fn resolve(mut self) -> Result<Config, super::Failure> {
        let workspace = workspace_directory(&self.workspace)?;
        let mut settings = self.settings(&workspace)?;
        let config_sources = settings.config_sources(self.offline, self.model.is_some());
        let memory_policy = settings
            .memory()
            .map_err(|error| Issue::repair(error.as_ref()))?;
        let mut extension_settings = settings.extensions();
        let knowledge_roots = settings.knowledge();
        if self.workspace_config {
            extension_settings.discover_workspace_skills();
        }
        let worker = settings.worker();
        let commands = settings.commands()?;
        let (delegation, workers) = self.delegation_settings(&settings);
        let hooks = settings.hooks();
        let state_dir = self.state_dir.take().map_or_else(default_state_dir, Ok)?;
        create_state_dir(&state_dir)?;
        let (provider, triage, model_profile): (Box<dyn Provider + Send>, _, _) = if self.offline {
            (
                Box::new(Offline(Duration::from_millis(
                    self.offline_delay_ms.unwrap_or_default(),
                ))),
                None,
                None,
            )
        } else {
            let can_configure = self.config.is_none()
                && !self.workspace_config
                && self.model.is_none()
                && !settings.has_manual_conversation();
            let triage = settings
                .triage()
                .map_err(|error| Issue::repair(error.as_ref()))?;
            let profile = settings
                .model_profile(self.model.take())
                .map_err(|error| Issue::provider(error.as_ref(), can_configure))?
                .with_catalog_directory(state_dir.join("model-catalog-v1"));
            let provider = profile
                .connect_conversation(None)
                .map_err(|error| Issue::provider(error.as_ref(), can_configure))?;
            (provider, triage, Some(profile))
        };
        let sub_agent_providers =
            self.connect_sub_agents(model_profile.as_ref(), &hooks, workers)?;
        let account = model_profile
            .as_ref()
            .and_then(ModelProfile::chatgpt_account);
        let model = model_label(provider.as_ref(), account);
        let memory_scope = workspace_identity(&workspace);
        let mode = if self.offline { "offline" } else { "workspace" };
        let database = state_dir.join(format!("{mode}-{memory_scope}.sqlite3"));
        let memory_path = state_file(&state_dir, "memory", &format!("{mode}.sqlite3"))?;
        let shares_path = state_file(&state_dir, "shares", &format!("rexy-shares-{mode}.sqlite3"))?;
        let readiness = Arc::new(crate::sandbox::Readiness::new(&workspace));
        let sandbox = readiness.info();
        Ok(Config {
            database,
            workspace: Workspace::open(&workspace)?,
            info: ServerInfo {
                provider: Some(
                    model_profile
                        .as_ref()
                        .map_or("Offline", ModelProfile::provider_name)
                        .into(),
                ),
                account: account.map(str::to_owned),
                version: VERSION,
                workspace: workspace.to_string_lossy().into_owned(),
                project_config: Some(self.workspace_config),
                config_sources: Some(config_sources),
                model,
                commands_unavailable: sandbox.unavailable.clone(),
                sandbox,
            },
            readiness,
            run_budget_ms: self.offline_run_budget_ms,
            worker,
            commands,
            hooks,
            provider,
            resume_children: self.sub_agents,
            delegation,
            sub_agent_providers,
            explorer_scope: self.explorer_scope,
            explorer_profiles: self.explorer_profile,
            model_profile,
            triage,
            memory_path,
            memory_scope,
            shares_path,
            memory_policy,
            extension_settings,
            knowledge_roots,
            workspace_path: workspace,
            offline: self.offline,
            listen: self.listen,
            supervision: self.supervision,
        })
    }

    fn connect_sub_agents(
        &self,
        profile: Option<&ModelProfile>,
        hooks: &crate::policy::Hooks,
        workers: u8,
    ) -> Result<Vec<SubAgentProviders>, super::Failure> {
        let implementation =
            self.implementation_sub_agents || (!self.sub_agents && hooks.is_empty());
        let explorer_profile = profile.filter(|_| self.explorer_scope.is_some());
        let connect_explorer = explorer_profile
            .map(|profile| profile.explorer_connector(self.explorer_model.as_deref()))
            .transpose()
            .map_err(|error| Issue::provider(error.as_ref(), false))?;
        let explorer_generation = explorer_profile
            .filter(|profile| profile.chatgpt_account().is_none())
            .map(|_| delegated_generation())
            .transpose()?;
        let implementation_profile = profile.filter(|_| implementation);
        let connect_implementation = implementation_profile
            .map(ModelProfile::implementation_connector)
            .transpose()
            .map_err(|error| Issue::provider(error.as_ref(), false))?;
        let implementation_generation = implementation_profile
            .filter(|profile| profile.chatgpt_account().is_none())
            .map(|_| delegated_generation())
            .transpose()?;
        let delay = Duration::from_millis(self.offline_delay_ms.unwrap_or_default());
        (0..workers)
            .map(|_| {
                let advisory = connect_advisory_provider(profile, delay)?;
                let explorer = match &connect_explorer {
                    Some(connect) => {
                        Some(connect().map_err(|error| Issue::provider(error.as_ref(), false))?)
                    }
                    None if self.explorer_scope.is_some() => {
                        Some(Box::new(Offline(delay)) as Box<dyn Provider + Send>)
                    }
                    None => None,
                };
                Ok(SubAgentProviders {
                    advisory,
                    explorer,
                    explorer_generation,
                    implementation: match &connect_implementation {
                        Some(connect) => Some(
                            connect().map_err(|error| Issue::provider(error.as_ref(), false))?,
                        ),
                        None if implementation => Some(Box::new(Offline(delay))),
                        None => None,
                    },
                    implementation_generation,
                })
            })
            .collect()
    }
}

fn state_file(
    root: &std::path::Path,
    directory: &str,
    name: &str,
) -> Result<PathBuf, super::Failure> {
    let path = root.join(directory);
    create_state_dir(&path)?;
    Ok(path.join(name))
}

pub(crate) struct SubAgentProviders {
    pub(crate) advisory: Box<dyn Provider + Send>,
    pub(crate) explorer: Option<Box<dyn Provider + Send>>,
    pub(crate) explorer_generation: Option<[u8; 16]>,
    pub(crate) implementation: Option<Box<dyn Provider + Send>>,
    pub(crate) implementation_generation: Option<[u8; 16]>,
}

fn delegated_generation() -> io::Result<[u8; 16]> {
    // API key sources do not attest tenant continuity across server starts.
    let mut generation = [0; 16];
    getrandom::fill(&mut generation)
        .map_err(|_| io::Error::other("delegated model generation unavailable"))?;
    Ok(generation)
}

fn connect_advisory_provider(
    profile: Option<&ModelProfile>,
    delay: Duration,
) -> Result<Box<dyn Provider + Send>, super::Failure> {
    if let Some(profile) = profile {
        return profile
            .connect_advisory()
            .map_err(|error| Issue::provider(error.as_ref(), false).into());
    }
    Ok(Box::new(Offline(delay)))
}

fn model_label(provider: &dyn Provider, account: Option<&str>) -> String {
    let model = provider.selection().model;
    match account {
        Some(account) => format!("{model} (ChatGPT: {account})"),
        None => model,
    }
}

/// Loads the hooks the server would install for these configuration options.
pub(crate) fn hooks(
    config: Option<&std::path::Path>,
    workspace: &std::path::Path,
    workspace_config: bool,
) -> Result<crate::policy::Hooks, super::Failure> {
    let workspace = workspace_directory(workspace)?;
    Ok(settings::Settings::load(config, &workspace, workspace_config)?.hooks())
}

fn workspace_directory(path: &std::path::Path) -> Result<PathBuf, super::Failure> {
    let workspace = path.canonicalize()?;
    if !workspace.is_dir() {
        return Err("workspace must be a directory".into());
    }
    Ok(workspace)
}

impl Config {
    /// Returns true when the person at this machine is the only client:
    /// a private stdio server or one the supervisor started for them.
    pub(crate) fn local_operator(&self) -> bool {
        self.listen.is_none() || self.supervision.supervised
    }
}

pub(crate) fn workspace_identity(path: &std::path::Path) -> String {
    format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()))
}

pub(crate) use rexy_protocol::state::default_state_dir;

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
            reasoning_effort: None,
        }
    }

    fn complete(
        &mut self,
        request: &model::Request,
        timeout: Duration,
    ) -> Result<model::Response, model::Error> {
        self.respond(request, timeout, None)
    }

    fn complete_with_progress(
        &mut self,
        request: &model::Request,
        timeout: Duration,
        on_draft: &mut dyn FnMut(&str),
    ) -> Result<model::Response, model::Error> {
        self.respond(request, timeout, Some(on_draft))
    }
}

impl Offline {
    fn respond(
        &self,
        request: &model::Request,
        timeout: Duration,
        on_draft: Option<&mut dyn FnMut(&str)>,
    ) -> Result<model::Response, model::Error> {
        let Some(message) = request
            .messages
            .iter()
            .rev()
            .find(|message| matches!(message.kind.as_str(), "message" | "request"))
        else {
            return Err(model::Error::new("offline_message_missing"));
        };
        let content = offline_content(request, message);
        let until = self.0.min(timeout);
        let halfway = until / 2;
        std::thread::sleep(halfway);
        if let (Some(on_draft), model::Content::Reply { text }) = (on_draft, &content) {
            if !halfway.is_zero() {
                let midpoint = text
                    .char_indices()
                    .find(|(index, _)| *index >= text.len() / 2);
                if let Some((index, _)) = midpoint {
                    on_draft(&text[..index]);
                }
            }
        }
        std::thread::sleep(until - halfway);
        if self.0 >= timeout {
            return Err(model::Error::new("offline_timeout"));
        }
        Ok(model::Response {
            prompt_revision: None,
            cache_trace: None,
            update: harness_runtime::model::ModelUpdate::default(),
            native_output: None,
            schema: model::SCHEMA,
            request_id: format!(
                "offline-{}",
                request
                    .messages
                    .last()
                    .map_or(message.sequence, |entry| entry.sequence)
            ),
            model: self.selection().model,
            content,
            usage: model::Usage {
                input_tokens: 0,
                output_tokens: 0,
                cached_input_tokens: 0,
                cache_write_tokens: None,
            },
        })
    }
}

/// Exercise the same read → grouped patch → operator decision path without a live provider.
/// Only the first line contains typed input. The annotation and notes remain conversation data.
fn offline_css(
    request: &model::Request,
    message: &model::Message,
    specification: &str,
) -> model::Content {
    use serde_json::json;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Move {
        path: String,
        selector: String,
        x: i32,
        y: i32,
    }

    let invalid = || model::Content::Reply {
        text: "Choose an existing CSS file and one class, ID or element selector.".into(),
    };
    let Ok(input) = serde_json::from_str::<Move>(specification.lines().next().unwrap_or_default())
    else {
        return invalid();
    };
    let selector = input
        .selector
        .strip_prefix(['.', '#'])
        .unwrap_or(&input.selector);
    if selector.is_empty()
        || !selector
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || !std::path::Path::new(&input.path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("css"))
        || input.path.chars().any(crate::review_character_is_hidden)
        || !crate::workspace::automatic_write_path(&input.path)
    {
        return invalid();
    }
    let read = request.messages.iter().find(|entry| {
        entry.sequence > message.sequence
            && matches!(entry.kind.as_str(), "tool_result" | "tool_rejected")
    });
    let Some(read) = read else {
        return offline_dispatch(
            request,
            message,
            ("workspace.read", json!({"path": input.path, "count": 1})),
        );
    };
    let Ok(result) = serde_json::from_str::<serde_json::Value>(&read.text) else {
        return invalid();
    };
    let Some(revision) = result["revision"].as_str() else {
        return model::Content::Reply {
            text: offline_tool_reply(read),
        };
    };
    let patch = format!(
        "*** Begin Patch\n*** Update File: {}\n@@\n+\n+{} {{\n+  translate: {}px {}px;\n+}}\n*** End of File\n*** End Patch",
        input.path, input.selector, input.x, input.y
    );
    let arguments = json!({"patch": patch, "revisions": {(input.path): revision}, "preview": true});
    offline_dispatch(request, read, ("workspace.apply_patch", arguments))
}

fn offline_content(request: &model::Request, message: &model::Message) -> model::Content {
    use serde_json::json;

    let text = message.text.trim();
    if let Some(content) = offline_sub_agent_content(request, message, text) {
        return content;
    }
    if let Some(specification) = text.strip_prefix(":review-css ") {
        return offline_css(request, message, specification);
    }
    let proposal = if let Some(replace) = text.strip_prefix(":replace ") {
        let Ok(mut arguments) = serde_json::from_str::<serde_json::Value>(replace) else {
            return model::Content::Reply {
                text: "Use :replace followed by a JSON object with path, revision, expected_text and replacement.".into(),
            };
        };
        if let Some(object) = arguments.as_object_mut() {
            object.entry("preview").or_insert(json!(false));
        }
        ("workspace.replace", arguments)
    } else if let Some(edit) = text.strip_prefix(":edit ") {
        let Ok(edit) = serde_json::from_str::<serde_json::Value>(edit) else {
            return model::Content::Reply {
                text: "Use :edit followed by a JSON object with path and content.".into(),
            };
        };
        ("workspace.edit", edit)
    } else if let Some(specification) = text.strip_prefix(":run-edit ") {
        let arguments = specification.split_once(' ').and_then(|(id, argv)| {
            Some((
                id.parse::<i64>().ok()?,
                serde_json::from_str::<Vec<String>>(argv).ok()?,
            ))
        });
        let Some((id, argv)) = arguments else {
            return model::Content::Reply {
                text: "Use :run-edit with an edit number and a JSON array of arguments.".into(),
            };
        };
        ("workspace.command", json!({"argv":argv,"edit_id":id}))
    } else if let Some(specification) = text.strip_prefix(":exec ") {
        let Ok(mut arguments) = serde_json::from_str::<serde_json::Value>(specification) else {
            return model::Content::Reply {
                text: "Use :exec followed by an object with argv and optional outputs.".into(),
            };
        };
        if let Some(object) = arguments.as_object_mut() {
            object.entry("preview").or_insert(json!(false));
        }
        ("workspace.command", arguments)
    } else if let Some(argv) = text.strip_prefix(":run ") {
        let Ok(argv) = serde_json::from_str::<Vec<String>>(argv) else {
            return model::Content::Reply {
                text: "Use :run followed by a JSON array of arguments.".into(),
            };
        };
        ("workspace.command", json!({"argv": argv}))
    } else if let Some(id) = text.strip_prefix(":result ") {
        let Ok(id) = id.parse::<i64>() else {
            return model::Content::Reply {
                text: "Enter a command number after :result.".into(),
            };
        };
        ("workspace.command_result", json!({"id": id}))
    } else if let Some(path) = text.strip_prefix(":access-read ") {
        ("external.read", json!({"path": path.trim()}))
    } else if let Some(arguments) = text.strip_prefix(":access-replace ") {
        let Ok(arguments) = serde_json::from_str(arguments) else {
            return model::Content::Reply {
                text: "Use :access-replace with an exact file, revision, and replacement.".into(),
            };
        };
        ("external.replace", arguments)
    } else if let Some(path) = text.strip_prefix(":read ") {
        let path = path.trim();
        let tagged = path.strip_prefix('@').map(|reference| {
            serde_json::from_str::<String>(reference).unwrap_or_else(|_| reference.into())
        });
        (
            "workspace.read",
            json!({"path": tagged.as_deref().unwrap_or(path), "format": "items", "count": 12}),
        )
    } else if let Some(query) = text.strip_prefix(":search ") {
        (
            "workspace.search",
            json!({"path": ".", "query": query.trim()}),
        )
    } else if let Some(query) = text.strip_prefix(":search-history ") {
        ("workspace.search_history", json!({"query": query.trim()}))
    } else if text == ":list" || text.starts_with(":list ") {
        (
            "workspace.list",
            json!({"path": text.strip_prefix(":list ").map_or(".", str::trim)}),
        )
    } else if let Some(proposal) = extension_proposal(text, request) {
        proposal
    } else {
        return model::Content::Reply {
            text: format!("Received: {}", message.text),
        };
    };

    offline_dispatch(request, message, proposal)
}

fn offline_sub_agent_content(
    request: &model::Request,
    message: &model::Message,
    text: &str,
) -> Option<model::Content> {
    let read = harness_store::EXPLORER_TOOLS[0].name;
    if request.turn_tools.iter().any(|tool| tool.name == read) {
        if let Ok(brief) =
            serde_json::from_str::<crate::workspace_tools::ExplorerRequest<String>>(text)
        {
            if let Some(path) = brief.question.strip_prefix(":read ") {
                let arguments = serde_json::json!({"path": path});
                return Some(offline_dispatch(request, message, (read, arguments)));
            }
        }
    }
    for (prefix, tool) in [
        (":delegate ", super::delegation::PIN.name),
        (":explore ", super::delegation::EXPLORE.name),
    ] {
        if let Some(arguments) = text.strip_prefix(prefix) {
            return Some(offline_delegation(request, message, arguments, tool));
        }
    }
    None
}

/// A reviewed command's completion belongs to the original command result.
/// Use its event as a new boundary so the offline provider reads fresh state.
fn offline_command_completion<'a>(
    request: &'a model::Request,
    result: &model::Message,
) -> Option<(&'a model::Message, i64)> {
    let value: serde_json::Value = serde_json::from_str(&result.text).ok()?;
    if value["approval_required"] != true {
        return None;
    }
    let id = value["command_id"].as_i64()?;
    let finding = request.messages.iter().rev().find(|entry| {
        entry.sequence > result.sequence
            && entry.kind == "related_finding"
            && serde_json::from_str::<serde_json::Value>(&entry.text)
                .is_ok_and(|value| value["command_completion"]["id"].as_i64() == Some(id))
    })?;
    Some((finding, id))
}

// A new :exec can arrive while a previous approval is being resolved.
// A late lookup for that command cannot answer the new request.
fn earlier_command_result(
    messages: &[model::Message],
    source: i64,
    result: &model::Message,
) -> bool {
    let Some(id) = serde_json::from_str::<serde_json::Value>(&result.text)
        .ok()
        .and_then(|value| value["command_id"].as_i64())
    else {
        return false;
    };
    messages.iter().rev().any(|entry| {
        if entry.sequence >= source
            || !matches!(entry.kind.as_str(), "related_finding" | "tool_result")
        {
            return false;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&entry.text) else {
            return false;
        };
        if entry.kind == "related_finding" {
            return value["command_completion"]["id"].as_i64() == Some(id);
        }
        value["approval_required"] == true && value["command_id"].as_i64() == Some(id)
    })
}

fn offline_delegation(
    request: &model::Request,
    message: &model::Message,
    arguments: &str,
    tool: &str,
) -> model::Content {
    let receipt = request.messages.iter().find_map(|entry| {
        if entry.sequence <= message.sequence || entry.kind != "tool_result" {
            return None;
        }
        let payload: serde_json::Value = serde_json::from_str(&entry.text).ok()?;
        payload["child_goal_id"].as_i64()
    });
    if let Some(child_goal) = receipt {
        let child_reply = request.messages.iter().find_map(|entry| {
            if entry.sequence <= message.sequence || entry.kind != "child_result" {
                return None;
            }
            let payload: serde_json::Value = serde_json::from_str(&entry.text).ok()?;
            if payload["child_goal"].as_i64() != Some(child_goal) {
                return None;
            }
            Some(payload["reply"].as_str().map_or_else(
                || format!("Sub-agent finished with status {}.", payload["status"]),
                |reply| format!("I received the sub-agent's findings: {reply}"),
            ))
        });
        if let Some(text) = child_reply {
            return model::Content::Reply { text };
        }
    }
    let Ok(arguments) = serde_json::from_str(arguments) else {
        return model::Content::Reply {
            text: "Supply an object with a question and optional context.".into(),
        };
    };
    offline_dispatch(request, message, (tool, arguments))
}

fn offline_dispatch(
    request: &model::Request,
    message: &model::Message,
    proposal: (&str, serde_json::Value),
) -> model::Content {
    if let Some(result) = request.messages.iter().rev().find(|entry| {
        entry.sequence > message.sequence
            && matches!(entry.kind.as_str(), "tool_result" | "tool_rejected")
            && !(proposal.0 == "workspace.command"
                && entry.kind == "tool_result"
                && earlier_command_result(&request.messages, message.sequence, entry))
    }) {
        if proposal.0 == "workspace.command" {
            if let Some((finding, id)) = offline_command_completion(request, result) {
                return offline_dispatch(
                    request,
                    finding,
                    ("workspace.command_result", serde_json::json!({"id":id})),
                );
            }
        }
        return model::Content::Reply {
            text: offline_tool_reply(result),
        };
    }
    if !request
        .turn_tools
        .iter()
        .any(|tool| tool.name == proposal.0)
    {
        return model::Content::Reply {
            text: if proposal.0 == "workspace.command" {
                "Command execution is unavailable. Press F1 for details.".into()
            } else if matches!(proposal.0, "workspace.edit" | "workspace.replace") {
                "Plan mode blocks workspace edits. Use /mode to switch to Work.".into()
            } else {
                "Workspace tools are unavailable.".into()
            },
        };
    }
    model::Content::TurnTools {
        calls: vec![model::TurnProposal {
            name: proposal.0.into(),
            arguments: proposal.1,
        }],
    }
}

fn extension_proposal<'a>(
    text: &str,
    request: &'a model::Request,
) -> Option<(&'a str, serde_json::Value)> {
    if let Some(name) = text.strip_prefix("@skill:") {
        if let Some(loader) = request
            .turn_tools
            .iter()
            .find(|tool| tool.name == "skill.load")
        {
            return Some((&loader.name, serde_json::json!({"name": name})));
        }
    }
    let (prefix, args) = if let Some(name) = text.strip_prefix("@skill:") {
        (
            format!("skill.{}.", name.replace('/', ".")),
            serde_json::json!({}),
        )
    } else if let Some(rest) = text.strip_prefix(":lua ") {
        let (plugin, args) = rest.split_once(' ')?;
        (format!("lua.{plugin}."), serde_json::from_str(args).ok()?)
    } else {
        let (server, rest) = text.strip_prefix(":mcp ")?.split_once(' ')?;
        let (tool, args) = rest.split_once(' ')?;
        (
            format!("mcp.{}.{tool}.", server.replace('/', ".")),
            serde_json::from_str(args).ok()?,
        )
    };
    let tool = request.turn_tools.iter().find(|tool| {
        tool.name
            .strip_prefix(&prefix)
            .is_some_and(|digest| digest.len() == 12)
    })?;
    Some((&tool.name, args))
}

fn offline_tool_reply(message: &model::Message) -> String {
    let Ok(result) = serde_json::from_str::<serde_json::Value>(&message.text) else {
        return "The workspace result could not be read.".into();
    };
    if let Some(code) = result["code"].as_str() {
        let detail = match code {
            "external_access_denied" => "Outside access was denied.",
            "external_path_changed" => "The outside file changed before access.",
            "invalid_workspace_path" | "workspace_path_unavailable" => {
                "That path is unavailable in this workspace."
            }
            "workspace_file_too_large" => "The file exceeds the workspace read limit.",
            "workspace_file_not_text" => "The file is not supported text.",
            "workspace_read_interrupted" => "The workspace read was interrupted.",
            "edit_file_unavailable" => "The file is unavailable for editing.",
            "edit_file_too_large" => "The file exceeds the targeted edit size limit.",
            "edit_revision_changed" => {
                "The file changed. Read the passage again before proposing an edit."
            }
            "edit_text_not_found" => "The expected text was not found in the file.",
            "edit_text_ambiguous" => "The expected text matches more than once.",
            "edit_has_no_change" => "The proposed content matches the file.",
            "staged_edit_unavailable" => "The edit no longer matches the workspace.",
            "operator_policy_denied" => "Your Rexy hooks refused that tool call.",
            "operator_review_required" => {
                "Your Rexy hooks require review before this command runs."
            }
            "operator_policy_unavailable" => {
                "Your Rexy hooks could not decide, so the call was refused."
            }
            _ => "The workspace tool rejected the request.",
        };
        return detail.into();
    }
    if result["state"] == "applied" && result["path"].is_string() {
        return format!(
            "Applied the edit to {}.",
            result["path"].as_str().unwrap_or("the file")
        );
    }
    if let Some(id) = result["edit_id"].as_i64() {
        if result["state"] == "pending" {
            return format!("Edit #{id} is ready. Open Changes to review the diff.");
        }
        return format!("Proposed edit #{id} for review.");
    }
    if let Some(id) = result["command_id"].as_i64() {
        if result["approval_required"] == true {
            return format!("Requested approval for command #{id}.");
        }
        if let Ok(state) =
            serde_json::from_value::<rexy_protocol::CommandState>(result["state"].clone())
        {
            let mut text = format!("Command #{id} · {}", state.label());
            for pipe in ["stdout", "stderr"] {
                if let Some(output) = result["output"][pipe]
                    .as_str()
                    .filter(|output| !output.is_empty())
                {
                    text.push('\n');
                    text.push_str(output);
                }
            }
            return text;
        }
    }
    if let Some(text) = result["text"]
        .as_str()
        .filter(|_| result["skill"].is_string() || result["revision"].is_string())
    {
        return text.into();
    }
    if let Some(content) = result["content"].as_array() {
        return content
            .iter()
            .filter_map(|value| value["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
    }
    let Some(items) = result["items"].as_array() else {
        return "The workspace result could not be read.".into();
    };
    if items.is_empty() {
        return "No results.".into();
    }

    let mut lines = Vec::new();
    for item in items {
        if let Some(path) = item["path"].as_str() {
            if let (Some(number), Some(text)) = (item["line"].as_u64(), item["text"].as_str()) {
                lines.push(format!("{path}:{number}  {text}"));
            } else {
                let suffix = if item["directory"] == true { "/" } else { "" };
                lines.push(format!("{path}{suffix}"));
            }
        }
    }
    if result["truncated"] == true {
        lines.push("Results limited.".into());
    }
    lines.join("\n")
}

#[test]
fn worker_pool_respects_configuration_and_explicit_override() -> Result<(), super::Failure> {
    let root = tempfile::tempdir()?;
    let user = root.path().join("init.lua");
    let state = root.path().join("state");
    let project = root.path().join("project");
    fs::create_dir(&project)?;
    let count = |extra: &[&str]| -> Result<usize, super::Failure> {
        let options = Args::try_parse_from(
            [
                "rexy-server",
                "--offline",
                "--config",
                user.to_str().ok_or("config path")?,
                "--workspace",
                project.to_str().ok_or("project path")?,
                "--state-dir",
                state.to_str().ok_or("state path")?,
            ]
            .into_iter()
            .chain(extra.iter().copied()),
        )?;
        Ok(options.resolve()?.sub_agent_providers.len())
    };
    fs::write(&user, "return {}")?;
    assert_eq!(count(&[])?, 5);
    assert_eq!(count(&["--sub-agents"])?, 5);
    fs::write(&user, "return { delegation = { max_workers = 3 } }")?;
    assert_eq!(count(&[])?, 3);
    assert_eq!(count(&["--sub-agents", "--sub-agent-workers", "1"])?, 1);
    Ok(())
}

#[test]
fn a_delayed_approval_lookup_cannot_consume_the_next_offline_command() {
    let record = |sequence, kind: &str, text: &str| model::Message {
        sequence,
        kind: kind.into(),
        text: text.into(),
        goal_id: None,
        truncated: false,
        action_id: None,
        action_state: None,
    };
    let approval = record(
        12,
        "tool_result",
        r#"{"command_id":2,"approval_required":true}"#,
    );
    let completion = record(
        16,
        "related_finding",
        r#"{"command_completion":{"id":2,"state":"succeeded"}}"#,
    );
    let lookup = record(21, "tool_result", r#"{"command_id":2,"state":"succeeded"}"#);
    let current = record(26, "tool_result", r#"{"command_id":3,"state":"succeeded"}"#);
    for marker in [approval, completion] {
        let messages = &[marker];
        assert!(earlier_command_result(messages, 19, &lookup));
        assert!(!earlier_command_result(messages, 10, &lookup));
        assert!(!earlier_command_result(messages, 19, &current));
    }
}
