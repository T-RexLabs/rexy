//! Local workspace server for Rexy.

mod access;
mod activity;
mod app;
mod auth;
mod broker;
mod child_worker;
mod commands;
mod config;
mod delegation;
mod edits;
mod extensions;
mod goals;
mod implementation;
mod improvements;
mod knowledge;
mod library;
mod lua_check;
mod mode;
mod models;
mod policy;
mod progress;
mod public_net;
mod question;
mod sandbox;
#[cfg(target_os = "macos")]
mod scratch;
mod session_title;
mod shares;
mod startup;
mod supervise;
mod tasks;
mod timings;
mod window_control;
mod workspace;
mod workspace_changes;
mod workspace_git;
mod workspace_history;
mod workspace_tools;

use clap::Parser;
use harness_runtime::{
    gateway::Gateway,
    memory::MemoryContext,
    worker::{ContextOptions, Limits, Outcome, RunOptions, Worker},
};
use harness_store::{ClaimScope, MemoryStore, Store, ToolPin};
use rexy_lua_runtime as program;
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
    // Check commands talk to a developer in a terminal rather than to a client.
    let label = match &args.account {
        Some(
            config::Command::PluginNew(_)
            | config::Command::PluginCheck(_)
            | config::Command::HooksCheck(_),
        ) => "error",
        _ => "Rexy server",
    };
    let result = if let Some(command) = args.account.take() {
        match command {
            config::Command::Account(command) => auth::run(command),
            config::Command::Configure(options) => config::configure(&options),
            config::Command::SetupModels(options) => config::setup_models(&options),
            config::Command::Supervise(options) => supervise::run(&options),
            config::Command::DesktopImage => extensions::desktop_image(),
            config::Command::DesktopDelete { state, offline } => {
                workspace_history::delete_conversation(&state, offline)
            }
            config::Command::DesktopMessages {
                project,
                state,
                session,
                after,
                library,
                images_at,
                offline,
            } => workspace_history::desktop_messages(
                &project, &state, &session, after, offline, library, images_at,
            )
            .map(|messages| println!("{messages}")),
            config::Command::DesktopPending { worktree, sessions } => {
                workspace_history::desktop_pending(&worktree, &sessions)
                    .map(|pending| println!("{pending}"))
            }
            config::Command::PluginNew(options) => lua_check::new(&options),
            config::Command::PluginCheck(options) => lua_check::plugin(&options),
            config::Command::HooksCheck(options) => lua_check::hooks(&options),
        }
    } else {
        run(args)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{label}: {error}");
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
    let Some(config) = resolve_startup(args)? else {
        return Ok(());
    };
    let _workspace_lock = match broker::lock_workspace(&config.database) {
        Err(error)
            if error.kind() == std::io::ErrorKind::AddrInUse
                && config.listen.is_none()
                && std::env::var_os("REXY_DESKTOP").is_some_and(|value| value == "1") =>
        {
            let message = if std::env::var_os("REXY_CHAT_ONLY").is_some_and(|value| value == "1") {
                "Another Rexy window is using your standalone chats. Continue there or close it and try again."
            } else {
                "Another Rexy session is using this project. Close that session and try again."
            };
            return config::initialization_error(-32002, message);
        }
        result => result?,
    };
    let transport = broker::Transport::prepare(config.listen.as_deref())?;
    serve_workspace(config, transport)
}

