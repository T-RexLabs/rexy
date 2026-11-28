use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
use serde::Serialize;
use std::{
    io::{self, Read},
    os::fd::AsFd,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Termination {
    Exited,
    Cancelled,
    TimedOut,
    OutputLimit,
}

#[derive(Debug, Serialize)]
pub(super) struct RunOutput {
    pub(super) termination: Termination,
    pub(super) exit_code: Option<i32>,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

impl RunOutput {
    pub(super) fn is_success(&self) -> bool {
        self.termination == Termination::Exited && self.exit_code == Some(0)
    }

    pub(super) fn empty(termination: Termination) -> Self {
        Self {
            termination,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

pub(super) struct RawOutput {
    pub(super) termination: Termination,
    pub(super) exit_code: Option<i32>,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
}

impl RawOutput {
    pub(super) fn into_text(self) -> RunOutput {
        RunOutput {
            termination: self.termination,
            exit_code: self.exit_code,
            stdout: String::from_utf8_lossy(&self.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&self.stderr).into_owned(),
        }
    }
}

pub(super) fn capture(
    command: Command,
    timeout: Duration,
    limit: usize,
    stopping: &impl Fn() -> bool,
) -> io::Result<RawOutput> {
    Process::new(command, false)?.collect(timeout, limit, stopping, &|_| false)
}

#[cfg(target_os = "macos")]
pub(super) fn capture_parent_bound(
    command: Command,
    timeout: Duration,
    limit: usize,
    stopping: &impl Fn() -> bool,
    observe: &impl Fn(&[u8]) -> bool,
) -> io::Result<RawOutput> {
    Process::new(command, true)?.collect(timeout, limit, stopping, observe)
}

struct Process {
    child: Child,
    finished: bool,
}

impl Process {
    fn new(mut command: Command, parent_bound: bool) -> io::Result<Self> {
        let child = command
            .stdin(if parent_bound {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        Ok(Self {
            child,
            finished: false,
        })
    }

    fn collect(
        mut self,
        timeout: Duration,
        limit: usize,
        stopping: &impl Fn() -> bool,
        observe: &impl Fn(&[u8]) -> bool,
    ) -> io::Result<RawOutput> {
        let mut stdout = Pipe::new(
            self.child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("Missing sandbox stdout"))?,
            limit,
        )?;
        let mut stderr = Pipe::new(
            self.child
                .stderr
                .take()
                .ok_or_else(|| io::Error::other("Missing sandbox stderr"))?,
            limit,
        )?;
        let deadline = Instant::now() + timeout;
        let (termination, status) = loop {
            let output_limited = stdout.read_available()? | stderr.read_available()?;
            if output_limited {
                break (Termination::OutputLimit, None);
            }
            if let Some(status) = self.child.try_wait()? {
                self.finished = true;
                break (Termination::Exited, Some(status));
            }
            if stopping() || observe(&stdout.bytes) {
                break (Termination::Cancelled, None);
            }
            if Instant::now() >= deadline {
                break (Termination::TimedOut, None);
            }
            thread::sleep(Duration::from_millis(12));
        };
        if !self.finished {
            self.stop()?;
        }
        let overflow = stdout.read_available()? | stderr.read_available()?;
        let termination = if overflow && termination == Termination::Exited {
            Termination::OutputLimit
        } else {
            termination
        };
        Ok(RawOutput {
            termination,
            exit_code: status.and_then(|status| status.code()),
            stdout: stdout.bytes,
            stderr: stderr.bytes,
        })
    }

    fn stop(&mut self) -> io::Result<ExitStatus> {
        // The launcher owns the native isolation boundary.
        let _ = self.child.kill();
        let status = self.child.wait()?;
        self.finished = true;
        Ok(status)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.stop();
        }
    }
}

struct Pipe<R> {
    reader: R,
    bytes: Vec<u8>,
    limit: usize,
}

impl<R: Read + AsFd> Pipe<R> {
    fn new(reader: R, limit: usize) -> io::Result<Self> {
        let flags = fcntl_getfl(&reader)? | OFlags::NONBLOCK;
        fcntl_setfl(&reader, flags)?;
        Ok(Self {
            reader,
            bytes: Vec::new(),
            limit,
        })
    }

    fn read_available(&mut self) -> io::Result<bool> {
        let mut chunk = [0; 4096];
        loop {
            match self.reader.read(&mut chunk) {
                Ok(0) => return Ok(false),
                Ok(size) => {
                    let allowed = (self.limit - self.bytes.len()).min(size);
                    self.bytes.extend_from_slice(&chunk[..allowed]);
                    if size > allowed {
                        return Ok(true);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}
