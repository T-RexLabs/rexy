use crate::AppTerminal;
use crate::{
    app::clean,
    composer::{self, Composer},
};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui_core::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    terminal::Frame,
    text::Line,
};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use rexy_protocol::{ChatGptModel, RemoteError, SETUP_REQUIRED};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};
use unicode_width::UnicodeWidthStr;

const ACCENT: Style = Style::new().fg(Color::LightCyan);
const MUTED: Style = Style::new().fg(Color::Gray);

pub(crate) enum Choice {
    Quit,
    Retry,
    Offline,
}

#[derive(Clone, Copy)]
enum Provider {
    OpenAi,
    Anthropic,
    ChatGpt,
}

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::ChatGpt => "ChatGPT",
        }
    }

    fn argument(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::ChatGpt => "chatgpt",
        }
    }

    fn key_name(self) -> &'static str {
        match self {
            Self::OpenAi => "OPENAI_API_KEY",
            Self::Anthropic => "ANTHROPIC_API_KEY",
            Self::ChatGpt => "",
        }
    }
}

enum Page {
    Welcome(usize),
    Credential { provider: Provider, selected: usize },
    Model(Form),
    CatalogUnavailable(usize),
}

struct Form {
    provider: Provider,
    env_file: bool,
    input: Composer,
    catalog: Vec<ChatGptModel>,
    selected: usize,
}

struct Setup {
    page: Page,
    env_file: Option<PathBuf>,
    initial: RemoteError,
    error: Option<String>,
    task: Option<Task>,
}

struct Task {
    activity: Activity,
    job: Job,
}

#[derive(Clone, Copy)]
enum Activity {
    Login,
    Models { sign_in_if_needed: bool },
    Save,
}

enum Action {
    None,
    Choose(Choice),
    Begin(Activity),
}

pub(crate) fn run(
    terminal: &mut AppTerminal,
    screen: &mut crate::Screen,
    server: &Path,
    workspace: &Path,
    issue: RemoteError,
) -> io::Result<Choice> {
    let path = workspace.join(".env");
    let env_file = path
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file())
        .then_some(path);
    let mut setup = Setup {
        page: Page::Welcome(0),
        env_file,
        initial: issue,
        error: None,
        task: None,
    };
    loop {
        if let Some(choice) = setup.poll(server) {
            return Ok(choice);
        }
        terminal.draw(|frame| setup.draw(frame))?;
        if event::poll(Duration::from_millis(40))? {
            let Some(input) = screen.read(terminal)? else {
                continue;
            };
            let action = setup.input(input);
            match action {
                Action::None => {}
                Action::Choose(choice) => return Ok(choice),
                Action::Begin(activity) => setup.start(server, activity),
            }
        }
    }
}

impl Setup {
    fn managed(&self) -> bool {
        self.initial.code == SETUP_REQUIRED
    }

