//! A child terminal whose screen occupies the editor side of a Rexy frame.
use super::input;
use crossterm::event::Event;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use ratatui_core::{
    layout::Rect,
    style::{Color, Modifier, Style},
    terminal::Frame,
};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
};

struct Answers(SyncSender<Vec<u8>>);

impl vt100::Callbacks for Answers {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        prefix: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        let n = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        let reply = match (prefix, command, n) {
            (None, 'n', 6) => {
                let (y, x) = screen.cursor_position();
                format!("\x1b[{};{}R", y + 1, x + 1)
            }
            (None, 'n', 5) => "\x1b[0n".into(),
            (None, 'c', 0) => "\x1b[?1;2c".into(),
            (Some(b'>'), 'c', 0) => "\x1b[>0;0;0c".into(),
            _ => return,
        };
        let _ = self.0.try_send(reply.into_bytes());
    }
}

pub(super) struct Terminal {
    parser: vt100::Parser<Answers>,
    output: Receiver<Vec<u8>>,
    input: SyncSender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
}

impl Terminal {
    pub(super) fn spawn(argv: Vec<OsString>, area: Rect) -> io::Result<Self> {
        let pair = native_pty_system()
            .openpty(size(area))
            .map_err(io::Error::other)?;
        let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let mut writer = pair.master.take_writer().map_err(io::Error::other)?;
        let (output_tx, output) = mpsc::sync_channel(16);
        let (input, input_rx) = mpsc::sync_channel::<Vec<u8>>(64);
        thread::Builder::new()
            .name("editor output".into())
            .spawn(move || {
                let mut buf = [0; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if output_tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            })?;
        thread::Builder::new()
            .name("editor input".into())
            .spawn(move || {
                for bytes in input_rx {
                    if writer
                        .write_all(&bytes)
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        let mut command = CommandBuilder::from_argv(argv);
        command.env("TERM", "xterm-256color");
        command.env_remove("TMUX");
        command.env_remove("TMUX_PANE");
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(io::Error::other)?;
        let parser =
            vt100::Parser::new_with_callbacks(area.height, area.width, 0, Answers(input.clone()));
        Ok(Self {
            parser,
            output,
            input,
            master: pair.master,
            child,
        })
    }

    pub(super) fn resize(&mut self, area: Rect) -> io::Result<()> {
        if self.parser.screen().size() != (area.height, area.width) {
            self.master.resize(size(area)).map_err(io::Error::other)?;
            self.parser.screen_mut().set_size(area.height, area.width);
        }
        Ok(())
    }

    pub(super) fn drain(&mut self) -> bool {
        let mut changed = false;
        for bytes in self.output.try_iter().take(32) {
            self.parser.process(&bytes);
            changed = true;
        }
        changed
    }

    pub(super) fn exit(&mut self) -> io::Result<Option<portable_pty::ExitStatus>> {
        self.child.try_wait()
    }

    pub(super) fn send(&self, event: &Event, area: Rect) -> io::Result<()> {
        let bytes = input::encode(event, self.parser.screen(), area);
        if !bytes.is_empty() {
            self.input
                .try_send(bytes)
                .map_err(|error| io::Error::other(format!("Editor input: {error}")))?;
        }
        Ok(())
    }

    pub(super) fn draw(&self, frame: &mut Frame, area: Rect, focused: bool) {
        let screen = self.parser.screen();
        for row in 0..area.height {
            for col in 0..area.width {
                if let Some(cell) = screen.cell(row, col) {
                    let output = &mut frame.buffer_mut()[(area.x + col, area.y + row)];
                    output.set_symbol(if cell.has_contents() {
                        cell.contents()
                    } else {
                        " "
                    });
                    output.set_style(style(cell));
                }
            }
        }
        let (row, col) = screen.cursor_position();
        if focused && !screen.hide_cursor() && row < area.height && col < area.width {
            frame.set_cursor_position((area.x + col, area.y + row));
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            // Closing the client unexpectedly must also release the foreground editor.
            #[cfg(unix)]
            if let Some(group) = self
                .master
                .process_group_leader()
                .and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::HUP);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn size(area: Rect) -> PtySize {
    PtySize {
        rows: area.height,
        cols: area.width,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn color(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn style(cell: &vt100::Cell) -> Style {
    let mut modifiers = Modifier::empty();
    modifiers.set(Modifier::BOLD, cell.bold());
    modifiers.set(Modifier::DIM, cell.dim());
    modifiers.set(Modifier::ITALIC, cell.italic());
    modifiers.set(Modifier::UNDERLINED, cell.underline());
    modifiers.set(Modifier::REVERSED, cell.inverse());
    Style::reset()
        .fg(color(cell.fgcolor()))
        .bg(color(cell.bgcolor()))
        .add_modifier(modifiers)
}
