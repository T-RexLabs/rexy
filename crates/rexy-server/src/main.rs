//! Local workspace server for Rexy.

mod activity;
mod app;
mod auth;
mod broker;
mod commands;
mod config;
mod edits;
mod extensions;
mod models;
mod sandbox;
mod shares;
mod workspace;
mod workspace_tools;

use clap::Parser;
use harness_runtime::{
    gateway::Gateway,
    memory::MemoryContext,
    worker::{ContextOptions, Limits, Outcome, RunOptions, Worker},
};
use harness_store::{MemoryStore, Store, ToolPin};
use std::{
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Failure = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let mut args = config::Args::parse();
    if args.sandbox_check {
        return check_sandbox();
    }
    let result = if let Some(command) = args.account.take() {
        match command {
            config::Command::Account(command) => auth::run(command),
            config::Command::Configure(options) => config::configure(&options),
            config::Command::SetupModels => config::setup_models(),
        }
    } else {
        run(args)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Rexy server: {error}");
            ExitCode::FAILURE
        }
    }
}

fn check_sandbox() -> ExitCode {
    let report = sandbox::check();
    match serde_json::to_string_pretty(&report) {
        Ok(json) => println!("{json}"),
        Err(error) => {
            eprintln!("Could not encode sandbox check: {error}");
            return ExitCode::FAILURE;
        }
    }
    if report.passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run(args: config::Args) -> Result<(), Failure> {
    let setup_client = args.setup_client();
    let config = match args.resolve() {
        Ok(config) => config,
        Err(error) => return config::startup_failure(error, setup_client),
    };
    let _workspace_lock = broker::lock_workspace(&config.database)?;
    let transport = broker::Transport::prepare(config.listen.as_deref())?;
    let extensions = Arc::new(extensions::Registry::load(
        config.extension_settings,
        &config.workspace_path,
        config.offline,
    )?);
    let worker_extensions = extensions.clone();
    let store = open_workspace_store(&config.database, &extensions)?;
    let mut worker_store = Store::open(&config.database)?;
    let mut worker_memory = MemoryStore::open(&config.memory_path)?;
    let memory = MemoryStore::open(&config.memory_path)?;
    let shares = shares::Shares::open(&config.shares_path)?;
    let memory_scope = config.memory_scope;
    let worker_scope = memory_scope.clone();
    let worker = worker_for(config.run_budget_ms)?;
    let models = models::State::new(config.provider.selection(), config.model_profile);
    let mut providers = models::Pool::new(models.clone(), config.provider);
    let mut triage = config.triage;
    let workspace = Arc::new(config.workspace);
    let workspace_files = workspace.clone();
    let enabled = config.info.commands_unavailable.is_none();
    let commands = commands::Commands::open(&config.database, enabled)?;
    let edits = edits::Edits::open(&config.database, workspace.clone())?;
    let stop = Arc::new(AtomicBool::new(false));
    let command_worker = commands.worker(workspace.clone(), stop.clone())?;
    let worker_stop = stop.clone();
    let drafts = Arc::new(app::Drafts::default());
    let worker_drafts = drafts.clone();
    let handle = thread::Builder::new()
        .name("rexy-worker".into())
        .spawn(move || {
            let mut gateway = Gateway::new();
            commands::register_worker(&mut gateway, &config.database, workspace.clone(), enabled)
                .map_err(|error| error.to_string())?;
            edits::register(&mut gateway, &config.database, workspace.clone())
                .map_err(|error| error.to_string())?;
            workspace_tools::register(&mut gateway, &workspace)
                .map_err(|error| error.to_string())?;
            worker_extensions
                .register(&mut gateway)
                .map_err(|error| error.to_string())?;
            while !worker_stop.load(Ordering::Relaxed) {
                match worker.run_next_routed(
                    &mut worker_store,
                    |store, session| providers.route(store, session),
                    &mut gateway,
                    &now_ms,
                    RunOptions {
                        finalizer: None,
                        stopping: &|| worker_stop.load(Ordering::Relaxed),
                        on_draft: Some(&mut |session, input, text| {
                            worker_drafts.set(session, input, text);
                        }),
                    },
                    ContextOptions {
                        triage: triage.as_mut(),
                        memory: Some(MemoryContext {
                            store: &mut worker_memory,
                            workspace: &worker_scope,
                            retrieve: config.memory_policy.retrieve,
                            capture: config.memory_policy.capture,
                        }),
                    },
                ) {
                    Ok(Outcome::Idle) => thread::park_timeout(Duration::from_millis(125)),
                    Ok(_) => {}
                    Err(error) => {
                        eprintln!("Worker stopped a run: {error}");
                        thread::park_timeout(Duration::from_secs(1));
                    }
                }
            }
            Ok::<(), String>(())
        })?;
    let server = Arc::new(Mutex::new(app::Server::new(
        store,
        commands,
        edits,
        config.info,
        handle.thread().clone(),
        drafts,
        app::WorkspaceContext {
            memory,
            identity: memory_scope,
            files: workspace_files,
            extensions,
            shares,
            models,
        },
    )));
    let result = transport.serve(&server, &stop);
    stop_workers(&stop, command_worker, handle)?;
    result?;
    Ok(())
}

fn stop_workers(
    stop: &AtomicBool,
    commands: Option<thread::JoinHandle<()>>,
    runs: thread::JoinHandle<Result<(), String>>,
) -> Result<(), Failure> {
    stop.store(true, Ordering::Relaxed);
    runs.thread().unpark();
    if let Some(commands) = commands {
        commands.thread().unpark();
        commands
            .join()
            .map_err(|_| "command worker stopped unexpectedly")?;
    }
    runs.join()
        .map_err(|_| "worker thread stopped unexpectedly")??;
    Ok(())
}

fn open_workspace_store(
    path: &std::path::Path,
    extensions: &extensions::Registry,
) -> Result<Store, harness_store::Error> {
    let mut store = Store::open(path)?;
    store.pin_owned_session_tools(app::ACTOR, &workspace_tool_pins(extensions))?;
    Ok(store)
}

fn worker_for(run_budget_ms: Option<u32>) -> Result<Worker, Failure> {
    let mut limits = Limits {
        context_bytes_per_record: u32::try_from(rexy_protocol::MAX_MESSAGE_BYTES)?,
        ..Limits::default()
    };
    if let Some(budget) = run_budget_ms {
        limits.duration_ms = budget;
    }
    Ok(Worker::new(limits)?)
}

fn pin_tools(
    store: &mut Store,
    session: &str,
    extensions: &extensions::Registry,
) -> Result<(), harness_store::Error> {
    store.pin_session_tools(session, app::ACTOR, &workspace_tool_pins(extensions))
}

fn workspace_tool_pins(extensions: &extensions::Registry) -> Vec<ToolPin<'_>> {
    let mut pins = extensions.pins();
    pins.extend(workspace_tools::PINS);
    pins.extend(commands::PINS);
    pins.push(edits::PIN);
    pins
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or_default()
}
fn review_character_is_hidden(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}