fn resolve_startup(args: config::Args) -> Result<Option<config::Config>, Failure> {
    let setup_client = args.setup_client();
    let report = args.startup_report();
    match args.resolve() {
        Ok(config) => Ok(Some(config)),
        Err(error) if report => config::report_failure(error).map(|()| None),
        Err(error) => config::startup_failure(error, setup_client).map(|()| None),
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep ownership and shutdown of both worker handles in one lifecycle"
)]
fn serve_workspace(
    mut config: config::Config,
    transport: broker::Transport,
) -> Result<(), Failure> {
    let (store, extensions, improvements) = open_workspace_features(&mut config)?;
    let local_operator = config.local_operator();
    let routes = improvements
        .as_ref()
        .ok()
        .map(|improvements| improvements.routes(extensions.library()))
        .transpose()?;
    let history = workspace_history::History::register(
        &config.workspace_path,
        &config.database,
        config.offline,
    )?;
    let worker_history = history.clone();
    let worker_extensions = extensions.clone();
    let mut worker_store = Store::open(&config.database)?;
    // `run` holds the exclusive workspace lock, so any live lease belongs to a server that
    // died mid-run. Release it now instead of leaving the session stuck until it expires.
    worker_store.expire_abandoned_leases(now_ms())?;
    let mut worker_memory = MemoryStore::open(&config.memory_path)?;
    let memory = MemoryStore::open(&config.memory_path)?;
    let shares = shares::Shares::open(&config.shares_path)?;
    let memory_scope = config.memory_scope;
    let worker_scope = memory_scope.clone();
    // Child sessions must never reach the interactive gateway, even when
    // delegation is disabled or child work is recovered after a restart.
    let worker =
        worker_for(config.run_budget_ms, config.worker)?.with_claim_scope(ClaimScope::Root);
    let workspace = Arc::new(config.workspace);
    let explorer_scope = delegation::explorer_scope(
        &workspace,
        config.explorer_scope.take(),
        std::mem::take(&mut config.explorer_profiles),
        &config.hooks,
        &config.sub_agent_providers,
    )?;
    let task_profile = config.model_profile.clone();
    let models = models::State::new(
        config.provider.as_ref(),
        config.model_profile,
        &config.workspace_path,
        worker.window_policy(),
    );
    if !config.offline {
        config.commands.reviewer = Some(models.clone());
    }
    let mut providers = models::Pool::new(models.clone(), config.provider);
    let mut triage = config.triage;
    let workspace_files = workspace.clone();
    let knowledge_state = config
        .database
        .with_file_name(format!("knowledge-{memory_scope}.json"));
    let knowledge = Arc::new(knowledge::Knowledge::open(
        workspace.clone(),
        config.knowledge_roots,
        &knowledge_state,
    ));
    let private_desktop =
        config.listen.is_none() && std::env::var_os("REXY_DESKTOP").is_some_and(|v| v == "1");
    let desktop_memory = private_desktop.then_some(config.memory_policy);
    let notes = if private_desktop && std::env::var_os("REXY_CHAT_ONLY").is_none_or(|v| v != "1") {
        config::default_state_dir()
            .ok()
            .map(|directory| directory.join(format!("knowledge-{memory_scope}.json")))
    } else {
        None
    };
    let worker_knowledge = knowledge.clone();
    let goals = goals::open(&config.workspace_path, &config.database, &workspace_files);
    let readiness = config.readiness.clone();
    let commands = commands::Commands::open(
        &config.database,
        readiness.clone(),
        config.commands.host.clone(),
    )?;
    let edits = edits::Edits::open(&config.database, workspace.clone())?;
    let stop = Arc::new(AtomicBool::new(false));
    let mut tasks = tasks::Tasks::open(
        workspace.clone(),
        readiness.clone(),
        stop.clone(),
        &config.database,
        task_profile,
        config
            .run_budget_ms
            .is_none()
            .then(|| review_timeout(config.worker))
            .flatten(),
    )?;
    // Even without task verification, isolated development checks can use the
    // provisioned guest. An explicit task registry keeps its own probe policy.
    config.commands.bundled_probes = tasks.as_ref().is_none_or(tasks::Tasks::bundled_probes);
    let implementation_policy = implementation::Policy::new(
        &workspace,
        &config.hooks,
        &config.sub_agent_providers,
        commands::PrivateChecks::new(&config.commands, readiness.clone()),
        stop.clone(),
    )?;
    let timings = (private_desktop && cfg!(debug_assertions)).then(timings::Samples::default);
    providers.timings.clone_from(&timings);
    let children_enabled = Arc::new(AtomicBool::new(config.resume_children));
    let mut sub_agent_workers = Vec::new();
    for providers in config.sub_agent_providers.drain(..) {
        let worker = child_worker_for(config.run_budget_ms, config.worker)?;
        let explorer = child_worker_for(config.run_budget_ms, config.worker)?;
        let implementation = if let Some(policy) = &implementation_policy {
            let worker = child_worker_for(config.run_budget_ms, config.worker)?;
            Some((worker, policy.clone()))
        } else {
            None
        };
        let mut store = Store::open(&config.database)?;
        if !config.resume_children {
            store.skip_existing_children()?;
        }
        sub_agent_workers.push(child_worker::ChildWorker::start(
            (worker, explorer),
            timings.clone(),
            store,
            children_enabled.clone(),
            providers,
            explorer_scope.clone(),
            implementation,
        )?);
    }
    let delegation_enabled = !sub_agent_workers.is_empty();
    let access = Arc::new(access::Access::new(
        stop.clone(),
        config.workspace_path.clone(),
        config.info.sandbox.https_grants,
        timings.clone(),
    ));
    let delegation_gate = delegation::Gate::new(
        access.clone(),
        children_enabled,
        config.delegation,
        config.offline,
        config.info.model.clone(),
        sub_agent_workers.len(),
    );
    let worker_access = access.clone();
    let drafts = Arc::new(app::Drafts::default());
    let worker_drafts = drafts.clone();
    let library = (private_desktop && !config.offline).then(|| library::Bridge::new(stop.clone()));
    let worker_library = library.clone();
    let controls = (config.listen.is_none()
        && !config.offline
        && std::env::var_os("REXY_DESKTOP").is_some_and(|v| v == "1")
        && std::env::var_os("REXY_DESKTOP_CONTROL").is_some_and(|v| v == "1"))
    .then(|| window_control::Bridge::new(stop.clone()));
    let worker_control = controls.clone();
    let progress = Arc::new(progress::Progress::new());
    let worker_progress = progress.clone();
    let summary_progress = progress.clone();
    let worker = worker.with_summary_observer(move |session, active| {
        summary_progress.set_summarizing(session, active);
    });
    let progress_store = Store::open_read_only(&config.database)?;
    let wake_dispatcher = progress.clone();
    let dispatcher = {
        let (progress, stop) = (progress.clone(), stop.clone());
        thread::Builder::new()
            .name("rexy-progress".into())
            .spawn(move || {
                progress.run(&stop, |session| progress_store.event_cursor(session).ok());
            })?
    };
    let _probe = sandbox::Probe::start(&readiness, &stop)?;
    let command_worker = commands.worker(workspace.clone(), stop.clone(), history.clone())?;
    let worker_stop = stop.clone();
    let worker_readiness = readiness.clone();
    let host_commands = config.commands.host.is_some();
    let (network_requests, services_only, reviewer) = config
        .commands
        .host
        .as_ref()
        .map_or((false, false, "profile"), commands::Host::capabilities);
    let watch = broker::Watch::new(&config.supervision);
    let report_ready = config.supervision.startup_report;
    let worker_timings = timings.clone();
    let worker_activity = watch.activity();
    let handle = thread::Builder::new()
        .name("rexy-worker".into())
        .spawn(move || {
            let mut gateway = worker_gateway(
                &config.database,
                &workspace,
                worker_readiness.clone(),
                &worker_extensions,
                &worker_access,
                worker_history.clone(),
                config.commands,
            )
            .map_err(|error| error.to_string())?;
            gateway
                .register_turn_tool(question::Ask)
                .map_err(|error| error.to_string())?;
            // Resolve existing pins even after an operator disables delegation.
            let delegation_store = delegation_enabled
                .then(|| Store::open(&config.database))
                .transpose()
                .map_err(|error| error.to_string())?;
            gateway
                .register_turn_tool(delegation::Spawn(
                    delegation::Role::Advisory(delegation_store),
                    config.delegation,
                ))
                .map_err(|error| error.to_string())?;
            let cancellation_store = delegation_enabled
                .then(|| Store::open(&config.database))
                .transpose()
                .map_err(|error| error.to_string())?;
            gateway
                .register_turn_tool(delegation::Cancel(cancellation_store))
                .map_err(|error| error.to_string())?;
            let wait_store = delegation_enabled
                .then(|| Store::open(&config.database))
                .transpose()
                .map_err(|error| error.to_string())?;
            gateway
                .register_turn_tool(delegation::Wait(wait_store))
                .map_err(|error| error.to_string())?;
            let steer_store = delegation_enabled
                .then(|| Store::open(&config.database))
                .transpose()
                .map_err(|error| error.to_string())?;
            gateway
                .register_turn_tool(delegation::Steer(steer_store))
                .map_err(|error| error.to_string())?;
            let explorer_store = explorer_scope
                .map(|scope| Store::open(&config.database).map(|store| (store, scope)))
                .transpose()
                .map_err(|error| error.to_string())?;
            gateway
                .register_turn_tool(delegation::Spawn(
                    delegation::Role::Explorer(explorer_store),
                    config.delegation,
                ))
                .map_err(|error| error.to_string())?;
            let implementation_store = implementation_policy
                .clone()
                .map(|policy| Store::open(&config.database).map(|store| (store, policy)))
                .transpose()
                .map_err(|error| error.to_string())?;
            gateway
                .register_turn_tool(implementation::Spawn(
                    implementation_store,
                    config.delegation,
                ))
                .map_err(|error| error.to_string())?;
            knowledge::register(&mut gateway, &workspace, &worker_knowledge)
                .map_err(|error| error.to_string())?;
            if let Some(bridge) = &worker_library {
                for pin in library::PINS {
                    gateway
                        .register_turn_tool(bridge.tool(pin))
                        .map_err(|error| error.to_string())?;
                }
            }
            let control = worker_control.is_some();
            if let Some(bridge) = worker_control.clone() {
                gateway
                    .register_turn_tool(bridge.for_plans())
                    .map_err(|error| error.to_string())?;
                gateway
                    .register_turn_tool(bridge)
                    .map_err(|error| error.to_string())?;
            }
            // Standalone desktop chats have a private history but no project authority.
            // Apply this at dispatch too, including retries of saved tool requests.
            let chat_only = std::env::var_os("REXY_CHAT_ONLY").is_some_and(|value| value == "1");
            let desktop = std::env::var_os("REXY_DESKTOP").is_some_and(|value| value == "1");
            let allowed = if chat_only {
                crate::mode::chat_tool_allowed
            } else if desktop {
                crate::mode::desktop_tool_allowed
            } else {
                crate::mode::tool_allowed
            };
            gateway.set_session_tool_filter(move |store, session, name| {
                (control || !window_control::is_control(name)) && allowed(store, session, name)
            });
            let patch_edits = implementation::patches::install(
                &mut gateway,
                &config.database,
                &workspace,
                implementation_policy.clone(),
                config.delegation,
            )
            .map_err(|error| error.to_string())?;
            gateway.set_session_host_status_source(move |store, session| {
                let mode = crate::mode::get(store, session).ok();
                // A desktop chat cannot use the terminal's development guest.
                // Keep the actual mode for enforcement and omit unavailable tools.
                if chat_only || (desktop && mode.is_some_and(crate::mode::desktop_access)) {
                    let scope = if chat_only { "no_project" } else { "project" };
                    let mut status = serde_json::json!({"workspace_mode":mode,"desktop":scope});
                    if let Some(bridge) = &worker_control {
                        bridge.describe_access(store, session, &mut status);
                    }
                    if !chat_only {
                        if let Some(changes) =
                            workspace_changes::observe(&workspace, store, session, true)
                        {
                            status["workspace_changes"] = serde_json::json!(changes);
                        }
                    }
                    return status;
                }
                let mut status = worker_readiness.host_status(host_commands);
                status["workspace_mode"] = serde_json::json!(mode);
                status["delegation"] = config.delegation.status(store, session, &patch_edits);
                let profile = crate::mode::profile(store, session).ok();
                status["command"]["reviewer"] = reviewer.into();
                if reviewer == "automatic_with_escalation"
                    && network_requests
                    && profile == Some(rexy_protocol::PermissionProfile::Trusted)
                {
                    status["command"]["automatic_review_network"] =
                        "on only for approved escalation".into();
                }
                status["command"]["services_only"] = services_only.into();
                status["command"]["network_enabled"] = (network_requests
                    && mode == Some(rexy_protocol::WorkspaceMode::Work)
                    && profile == Some(rexy_protocol::PermissionProfile::Trusted))
                .into();
                status["command"]["permission_profile"] = serde_json::json!(profile);
                status["command"]["network_requests"] = serde_json::json!(
                    network_requests
                        && mode == Some(rexy_protocol::WorkspaceMode::Work)
                        && profile.is_some_and(
                            |value| value != rexy_protocol::PermissionProfile::Restricted
                        )
                );
                if mode != Some(rexy_protocol::WorkspaceMode::Work) {
                    status["command"]["available"] = false.into();
                    status["command"]["reason"] = "Commands require Work mode.".into();
                }
                if let Some(changes) = workspace_changes::observe(&workspace, store, session, false)
                {
                    status["workspace_changes"] = serde_json::json!(changes);
                }
                status
            });
            gateway
                .register_turn_tool(workspace_history::ReadHistory(worker_history.clone()))
                .map_err(|error| error.to_string())?;
            gateway
                .register_turn_tool(worker_history)
                .map_err(|error| error.to_string())?;
            config
                .hooks
                .install(&mut gateway, desktop, delegation_gate)
                .map_err(|error| error.to_string())?;
            let routes = std::cell::RefCell::new(routes);
            while !worker_stop.load(Ordering::Relaxed) {
                let running = worker_activity.start();
                let outcome = harness_runtime::worker::settle_explorer_cancellation(
                    &mut worker_store,
                    &now_ms,
                )
                .and_then(|outcome| match outcome {
                    Outcome::Idle => {
                        let outcome = harness_runtime::worker::settle_implementation_cancellation(
                            &mut worker_store,
                            &now_ms,
                        )?;
                        if outcome != Outcome::Idle {
                            if let Some(policy) = &implementation_policy {
                                policy.release_finished(&worker_store);
                            }
                        }
                        Ok(outcome)
                    }
                    _ => Ok(outcome),
                })
                .and_then(|outcome| match outcome {
                    Outcome::Idle => worker.run_next_with_provider_route(
                        &mut worker_store,
                        |store, lease, deadline| {
                            route_provider(
                                &mut providers,
                                store,
                                lease,
                                deadline,
                                routes.borrow().as_ref(),
                            )
                        },
                        &mut gateway,
                        &now_ms,
                        RunOptions {
                            finalizer: tasks
                                .as_mut()
                                .map(|tasks| tasks as &mut dyn harness_runtime::worker::Finalizer),
                            stopping: &|| worker_stop.load(Ordering::Relaxed),
                            on_draft: Some(&mut |session, input, text| {
                                worker_drafts.set(session, input, text);
                                worker_progress.touch(session);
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
                        |session, gateway| {
                            if let Some(samples) = &worker_timings {
                                samples.observe(session, gateway);
                            }
                            configure_tools(routes.borrow_mut().as_mut(), session, gateway)
                        },
                    ),
                    _ => Ok(outcome),
                });
                if !matches!(outcome, Ok(Outcome::Idle)) {
                    worker_activity.worked();
                }
                drop(running);
                match outcome {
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
            timings,
            delegation: config.delegation,
            progress,
            memory,
            desktop_memory,
            history,
            identity: memory_scope,
            files: workspace_files,
            knowledge,
            notes,
            readiness,
            access,
            extensions,
            shares,
            models,
            goals,
            improvements,
            local_improvement_review: local_operator,
            library,
            controls,
        },
    )));
    let automation = start_improvement_worker(!config.offline && local_operator, &server, &stop);
    let result = match &automation {
        Ok(_) if report_ready => startup::report(&startup::Report::Ready)
            .and_then(|()| transport.serve(&server, &stop, &watch)),
        Ok(_) => transport.serve(&server, &stop, &watch),
        Err(_) => Ok(()),
    };
    stop.store(true, Ordering::Relaxed);
    for worker in &sub_agent_workers {
        worker.stop();
    }
    drop(sub_agent_workers);
    let stopped = stop_workers(&stop, command_worker, handle);
    wake_dispatcher.wake();
    dispatcher
        .join()
        .map_err(|_| "progress dispatcher stopped unexpectedly")?;
    if let Some(worker) = automation? {
        worker.thread().unpark();
        worker
            .join()
            .map_err(|_| "improvement scheduling stopped unexpectedly")?;
    }
    stopped?;
    result?;
    Ok(())
}

fn start_improvement_worker(
    enabled: bool,
    server: &Arc<Mutex<app::Server>>,
    stop: &Arc<AtomicBool>,
) -> std::io::Result<Option<thread::JoinHandle<()>>> {
    if !enabled
        || std::env::var_os("REXY_IMPROVEMENT_AUTOMATION").is_some_and(|value| value == "off")
    {
        return Ok(None);
    }
    let server = Arc::clone(server);
    let stop = Arc::clone(stop);
    thread::Builder::new()
        .name("rexy-improvement-scheduler".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let Ok(mut server) = server.lock() else {
                    return;
                };
                if let Err(error) = server.advance_improvements() {
                    eprintln!("Could not advance automatic improvement: {error}");
                }
                drop(server);
                thread::park_timeout(Duration::from_secs(2));
            }
        })
        .map(Some)
}

fn route_provider<'a>(
    providers: &'a mut models::Pool,
    store: &mut Store,
    lease: &harness_store::Lease,
    deadline: i64,
    routes: Option<&improvements::Routes>,
) -> Result<harness_runtime::worker::ProviderRoute<'a>, harness_runtime::worker::Error> {
    let guidance = routes
        .map(|routes| routes.instruction(lease.session()))
        .transpose()
        .map_err(|_| harness_runtime::worker::Error::ProviderUnavailable)?;
    providers.route(store, lease, deadline, guidance)
}

