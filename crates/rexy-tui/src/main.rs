//! Rexy terminal client.

mod actions;
mod app;
mod command_view;
mod commands;
mod composer;
mod connection;
mod edits;
mod ui;
mod view;

use app::{App, Input};
use clap::Parser;
use connection::Connection;
use crossterm::{
    event::{self, DisableBracketedPaste, EnableBracketedPaste, Event},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::DefaultTerminal;
use std::{
    io,
    path::PathBuf,
    process::{Command, ExitCode},
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(about = "Work with a local coding agent")]
struct Args {
    /// Directory to open. Defaults to the current directory.
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    /// Open a named session.
    #[arg(long)]
    session: Option<String>,
    /// Directory for Rexy's databases.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Override the configured conversation model.
    #[arg(long, conflicts_with = "offline")]
    model: Option<String>,
    /// Load user settings from a Lua file.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Load client commands, mappings, and panels from a Lua file.
    #[arg(long)]
    ui_config: Option<PathBuf>,
    /// Allow this workspace's .rexy/config.lua to override user settings.
    #[arg(long)]
    workspace_config: bool,
    /// Use a deterministic local provider.
    #[arg(long)]
    offline: bool,
    /// Path to the Rexy server executable.
    #[arg(long)]
    server: Option<PathBuf>,
    /// Attach to a running server at this local socket or Windows named pipe.
    #[arg(long, conflicts_with_all = ["workspace", "state_dir", "model", "offline", "server", "config", "workspace_config"])]
    attach: Option<PathBuf>,
    #[arg(long, requires = "offline", hide = true)]
    offline_delay_ms: Option<u64>,
}

impl Args {
    fn command(&self) -> io::Result<Command> {
        let server = self.server.clone().map_or_else(server_executable, Ok)?;
        let mut command = Command::new(server);
        command.arg("--workspace").arg(&self.workspace);
        if let Some(path) = &self.state_dir {
            command.arg("--state-dir").arg(path);
        }
        if let Some(model) = &self.model {
            command.arg("--model").arg(model);
        }
        if let Some(config) = &self.config {
            command.arg("--config").arg(config);
        }
        if self.workspace_config {
            command.arg("--workspace-config");
        }
        if self.offline {
            command.arg("--offline");
            if let Some(delay) = self.offline_delay_ms {
                command.arg("--offline-delay-ms").arg(delay.to_string());
            }
        }
        Ok(command)
    }
}

fn server_executable() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .with_file_name(format!("rexy-server{}", std::env::consts::EXE_SUFFIX)))
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Rexy: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> io::Result<()> {
    let mut connection = if let Some(path) = &args.attach {
        Connection::attach(path)?
    } else {
        Connection::start(args.command()?)?
    };
    let ui = ui::Ui::load(args.ui_config.as_deref(), args.offline);
    let mut app = App::new(args.session, ui);
    if args.attach.is_some() {
        app.mode = app::ConnectionMode::Attached;
    }
    App::initialize(&connection)?;
    let screen = Screen::enter()?;
    let mut terminal = DefaultTerminal::new(ratatui::backend::CrosstermBackend::new(io::stdout()))?;
    let result = interact(&mut terminal, &mut app, &mut connection);
    drop(terminal);
    drop(screen);
    connection.close();
    result
}

struct Screen;

impl Screen {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let screen = Self;
        execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let _ = terminal::disable_raw_mode();
    }
}

fn interact(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    connection: &mut Connection,
) -> io::Result<()> {
    let mut next_refresh = Instant::now();
    loop {
        while let Some(notice) = connection.receive() {
            app.notice(notice, connection)?;
        }
        if Instant::now() >= next_refresh {
            app.refresh(connection)?;
            next_refresh = Instant::now() + Duration::from_millis(200);
        }
        terminal.draw(|frame| {
            let area = frame.area();
            app.update_ui(area.width, area.height);
            view::draw(frame, app);
        })?;
        if event::poll(Duration::from_millis(40))? {
            let input = match event::read()? {
                Event::Key(key)
                    if app.mode == app::ConnectionMode::Attached
                        && app.phase == app::Phase::Disconnected
                        && key.kind != event::KeyEventKind::Release
                        && key.code == event::KeyCode::Char('r')
                        && key.modifiers.contains(event::KeyModifiers::CONTROL) =>
                {
                    if let Err(error) = connection
                        .reconnect()
                        .and_then(|()| app.reconnect(connection))
                    {
                        app.error = Some(error.to_string());
                    }
                    continue;
                }
                Event::Key(key) => Input::Key(key),
                Event::Paste(text) => Input::Paste(text),
                _ => continue,
            };
            if app.input(input, connection)? {
                return Ok(());
            }
        }
    }
}
