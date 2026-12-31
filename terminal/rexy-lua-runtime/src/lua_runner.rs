//! The host starts a fresh `rexy-lua-runner` process for each Lua call. The
//! runner lowers its own resource limits, runs one function in the restricted
//! VM, and asks the host for every effect through `rexy.call`. The host answers
//! only the capabilities the operator granted and kills the process at the
//! deadline, on cancellation, or when it exceeds an output limit.

mod confinement;

use confinement::Launch;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Stdio},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

/// Version of the request and message format.
pub const SCHEMA: u32 = 1;
/// Restricted model program with typed JSON and read helpers.
pub const PROGRAM_SCHEMA: u32 = 2;
/// Program with explicit host-selected resource limits in the request argument.
/// Older runners must reject this request instead of silently ignoring the limits.
pub const LIMITED_PROGRAM_SCHEMA: u32 = 3;
/// Highest Lua API version the runner offers in `rexy.api_version`.
pub const API_VERSION: u32 = 1;
/// File name of the runner executable installed next to the server.
pub const PROGRAM: &str = "rexy-lua-runner";
/// Largest request, message, or reply line in bytes.
pub const MAX_LINE: usize = 512 * 1024;
/// Largest error text the runner reports.
pub const MAX_ERROR: usize = 1024;
const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_CALLS: usize = 32;
const POLL: Duration = Duration::from_millis(20);

/// Lua source and the function the runner calls in it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Format version, [`SCHEMA`], [`PROGRAM_SCHEMA`] or [`LIMITED_PROGRAM_SCHEMA`].
    pub schema: u32,
    /// Chunk name shown in Lua error locations.
    pub name: String,
    /// Lua source that returns the function or a table that contains it.
    pub source: String,
    /// Keys from the returned value to the function. Empty when the chunk returns it.
    pub function: Vec<String>,
    /// Value passed as the function's only argument.
    pub argument: Value,
}

/// Only these error categories can leave a model program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProgramError {
    /// Invalid Lua source.
    Syntax,
    /// Backslash escape unsupported by the Lua parser.
    InvalidEscape,
    /// Attempted to call an unavailable function.
    UnavailableFunction,
    /// Lua allocator limit.
    Memory,
    /// VM instruction limit.
    Instructions,
    /// Invalid JSON text or unrepresentable JSON number.
    InvalidJson,
    /// A table is ambiguous, sparse or too large to serialize.
    InvalidValue,
    /// A short read helper cannot return a complete file.
    Paging,
    /// Invalid tabular header, quoting or field count.
    InvalidRow,
    /// Invalid pattern or excessive compiled expression size.
    InvalidRegex,
    /// The program exhausted its native regex budget.
    RegexLimit,
    /// Another execution error.
    Script,
}

impl std::fmt::Display for ProgramError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{self:?}")
    }
}

impl std::error::Error for ProgramError {}

/// A line the runner writes to its standard output.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Message {
    /// Asks the host to perform one capability.
    Call {
        /// Name the operator must have granted, such as `workspace.read`.
        capability: String,
        /// Typed input for the capability.
        argument: Value,
    },
    /// The function returned this value.
    Returned {
        /// A program looked for a missing field present on a child object.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        nested: bool,
        /// Result converted from Lua.
        value: Value,
    },
    /// A model program failed. No script text or raw trace is included.
    ProgramFailed {
        /// Closed set of failure reasons.
        kind: ProgramError,
        /// One-based line when the VM supplies one.
        line: Option<u32>,
    },
    /// The source or function raised an error, or a limit stopped it.
    Failed {
        /// Lua error text, cropped to [`MAX_ERROR`] bytes.
        error: String,
    },
}

/// The host's answer to one capability call.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    /// Result of a granted capability.
    Value(Value),
    /// Credential-free code for a refused or failed capability.
    Error(String),
}

/// Effects the host performs for Lua code.
pub trait Capabilities {
    /// Lets a bridge consult its worker while it owns the dispatch handle.
    fn cancelled(&self) -> bool {
        false
    }

    /// Performs a capability that the operator granted.
    ///
    /// # Errors
    ///
    /// Returns a credential-free code when the call cannot complete.
    fn call(&mut self, capability: &str, argument: &Value) -> Result<Value, &'static str>;
}

/// Grants nothing, for Lua code that must not reach the host.
pub struct NoCapabilities;

impl Capabilities for NoCapabilities {
    fn call(&mut self, _capability: &str, _argument: &Value) -> Result<Value, &'static str> {
        Err("capability_not_granted")
    }
}