    fn input(&mut self, event: Event) -> Action {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                self.key(crate::keys::list_navigation(key))
            }
            Event::Paste(text) if self.task.is_none() => {
                if let Page::Model(form) = &mut self.page {
                    form.insert(text.trim());
                }
                Action::None
            }
            _ => Action::None,
        }
    }

    fn key(&mut self, key: KeyEvent) -> Action {
        if composer::is_word_erase(key) {
            if let (None, Page::Model(form)) = (&self.task, &mut self.page) {
                form.input.erase_word();
            }
            return Action::None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return match key.code {
                KeyCode::Char('q' | 'c') => Action::Choose(Choice::Quit),
                KeyCode::Char('r') if self.task.is_none() => self.retry(),
                _ => Action::None,
            };
        }
        if self.task.is_some() {
            if key.code == KeyCode::Esc {
                self.task = None;
                self.error = Some("Setup cancelled.".into());
            }
            return Action::None;
        }
        let managed = self.managed();
        let env_file = self.env_file.is_some();
        match &mut self.page {
            Page::Welcome(selected) => match key.code {
                KeyCode::Esc => Action::Choose(Choice::Quit),
                KeyCode::Enter => match *selected {
                    0 => Action::Choose(Choice::Offline),
                    1 => {
                        self.page = Page::Credential {
                            provider: Provider::OpenAi,
                            selected: 0,
                        };
                        self.error = None;
                        Action::None
                    }
                    2 => {
                        self.page = Page::Credential {
                            provider: Provider::Anthropic,
                            selected: 0,
                        };
                        self.error = None;
                        Action::None
                    }
                    _ => Action::Begin(Activity::Models {
                        sign_in_if_needed: true,
                    }),
                },
                code => {
                    move_selection(selected, if managed { 4 } else { 1 }, code);
                    Action::None
                }
            },
            Page::Credential { provider, selected } => {
                match key.code {
                    KeyCode::Esc => self.welcome(),
                    KeyCode::Enter => {
                        self.page = Page::Model(Form::new(*provider, *selected == 1, Vec::new()));
                    }
                    code => move_selection(selected, if env_file { 2 } else { 1 }, code),
                }
                Action::None
            }
            Page::CatalogUnavailable(selected) => match key.code {
                KeyCode::Esc => {
                    self.welcome();
                    Action::None
                }
                KeyCode::Enter if *selected == 0 => Action::Begin(Activity::Models {
                    sign_in_if_needed: false,
                }),
                KeyCode::Enter if *selected == 1 => Action::Begin(Activity::Login),
                KeyCode::Enter => {
                    self.page = Page::Model(Form::new(Provider::ChatGpt, false, Vec::new()));
                    self.error = None;
                    Action::None
                }
                code => {
                    move_selection(selected, 3, code);
                    Action::None
                }
            },
            Page::Model(form) => {
                match key.code {
                    KeyCode::Esc if matches!(form.provider, Provider::ChatGpt) => self.welcome(),
                    KeyCode::Esc => {
                        self.page = Page::Credential {
                            provider: form.provider,
                            selected: usize::from(form.env_file),
                        };
                        self.error = None;
                    }
                    KeyCode::Enter if form.model().is_empty() => {
                        self.error = Some("Enter a model ID.".into());
                    }
                    KeyCode::Enter => return Action::Begin(Activity::Save),
                    _ => form.key(key.code),
                }
                Action::None
            }
        }
    }

    fn retry(&self) -> Action {
        match &self.page {
            Page::CatalogUnavailable(_)
            | Page::Model(Form {
                provider: Provider::ChatGpt,
                ..
            }) => Action::Begin(Activity::Models {
                sign_in_if_needed: false,
            }),
            _ => Action::Choose(Choice::Retry),
        }
    }

    fn welcome(&mut self) {
        self.page = Page::Welcome(0);
        self.error = None;
    }

    fn start(&mut self, server: &Path, activity: Activity) {
        self.error = None;
        let mut command = Command::new(server);
        match activity {
            Activity::Login => {
                command.arg("login");
            }
            Activity::Models { .. } => {
                command.arg("setup-models");
            }
            Activity::Save => {
                let Page::Model(form) = &self.page else {
                    return;
                };
                command
                    .args(["configure", "--provider", form.provider.argument()])
                    .arg(format!("--model={}", form.model()));
                if form.env_file {
                    if let Some(path) = &self.env_file {
                        command.arg("--env-file").arg(path);
                    }
                }
            }
        }
        match Job::start(&mut command) {
            Ok(job) => self.task = Some(Task { activity, job }),
            Err(_) => {
                self.error =
                    Some("Could not start provider setup. Check the Rexy installation.".into());
            }
        }
    }

    fn poll(&mut self, server: &Path) -> Option<Choice> {
        let task = self.task.as_mut()?;
        let activity = task.activity;
        let outcome = match task.job.poll() {
            Ok(Some(outcome)) => outcome,
            Ok(None) => return None,
            Err(_) => {
                self.task = None;
                self.error = Some("Provider setup ended before it finished.".into());
                return None;
            }
        };
        self.task = None;
        match activity {
            Activity::Login if outcome.status.success() => {
                self.start(
                    server,
                    Activity::Models {
                        sign_in_if_needed: false,
                    },
                );
            }
            Activity::Models { sign_in_if_needed } => {
                self.accept_catalog(server, &outcome, sign_in_if_needed);
            }
            Activity::Save if outcome.status.success() => return Some(Choice::Retry),
            _ => self.error = Some(outcome.error()),
        }
        None
    }

    fn accept_catalog(&mut self, server: &Path, outcome: &JobResult, sign_in_if_needed: bool) {
        if !outcome.status.success() {
            self.catalog_unavailable(outcome.error());
            return;
        }
        match serde_json::from_slice::<Option<Vec<ChatGptModel>>>(&outcome.stdout) {
            Ok(Some(catalog)) if !catalog.is_empty() => {
                self.page = Page::Model(Form::new(Provider::ChatGpt, false, catalog));
            }
            Ok(None) if sign_in_if_needed => self.start(server, Activity::Login),
            Ok(None) => self.catalog_unavailable("Sign in to list your ChatGPT models.".into()),
            Ok(Some(_)) => self
                .catalog_unavailable("Your ChatGPT account returned no selectable models.".into()),
            Err(_) => self
                .catalog_unavailable("Rexy could not read the model list from its server.".into()),
        }
    }

    fn catalog_unavailable(&mut self, message: String) {
        self.page = Page::CatalogUnavailable(0);
        self.error = Some(message);
    }

    fn draw(&self, frame: &mut Frame) {
        let outer = frame.area();
        let area = crate::view::centered(outer, 68);
        let height = area.height.min(18);
        let area = Rect {
            y: area.y + (area.height - height) / 3,
            height,
            ..area
        };
        let [body, footer] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
        let stage = match self.page {
            Page::Welcome(_) => "Set up Rexy · Provider",
            Page::Credential { .. } => "Set up Rexy · Credentials",
            Page::Model(_) | Page::CatalogUnavailable(_) => "Set up Rexy · Model",
        };
        let inner = crate::view::section(frame, body, stage);
        let mut lines = self.lines(usize::from(inner.height), usize::from(inner.width));
        if let Some(error) = &self.error {
            lines.push(Line::raw(""));
            lines.push(Line::styled(clean(error), Style::new().fg(Color::LightRed)));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        if self.task.is_none() && inner.height > 3 && inner.width > 2 {
            if let Page::Model(form) = &self.page {
                let (_, offset) = form.visible_input(usize::from(inner.width));
                let offset = u16::try_from(offset).unwrap_or_default();
                frame.set_cursor_position((inner.x + offset, inner.y + 3));
            }
        }
        let keys = match (&self.task, &self.page) {
            (Some(_), _) => "Esc Cancel   Ctrl+Q Quit",
            (None, Page::Welcome(_)) => "↑↓ Move   Enter Select   Ctrl+Q Quit",
            (None, Page::Model(_)) => "Enter Save   Esc Back   Ctrl+Q Quit",
            (None, Page::CatalogUnavailable(_) | Page::Credential { .. }) => {
                "↑↓ Move   Enter Select   Esc Back"
            }
        };
        frame.render_widget(Paragraph::new(keys).style(MUTED), footer);
    }

    fn lines(&self, rows: usize, columns: usize) -> Vec<Line<'_>> {
        if let Some(task) = &self.task {
            return match task.activity {
                Activity::Login => vec![
                    Line::raw("Complete ChatGPT sign-in in your browser."),
                    Line::styled("Waiting for your account.", MUTED),
                ],
                Activity::Models { .. } => {
                    vec![Line::raw("Loading models for your ChatGPT account.")]
                }
                Activity::Save => vec![Line::raw("Checking and saving provider settings.")],
            };
        }
        match &self.page {
            Page::Welcome(index) => {
                let mut lines = vec![Line::raw(clean(&self.initial.message)), Line::raw("")];
                let labels = if self.managed() {
                    &[
                        "Try offline",
                        "Use an OpenAI API key",
                        "Use an Anthropic API key",
                        "Use a ChatGPT account",
                    ][..]
                } else {
                    &["Try offline"][..]
                };
                lines.extend(
                    labels
                        .iter()
                        .enumerate()
                        .map(|(i, label)| option(label, i == *index)),
                );
                lines.push(Line::raw(""));
                let hint = if self.managed() {
                    "Offline uses a local test provider."
                } else {
                    "Fix your settings and press Ctrl+R to retry."
                };
                lines.push(Line::styled(hint, MUTED));
                lines
            }
            Page::Credential { provider, selected } => {
                let title = format!("Where should Rexy get {}?", provider.key_name());
                let mut lines = vec![
                    Line::raw(title),
                    Line::raw(""),
                    option("Use the terminal environment", *selected == 0),
                ];
                if self.env_file.is_some() {
                    lines.push(option("Use this workspace’s .env file", *selected == 1));
                    lines.push(Line::raw(""));
                    lines.push(Line::styled(
                        "Rexy saves the file path. The key stays in .env.",
                        MUTED,
                    ));
                } else {
                    lines.push(Line::raw(""));
                    lines.push(Line::styled("Export the key before starting Rexy.", MUTED));
                }
                lines
            }
            Page::CatalogUnavailable(selected) => {
                let mut lines = vec![Line::styled("ChatGPT models", ACCENT), Line::raw("")];
                lines.extend(
                    ["Retry the model list", "Sign in again", "Enter a model ID"]
                        .iter()
                        .enumerate()
                        .map(|(index, label)| option(label, index == *selected)),
                );
                lines
            }
            Page::Model(form) => form.lines(rows, columns),
        }
    }
}

