//! Address only the tmux pane that owns Rexy's terminal and its new sibling.
use std::{env, ffi::OsString, io, process::Command};

pub(super) struct Pane {
    id: String,
    pid: u32,
}

fn output(command: &mut Command) -> io::Result<String> {
    let result = command.output()?;
    if !result.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&result.stderr).trim().to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&result.stdout).trim().to_owned())
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix('%')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl Pane {
    pub(super) fn split(argv: &[OsString]) -> io::Result<Option<Self>> {
        let Some(owner) = env::var("TMUX_PANE").ok().filter(|id| valid_id(id)) else {
            return Ok(None);
        };
        if env::var_os("TMUX").is_none() {
            return Ok(None);
        }
        // An SSH session or a nested terminal can inherit another pane's environment.
        #[cfg(unix)]
        {
            let tty = rustix::termios::ttyname(io::stdin(), Vec::new())?;
            let Ok(pane_tty) = output(Command::new("tmux").args([
                "display-message",
                "-p",
                "-t",
                &owner,
                "#{pane_tty}",
            ])) else {
                return Ok(None);
            };
            if tty.as_bytes() != pane_tty.as_bytes() {
                return Ok(None);
            }
        }
        let mut split = Command::new("tmux");
        split.args([
            "split-window",
            "-h",
            "-P",
            "-F",
            "#{pane_id} #{pane_pid}",
            "-t",
            &owner,
        ]);
        // The tmux server can predate the shell that launched this Rexy.
        for key in [
            "PATH",
            "XDG_STATE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "HOME",
        ] {
            if let Some(value) = env::var_os(key) {
                let mut assignment = OsString::from(format!("{key}="));
                assignment.push(value);
                split.arg("-e").arg(assignment);
            }
        }
        let identity = output(split.arg("--").args(argv))?;
        let (id, pid) = identity
            .split_once(' ')
            .filter(|(id, _)| valid_id(id))
            .and_then(|(id, pid)| Some((id.to_owned(), pid.parse::<u32>().ok()?)))
            .ok_or_else(|| io::Error::other("tmux returned an invalid pane identity"))?;
        let pane = Self { id, pid };
        // Inherit key bindings and styling, but let a completed editor close its split.
        output(Command::new("tmux").args([
            "set-option",
            "-p",
            "-t",
            &pane.id,
            "remain-on-exit",
            "off",
        ]))?;
        Ok(Some(pane))
    }

    pub(super) fn alive(&self) -> io::Result<bool> {
        // list-panes also succeeds when the original editor has already been closed.
        let panes = output(Command::new("tmux").args([
            "list-panes",
            "-a",
            "-F",
            "#{pane_id} #{pane_pid} #{pane_dead}",
        ]))?;
        let identity = format!("{} {} 0", self.id, self.pid);
        Ok(panes.lines().any(|line| line == identity))
    }

    pub(super) fn focus(&self) -> io::Result<()> {
        output(Command::new("tmux").args(["select-pane", "-t", &self.id])).map(drop)
    }
}