/// Authority and limits for one run.
pub struct Access<'a> {
    /// Capability names the operator granted. Every other call is refused.
    pub granted: &'a [String],
    /// Performs granted calls.
    pub capabilities: &'a mut dyn Capabilities,
    /// The runner is killed when this passes.
    pub deadline: Instant,
    /// Checked while waiting. The runner is killed when this returns true.
    pub cancelled: &'a dyn Fn() -> bool,
}

/// Why a run produced no value.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The runner could not start or receive its request.
    Unavailable,
    /// Lua raised an error or reached a VM limit.
    Script(String),
    /// A model program failed at an optional source line.
    Program(ProgramError, Option<u32>),
    /// The deadline passed.
    Deadline,
    /// The caller cancelled the run.
    Cancelled,
    /// The runner wrote more than its output allowance.
    OutputLimit,
    /// The Lua code made more capability calls than one run allows.
    CallLimit,
    /// The runner exited before it reported a result, such as at its CPU limit.
    Exited,
    /// The runner wrote a line that is not a valid message.
    Protocol,
}

impl Failure {
    /// Returns a stable code for audit records.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable => "lua_runner_unavailable",
            Self::Program(kind, _) => match kind {
                ProgramError::Syntax => "program_lua_syntax",
                ProgramError::InvalidEscape => "program_invalid_escape",
                ProgramError::UnavailableFunction => "program_function_unavailable",
                ProgramError::Memory => "program_memory_limit",
                ProgramError::Instructions => "program_instruction_limit",
                ProgramError::InvalidJson => "program_invalid_json",
                ProgramError::InvalidValue => "program_invalid_value",
                ProgramError::InvalidRow => "program_invalid_row",
                ProgramError::Paging => "program_use_paged_read",
                ProgramError::InvalidRegex => "program_invalid_regex",
                ProgramError::RegexLimit => "program_regex_limit",
                ProgramError::Script => "lua_script_failed",
            },
            Self::Script(_) => "lua_script_failed",
            Self::Deadline => "lua_deadline",
            Self::Cancelled => "lua_cancelled",
            Self::OutputLimit => "lua_output_limit",
            Self::CallLimit => "lua_call_limit",
            Self::Exited => "lua_runner_exited",
            Self::Protocol => "lua_protocol_error",
        }
    }
}

/// Result of one run and the refused capability requests it made.
#[derive(Debug)]
pub struct Report {
    /// Returned value, or why there is none.
    pub outcome: Result<Value, Failure>,
    /// Capabilities the Lua code requested without a grant, in request order.
    pub denied: Vec<String>,
    /// A program looked up a field at a possibly incorrect level.
    pub nested: bool,
}

/// Starts runner processes from one executable.
#[derive(Clone, Debug)]
pub struct Runner {
    program: PathBuf,
    launch: Launch,
}

impl Runner {
    /// Starts the runner executable at `program` directly, with only its own limits.
    #[must_use]
    pub fn new(program: PathBuf) -> Self {
        Self {
            program,
            launch: Launch::Direct,
        }
    }

    /// Starts `program` inside the platform sandbox when one is installed and
    /// works on this host, and directly otherwise.
    #[must_use]
    pub fn confined(program: PathBuf) -> Self {
        let program = program.canonicalize().unwrap_or(program);
        let Some(launch) = Launch::platform(&program) else {
            return Self::new(program);
        };
        let candidate = Self {
            program: program.clone(),
            launch,
        };
        if candidate.works() {
            candidate
        } else {
            Self::new(program)
        }
    }

    /// Uses the runner installed next to the current executable, confined when possible.
    ///
    /// The sandbox check runs once per process.
    ///
    /// # Errors
    ///
    /// Returns an error if the current executable path is unavailable.
    pub fn installed() -> io::Result<Self> {
        static INSTALLED: OnceLock<Runner> = OnceLock::new();
        if let Some(runner) = INSTALLED.get() {
            return Ok(runner.clone());
        }
        let name = format!("{PROGRAM}{}", env::consts::EXE_SUFFIX);
        let runner = Self::confined(env::current_exe()?.with_file_name(name));
        Ok(INSTALLED.get_or_init(|| runner).clone())
    }

    /// Reports whether runs use an operating system sandbox as well as resource limits.
    #[must_use]
    pub fn sandboxed(&self) -> bool {
        self.launch.sandboxed()
    }

    /// Runs a trivial function to check that this launch can start the runner.
    fn works(&self) -> bool {
        let report = self.run(
            &Request {
                schema: SCHEMA,
                name: "check.lua".into(),
                source: "return function() return 1 end".into(),
                function: Vec::new(),
                argument: Value::Null,
            },
            &mut Access {
                granted: &[],
                capabilities: &mut NoCapabilities,
                deadline: Instant::now() + Duration::from_secs(5),
                cancelled: &|| false,
            },
        );
        report.outcome == Ok(Value::from(1))
    }

