//! Local HTTP host for the connected Rexy platform.
mod auth;
mod brief;
mod calendar;
mod calendar_intent;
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
    net::{Ipv4Addr, SocketAddr},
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
    #[arg(long, global = true, default_value = "rexy-platform-state")]
    state: PathBuf,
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
    /// Run the seeded platform checks in fresh state and save a report.
    Evaluate {
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Clear known local platform databases and credentials.
    Reset,
    /// Sign a webhook body from standard input with the selected workspace key.
    Sign,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Serve {
            port,
            seed,
            providers,
        } => serve(&cli.state, port, seed, providers.configure()?, None).await,
        Command::Evaluate { seed } => {
            let report =
                tokio::task::spawn_blocking(move || evaluation::evaluate(&cli.state, seed))
                    .await??;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if report["status"] != "passed" {
                return Err("The seeded platform evaluation did not pass".into());
            }
            Ok(())
        }
        Command::Reset => {
            let _lock = lock(&cli.state)?;
            reset(&cli.state)
        }
        Command::Sign => {
            let credentials = auth::Credentials::load(&cli.state)?;
            let mut bytes = Vec::new();
            io::stdin().lock().take(16_385).read_to_end(&mut bytes)?;
            if bytes.len() > 16_384 {
                return Err("Webhook body is too large".into());
            }
            println!("{}", auth::sign(credentials.webhook(), &bytes)?);
            Ok(())
        }
    }
}

fn lock(path: &Path) -> Result<fs::File> {
    if !path.try_exists()? {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(path)?;
    }
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.join("serve.lock"))?;
    file.try_lock()
        .map_err(|_| "Platform state is already in use")?;
    Ok(file)
}

fn reset(path: &Path) -> Result<()> {
    let shared = path.join("workspaces").join(auth::SHARED_WORKSPACE);
    if shared.is_dir() {
        let _lock = lock(&shared)?;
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
    let mut files = vec!["connected-credentials.json", "connected-credentials.tmp"];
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

async fn serve(
    directory: &Path,
    port: u16,
    seed: u64,
    models: providers::Configured,
    isolated: Option<evaluation::IsolatedServer>,
) -> Result<()> {
    let _lock = lock(directory)?;
    let shared_directory = directory.join("workspaces").join(auth::SHARED_WORKSPACE);
    let _shared_lock = lock(&shared_directory)?;
    let membership_db = directory.join("connected.sqlite");
    auth::initialize_local_memberships(&mut data::initialize(&membership_db)?)?;
    let operator =
        if checks::requires_operator(directory)? || checks::requires_operator(&shared_directory)? {
            auth::require_private_directory(directory)?;
            auth::require_private_directory(&shared_directory)?;
            Some(Arc::new(auth::Operator::initialize(directory)?))
        } else {
            None
        };
    let mock_listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let mock_origin = format!("http://{}", mock_listener.local_addr()?);
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let address: SocketAddr = listener.local_addr()?;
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
    let frontend =
        http::router(Arc::clone(&personal)).nest(shared_path, http::router(Arc::clone(&shared)));

    let (failure, mut failures) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(async move { axum::serve(mock_listener, mock_router).await });
    let drivers = [personal, shared].map(|app| {
        let failure = failure.clone();
        let chat = models.chat.clone();
        std::thread::spawn(move || {
            let result = workflows::Authority::open(&app.membership_db, app.workspace).and_then(
                |authority| {
                    worker::run(
                        &app.state,
                        &app.sources,
                        app.checks.as_ref(),
                        chat,
                        app.decider.as_ref(),
                        &app.stopping,
                        &authority,
                    )
                },
            );
            let _ = failure.send(());
            result
        })
    });
    drop(failure);
    let (evaluation, requested_stop) = evaluation::control(directory, seed, address, isolated);
    let signal = Arc::clone(&stop);
    let shutdown = async move {
        tokio::select! {
            () = evaluation::wait_for_shutdown(requested_stop) => (),
            _ = failures.recv() => (),
        }
        signal.store(true, Ordering::Relaxed);
    };
    let result = axum::serve(listener, frontend)
        .with_graceful_shutdown(shutdown)
        .await;
    stop.store(true, Ordering::Relaxed);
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
    let checks = checks::configure(directory, &mut db, workspace.id, seed)?;
    let sources = sources::Sources::new(mock_origin.to_owned(), credentials.source().to_owned());
    let app = Arc::new(http::App {
        state: directory.to_owned(),
        membership_db: workspace.membership_db.to_owned(),
        workspace: workspace.id,
        seed,
        operator: workspace.operator.clone(),
        address,
        sources,
        checks,
        credentials,
        decider: models.decision.clone(),
        responses: models.chat.is_some(),
        stopping: Arc::clone(stop),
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
