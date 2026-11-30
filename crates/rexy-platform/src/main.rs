//! Local HTTP host for the connected Rexy platform.
mod auth;
mod calendar;
mod calendar_intent;
mod capabilities;
mod data;
mod decision;
mod feedback;
mod http;
mod markdown;
mod mock;
mod providers;
mod sources;
mod work;
mod worker;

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
    /// Clear known local platform databases and credentials.
    Reset,
    /// Sign a fixture webhook body read from standard input.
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
        } => serve(&cli.state, port, seed, providers.configure()?).await,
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
) -> Result<()> {
    let _lock = lock(directory)?;
    let credentials = auth::Credentials::initialize(directory)?;
    data::initialize(&directory.join("connected.sqlite"))?;
    let mock_listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let mock_address = mock_listener.local_addr()?;
    let mock_router = mock::router(
        directory.join("connected-sources.sqlite"),
        seed,
        credentials.source().to_owned(),
    )?;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let address: SocketAddr = listener.local_addr()?;
    let stop = Arc::new(AtomicBool::new(false));
    let sources = sources::Sources::new(
        format!("http://{mock_address}"),
        credentials.source().to_owned(),
    );
    let app = Arc::new(http::App {
        state: directory.to_owned(),
        address,
        sources: sources.clone(),
        credentials,
        decider: models.decision.clone(),
        responses: models.chat.is_some(),
        stopping: Arc::clone(&stop),
        drafts: Arc::new(tokio::sync::Semaphore::new(8)),
    });

    let (failure, mut failures) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move { axum::serve(mock_listener, mock_router).await });
    let stop_worker = Arc::clone(&stop);
    let directory = directory.to_owned();
    let driver = std::thread::spawn(move || {
        let result = worker::run(
            &directory,
            &sources,
            models.chat,
            models.decision.as_ref(),
            &stop_worker,
        );
        let _ = failure.send(());
        result
    });
    println!("Connected HTTP fixtures use seed {seed}.");
    println!("Rexy Platform is listening at http://{address}");
    let signal = Arc::clone(&stop);
    let shutdown = async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => (),
            _ = &mut failures => (),
        }
        signal.store(true, Ordering::Relaxed);
    };
    let result = axum::serve(listener, http::router(app))
        .with_graceful_shutdown(shutdown)
        .await;
    stop.store(true, Ordering::Relaxed);
    let worker =
        tokio::task::spawn_blocking(move || driver.join().map_err(|_| "Platform worker panicked"))
            .await??;
    task.abort();
    result?;
    worker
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