    /// Runs one Lua function in a new process and answers its capability calls.
    #[must_use]
    pub fn run(&self, request: &Request, access: &mut Access<'_>) -> Report {
        let mut denied = Vec::new();
        let mut nested = false;
        let outcome = self.exchange(request, access, &mut denied, &mut nested);
        Report {
            outcome,
            denied,
            nested,
        }
    }

    fn exchange(
        &self,
        request: &Request,
        access: &mut Access<'_>,
        denied: &mut Vec<String>,
        nested: &mut bool,
    ) -> Result<Value, Failure> {
        let mut process = Process::start(&self.launch, &self.program, request)
            .map_err(|_| Failure::Unavailable)?;
        let mut calls = 0;
        loop {
            match process.next(access)? {
                Message::Returned {
                    value,
                    nested: warning,
                } => {
                    *nested = warning;
                    return Ok(value);
                }
                Message::ProgramFailed { kind, line } => return Err(Failure::Program(kind, line)),
                Message::Failed { error } => return Err(Failure::Script(error)),
                Message::Call {
                    capability,
                    argument,
                } => {
                    calls += 1;
                    if calls > MAX_CALLS {
                        return Err(Failure::CallLimit);
                    }
                    let reply = if access.granted.contains(&capability) {
                        match access.capabilities.call(&capability, &argument) {
                            Ok(value) => Reply::Value(value),
                            Err(code) => Reply::Error(code.into()),
                        }
                    } else {
                        denied.push(capability);
                        Reply::Error("capability_not_granted".into())
                    };
                    process.write(&reply).map_err(|_| Failure::Exited)?;
                }
            }
        }
    }
}

/// A started runner and the pipes the host uses to talk to it.
struct Process {
    _child: Reaped,
    stdin: ChildStdin,
    lines: Receiver<Result<Vec<u8>, Failure>>,
    output: usize,
    // Dropped after the child, so the working directory outlives the process.
    _scratch: tempfile::TempDir,
}

/// Kills and waits for the runner, so no run leaves a process behind.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        // Both calls fail harmlessly when the runner has already exited.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Process {
    fn start(launch: &Launch, program: &Path, request: &Request) -> io::Result<Self> {
        let scratch = tempfile::tempdir()?;
        let mut child = Reaped(
            launch
                .command(program)
                .env_clear()
                .current_dir(scratch.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let (Some(stdin), Some(stdout)) = (child.0.stdin.take(), child.0.stdout.take()) else {
            return Err(io::Error::other("runner pipes are unavailable"));
        };
        let (sender, lines) = mpsc::channel();
        // The reader ends when the runner's output closes, which `Reaped` guarantees.
        thread::Builder::new()
            .name("rexy-lua-output".into())
            .spawn(move || read_lines(stdout, &sender))?;
        let mut process = Self {
            _child: child,
            stdin,
            lines,
            output: 0,
            _scratch: scratch,
        };
        process.write(request)?;
        Ok(process)
    }

    fn write(&mut self, value: &impl Serialize) -> io::Result<()> {
        let mut line = serde_json::to_vec(value)?;
        if line.len() > MAX_LINE {
            return Err(io::Error::other("runner input exceeds its line limit"));
        }
        line.push(b'\n');
        self.stdin.write_all(&line)?;
        self.stdin.flush()
    }

    fn next(&mut self, access: &Access<'_>) -> Result<Message, Failure> {
        loop {
            if (access.cancelled)() || access.capabilities.cancelled() {
                return Err(Failure::Cancelled);
            }
            let remaining = access
                .deadline
                .checked_duration_since(Instant::now())
                .filter(|remaining| !remaining.is_zero())
                .ok_or(Failure::Deadline)?;
            match self.lines.recv_timeout(remaining.min(POLL)) {
                Ok(line) => {
                    let line = line?;
                    self.output += line.len();
                    if self.output > MAX_OUTPUT {
                        return Err(Failure::OutputLimit);
                    }
                    return serde_json::from_slice(&line).map_err(|_| Failure::Protocol);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Failure::Exited),
            }
        }
    }
}

fn read_lines(stdout: ChildStdout, sender: &Sender<Result<Vec<u8>, Failure>>) {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut line = Vec::new();
        match Read::take(&mut reader, MAX_LINE as u64 + 1).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) if line.len() > MAX_LINE => {
                let _ = sender.send(Err(Failure::OutputLimit));
                return;
            }
            Ok(_) => {
                if sender.send(Ok(line)).is_err() {
                    return;
                }
            }
        }
    }
}