impl Form {
    fn new(provider: Provider, env_file: bool, catalog: Vec<ChatGptModel>) -> Self {
        Self {
            provider,
            env_file,
            input: Composer::default(),
            catalog,
            selected: 0,
        }
    }

    fn model(&self) -> &str {
        if self.input.text.is_empty() {
            self.catalog
                .get(self.selected)
                .map_or("", |model| model.id.as_str())
        } else {
            self.input.text.trim()
        }
    }

    fn insert(&mut self, text: &str) {
        if self.input.text.len() + text.len() <= 256
            && !text.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        {
            let _ = self.input.insert(text);
        }
    }

    fn key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::BackTab
                if self.input.text.is_empty() =>
            {
                move_selection(&mut self.selected, self.catalog.len(), code);
            }
            KeyCode::Backspace => self.input.backspace(),
            KeyCode::Left => self.input.left(),
            KeyCode::Right => self.input.right(),
            KeyCode::Home => self.input.home(),
            KeyCode::End => self.input.end(),
            KeyCode::Delete => self.input.delete(),
            KeyCode::Char(ch) => self.insert(ch.encode_utf8(&mut [0; 4])),
            _ => {}
        }
    }

    fn visible_input(&self, columns: usize) -> (String, usize) {
        let before = &self.input.text[..self.input.cursor];
        let limit = columns.saturating_sub(3);
        let mut start = 0;
        while before[start..].width() > limit {
            start += before[start..].chars().next().map_or(0, char::len_utf8);
        }
        (
            format!("› {}", &self.input.text[start..]),
            before[start..].width() + 2,
        )
    }

    fn lines(&self, rows: usize, columns: usize) -> Vec<Line<'_>> {
        let mut lines = vec![Line::styled(
            format!("{} model", self.provider.name()),
            ACCENT,
        )];
        let has_catalog = !self.catalog.is_empty();
        let hint = if has_catalog {
            "Select a model or type a model ID."
        } else {
            "Enter a model ID from your provider."
        };
        lines.push(Line::styled(hint, MUTED));
        lines.push(Line::raw(""));
        lines.push(Line::raw(self.visible_input(columns).0));
        if has_catalog && self.input.text.is_empty() {
            let count = rows.saturating_sub(6).clamp(1, 6);
            let start = (self.selected + 1).saturating_sub(count);
            lines.extend(
                self.catalog
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(count)
                    .map(|(i, model)| option(&model.label, i == self.selected)),
            );
        }
        lines
    }
}

