//! Rexy terminal client.

mod actions;
mod activity;
mod app;
mod clipboard;
mod command_view;
mod commands;
mod composer;
mod connection;
mod diff;
mod doctor;
mod drafts;
mod editor;
mod edits;
mod follow;
mod history;
mod images;
mod improvements;
mod keys;
mod lua_dialog;
mod markdown;
mod models;
mod pacing;
mod paste;
mod permissions;
mod queue;
mod recent_workspaces;
mod redraw;
mod references;
mod selection;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod server_command;
mod sessions;
mod setup;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod supervised;
mod task_result;
mod theme;
mod training;
mod trust;
mod ui;
mod view;

use app::{App, ConnectionMode, Input, Switch};
use clap::{Parser, Subcommand};
use connection::{Connection, Notice};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, MouseEventKind,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui_core::terminal::Terminal;
use ratatui_crossterm::CrosstermBackend;
use rexy_protocol::RemoteError;
use std::{
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{Duration, Instant},
};

type AppTerminal = Terminal<CrosstermBackend<io::Stdout>>;

#[derive(Clone, Parser)]
#[command(name = "rexy", version, about = "Work with a local coding agent")]
struct Args {
    #[command(subcommand)]
    command: Option<ClientCommand>,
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
    /// Load client settings, colors, commands, and panels from a Lua file.
    #[arg(long)]
    ui_config: Option<PathBuf>,
    #[command(flatten)]
    workspace_trust: ProjectOptions,
    /// Use a deterministic local provider.
    #[arg(long)]
    offline: bool,
    /// Path to the Rexy server executable.
    #[arg(long)]
    server: Option<PathBuf>,
    /// Attach to a running server at this local socket or Windows named pipe.
    #[arg(long, conflicts_with_all = ["workspace", "state_dir", "model", "offline", "server", "config", "workspace_config"])]
    attach: Option<PathBuf>,
    /// Run a private server for this terminal instead of the shared one.
    #[arg(long, conflicts_with = "attach")]
    standalone: bool,
    #[command(flatten)]
    delegation: SubAgentOptions,
    #[arg(long, requires = "offline", hide = true)]
    offline_delay_ms: Option<u64>,
}

#[derive(Clone, clap::Args)]
struct SubAgentOptions {
    /// Resume previous sub-agent assignments and select roles explicitly.
    #[arg(long, requires = "standalone")]
    sub_agents: bool,
    /// Allow implementation sub-agents to prepare private patches for the parent.
    #[arg(long, requires = "sub_agents")]
    implementation_sub_agents: bool,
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
    #[arg(long, requires = "explorer_scope")]
    explorer_profile: Vec<String>,
}

impl SubAgentOptions {
    fn forward(&self, command: &mut Command) {
        if self.sub_agents {
            command.arg("--sub-agents");
        }
        if self.implementation_sub_agents {
            command.arg("--implementation-sub-agents");
        }
        if let Some(count) = self.sub_agent_workers {
            command.arg("--sub-agent-workers").arg(count.to_string());
        }
        if let Some(scope) = &self.explorer_scope {
            command.arg("--explorer-scope").arg(scope);
        }
        if let Some(model) = &self.explorer_model {
            command.arg("--explorer-model").arg(model);
        }
        for profile in &self.explorer_profile {
            command.arg("--explorer-profile").arg(profile);
        }
    }
}

#[derive(Clone, clap::Args)]
struct ProjectOptions {
    /// Load project configuration and discover repository skills.
    #[arg(long)]
    workspace_config: bool,
    /// Remember explicit permission to load project settings on later launches.
    #[arg(long, conflicts_with_all = ["workspace_config", "offline", "attach", "forget_workspace_trust"])]
    trust_workspace: bool,
    /// Remove remembered permission to load project settings.
    #[arg(long, conflicts_with_all = ["workspace_config", "offline", "attach"])]
    forget_workspace_trust: bool,
}

