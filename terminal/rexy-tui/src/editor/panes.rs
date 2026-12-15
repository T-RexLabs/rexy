//! Own the editor beside one Rexy client and route input to its focused surface.
use super::{embedded, tmux, Target};
use crate::{app::App, AppTerminal, Screen};
use crossterm::event::{Event, KeyCode, KeyEventKind, MouseEventKind};
use ratatui_core::{layout::Rect, terminal::Frame};
use ratatui_widgets::paragraph::Paragraph;
use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;

const MIN_WIDTH: u16 = 96;

enum Backend {
    Embedded(Box<embedded::Terminal>),
    Tmux(tmux::Pane),
}

struct Session {
    backend: Backend,
    target: Target,
    directory: TempDir,
    endpoint: PathBuf,
    client: String,
}

struct Retarget {
    child: Child,
    target: Target,
    deadline: Instant,
}

impl Drop for Retarget {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[derive(Default)]
pub(crate) struct Panes {
    session: Option<Session>,
    switching: Option<Retarget>,
    next: Option<(PathBuf, String)>,
    probe_at: Option<Instant>,
    focused: bool,
    area: Rect,
    mouse_in_editor: Option<bool>,
}

impl Panes {
    pub(crate) fn embedded(&self) -> bool {
        matches!(
            self.session.as_ref().map(|s| &s.backend),
            Some(Backend::Embedded(_))
        )
    }

    pub(crate) fn focused(&self) -> bool {
        self.embedded() && self.focused
    }

    pub(crate) fn layout(&mut self, outer: Rect) -> Rect {
        self.area = Rect::default();
        if !self.embedded() {
            return outer;
        }
        let (chat, editor) = split(outer, self.focused);
        self.area = editor;
        chat
    }

    pub(crate) fn draw(&self, frame: &mut Frame) {
        if let Some(Session {
            backend: Backend::Embedded(terminal),
            ..
        }) = &self.session
        {
            if !self.area.is_empty() {
                let area = self.area;
                let header = Rect::new(area.x, area.y.saturating_sub(1), area.width, 1);
                frame.render_widget(Paragraph::new("Editor  ·  F12 switch focus"), header);
                if area.x > 0 {
                    for row in 0..area.bottom() {
                        frame.buffer_mut()[(area.x - 1, row)].set_symbol("│");
                    }
                }
                terminal.draw(frame, area, self.focused);
            }
        }
    }

    pub(crate) fn route(&mut self, event: &Event) -> io::Result<bool> {
        let Some(Session {
            backend: Backend::Embedded(terminal),
            ..
        }) = &self.session
        else {
            return Ok(false);
        };
        match event {
            Event::Key(k) if k.code == KeyCode::F(12) && k.modifiers.is_empty() => {
                if k.kind == KeyEventKind::Press {
                    self.focused = !self.focused;
                }
                return Ok(true);
            }
            Event::Mouse(m) => {
                let right = !self.area.is_empty() && m.column >= self.area.x;
                let owned = match m.kind {
                    MouseEventKind::Down(_) => {
                        self.focused = right;
                        self.mouse_in_editor = Some(right);
                        right
                    }
                    MouseEventKind::Up(_) => self.mouse_in_editor.take().unwrap_or(right),
                    MouseEventKind::Drag(_) => self.mouse_in_editor.unwrap_or(right),
                    _ => right,
                };
                if !owned {
                    return Ok(false);
                }
                if m.row < self.area.y
                    && !matches!(m.kind, MouseEventKind::Drag(_) | MouseEventKind::Up(_))
                {
                    return Ok(true);
                }
            }
            Event::Resize(..) => return Ok(false),
            _ if !self.focused => return Ok(false),
            _ => {}
        }
        terminal.send(event, self.area)?;
        Ok(true)
    }

