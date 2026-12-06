use super::output::{RunOutput, Termination};
use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
use rustix::process::{kill_process_group, Pid, Signal};
use std::{
    io::{self, Read},
    os::fd::AsFd,
    os::unix::process::CommandExt,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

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

/// What happens when a stream produces more than the output limit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Overflow {
    /// Stop the command; its output is incomplete.
    Stop,
    /// Keep running and keep the most recent output.
    KeepLatest,
}

pub(super) fn capture(
    command: Command,
    timeout: Duration,
    limit: usize,
    stopping: &impl Fn() -> bool,
) -> io::Result<RawOutput> {
    Process::new(command, Launch::default())?.collect(timeout, limit, stopping, &|_| false)
}

/// Runs the command in its own process group and stops the whole group when
/// it finishes, so background children do not outlive it. Keeps the latest
/// output and reports the output kept so far while the command runs.
pub(super) fn capture_group_with_progress(
    command: Command,
    timeout: Duration,
    limit: usize,
    stopping: &impl Fn() -> bool,
    progress: &impl Fn(&str, &str),
) -> io::Result<RawOutput> {
    let launch = Launch {
        group: true,
        overflow: Overflow::KeepLatest,
        ..Launch::default()
    };
    Process::new(command, launch)?.collect_with_progress(
        timeout,
        limit,
        (stopping, &|_| false),
        progress,
    )
}

#[derive(Clone, Copy)]
struct Launch {
    parent_bound: bool,
    group: bool,
    overflow: Overflow,
}

impl Default for Launch {
    fn default() -> Self {
        Self {
            parent_bound: false,
            group: false,
            overflow: Overflow::Stop,
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn capture_parent_bound(
    command: Command,
    timeout: Duration,
    limit: usize,
    stopping: &impl Fn() -> bool,
    observe: &impl Fn(&[u8]) -> bool,
) -> io::Result<RawOutput> {
    let launch = Launch {
        parent_bound: true,
        ..Launch::default()
    };
    Process::new(command, launch)?.collect(timeout, limit, stopping, observe)
}

struct Process {
    child: Child,
    finished: bool,
    launch: Launch,
}

impl Process {
    fn new(mut command: Command, launch: Launch) -> io::Result<Self> {
        if launch.group {
            command.process_group(0);
        }
        let child = command
            .stdin(if launch.parent_bound {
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
            launch,
        })
    }

    fn collect(
        self,
        timeout: Duration,
        limit: usize,
        stopping: &impl Fn() -> bool,
        observe: &impl Fn(&[u8]) -> bool,
    ) -> io::Result<RawOutput> {
        self.collect_with_progress(timeout, limit, (stopping, observe), &|_, _| ())
    }

    fn collect_with_progress(
        mut self,
        timeout: Duration,
        limit: usize,
        (stopping, observe): (&impl Fn() -> bool, &impl Fn(&[u8]) -> bool),
        progress: &impl Fn(&str, &str),
    ) -> io::Result<RawOutput> {
        let mut stdout = Pipe::new(
            self.child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("Missing sandbox stdout"))?,
            limit,
            self.launch.overflow,
        )?;
        let mut stderr = Pipe::new(
            self.child
                .stderr
                .take()
                .ok_or_else(|| io::Error::other("Missing sandbox stderr"))?,
            limit,
            self.launch.overflow,
        )?;
        let deadline = Instant::now() + timeout;
        let mut reported = Reported::default();
        let (termination, status) = loop {
            let output_limited = stdout.read_available()? | stderr.read_available()?;
            if output_limited {
                break (Termination::OutputLimit, None);
            }
            reported.offer(&stdout, &stderr, progress);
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
        self.stop_group();
        let overflow = stdout.read_available()? | stderr.read_available()?;
        let termination = if overflow && termination == Termination::Exited {
            Termination::OutputLimit
        } else {
            termination
        };
        Ok(RawOutput {
            termination,
            exit_code: status.and_then(|status| status.code()),
            stdout: stdout.into_bytes(),
            stderr: stderr.into_bytes(),
        })
    }

    fn stop(&mut self) -> io::Result<ExitStatus> {
        // The launcher owns the native isolation boundary.
        self.stop_group();
        let _ = self.child.kill();
        let status = self.child.wait()?;
        self.finished = true;
        Ok(status)
    }
}

impl Process {
    /// Kills every process left in the command's group.
    fn stop_group(&self) {
        if !self.launch.group {
            return;
        }
        let pid = i32::try_from(self.child.id()).ok().and_then(Pid::from_raw);
        if let Some(pid) = pid {
            // The group may already be empty.
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.stop();
        }
        self.stop_group();
    }
}

/// How often kept output is offered to a progress observer.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

/// Throttles progress reports to changed output.
struct Reported {
    at: Instant,
    received: usize,
}

impl Default for Reported {
    fn default() -> Self {
        Self {
            at: Instant::now(),
            received: 0,
        }
    }
}

impl Reported {
    fn offer<O: Read + AsFd, E: Read + AsFd>(
        &mut self,
        stdout: &Pipe<O>,
        stderr: &Pipe<E>,
        progress: &impl Fn(&str, &str),
    ) {
        let received = stdout.received + stderr.received;
        if received == self.received || self.at.elapsed() < PROGRESS_INTERVAL {
            return;
        }
        self.at = Instant::now();
        self.received = received;
        progress(
            &String::from_utf8_lossy(&stdout.kept()),
            &String::from_utf8_lossy(&stderr.kept()),
        );
    }
}

struct Pipe<R> {
    reader: R,
    bytes: Vec<u8>,
    limit: usize,
    overflow: Overflow,
    /// Bytes dropped from the front under `Overflow::KeepLatest`.
    dropped: usize,
    /// Bytes read from the stream so far.
    received: usize,
}

impl<R: Read + AsFd> Pipe<R> {
    fn new(reader: R, limit: usize, overflow: Overflow) -> io::Result<Self> {
        let flags = fcntl_getfl(&reader)? | OFlags::NONBLOCK;
        fcntl_setfl(&reader, flags)?;
        Ok(Self {
            reader,
            bytes: Vec::new(),
            limit,
            overflow,
            dropped: 0,
            received: 0,
        })
    }

    /// The kept output, starting with a note when earlier output was dropped.
    fn kept(&self) -> Vec<u8> {
        let mut bytes = if self.dropped == 0 {
            Vec::new()
        } else {
            format!("[{} earlier bytes omitted]\n", self.dropped).into_bytes()
        };
        bytes.extend_from_slice(&self.bytes);
        bytes
    }

    fn into_bytes(self) -> Vec<u8> {
        if self.dropped == 0 {
            return self.bytes;
        }
        self.kept()
    }

    fn read_available(&mut self) -> io::Result<bool> {
        let mut chunk = [0; 4096];
        loop {
            match self.reader.read(&mut chunk) {
                Ok(0) => return Ok(false),
                Ok(size) if self.overflow == Overflow::KeepLatest => {
                    self.received += size;
                    self.bytes.extend_from_slice(&chunk[..size]);
                    let excess = self.bytes.len().saturating_sub(self.limit);
                    self.bytes.drain(..excess);
                    self.dropped += excess;
                }
                Ok(size) => {
                    self.received += size;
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