#[derive(Clone, Subcommand)]
enum ClientCommand {
    /// Run the configured editor on the terminal allocated to its pane.
    #[command(hide = true)]
    EditorPane {
        workspace: PathBuf,
        path: String,
        directory: PathBuf,
        #[arg(long, allow_hyphen_values = true)]
        editor: Option<String>,
    },
    #[command(flatten)]
    Account(AccountCommand),
    /// Inspect local startup paths without launching Rexy or loading Lua.
    Doctor {
        /// Emit a structured JSON report instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Manage the shared workspace servers.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[command(subcommand)]
    Server(server_command::ServerCommand),
    /// Work with the terminal client's ui.lua.
    #[command(subcommand)]
    Ui(UiCommand),
    /// Develop server-side Lua plugins.
    #[command(subcommand)]
    Plugin(PluginCommand),
    /// Develop the hooks in init.lua.
    #[command(subcommand)]
    Hooks(HooksCommand),
}

#[derive(Clone, Subcommand)]
enum PluginCommand {
    /// Create a plugin directory from a working template.
    New {
        /// Directory to create. Its name becomes the plugin ID.
        directory: PathBuf,
    },
    /// Validate a plugin directory, print the entry that approves it, and optionally run it.
    Check {
        /// Plugin directory that holds rexy-plugin.json.
        directory: PathBuf,
        /// Call the plugin's run function with these JSON arguments, reading --workspace.
        #[arg(long, value_name = "JSON")]
        run: Option<String>,
    },
}

#[derive(Clone, Subcommand)]
enum HooksCommand {
    /// Show what each configured hook decides about one tool call.
    Check {
        /// Tool name of the call, such as workspace.read or workspace.command.
        #[arg(long)]
        tool: String,
        /// JSON arguments of the call.
        #[arg(long, value_name = "JSON", default_value = "{}")]
        arguments: String,
    },
}

#[derive(Clone, Subcommand)]
enum UiCommand {
    /// Load ui.lua, run its view callbacks once, and report errors.
    Check {
        /// File to check instead of the configured ui.lua.
        #[arg(long)]
        ui_config: Option<PathBuf>,
    },
}

#[derive(Clone, Subcommand)]
enum AccountCommand {
    /// Sign in with `ChatGPT`.
    Login {
        /// Local label to use for this account.
        #[arg(long)]
        account: Option<String>,
    },
    /// Sign out of a `ChatGPT` account.
    Logout {
        /// Local label for this account.
        #[arg(long)]
        account: Option<String>,
    },
    /// List `ChatGPT` accounts.
    Accounts,
    /// List models available to a `ChatGPT` account.
    Models {
        /// Local label for this account.
        #[arg(long)]
        account: Option<String>,
    },
}

impl AccountCommand {
    fn execute(&self, server: &Path) -> io::Result<()> {
        let (verb, account) = match self {
            Self::Login { account } => ("login", account.as_deref()),
            Self::Logout { account } => ("logout", account.as_deref()),
            Self::Accounts => ("accounts", None),
            Self::Models { account } => ("models", account.as_deref()),
        };
        let mut command = Command::new(server);
        command.arg(verb);
        if let Some(account) = account {
            command.arg("--account").arg(account);
        }
        if !command.status()?.success() {
            return Err(io::Error::other("The account command failed"));
        }
        Ok(())
    }
}

impl Args {
    fn server_path(&self) -> io::Result<PathBuf> {
        self.server.clone().map_or_else(server_executable, Ok)
    }

    fn draft_store(&self, target: &Path, attached: bool) -> Option<drafts::Store> {
        let mode = if attached {
            "attached"
        } else if self.offline {
            "offline"
        } else {
            "workspace"
        };
        drafts::Store::new(self.state_dir.as_deref(), target, mode).ok()
    }

    /// Connects to the attach target, the shared workspace server, or a
    /// private server. Returns the setup issue when the shared server cannot
    /// start until setup changes.
    fn connect(&self) -> io::Result<Result<Connection, RemoteError>> {
        match &self.attach {
            Some(path) => Connection::attach(path).map(Ok),
            None => self.open(&self.workspace, self.workspace_trust.workspace_config),
        }
    }