    pub(crate) fn update(
        &mut self,
        app: &mut App,
        screen: &mut Screen,
        terminal: &mut AppTerminal,
    ) -> io::Result<bool> {
        let clicked = app
            .open_file
            .take()
            .map(|path| (path, self.session.is_some()));
        let mut redraw = false;
        if let Some(Session {
            backend: Backend::Embedded(editor),
            ..
        }) = &mut self.session
        {
            let size = terminal.size()?;
            let (_, area) = split(Rect::new(0, 0, size.width, size.height), self.focused);
            if !area.is_empty() {
                editor.resize(area)?;
            }
            redraw = editor.drain();
            if let Some(status) = editor.exit()? {
                if !status.success() {
                    app.error = Some(format!("Editor exited with {status}"));
                }
                self.session = None;
                redraw = true;
            }
        }
        if let Some(job) = &mut self.switching {
            let status = job.child.try_wait()?;
            if status.is_some() || Instant::now() >= job.deadline {
                if status.is_some_and(|s| s.success()) {
                    if let Some(session) = &mut self.session {
                        session.target = job.target.clone();
                    }
                } else {
                    app.error = Some("The editor could not switch files. Finish the active editor command and try again.".into());
                }
                self.switching = None;
                redraw = true;
            }
        }
        if self.probe_at.is_none_or(|t| Instant::now() >= t) {
            redraw |= self.poll_closed(app);
            self.probe_at = Some(Instant::now() + Duration::from_millis(300));
        }
        if let Some((path, continuing)) =
            clicked.or_else(|| self.queued_link(app).map(|path| (path, true)))
        {
            let Some(info) = &app.info else {
                return Ok(redraw);
            };
            let workspace = Path::new(&info.workspace);
            let size = terminal.size()?;
            let outer = Rect::new(0, 0, size.width, size.height);
            match self.open(workspace, &path, outer, continuing) {
                Ok(Open::Full(target)) => {
                    app.error = screen.open_editor(terminal, workspace, &target)?;
                }
                Ok(Open::Pane) => app.error = None,
                Ok(Open::Queued) => {
                    app.status = Some(format!("Close the current editor to open {path}."));
                }
                Err(error) => app.error = Some(format!("Cannot open {path}: {error}")),
            }
            redraw = true;
        }
        Ok(redraw)
    }

    fn poll_closed(&mut self, app: &mut App) -> bool {
        if let Some(Session {
            backend: Backend::Tmux(_),
            directory,
            ..
        }) = &self.session
        {
            let report = std::fs::read_to_string(directory.path().join("exited")).ok();
            if report.is_none() && self.next.is_none() {
                return false;
            }
            if let Err(error) = self.discard_closed_tmux() {
                app.error = Some(format!("Could not find the tmux editor: {error}"));
                self.session = None;
                self.next = None;
                return true;
            }
            if self.session.is_none() {
                if let Some(error) = report.filter(|text| !text.is_empty()) {
                    app.error = Some(error);
                }
            }
        }
        false
    }

    fn queued_link(&mut self, app: &mut App) -> Option<String> {
        if self.session.is_some() {
            return None;
        }
        let (workspace, path) = self.next.take()?;
        app.status = None;
        app.info
            .as_ref()
            .filter(|info| Path::new(&info.workspace) == workspace)
            .map(|_| path)
    }

    fn discard_closed_tmux(&mut self) -> io::Result<()> {
        if let Some(Session {
            backend: Backend::Tmux(pane),
            ..
        }) = &self.session
        {
            if !pane.alive()? {
                self.session = None;
                self.switching = None;
            }
        }
        Ok(())
    }