fn configure_tools(
    routes: Option<&mut improvements::Routes>,
    session: &str,
    gateway: &mut Gateway<'_>,
) -> Result<(), harness_runtime::worker::Error> {
    if let Some(routes) = routes {
        routes
            .configure(session, gateway)
            .map_err(|_| harness_runtime::worker::Error::ProviderUnavailable)?;
    }
    Ok(())
}

type WorkspaceFeatures = (
    Store,
    Arc<extensions::Registry>,
    Result<improvements::Improvements, String>,
);

fn open_workspace_features(config: &mut config::Config) -> Result<WorkspaceFeatures, Failure> {
    let has_guidance = config
        .database
        .with_extension("improvements.sqlite3")
        .exists();
    let mut settings = std::mem::take(&mut config.extension_settings);
    if has_guidance
        && (!config.local_operator()
            || improvements::Improvements::has_decisions(&config.database)?)
    {
        settings.skip_workspace_skills();
    }
    let mut extensions =
        extensions::Registry::load(settings, &config.workspace_path, config.offline)?;
    let mut store = Store::open(&config.database)?;
    let improvement_state = improvements::Improvements::start(
        &config.workspace_path,
        &config.database,
        config.model_profile.as_ref(),
        &extensions,
        config.local_operator(),
        || store.owned_sessions(app::ACTOR),
    );
    if has_guidance && improvement_state.is_err() {
        return Err(improvement_state
            .err()
            .ok_or("Could not load pinned guidance")?);
    }
    let improvements = improvement_state.map_err(|error| error.to_string());
    if improvements.is_ok() {
        extensions.remove_workspace_skills();
    }
    store.pin_owned_session_tools(app::ACTOR, &workspace_tool_pins(&extensions))?;
    Ok((store, Arc::new(extensions), improvements))
}