    fn trust_project(&self, workspace: &Path, once: bool) -> io::Result<bool> {
        if once || self.offline {
            return Ok(once);
        }
        trust::Entry::new(self.state_dir.as_deref(), workspace)?.trusted()
    }

    fn open(
        &self,
        workspace: &Path,
        trust_project: bool,
    ) -> io::Result<Result<Connection, RemoteError>> {
        let trust_project = self.trust_project(workspace, trust_project)?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if !self.standalone && self.offline_delay_ms.is_none() {
            return Connection::supervised(supervised::Launch::new(
                self.server_path()?,
                self.state_dir.as_deref(),
                workspace,
                self.offline,
                self.model.clone(),
                self.config.as_deref(),
                trust_project,
            )?);
        }
        Connection::start(self.command(workspace, trust_project)?).map(Ok)
    }

    fn command(&self, workspace: &Path, trust_project: bool) -> io::Result<Command> {
        let server = self.server_path()?;
        let mut command = Command::new(server);
        command.arg("--workspace").arg(workspace);
        self.delegation.forward(&mut command);
        if !self.offline {
            command.env("REXY_EMBEDDED_SETUP", "1");
        }
        if let Some(path) = &self.state_dir {
            command.arg("--state-dir").arg(path);
        }
        if let Some(model) = &self.model {
            command.arg("--model").arg(model);
        }
        if let Some(config) = &self.config {
            command.arg("--config").arg(config);
        }
        if trust_project {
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
    match run(&Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Rexy: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs a server check command in this terminal. The server prints its own
/// findings, so a failed check exits with its status and no further message.
fn check(mut command: Command) -> io::Result<()> {
    let status = command.status()?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

fn run(args: &Args) -> io::Result<()> {
    match &args.command {
        Some(ClientCommand::Doctor { json }) => return doctor::run(args, *json),
        Some(ClientCommand::EditorPane {
            workspace,
            path,
            directory,
            editor,
        }) => {
            return editor::run_pane(workspace, path, directory, editor.as_deref());
        }
        Some(ClientCommand::Account(account)) => {
            let server = args.server.clone().map_or_else(server_executable, Ok)?;
            return account.execute(&server);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Some(ClientCommand::Server(command)) => return command.execute(),
        Some(ClientCommand::Plugin(PluginCommand::New { directory })) => {
            let mut command = Command::new(args.server_path()?);
            command.arg("plugin-new").arg(directory);
            return check(command);
        }
        Some(ClientCommand::Plugin(PluginCommand::Check { directory, run })) => {
            let mut command = Command::new(args.server_path()?);
            command
                .arg("plugin-check")
                .arg(directory)
                .arg("--workspace")
                .arg(&args.workspace);
            if let Some(run) = run {
                command.arg("--run").arg(run);
            }
            return check(command);
        }
        Some(ClientCommand::Hooks(HooksCommand::Check { tool, arguments })) => {
            let mut command = Command::new(args.server_path()?);
            command
                .args(["hooks-check", "--tool", tool, "--arguments", arguments])
                .arg("--workspace")
                .arg(&args.workspace);
            if let Some(config) = &args.config {
                command.arg("--config").arg(config);
            }
            if args.workspace_trust.workspace_config {
                command.arg("--workspace-config");
            }
            return check(command);
        }
        Some(ClientCommand::Ui(UiCommand::Check { ui_config })) => {
            let path = ui_config.as_deref().or(args.ui_config.as_deref());
            let summary = ui::check(path).map_err(io::Error::other)?;
            println!("{summary}");
            return Ok(());
        }
        None => {}
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("Run Rexy in an interactive terminal."));
    }
    if args.workspace_trust.trust_workspace || args.workspace_trust.forget_workspace_trust {
        let entry = trust::Entry::new(args.state_dir.as_deref(), &args.workspace)?;
        if args.workspace_trust.trust_workspace {
            entry.remember()?;
        } else {
            entry.forget()?;
        }
    }
    restore_terminal_on_panic();
    let mut screen = Screen::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let result = run_client(&mut terminal, &mut screen, args.clone());
    drop(terminal);
    drop(screen);
    result
}

fn run_client(terminal: &mut AppTerminal, screen: &mut Screen, mut args: Args) -> io::Result<()> {
    loop {
        let ui = load_ui(&args);
        let theme = ui.theme;
        terminal.draw(|frame| view::opening_workspace(frame, &theme.surface))?;
        let issue = match args.connect()? {
            Ok(mut connection) => {
                let Some(issue) = run_session(terminal, screen, &mut connection, &args, ui)? else {
                    return Ok(());
                };
                issue
            }
            Err(issue) => issue,
        };
        match setup::run(
            terminal,
            screen,
            &args.server_path()?,
            &args.workspace,
            issue,
            &theme,
        )? {
            setup::Choice::Quit => return Ok(()),
            setup::Choice::Retry => {}
            setup::Choice::Offline => {
                args.offline = true;
                args.config = None;
                args.workspace_trust.workspace_config = false;
                args.model = None;
            }
        }
    }
}

fn load_ui(args: &Args) -> ui::Ui {
    let mut ui = ui::Ui::load(args.ui_config.as_deref(), args.offline);
    ui.load_preference(args.state_dir.as_deref());
    ui
}

/// Bind the already loaded UI to this workspace's store.
fn workspace_ui(
    mut ui: ui::Ui,
    drafts: Option<&drafts::Store>,
    previous: Option<&ui::Ui>,
) -> ui::Ui {
    if let Some(previous) = previous {
        ui.continue_log(previous);
    }
    if let Some((state, target, mode)) = drafts.map(drafts::Store::scope) {
        ui.open_store(state, target, mode);
    }
    ui
}

/// Runs one connection until the user quits or setup must change.
fn run_session(
    terminal: &mut AppTerminal,
    screen: &mut Screen,
    connection: &mut Connection,
    args: &Args,
    ui: ui::Ui,
) -> io::Result<Option<RemoteError>> {
    let draft_store = args.draft_store(
        args.attach.as_deref().unwrap_or(&args.workspace),
        args.attach.is_some(),
    );
    let ui = workspace_ui(ui, draft_store.as_ref(), None);
    let mut app = App::new(args.session.clone(), ui);
    app.draft_store = draft_store;
    app.recent_workspaces = recent_workspaces::Store::new(args.state_dir.as_deref()).ok();
    if args.attach.is_some() {
        app.mode = ConnectionMode::Attached;
    } else if args.offline {
        app.mode = ConnectionMode::Offline;
    }
    App::initialize(connection)?;
    let outcome = interact(terminal, screen, &mut app, connection, args);
    connection.close();
    outcome
}

/// Leaves the alternate screen before the panic message prints, so it stays visible.
fn restore_terminal_on_panic() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(
            io::stdout(),
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let _ = terminal::disable_raw_mode();
        report(info);
    }));
}

struct Screen {
    active: bool,
}

impl Screen {
    fn enter() -> io::Result<Self> {
        let mut screen = Self { active: false };
        screen.activate()?;
        Ok(screen)
    }

    fn activate(&mut self) -> io::Result<()> {
        terminal::enable_raw_mode()?;
        self.active = true;
        execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
        execute!(io::stdout(), EnableMouseCapture)
    }

    fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        let screen = execute!(
            io::stdout(),
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let mode = terminal::disable_raw_mode();
        self.active = screen.is_err() || mode.is_err();
        screen.and(mode)
    }

    /// Local editor failures belong in the TUI. Terminal failures end the input loop.
    fn open_editor(
        &mut self,
        terminal: &mut AppTerminal,
        workspace: &Path,
        target: &editor::Target,
    ) -> io::Result<Option<String>> {
        self.restore()?;
        let command = editor::configured(workspace);
        let result = editor::open(target, workspace, command.as_deref(), None);
        self.activate()?;
        terminal.clear()?;
        Ok(result.err().map(|error| error.to_string()))
    }

    fn read(&mut self, terminal: &mut AppTerminal) -> io::Result<Option<Event>> {
        debug_assert!(self.active);
        #[cfg(not(unix))]
        let _ = terminal;
        let mut event = event::read()?;
        if let Event::Key(key) = &mut event {
            if key.modifiers == event::KeyModifiers::CONTROL {
                match key.code {
                    event::KeyCode::Char('z') => {
                        #[cfg(unix)]
                        if key.kind == event::KeyEventKind::Press {
                            self.suspend(terminal)?;
                        }
                        return Ok(None);
                    }
                    // Crossterm decodes the legacy Ctrl+_ byte (0x1f) as Ctrl+7.
                    event::KeyCode::Char('7') => key.code = event::KeyCode::Char('_'),
                    _ => {}
                }
            }
        }
        Ok(Some(event))
    }

    #[cfg(unix)]
    fn suspend(&mut self, terminal: &mut AppTerminal) -> io::Result<()> {
        use rustix::{
            process::{getpgrp, kill_process_group, Signal},
            termios::tcgetpgrp,
        };

        let group = getpgrp();
        if tcgetpgrp(io::stdin()).ok() != Some(group) {
            return Ok(());
        }
        self.restore()?;
        // Stop the shell job, including wrappers such as make that are waiting
        // for Rexy. The call returns when the shell continues the job.
        kill_process_group(group, Signal::TSTP)?;
        while tcgetpgrp(io::stdin())? != group {
            // A background continue must leave the terminal with the shell.
            kill_process_group(group, Signal::TTIN)?;
        }
        self.activate()?;
        terminal.clear()
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn is_history_page(notice: &Notice) -> bool {
    matches!(notice, Notice::Reply(rexy_protocol::Call::Events { .. }, _))
}

fn interact(
    terminal: &mut AppTerminal,
    screen: &mut Screen,
    app: &mut App,
    connection: &mut Connection,
    args: &Args,
) -> io::Result<Option<RemoteError>> {
    let mut pending = None;
    let mut editors = editor::Panes::default();
    let mut selection = selection::Selection::default();
    let mut next_refresh = Instant::now();
    let mut frames = redraw::Frames::new(Instant::now());
    loop {
        if let Some(request) = app.switch.take() {
            if pending.is_some() {
                app.error = Some("A workspace switch is already in progress.".into());
            } else {
                match PendingWorkspace::start(request, args, app) {
                    Ok(next) => pending = next,
                    Err(error) => app.error = Some(error.to_string()),
                }
            }
        }
        if let Some(next) = &mut pending {
            match next.poll() {
                Ok(Some(notice)) => {
                    let next = pending
                        .take()
                        .ok_or_else(|| io::Error::other("Workspace switch ended"))?;
                    let ui = workspace_ui(load_ui(args), next.draft_store.as_ref(), Some(&app.ui));
                    let mut fresh = App::new(None, ui);
                    fresh.mode = next.mode;
                    fresh.draft_store = next.draft_store;
                    fresh.recent_workspaces =
                        recent_workspaces::Store::new(args.state_dir.as_deref()).ok();
                    match fresh.notice(notice, &next.connection) {
                        Ok(()) if fresh.info.is_some() => {
                            *app = fresh;
                            *connection = next.connection;
                        }
                        Ok(()) => app.error = fresh.error,
                        Err(error) => app.error = Some(error.to_string()),
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    pending = None;
                    app.error = Some(error.to_string());
                }
            }
        }
        app.viewport.focus_held = selection.active() || editors.focused();
        while let Some(notice) = connection.receive() {
            let sending = app.sending_prompt();
            let replay_page = app.replaying && is_history_page(&notice);
            match notice {
                Notice::Rejected(rexy_protocol::Call::Initialize { .. }, issue)
                    if args.attach.is_none()
                        && matches!(
                            issue.code,
                            rexy_protocol::SETUP_REQUIRED | rexy_protocol::SETUP_REPAIR
                        ) =>
                {
                    return Ok(Some(issue));
                }
                notice => {
                    let result = app.notice(notice, connection);
                    recover(result, app, connection);
                }
            }
            frames.request();
            if sending && !app.sending_prompt() {
                break;
            }
            if replay_page {
                break;
            }
        }
        if editors.update(app, screen, terminal)? {
            frames.request();
        }
        if Instant::now() >= next_refresh {
            let result = app.tick(connection);
            recover(result, app, connection);
            next_refresh = Instant::now() + Duration::from_millis(200);
        }
        if app.pace_draft(Instant::now()) {
            frames.request();
        }
        // Input, replies, paced text and animation share one draw per iteration.
        if frames.due(Instant::now()) {
            draw_frame(terminal, app, &mut selection, &mut editors)?;
            let result = app.request_older(connection);
            recover(result, app, connection);
            frames.drew(Instant::now(), app.viewport.redraw_after);
        }
        if event::poll(input_wait(app, &frames, Instant::now()))? {
            frames.request_input();
            if let Some(input) = screen.read(terminal)? {
                if route_input(input, app, connection, &mut selection, &mut editors) {
                    return Ok(None);
                }
            }
        }
    }
}

/// Keep editor input and errors local to the client that owns the pane.
fn route_input(
    input: Event,
    app: &mut App,
    connection: &mut Connection,
    selection: &mut selection::Selection,
    editors: &mut editor::Panes,
) -> bool {
    match editors.route(&input) {
        Ok(true) => return false,
        Err(error) => {
            app.error = Some(error.to_string());
            return false;
        }
        Ok(false) => {}
    }
    let result = terminal_input(input, app, connection, selection);
    if recover(result, app, connection) {
        if editors.embedded() {
            app.error = Some("Close the editor before quitting Rexy.".into());
        } else {
            return true;
        }
    }
    false
}

/// Returns how long to wait for input before the loop has work again.
fn input_wait(app: &App, frames: &redraw::Frames, now: Instant) -> Duration {
    let busy = app.sending_prompt()
        || app.loading_history()
        || (app.phase == app::Phase::Connecting && app.error.is_none());
    let poll = Duration::from_millis(if busy { 5 } else { 40 });
    poll.min(frames.wait(now))
        .min(app.pace_due(now).unwrap_or(poll))
}

/// Keeps the client open after a call or reply it could not handle.
///
/// The link is abandoned because later replies may depend on the failed one.
/// The app shows the reason and reconnects to the same session on Ctrl+R.
fn recover<T: Default>(result: io::Result<T>, app: &mut App, connection: &mut Connection) -> T {
    result.unwrap_or_else(|error| {
        connection.abandon();
        app.lose_sync(&error);
        T::default()
    })
}

fn draw_frame(
    terminal: &mut AppTerminal,
    app: &mut App,
    selection: &mut selection::Selection,
    editors: &mut editor::Panes,
) -> io::Result<()> {
    let mut viewport = view::Viewport::default();
    terminal.draw(|frame| {
        let area = editors.layout(frame.area());
        if !area.is_empty() {
            app.update_ui(area.width, area.height);
            viewport = view::draw_in(
                frame,
                app,
                area,
                !editors.focused(),
                jiff::Timestamp::now().as_millisecond(),
            );
        }
        editors.draw(frame);
        selection.draw(frame, viewport.transcript.as_slice());
    })?;
    app.update_viewport(viewport);
    Ok(())
}

fn copy_selection(app: &mut App, text: &str) {
    match clipboard::copy(text) {
        Ok(message) => app.status = Some(message.into()),
        Err(error) => app.error = Some(format!("Could not copy selection: {error}")),
    }
}

fn terminal_input(
    event: Event,
    app: &mut App,
    connection: &mut Connection,
    selection: &mut selection::Selection,
) -> io::Result<bool> {
    match event {
        Event::Key(key)
            if app.phase == app::Phase::Disconnected
                && key.kind != event::KeyEventKind::Release
                && key.code == event::KeyCode::Char('r')
                && key.modifiers.contains(event::KeyModifiers::CONTROL) =>
        {
            selection.clear();
            if let Err(error) = connection
                .reconnect()
                .and_then(|()| app.reconnect(connection))
            {
                app.error = Some(error.to_string());
            }
            Ok(false)
        }
        Event::Key(key) => {
            if key.kind != event::KeyEventKind::Release {
                if matches!(key.code, event::KeyCode::Modifier(_)) {
                    return Ok(false);
                }
                if matches!(key.code, event::KeyCode::Char('c' | 'C'))
                    && key
                        .modifiers
                        .intersects(event::KeyModifiers::CONTROL | event::KeyModifiers::SUPER)
                {
                    if let Some(text) = selection.text() {
                        copy_selection(app, &text);
                        return Ok(false);
                    }
                }
                selection.clear();
            }
            app.input(Input::Key(key), connection)
        }
        Event::Paste(text) => {
            selection.clear();
            app.input(Input::Paste(text), connection)
        }
        Event::Mouse(mouse) => {
            let point = ratatui_core::layout::Position::new(mouse.column, mouse.row);
            match mouse.kind {
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                    selection.clear();
                    app.scroll_wheel(mouse.kind == MouseEventKind::ScrollDown);
                }
                MouseEventKind::Down(event::MouseButton::Left) => selection.down(point),
                MouseEventKind::Drag(event::MouseButton::Left) => selection.drag(point),
                MouseEventKind::Up(event::MouseButton::Left) => match selection.up(point) {
                    selection::Release::Click => {
                        app.click_transcript(mouse.column, mouse.row, connection)?;
                    }
                    selection::Release::Selected if clipboard::copy_on_release() => {
                        if let Some(text) = selection.text().filter(|text| !text.trim().is_empty())
                        {
                            copy_selection(app, &text);
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
            Ok(false)
        }
        Event::Resize(..) => {
            selection.clear();
            Ok(false)
        }
        _ => Ok(false),
    }
}

struct PendingWorkspace {
    connection: Connection,
    mode: ConnectionMode,
    draft_store: Option<drafts::Store>,
    deadline: Instant,
}

impl PendingWorkspace {
    fn start(request: Switch, args: &Args, app: &App) -> io::Result<Option<Self>> {
        let (connection, mode, draft_store) = match request {
            Switch::Workspace(path) => {
                let path = path.canonicalize()?;
                if !path.is_dir() {
                    return Err(io::Error::other("Choose a workspace directory."));
                }
                if app
                    .info
                    .as_ref()
                    .is_some_and(|info| Path::new(&info.workspace) == path)
                {
                    return Ok(None);
                }
                (
                    args.open(&path, false)?
                        .map_err(|issue| io::Error::other(issue.message))?,
                    if args.offline {
                        ConnectionMode::Offline
                    } else {
                        ConnectionMode::Stdio
                    },
                    args.draft_store(&path, false),
                )
            }
            Switch::Endpoint(path) => (
                Connection::attach(&path)?,
                ConnectionMode::Attached,
                args.draft_store(&path, true),
            ),
        };
        App::initialize(&connection)?;
        Ok(Some(Self {
            connection,
            mode,
            draft_store,
            deadline: Instant::now() + Duration::from_secs(15),
        }))
    }

    fn poll(&self) -> io::Result<Option<Notice>> {
        match self.connection.receive() {
            Some(notice @ Notice::Reply(rexy_protocol::Call::Initialize { .. }, _)) => {
                Ok(Some(notice))
            }
            Some(Notice::Rejected(_, error)) => Err(io::Error::other(error.message)),
            Some(Notice::Closed(reason)) => Err(io::Error::other(reason)),
            Some(Notice::Reply(..)) => Err(io::Error::other("Invalid workspace handshake.")),
            None if Instant::now() >= self.deadline => {
                Err(io::Error::other("The workspace server did not start."))
            }
            None | Some(Notice::Progress(_)) => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_protocol::Call;

    #[test]
    fn implementation_workers_require_explicit_private_server_opt_in(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let flag = "--implementation-sub-agents";
        let base = [
            "rexy",
            "--standalone",
            "--server",
            "rexy-server",
            "--sub-agents",
        ];
        let forwarded = |args: Args| -> io::Result<bool> {
            Ok(args
                .command(Path::new("."), false)?
                .get_args()
                .any(|arg| arg == flag))
        };
        assert!(!forwarded(Args::try_parse_from(base)?)?);
        assert!(forwarded(Args::try_parse_from(
            base.into_iter().chain([flag])
        )?)?);
        assert!(Args::try_parse_from(["rexy", "--standalone", flag]).is_err());
        assert!(Args::try_parse_from(["rexy", "--sub-agents", flag]).is_err());
        Ok(())
    }

    #[test]
    fn explorer_profiles_are_forwarded_to_the_private_server(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let args = Args::try_parse_from([
            "rexy",
            "--standalone",
            "--server",
            "rexy-server",
            "--sub-agents",
            "--explorer-scope",
            "src",
            "--explorer-profile",
            "review:2048:read,search",
            "--explorer-profile",
            "index:0:list",
        ])?;
        let command = args.command(Path::new("."), false)?;
        let forwarded: Vec<_> = command.get_args().collect();
        let profiles: Vec<_> = forwarded
            .windows(2)
            .filter(|pair| pair[0] == "--explorer-profile")
            .map(|pair| pair[1])
            .collect();
        assert_eq!(profiles, ["review:2048:read,search", "index:0:list"]);
        Ok(())
    }

    #[test]
    fn explorer_model_is_forwarded_to_the_private_server() -> Result<(), Box<dyn std::error::Error>>
    {
        let args = Args::try_parse_from([
            "rexy",
            "--standalone",
            "--server",
            "rexy-server",
            "--sub-agents",
            "--explorer-scope",
            "src",
            "--explorer-model",
            "gpt-4.1",
        ])?;
        let command = args.command(Path::new("."), false)?;
        let forwarded: Vec<_> = command.get_args().collect();
        assert!(forwarded
            .windows(2)
            .any(|pair| pair == ["--explorer-model", "gpt-4.1"]));
        Ok(())
    }

    #[test]
    fn explorer_model_requires_an_operator_scope() {
        let result = Args::try_parse_from([
            "rexy",
            "--standalone",
            "--sub-agents",
            "--explorer-model",
            "gpt-4.1",
        ]);
        assert_eq!(
            result.err().map(|error| error.kind()),
            Some(clap::error::ErrorKind::MissingRequiredArgument)
        );
    }

    #[test]
    fn calls_queue_while_the_server_is_slow_to_answer() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        for _ in 0..64 {
            connection.send(Call::List)?;
        }
        assert_eq!(calls.try_iter().count(), 64);
        Ok(())
    }

    #[test]
    fn a_reply_the_client_cannot_read_offers_a_reconnect_instead_of_quitting() {
        let (mut connection, _calls) = Connection::test_requests();
        let mut app = App::new(None, ui::Ui::default());
        app.phase = app::Phase::Ready;
        app.session = Some("main".into());
        app.composer = composer::Composer::from_draft("unsent draft".into(), 12);

        let result = app.notice(
            Notice::Reply(Call::List, serde_json::json!("not a session list")),
            &connection,
        );
        assert!(result.is_err());
        recover(result, &mut app, &mut connection);

        assert!(app.phase == app::Phase::Disconnected);
        assert!(app
            .error
            .as_deref()
            .is_some_and(|error| error.contains("Ctrl+R")));
        assert_eq!(app.session.as_deref(), Some("main"));
        assert_eq!(app.composer.text, "unsent draft");
        // Replies to calls sent on the abandoned link must not reach the app.
        assert!(connection.send(Call::List).is_err());
        assert!(connection.receive().is_none());
    }
}