    fn open(
        &mut self,
        workspace: &Path,
        path: &str,
        outer: Rect,
        continuing: bool,
    ) -> io::Result<Open> {
        let target = Target::resolve(workspace, path)?;
        self.discard_closed_tmux()?;
        self.next = None;
        if let Some(session) = &self.session {
            self.focused = true;
            if let Backend::Tmux(pane) = &session.backend {
                pane.focus()?;
            }
            if self.switching.is_some() {
                return Err(io::Error::other("An editor file switch is in progress"));
            }
            if session.remote_ready() {
                match session.retarget(target.clone()) {
                    Ok(job) => {
                        self.switching = Some(job);
                        return Ok(Open::Pane);
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            if session.target == target {
                return Ok(Open::Pane);
            }
            self.next = Some((workspace.into(), path.into()));
            return Ok(Open::Queued);
        }
        // The owner tty can still report its half-width when tmux removes the old pane.
        // A link accepted in a split continues there even during that resize.
        if (!continuing && outer.width < MIN_WIDTH) || outer.height < 6 {
            return Ok(Open::Full(target));
        }
        self.session = Some(Session::start(workspace, target, outer)?);
        self.focused = true;
        self.mouse_in_editor = None;
        Ok(Open::Pane)
    }
}

enum Open {
    Pane,
    Queued,
    Full(Target),
}

fn split(outer: Rect, focused: bool) -> (Rect, Rect) {
    if outer.height < 2 {
        return (outer, Rect::default());
    }
    let chat_width = if outer.width >= MIN_WIDTH {
        outer.width / 2
    } else if focused {
        0
    } else {
        return (outer, Rect::default());
    };
    let start = chat_width + u16::from(chat_width > 0);
    (
        Rect {
            width: chat_width,
            ..outer
        },
        Rect::new(start, 1, outer.width - start, outer.height - 1),
    )
}

impl Session {
    fn start(workspace: &Path, target: Target, outer: Rect) -> io::Result<Self> {
        let directory = tempfile::Builder::new().prefix("rexy-e").tempdir()?;
        let endpoint = super::endpoint(directory.path());
        let configured = super::configured(workspace);
        let mut argv: Vec<OsString> = vec![
            env::current_exe()?.into_os_string(),
            "editor-pane".into(),
            workspace.into(),
            target.path.as_os_str().into(),
            directory.path().into(),
        ];
        let client = configured
            .as_ref()
            .and_then(|c| shlex::split(c))
            .and_then(|v| v.into_iter().next())
            .filter(|p| super::is_nvim(p))
            .unwrap_or_else(|| "nvim".into());
        if let Some(configured) = configured {
            argv.extend(["--editor".into(), configured.into()]);
        }
        let backend = match tmux::Pane::split(&argv)? {
            Some(pane) => Backend::Tmux(pane),
            None => Backend::Embedded(Box::new(embedded::Terminal::spawn(
                argv,
                split(outer, true).1,
            )?)),
        };
        Ok(Self {
            backend,
            target,
            directory,
            endpoint,
            client,
        })
    }

    fn remote_ready(&self) -> bool {
        #[cfg(windows)]
        {
            // Named pipes do not provide ordinary file metadata.
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.endpoint)
                .is_ok()
        }
        #[cfg(not(windows))]
        self.endpoint.exists()
    }

    fn retarget(&self, target: Target) -> io::Result<Retarget> {
        // Quote the Vim string, then let fnameescape handle Ex filename syntax.
        // :drop keeps modified buffers alive when the user follows another link.
        let quote = |p: &Path| -> io::Result<String> {
            let text = p
                .to_str()
                .filter(|s| !s.chars().any(char::is_control))
                .ok_or_else(|| io::Error::other("Unsupported editor path"))?;
            Ok(format!("'{}'", text.replace('\'', "''")))
        };
        let expr = format!(
            "execute('drop ' . fnameescape({})) . execute('lcd ' . fnameescape({}))",
            quote(&target.path)?,
            quote(&target.cwd)?,
        );
        let child = Command::new(&self.client)
            .arg("--server")
            .arg(&self.endpoint)
            .arg("--remote-expr")
            .arg(expr)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Retarget {
            child,
            target,
            deadline: Instant::now() + Duration::from_secs(5),
        })
    }
}