fn worker_gateway(
    database: &std::path::Path,
    workspace: &Arc<workspace::Workspace>,
    readiness: Arc<sandbox::Readiness>,
    extensions: &extensions::Registry,
    access: &Arc<access::Access>,
    history: workspace_history::History,
    commands: commands::Settings,
) -> Result<Gateway<'static>, Failure> {
    let mut gateway = Gateway::new();
    commands::register_worker(
        &mut gateway,
        database,
        workspace.clone(),
        readiness,
        access,
        history,
        commands,
    )?;
    edits::register(&mut gateway, database, workspace)?;
    workspace_tools::register(&mut gateway, workspace)?;
    // Resolve existing pins even when the operator has disabled new programs.
    let runner = (!extensions.code_mode_disabled)
        .then(rexy_server::lua_runner::Runner::installed)
        .transpose()?;
    let mut program = program::LuaProgram::new(runner);
    if std::env::var_os("REXY_CHAT_ONLY").is_some_and(|value| value == "1") {
        program = program.without_workspace_examples();
    }
    gateway.register_turn_tool(
        program
            .with_limits(extensions.program_limits)
            .with_resources(extensions.lua_resources)?,
    )?;
    gateway.register_turn_tool(workspace_git::Git(workspace.clone()))?;
    access::register(&mut gateway, access)?;
    gateway.register_turn_tool(harness_runtime::gateway::SavedToolResult)?;
    gateway.register_turn_tool(harness_runtime::gateway::SearchContext)?;
    gateway.register_turn_tool(harness_runtime::gateway::SavedTaskDraft)?;
    gateway.register_turn_tool(harness_runtime::gateway::ToolSearch)?;
    extensions.register(&mut gateway, workspace)?;
    Ok(gateway)
}