fn move_selection(selection: &mut usize, count: usize, key: KeyCode) {
    match key {
        KeyCode::Up | KeyCode::BackTab => *selection = selection.saturating_sub(1),
        KeyCode::Down | KeyCode::Tab => *selection = (*selection + 1).min(count.saturating_sub(1)),
        _ => {}
    }
}

fn option(label: &str, selected: bool) -> Line<'static> {
    let prefix = if selected { "›" } else { " " };
    let style = if selected {
        ACCENT.add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    Line::styled(format!("{prefix} {}", clean(label)), style)
}

struct Job {
    child: Child,
    stdout: Receiver<Vec<u8>>,
    stderr: Receiver<Vec<u8>>,
    captured_stdout: Option<Vec<u8>>,
    captured_stderr: Option<Vec<u8>>,
}

struct JobResult {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Job {
    fn start(command: &mut Command) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout = capture(child.stdout.take(), 512 * 1024);
        let stderr = capture(child.stderr.take(), 4 * 1024);
        Ok(Self {
            child,
            stdout,
            stderr,
            captured_stdout: None,
            captured_stderr: None,
        })
    }

    fn poll(&mut self) -> io::Result<Option<JobResult>> {
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        capture_done(&self.stdout, &mut self.captured_stdout);
        capture_done(&self.stderr, &mut self.captured_stderr);
        if self.captured_stdout.is_none() || self.captured_stderr.is_none() {
            return Ok(None);
        }
        Ok(Some(JobResult {
            status,
            stdout: self.captured_stdout.take().unwrap_or_default(),
            stderr: self.captured_stderr.take().unwrap_or_default(),
        }))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl JobResult {
    fn error(&self) -> String {
        let text = String::from_utf8_lossy(&self.stderr);
        let text = text
            .trim()
            .strip_prefix("Rexy server: ")
            .unwrap_or(text.trim());
        if text.is_empty() {
            "Provider setup did not complete.".into()
        } else {
            clean(text)
        }
    }
}

fn capture(pipe: Option<impl Read + Send + 'static>, limit: u64) -> Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = pipe {
            let _ = pipe.take(limit).read_to_end(&mut bytes);
        }
        let _ = sender.send(bytes);
    });
    receiver
}

