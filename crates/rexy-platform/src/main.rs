//! Local HTTP host for the connected Rexy platform.
mod auth;
mod brief;
mod calendar;
mod calendar_intent;
mod calendar_shadow;
mod capabilities;
mod checks;
mod connections;
mod data;
mod decision;
mod discussions;
mod evaluation;
mod feedback;
mod http;
mod improvements;
mod investigation;
mod markdown;
mod mock;
mod operations;
mod providers;
mod simulation;
mod sources;
mod work;
mod worker;
mod workflows;

use clap::{Parser, Subcommand};
use sha2::{Digest as _, Sha256};
use std::{
    fs,
    io::{self, Read as _},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(about = "Rexy local chat, search, and event host")]
struct Cli {
    /// State directory (default: rexy-platform-state).
    #[arg(long, global = true)]
    state: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the start page, API, and seeded HTTP sources.
    Serve {
        #[arg(long, default_value_t = 8787)]
        port: u16,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        #[command(flatten)]
        providers: providers::Options,
    },
    /// Try the platform offline with disposable state and an available loopback port.
    Demo {
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Check local platform configuration and state without starting the host.
    Doctor {
        #[command(flatten)]
        providers: providers::Options,
    },
    /// Run the seeded platform checks in fresh state and save a report.
    Evaluate {
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },

    /// Authorize the configured Microsoft 365 test calendar for Personal.
    SignInMicrosoftCalendar,
    /// Clear known local platform databases and credentials.
    Reset,
    /// Sign a webhook body from standard input with the selected workspace key.
    Sign,
    /// Read the saved shadow verifier result for a calendar booking.
    BookingVerification {
        #[arg(long)]
        booking: String,
        #[arg(long)]
        shared: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let state = || operations::absolute_state(cli.state.as_deref());
    match cli.command {
        Command::Serve {
            port,
            seed,
            providers,
        } => {
            serve(
                &state()?,
                port,
                seed,
                providers.configure()?,
                HostMode::Persistent,
            )
            .await
        }
        Command::Demo { seed } => {
            if cli.state.is_some() {
                return Err("The demo uses disposable state. Omit --state.".into());
            }
            let temporary = operations::demo_state()?;
            let directory = std::path::absolute(temporary.path())?;
            serve(
                &directory,
                0,
                seed,
                providers::Configured::offline(),
                HostMode::Demo,
            )
            .await
        }
        Command::Doctor { providers } => operations::doctor(&state()?, &providers.configure()?),
        Command::Evaluate { seed } => {
            let state = state()?;
            let report =
                tokio::task::spawn_blocking(move || evaluation::evaluate(&state, seed)).await??;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if report["status"] != "passed" {
                return Err("The seeded platform evaluation did not pass".into());
            }
            Ok(())
        }
        Command::SignInMicrosoftCalendar => sources::sign_in_microsoft_calendar(&state()?).await,
        Command::Reset => {
            let state = state()?;
            let _lock = operations::state_lock(&state)?;
            reset(&state)
        }
        Command::Sign => {
            let credentials = auth::Credentials::load(&state()?)?;
            let mut bytes = Vec::new();
            io::stdin().lock().take(16_385).read_to_end(&mut bytes)?;
            if bytes.len() > 16_384 {
                return Err("Webhook body is too large".into());
            }
            println!("{}", auth::sign(credentials.webhook(), &bytes)?);
            Ok(())
        }
        Command::BookingVerification { booking, shared } => {
            let mut directory = state()?;
            if shared {
                directory = directory.join("workspaces").join(auth::SHARED_WORKSPACE);
            }
            let report = calendar_shadow::history(&directory.join("connected.sqlite"), &booking)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
    }
}

fn reset(path: &Path) -> Result<()> {
    let shared = path.join("workspaces").join(auth::SHARED_WORKSPACE);
    if shared.is_dir() {
        let _lock = operations::state_lock(&shared)?;
        reset_workspace(&shared)?;
    }
    reset_workspace(path)
}

fn reset_workspace(path: &Path) -> Result<()> {
    let legacy = path.join("platform.sqlite").is_file() && path.join("recipes.toml").is_file();
    let mut databases = vec![
        "connected.sqlite",
        "connected-harness.sqlite",
        "connected-sources.sqlite",
    ];
    let mut files = vec![
        "connected-credentials.json",
        "connected-credentials.tmp",
        "microsoft-calendar.credentials.json",
    ];
    if legacy {
        databases.extend(["platform.sqlite", "harness.sqlite"]);
        files.extend(["credentials.json", "recipes.toml"]);
    }
    for database in databases {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            remove_file(&path.join(format!("{database}{suffix}")))?;
        }
    }
    for file in files {
        remove_file(&path.join(file))?;
    }
    if legacy {
        let contracts = path.join("contracts");
        if contracts
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir())
        {
            fs::remove_dir_all(contracts)?;
        }
    }
    Ok(())
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

enum HostMode {
    Persistent,
    Demo,
    Evaluation(evaluation::IsolatedServer),
}

async fn serve(
    directory: &Path,
    port: u16,
    seed: u64,
    models: providers::Configured,
    mode: HostMode,
) -> Result<()> {
    let _lock = operations::state_lock(directory)?;
    let shared_directory = directory.join("workspaces").join(auth::SHARED_WORKSPACE);
    let _shared_lock = operations::state_lock(&shared_directory)?;
    let listener = operations::listener(port).await?;
    let address = listener.local_addr()?;

    let membership_db = directory.join("connected.sqlite");
    auth::initialize_local_memberships(&mut data::initialize(&membership_db)?)?;
    let (operator, microsoft_calendar) = local_operator(directory, &shared_directory)?;
    let mock_listener = operations::listener(0).await?;
    let mock_origin = format!("http://{}", mock_listener.local_addr()?);
    let stop = Arc::new(AtomicBool::new(false));
    let (personal, mock_personal) = local_workspace(
        &WorkspaceState {
            path: directory,
            membership_db: &membership_db,
            id: auth::PERSONAL_WORKSPACE,
            operator: &operator,
        },
        address,
        &mock_origin,
        seed,
        &models,
        &stop,
    )?;
    let shared_path = auth::SHARED_PATH;
    let (shared, mock_shared) = local_workspace(
        &WorkspaceState {
            path: &shared_directory,
            membership_db: &membership_db,
            id: auth::SHARED_WORKSPACE,
            operator: &operator,
        },
        address,
        &format!("{mock_origin}{shared_path}"),
        seed.wrapping_add(1),
        &models,
        &stop,
    )?;
    let mock_router = mock_personal.nest(shared_path, mock_shared);
    let frontend = http::router(Arc::clone(&personal))
        .nest(shared_path, http::router(Arc::clone(&shared)))
        .merge(http::readiness([
            Arc::clone(&personal),
            Arc::clone(&shared),
        ]));

    let (failure, mut failures) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(async move { axum::serve(mock_listener, mock_router).await });
    let github = [personal.github, shared.github];
    let drivers =
        [personal, shared].map(|app| spawn_worker(app, models.chat.clone(), failure.clone()));
    drop(failure);
    if !matches!(mode, HostMode::Evaluation(_)) {
        operations::print_startup(
            directory,
            address,
            seed,
            &models,
            operator.is_some(),
            github,
            microsoft_calendar,
        );
    }
    let (evaluation, requested_stop) = match mode {
        HostMode::Persistent => (Some(evaluation::schedule(directory.to_owned(), seed)), None),
        HostMode::Demo => (None, None),
        HostMode::Evaluation(isolated) => (None, Some(isolated.start(address))),
    };
    let signal = Arc::clone(&stop);
    let shutdown = async move {
        tokio::select! {
            () = evaluation::wait_for_shutdown(requested_stop) => (),
            _ = failures.recv() => (),
        }
        signal.store(true, Ordering::Release);
    };
    let result = axum::serve(listener, frontend)
        .with_graceful_shutdown(shutdown)
        .await;
    stop.store(true, Ordering::Release);
    if let Some(task) = evaluation {
        task.abort();
    }
    let workers =
        tokio::task::spawn_blocking(move || drivers.map(std::thread::JoinHandle::join)).await?;
    task.abort();
    result?;
    for worker in workers {
        worker.map_err(|_| "Platform worker panicked")??;
    }
    Ok(())
}

fn local_operator(directory: &Path, shared: &Path) -> Result<(Option<Arc<auth::Operator>>, bool)> {
    let microsoft_calendar = sources::Sources::microsoft_configured(directory)?;
    let operator = if microsoft_calendar
        || checks::requires_operator(directory)?
        || checks::requires_operator(shared)?
    {
        operations::private_state(directory)?;
        operations::private_state(shared)?;
        Some(Arc::new(auth::Operator::initialize(directory)?))
    } else {
        None
    };
    Ok((operator, microsoft_calendar))
}

fn spawn_worker(
    app: Arc<http::App>,
    chat: Option<providers::ChatSettings>,
    failure: tokio::sync::mpsc::UnboundedSender<()>,
) -> std::thread::JoinHandle<Result<()>> {
    std::thread::spawn(move || {
        let result =
            workflows::Authority::open(&app.membership_db, app.workspace).and_then(|authority| {
                worker::run(
                    &app.state,
                    &app.sources,
                    app.checks.as_ref(),
                    chat,
                    app.decider.as_ref(),
                    &app.worker,
                    &authority,
                )
            });
        let _ = failure.send(());
        result
    })
}

struct WorkspaceState<'a> {
    path: &'a Path,
    membership_db: &'a Path,
    id: &'static str,
    operator: &'a Option<Arc<auth::Operator>>,
}

fn local_workspace(
    workspace: &WorkspaceState<'_>,
    address: SocketAddr,
    mock_origin: &str,
    seed: u64,
    models: &providers::Configured,
    stop: &Arc<AtomicBool>,
) -> Result<(Arc<http::App>, axum::Router)> {
    let directory = workspace.path;
    let credentials = auth::Credentials::initialize(directory)?;
    let mut db = data::initialize(&directory.join("connected.sqlite"))?;
    workflows::initialize(&db)?;
    improvements::initialize(&db)?;
    let mock_router = mock::router(
        directory.join("connected-sources.sqlite"),
        seed,
        credentials.source().to_owned(),
    )?;
    let (checks, github) = checks::configure(directory, &mut db, workspace.id, seed)?;
    let mut sources =
        sources::Sources::new(mock_origin.to_owned(), credentials.source().to_owned());
    if workspace.id == auth::PERSONAL_WORKSPACE {
        sources = sources.with_microsoft_calendar(directory, credentials.source())?;
    }
    let app = Arc::new(http::App {
        state: directory.to_owned(),
        membership_db: workspace.membership_db.to_owned(),
        workspace: workspace.id,
        seed,
        operator: workspace.operator.clone(),
        address,
        sources,
        checks,
        github,
        credentials,
        decider: models.decision.clone(),
        responses: models.chat.is_some(),
        worker: worker::Lifecycle::new(Arc::clone(stop)),
        drafts: Arc::new(tokio::sync::Semaphore::new(8)),
    });
    Ok((app, mock_router))
}

fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "Could not obtain random bytes")?;
    Ok(hex::encode(bytes))
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}