fn stop_workers(
    stop: &AtomicBool,
    commands: thread::JoinHandle<()>,
    runs: thread::JoinHandle<Result<(), String>>,
) -> Result<(), Failure> {
    stop.store(true, Ordering::Relaxed);
    runs.thread().unpark();
    commands.thread().unpark();
    commands
        .join()
        .map_err(|_| "command worker stopped unexpectedly")?;
    let runs = runs
        .join()
        .map_err(|_| "worker thread stopped unexpectedly");
    // The worker may start a background command until it stops.
    commands::join_background();
    runs??;
    Ok(())
}

/// Source bytes of one earlier message or tool result that the model sees.
/// Larger records keep their start and end around an omission marker.
const CONTEXT_BYTES_PER_RECORD: u32 = 32 * 1024;

// Explicit deadlines remain absolute. By default a monitored reply may
// continue across several five-minute windows, up to twenty minutes total.
fn stream_ceiling(settings: config::WorkerSettings) -> Option<std::num::NonZeroU32> {
    if settings.model_timeout_ms.is_some() {
        None
    } else {
        std::num::NonZeroU32::new(1_200_000)
    }
}

fn model_timeout(settings: config::WorkerSettings) -> Option<std::num::NonZeroU32> {
    settings
        .model_timeout_ms
        .or(std::num::NonZeroU32::new(300_000))
}