fn capture_done(receiver: &Receiver<Vec<u8>>, captured: &mut Option<Vec<u8>>) {
    if captured.is_none() {
        match receiver.try_recv() {
            Ok(bytes) => *captured = Some(bytes),
            Err(TryRecvError::Disconnected) => *captured = Some(Vec::new()),
            Err(TryRecvError::Empty) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_failure_keeps_retry_in_setup() {
        let mut setup = Setup {
            page: Page::Welcome(3),
            env_file: None,
            initial: RemoteError {
                code: SETUP_REQUIRED,
                message: String::new(),
            },
            error: None,
            task: None,
        };
        setup.catalog_unavailable("OpenAI rejected the model list request (HTTP 403).".into());
        assert!(matches!(setup.page, Page::CatalogUnavailable(0)));
        assert!(setup
            .error
            .as_deref()
            .is_some_and(|error| error.contains("HTTP 403")));
        let retry = setup.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            retry,
            Action::Begin(Activity::Models {
                sign_in_if_needed: false
            })
        ));
    }

    #[test]
    fn catalog_picker_uses_the_model_id() {
        let form = Form::new(
            Provider::ChatGpt,
            false,
            vec![ChatGptModel {
                id: "fixture-id".into(),
                label: "Fixture Model".into(),
            }],
        );
        assert_eq!(form.model(), "fixture-id");
        assert!(form
            .lines(18, 48)
            .iter()
            .any(|line| line.to_string().contains("Fixture Model")));
    }

    #[test]
    fn ctrl_w_erases_the_setup_model_id() {
        let mut form = Form::new(Provider::OpenAi, false, Vec::new());
        form.insert("fixture-model");
        let mut setup = Setup {
            page: Page::Model(form),
            env_file: None,
            initial: RemoteError {
                code: SETUP_REQUIRED,
                message: String::new(),
            },
            error: None,
            task: None,
        };
        let action = setup.key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert!(matches!(action, Action::None));
        assert!(matches!(setup.page, Page::Model(form) if form.model().is_empty()));
    }
}
