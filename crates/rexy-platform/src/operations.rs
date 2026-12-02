use crate::{auth, checks, providers::Configured, Result};
use std::{
    fs::{self, TryLockError},
    io,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};
use tokio::net::TcpListener;

pub fn demo_state() -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("rexy-platform-demo-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    Ok(builder.tempdir()?)
}

pub fn state_lock(directory: &Path) -> Result<fs::File> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    if !directory.try_exists()? {
        builder.create(directory)?;
    }
    open_lock(directory, true)?.ok_or_else(|| "Platform state lock could not be opened".into())
}

fn open_lock(directory: &Path, create: bool) -> Result<Option<fs::File>> {
    let path = directory.join("serve.lock");
    let file = match fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if !create && error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!("Cannot open the state lock at {}: {error}", path.display()).into())
        }
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Err(format!(
            "Platform state is already in use at {}. Stop the other instance or choose a different --state directory.",
            directory.display()
        ).into()),
        Err(TryLockError::Error(error)) => Err(format!("Cannot lock {}: {error}", path.display()).into()),
    }
}

pub async fn listener(port: u16) -> Result<TcpListener> {
    match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
        Ok(listener) => Ok(listener),
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => Err(format!(
            "Platform port {port} is already in use. Set PLATFORM_PORT to a different port or use serve --port 0."
        ).into()),
        Err(error) => Err(format!("Cannot listen on 127.0.0.1:{port}: {error}").into()),
    }
}

pub fn print_startup(
    directory: &Path,
    address: SocketAddr,
    seed: u64,
    models: &Configured,
    sign_in_required: bool,
    github: [checks::GitHubMode; 2],
    microsoft_calendar: bool,
) {
    println!("State directory: {}", directory.display());
    if microsoft_calendar {
        println!("Personal calendar: Microsoft 365 delegated connection");
        println!("Other sources: fixtures (seed {seed})");
    } else {
        println!("Calendar, files, messages and telemetry: fixtures (seed {seed})");
    }
    println!(
        "GitHub CI: Personal {}; Checkout Engineering {}",
        github[0].label(),
        github[1].label()
    );
    print_models(models);
    if sign_in_required {
        println!("Sign-in: required (use the operator-key file in the state directory)");
    } else {
        println!("Sign-in: not required");
        println!("Try: Find documents");
    }
    println!("Rexy Platform is listening at http://{address}");
}

fn print_models(models: &Configured) {
    let chat = match &models.chat {
        Some(chat) if chat.endpoint.is_some() => "custom Responses gateway",
        Some(_) => "OpenAI Responses",
        None => "local fixture",
    };
    let routing = match &models.decision {
        Some(decider) if decider.is_custom() => "custom Decisions endpoint",
        Some(_) => "OpenAI Decisions",
        None => "local rules",
    };
    let draft_mode = match models
        .decision
        .as_ref()
        .filter(|decider| decider.accepts_drafts())
    {
        Some(decider) if decider.is_custom() => {
            "remote (drafts sent to the configured Decisions endpoint)"
        }
        Some(_) => "remote (drafts sent to OpenAI)",
        None => "local",
    };
    println!("Models: chat {chat}; routing {routing}");
    println!("Draft refinement: {draft_mode}");
}

pub fn doctor(directory: &Path, models: &Configured) -> Result<()> {
    println!("State directory: {}", directory.display());
    print_models(models);

    let shared = directory.join("workspaces").join(auth::SHARED_WORKSPACE);
    check_directory(directory)?;
    check_directory(&shared)?;
    let _personal_lock = open_lock(directory, false)?;
    let _shared_lock = open_lock(&shared, false)?;

    let personal = checks::inspect(directory, auth::PERSONAL_WORKSPACE)?;
    let checkout = checks::inspect(&shared, auth::SHARED_WORKSPACE)?;
    if personal.is_some() || checkout.is_some() || directory.join("operator-key").try_exists()? {
        for path in [directory, &shared] {
            if path.try_exists()? {
                private_state(path)?;
            }
        }
    }

    let calendar = crate::sources::Sources::inspect_microsoft_calendar(directory)?;
    if calendar {
        println!("Personal calendar: Microsoft 365 local credentials present");
    }
    println!("State: no existing locks held; directory checks passed");
    let mut degraded = false;
    for (name, mode) in [("Personal", personal), ("Checkout Engineering", checkout)] {
        let label = mode.map_or("no host configuration", checks::GitHubMode::label);
        println!("GitHub CI ({name}): {label}");
        degraded |= mode == Some(checks::GitHubMode::Degraded);
    }
    if degraded {
        return Err("Check the GitHub connection files and token environment variables. No network checks were made.".into());
    }
    Ok(())
}

pub fn private_state(directory: &Path) -> Result<()> {
    auth::require_private_directory(directory).map_err(|error| {
        format!(
            "{error}: {}. Use an owner-only directory (chmod 700 on Unix).",
            directory.display()
        )
        .into()
    })
}

fn check_directory(directory: &Path) -> Result<()> {
    for path in directory.ancestors() {
        match fs::metadata(path) {
            Ok(metadata) if !metadata.is_dir() || metadata.permissions().readonly() => {
                return Err(format!(
                    "Choose a writable state directory; {} is not a writable directory.",
                    path.display()
                )
                .into());
            }
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Cannot inspect {}: {error}", path.display()).into()),
        }
    }
    Err(format!("Cannot find a parent directory for {}", directory.display()).into())
}

pub fn absolute_state(state: Option<&Path>) -> Result<PathBuf> {
    Ok(std::path::absolute(
        state.unwrap_or_else(|| Path::new("rexy-platform-state")),
    )?)
}