#[test]
fn streaming_budget_preserves_explicit_deadlines_and_review_limits() {
    let mut settings = config::WorkerSettings::default();
    assert_eq!(
        model_timeout(settings).map(std::num::NonZeroU32::get),
        Some(300_000)
    );
    assert_eq!(
        review_timeout(settings).map(std::num::NonZeroU32::get),
        Some(120_000)
    );
    assert_eq!(
        stream_ceiling(settings).map(std::num::NonZeroU32::get),
        Some(1_200_000)
    );
    settings.model_timeout_ms = std::num::NonZeroU32::new(1_500);
    assert_eq!(stream_ceiling(settings), None);
    assert_eq!(model_timeout(settings), settings.model_timeout_ms);
    assert_eq!(review_timeout(settings), settings.model_timeout_ms);
}

fn review_timeout(settings: config::WorkerSettings) -> Option<std::num::NonZeroU32> {
    settings
        .model_timeout_ms
        .or(std::num::NonZeroU32::new(120_000))
}

// Child assignments are bounded runs. The interactive worker's continuous
// context would bypass the model, tool and reported-token limits.
fn child_worker_for(
    run_budget_ms: Option<u32>,
    settings: config::WorkerSettings,
) -> Result<Worker, Failure> {
    let mut limits = Limits {
        context_bytes_per_record: CONTEXT_BYTES_PER_RECORD,
        ..Limits::default()
    };
    if let Some(duration) =
        run_budget_ms.or_else(|| model_timeout(settings).map(std::num::NonZeroU32::get))
    {
        limits.duration_ms = duration;
    }
    if let Some(tokens) = settings.tokens {
        limits.tokens = tokens.get();
    }
    if let Some(calls) = settings.tool_calls {
        limits.tool_calls = calls.get();
    }
    Ok(Worker::new(limits)?
        .with_context_token_limit(settings.context_tokens)
        .with_unknown_model_limits(settings.model_context_tokens, settings.model_output_tokens))
}

