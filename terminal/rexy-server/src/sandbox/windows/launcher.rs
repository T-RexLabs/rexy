use crate::sandbox::{
    output::{RunOutput, Termination},
    windows_result::{decode, FRAME_LIMIT},
};
use std::{
    io::{self, Read},
    os::windows::process::CommandExt,
    process::{Child, Command, ExitStatus, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// The launcher starts a Windows Job and owns its only host-side handle.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const START_BUDGET: Duration = Duration::from_secs(15);
const STOP_BUDGET: Duration = Duration::from_secs(5);

pub(super) fn run(
    mut command: Command,
    timeout: Duration,
    stopping: &impl Fn() -> bool,
) -> io::Result<RunOutput> {
    let child = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut launcher = Launcher {
        child,
        finished: false,
    };
    let output = launcher.child.stdout.take().ok_or_else(missing_pipe)?;
    let diagnostics = launcher.child.stderr.take().ok_or_else(missing_pipe)?;
    let output = read_pipe(output, FRAME_LIMIT)?;
    let diagnostics = read_pipe(diagnostics, 4096)?;
    let completion = launcher.wait(timeout, stopping)?;
    let output = output.join().map_err(|_| broken_pipe())??;
    let diagnostics = diagnostics.join().map_err(|_| broken_pipe())??;

    let (exit, requested) = match completion {
        Completion::Reported(exit, requested) => (exit, requested),
        Completion::Forced(reason) => return Ok(RunOutput::empty(reason)),
    };
    if !exit.success() {
        let message = String::from_utf8_lossy(&diagnostics);
        return Err(io::Error::other(if message.trim().is_empty() {
            "The Windows sandbox launcher failed".into()
        } else {
            message.trim().to_owned()
        }));
    }
    let mut result = decode(&output)?;
    // Both a host deadline and an operator cancellation close the same pipe.
    if result.termination == Termination::Cancelled {
        if let Some(reason) = requested {
            result.termination = reason;
        }
    }
    Ok(result)
}

enum Completion {
    Reported(ExitStatus, Option<Termination>),
    Forced(Termination),
}

struct Launcher {
    child: Child,
    finished: bool,
}

impl Launcher {
    fn wait(&mut self, timeout: Duration, stopping: &impl Fn() -> bool) -> io::Result<Completion> {
        let deadline = Instant::now() + timeout + START_BUDGET;
        let mut shutdown = None;
        loop {
            if let Some(status) = self.child.try_wait()? {
                self.finished = true;
                return Ok(Completion::Reported(
                    status,
                    shutdown.map(|(reason, _)| reason),
                ));
            }
            let now = Instant::now();
            if let Some((reason, stop_at)) = shutdown {
                if now >= stop_at {
                    self.kill_and_wait()?;
                    return Ok(Completion::Forced(reason));
                }
            } else if stopping() || now >= deadline {
                let reason = if now >= deadline {
                    Termination::TimedOut
                } else {
                    Termination::Cancelled
                };
                // EOF asks the launcher to terminate the job and remove its profile.
                self.child.stdin.take();
                shutdown = Some((reason, now + STOP_BUDGET));
            }
            thread::sleep(Duration::from_millis(12));
        }
    }

    fn kill_and_wait(&mut self) -> io::Result<()> {
        self.child.stdin.take();
        let _ = self.child.kill();
        self.child.wait()?;
        self.finished = true;
        Ok(())
    }
}

impl Drop for Launcher {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.kill_and_wait();
        }
    }
}

fn read_pipe(
    pipe: impl Read + Send + 'static,
    limit: usize,
) -> io::Result<JoinHandle<io::Result<Vec<u8>>>> {
    thread::Builder::new()
        .name("rexy-windows-command-output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            pipe.take((limit + 1) as u64).read_to_end(&mut bytes)?;
            if bytes.len() > limit {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Windows launcher output exceeded its limit",
                ));
            }
            Ok(bytes)
        })
}

fn missing_pipe() -> io::Error {
    io::Error::other("Missing Windows launcher pipe")
}

fn broken_pipe() -> io::Error {
    io::Error::other("Windows launcher output reader failed")
}
