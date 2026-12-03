#[cfg(unix)]
mod unix {
    use super::super::registry::Program;
    use nix::{
        sys::signal::{killpg, Signal},
        unistd::Pid,
    };
    use std::{
        fs::OpenOptions,
        io::{Read, Write},
        os::unix::{fs::OpenOptionsExt, process::CommandExt},
        path::Path,
        process::{Child, Command, Stdio},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    const IO_LIMIT: u64 = 65_536;
    const POLL: Duration = Duration::from_millis(5);

    pub(super) fn run(
        program: &Program<'_>,
        input: Vec<u8>,
        timeout: Duration,
        report: bool,
    ) -> Result<Vec<u8>, &'static str> {
        if input.len() as u64 > IO_LIMIT {
            return Err("verifier_input_limit");
        }
        let directory = tempfile::tempdir().map_err(|_| "verifier_start")?;
        let path = directory.path().join("verifier");
        write_executable(&path, &program.entrypoint)?;
        for (name, bytes) in &program.artifacts {
            write_executable(&directory.path().join(name), bytes)?;
        }
        let mut command = Command::new(&path);
        command.current_dir(directory.path()).env_clear();
        if report {
            command.env(super::super::CHECK_REPORT_ENV, "1");
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        let child = spawn(&mut command)?;
        let group = if let Ok(id) = i32::try_from(child.id()) {
            Pid::from_raw(id)
        } else {
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            return Err("verifier_start");
        };
        let mut process = Process {
            child,
            group,
            finished: false,
        };
        let mut stdin = process.child.stdin.take().ok_or("verifier_io")?;
        let stdout = process.child.stdout.take().ok_or("verifier_io")?;
        let (sender, receiver) = mpsc::channel();

        let writer = sender.clone();
        thread::Builder::new()
            .spawn(move || {
                let result = stdin.write_all(&input);
                drop(stdin);
                let _ = writer.send(Progress::Input(result));
            })
            .map_err(|_| "verifier_io")?;
        thread::Builder::new()
            .spawn(move || {
                let mut bytes = Vec::new();
                let result = stdout
                    .take(IO_LIMIT + 1)
                    .read_to_end(&mut bytes)
                    .map(|_| bytes);
                let _ = sender.send(Progress::Output(result));
            })
            .map_err(|_| "verifier_io")?;
        collect(&mut process, &receiver, timeout)
    }

    /// Attempts to start a verifier whose file is briefly held open by another fork.
    const START_ATTEMPTS: u32 = 20;

    /// Starts the verifier, retrying while its file is busy.
    ///
    /// A thread that forks while the verifier file is still open for writing
    /// passes that descriptor to its child until the child execs. Exec of the
    /// verifier then fails with ETXTBSY. The descriptor closes on the child's
    /// exec, so a short retry starts the same verifier.
    fn spawn(command: &mut Command) -> Result<Child, &'static str> {
        let mut attempt = 1;
        loop {
            match command.spawn() {
                Err(error)
                    if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                        && attempt < START_ATTEMPTS =>
                {
                    attempt += 1;
                    thread::sleep(POLL);
                }
                result => return result.map_err(|_| "verifier_start"),
            }
        }
    }

    fn write_executable(path: &Path, bytes: &[u8]) -> Result<(), &'static str> {
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(path)
            .map_err(|_| "verifier_start")?;
        output.write_all(bytes).map_err(|_| "verifier_start")
    }

    enum Progress {
        Input(std::io::Result<()>),
        Output(std::io::Result<Vec<u8>>),
    }

    struct Process {
        child: Child,
        group: Pid,
        finished: bool,
    }

    impl Drop for Process {
        fn drop(&mut self) {
            if !self.finished {
                let _ = killpg(self.group, Signal::SIGKILL);
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }

    fn collect(
        process: &mut Process,
        receiver: &mpsc::Receiver<Progress>,
        timeout: Duration,
    ) -> Result<Vec<u8>, &'static str> {
        let started = Instant::now();
        let mut input_written = false;
        let mut output = None;
        let mut exited = false;
        loop {
            if let Some(status) = process.child.try_wait().map_err(|_| "verifier_io")? {
                if !status.success() {
                    return Err("verifier_exit");
                }
                exited = true;
            }
            if exited && input_written {
                if let Some(output) = output.take() {
                    process.finished = true;
                    return Ok(output);
                }
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err("verifier_timeout");
            }
            match receiver.recv_timeout(remaining.min(POLL)) {
                Ok(Progress::Input(result)) => {
                    result.map_err(|_| "verifier_io")?;
                    input_written = true;
                }
                Ok(Progress::Output(result)) => {
                    let bytes = result.map_err(|_| "verifier_io")?;
                    if bytes.len() as u64 > IO_LIMIT {
                        return Err("verifier_output_limit");
                    }
                    output = Some(bytes);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if !input_written || output.is_none() {
                        return Err("verifier_io");
                    }
                    thread::sleep(remaining.min(POLL));
                }
            }
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    mod tests {
        use super::*;

        #[test]
        fn a_verifier_starts_once_its_file_is_no_longer_open_for_writing(
        ) -> Result<(), Box<dyn std::error::Error>> {
            let directory = tempfile::tempdir()?;
            let path = directory.path().join("verifier");
            let mut writer = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o700)
                .open(&path)?;
            writer.write_all(b"#!/bin/sh\nexit 0\n")?;
            let release = thread::spawn(move || {
                thread::sleep(POLL * 4);
                drop(writer);
            });
            let mut child = spawn(&mut Command::new(&path))?;
            release.join().map_err(|_| "writer thread panicked")?;
            assert!(child.wait()?.success());
            Ok(())
        }
    }
}

#[cfg(unix)]
pub(super) fn run(
    program: &super::registry::Program<'_>,
    input: Vec<u8>,
    timeout: std::time::Duration,
    report: bool,
) -> Result<Vec<u8>, &'static str> {
    unix::run(program, input, timeout, report)
}

#[cfg(not(unix))]
pub(super) fn run(
    _program: &super::registry::Program<'_>,
    _input: Vec<u8>,
    _timeout: std::time::Duration,
    _report: bool,
) -> Result<Vec<u8>, &'static str> {
    Err("verifier_platform_unsupported")
}