fn worker_for(
    run_budget_ms: Option<u32>,
    settings: config::WorkerSettings,
) -> Result<Worker, Failure> {
    let mut limits = Limits {
        context_bytes_per_record: CONTEXT_BYTES_PER_RECORD,
        ..Limits::default()
    };
    if let Some(budget) = run_budget_ms {
        limits.duration_ms = budget;
    } else if sandbox::development_enabled() || sandbox::verification_development_enabled() {
        limits.duration_ms = sandbox::DEVELOPMENT_TIMEOUT_MS;
    }
    if settings.tokens.is_some() || settings.tool_calls.is_some() {
        eprintln!(
            "Rexy ignores the legacy worker.tokens and worker.tool_calls settings in interactive sessions"
        );
    }
    let worker = Worker::new(limits)?
        .with_context_token_limit(settings.context_tokens)
        .with_unknown_model_limits(settings.model_context_tokens, settings.model_output_tokens);
    Ok(if run_budget_ms.is_some() {
        worker.with_history_byte_limit(16 * 1024)
    } else {
        worker
            .with_continuous_context()
            .with_model_timeout(model_timeout(settings))
            .with_stream_ceiling(stream_ceiling(settings))
    })
}

fn pin_tools(
    store: &mut Store,
    session: &str,
    extensions: &extensions::Registry,
) -> Result<(), harness_store::Error> {
    store.pin_session_tools(session, app::ACTOR, &workspace_tool_pins(extensions))
}

fn workspace_tool_pins(extensions: &extensions::Registry) -> Vec<ToolPin<'_>> {
    let mut pins = Vec::from(workspace_tools::PINS);
    pins.extend(knowledge::PINS);
    if !extensions.code_mode_disabled {
        pins.push(program::PIN);
    }
    pins.push(workspace_git::PIN);
    pins.extend([workspace_history::PIN, workspace_history::READ_PIN]);
    pins.push(harness_runtime::gateway::SAVED_TOOL_RESULT);
    pins.push(harness_runtime::gateway::SEARCH_CONTEXT);
    pins.push(harness_runtime::gateway::SAVED_TASK_DRAFT);
    // Availability is checked on each turn and again before dispatch.
    pins.push(question::PIN);
    pins.push(delegation::PIN);
    pins.push(delegation::EXPLORE);
    pins.push(implementation::PIN);
    pins.push(delegation::CANCEL);
    pins.push(delegation::WAIT);
    pins.push(delegation::STEER);
    pins.push(harness_runtime::gateway::TOOL_SEARCH);
    pins.extend(commands::PINS);
    pins.extend(edits::PINS);
    pins.extend(access::PINS);
    pins.extend(extensions.pins());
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
