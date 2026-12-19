use crate::{
    now_ms, sandbox,
    workspace::{FileDigests, Snapshot, Workspace},
};
use harness_store::verification::{Collector, CollectorId, Observation, Subject};
use rexy_protocol::{CommandState, CommandSummary};
use rexy_server::task_rules::{
    fragments_found, patterns_matched, Measurements, Predicate, Task, Value, SCHEMA,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) struct TaskCollector<'a> {
    pub workspace: &'a Workspace,
    pub readiness: Option<&'a sandbox::Readiness>,
    pub review: Option<&'static str>,
    pub stopping: &'a AtomicBool,
    pub deadline_ms: i64,
}

/// One immutable pre-change snapshot and the failed build observations that belong to it.
pub(super) struct Baseline {
    snapshot: Snapshot,
    pub(super) files: FileDigests,
    failed_builds: BTreeMap<BuildKey, Measured>,
}

type BuildKey = (String, Vec<String>, String);

impl Baseline {
    pub(super) fn capture(
        workspace: &Workspace,
        names: &[&str],
        stop: &impl Fn() -> bool,
    ) -> Result<Self, &'static str> {
        let (snapshot, files) = workspace
            .stage_with_digests(stop, names)
            .map_err(|_| "task_snapshot_unavailable")?;
        Ok(Self {
            snapshot,
            files,
            failed_builds: BTreeMap::new(),
        })
    }

    pub(super) fn revision(&self) -> &str {
        self.snapshot.stamp()
    }
}

impl TaskCollector<'_> {
    fn stopped(&self) -> bool {
        self.stopping.load(Ordering::Relaxed) || now_ms() >= self.deadline_ms
    }

    fn snapshot(&self) -> Result<Snapshot, &'static str> {
        self.workspace
            .stage(&|| self.stopped())
            .map_err(|_| "task_snapshot_unavailable")
    }

    fn measure(&self, task: &Task) -> Result<(String, Vec<Value>), &'static str> {
        let (revision, measured) = self.measure_rules(task).map_err(|error| error.code)?;
        Ok((
            revision,
            measured.into_iter().map(|rule| rule.value).collect(),
        ))
    }

    /// Measures every rule on the current workspace, before the requested change.
    pub(super) fn baseline(&self, task: &Task) -> Result<Vec<Measured>, ProbeFailure> {
        self.measure_rules(task).map(|(_, measured)| measured)
    }

    fn measure_rules(&self, task: &Task) -> Result<(String, Vec<Measured>), ProbeFailure> {
        if !task.rules.iter().any(|rule| rule.predicate.needs_probe()) {
            let (revision, values) = self.read_files(task)?;
            return Ok((revision, values.into_iter().map(Measured::file).collect()));
        }

        self.readiness
            .ok_or("task_sandbox_unavailable")?
            .wait_bound_probe(task.probe_policy.as_deref(), &|| self.stopped())?;
        let snapshot = self.snapshot()?;
        self.measure_snapshot(task, &snapshot, None)
    }

    /// Measures all draft checks against a single frozen pre-change workspace.
    pub(super) fn baseline_on(
        &self,
        task: &Task,
        baseline: &mut Baseline,
    ) -> Result<Vec<Measured>, ProbeFailure> {
        if task.rules.iter().any(|rule| rule.predicate.needs_probe()) {
            self.readiness
                .ok_or("task_sandbox_unavailable")?
                .wait_bound_probe(task.probe_policy.as_deref(), &|| self.stopped())?;
        }
        self.measure_snapshot(task, &baseline.snapshot, Some(&mut baseline.failed_builds))
            .map(|(_, measured)| measured)
    }

    fn measure_snapshot(
        &self,
        task: &Task,
        snapshot: &Snapshot,
        mut failed_builds: Option<&mut BTreeMap<BuildKey, Measured>>,
    ) -> Result<(String, Vec<Measured>), ProbeFailure> {
        self.validate_inline_probes(task, snapshot)?;
        let staged = Workspace::open(snapshot.path()).map_err(|_| "task_snapshot_unavailable")?;
        let values = task
            .rules
            .iter()
            .map(|rule| match &rule.predicate {
                Predicate::FileText { .. } | Predicate::FileContains { .. } => {
                    read_rule(&staged, &rule.predicate)
                        .map(|observed| Measured::file(observed.value))
                        .map_err(ProbeFailure::from)
                }
                Predicate::Cli {
                    argv,
                    directory,
                    build,
                    stderr,
                    stdin,
                    ..
                } => self.run_cached_probe(
                    snapshot,
                    directory,
                    &Probe {
                        argv,
                        build,
                        stdin: stdin.as_deref(),
                        status_only: false,
                        stderr: stderr.is_some(),
                    },
                    task.probe_policy.as_deref(),
                    failed_builds.as_deref_mut(),
                ),
                Predicate::CliStatus {
                    argv,
                    directory,
                    build,
                    stdin,
                    ..
                } => self.run_cached_probe(
                    snapshot,
                    directory,
                    &Probe {
                        argv,
                        build,
                        stdin: stdin.as_deref(),
                        status_only: true,
                        stderr: false,
                    },
                    task.probe_policy.as_deref(),
                    failed_builds.as_deref_mut(),
                ),
                Predicate::CliMatches {
                    argv,
                    directory,
                    build,
                    stdout_patterns,
                    stdin,
                    ..
                } => self
                    .run_cached_probe(
                        snapshot,
                        directory,
                        &Probe {
                            argv,
                            build,
                            stdin: stdin.as_deref(),
                            status_only: false,
                            stderr: false,
                        },
                        task.probe_policy.as_deref(),
                        failed_builds.as_deref_mut(),
                    )
                    .map(|measured| measured.matching(stdout_patterns)),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((snapshot.stamp().into(), values))
    }

    /// Parses recognized inline scripts as data before any build can mask a syntax error.
    fn validate_inline_probes(&self, task: &Task, snapshot: &Snapshot) -> Result<(), ProbeFailure> {
        let Some(argv) = syntax_command(task) else {
            return Ok(());
        };
        let command = CommandSummary {
            id: 0,
            argv,
            directory: ".".into(),
            snapshot: snapshot.stamp().into(),
            policy: task
                .probe_policy
                .as_deref()
                .unwrap_or(sandbox::AUTOMATIC_POLICY)
                .into(),
            edit_id: None,
            state: CommandState::Approved,
            permission: None,
        };
        let (_, output) = sandbox::run_approved(snapshot, &command, false, &|| self.stopped())
            .map_err(|_| "task_probe_unavailable")?;
        if output.detail != "Command completed." && output.detail != sandbox::COMMAND_EXIT_ERROR {
            return Err(ProbeFailure::inconclusive(output.detail));
        }
        match output.exit_code {
            Some(0) => Ok(()),
            Some(126) => Err(ProbeFailure {
                code: "task_probe_invalid",
                detail: Some(tail(&output.stderr, DIAGNOSTIC_TAIL).to_owned()),
            }),
            _ => Err(ProbeFailure::inconclusive(
                "The inline probe syntax check did not complete.",
            )),
        }
    }

    /// Shares only a failed build prerequisite inside one immutable baseline and environment.
    /// Successful builds and all actual behavior observations remain independent invocations.
    fn run_cached_probe(
        &self,
        snapshot: &Snapshot,
        directory: &str,
        probe: &Probe<'_>,
        policy: Option<&str>,
        failed_builds: Option<&mut BTreeMap<BuildKey, Measured>>,
    ) -> Result<Measured, ProbeFailure> {
        let Some(cache) = failed_builds.filter(|_| !probe.build.is_empty()) else {
            return self.run_probe(snapshot, directory, probe, policy);
        };
        let key = (
            directory.to_owned(),
            probe.build.to_vec(),
            policy.unwrap_or(sandbox::AUTOMATIC_POLICY).to_owned(),
        );
        cached_failed_build(cache, key, || {
            self.run_probe(snapshot, directory, probe, policy)
        })
    }

    /// Reads every file rule and binds the result to the exact file revisions observed.
    fn read_files(&self, task: &Task) -> Result<(String, Vec<Value>), &'static str> {
        let observed = task
            .rules
            .iter()
            .map(|rule| read_rule(self.workspace, &rule.predicate))
            .collect::<Result<Vec<_>, _>>()?;

        let revisions: Vec<_> = observed.iter().map(|file| &file.revision).collect();
        let bytes = serde_json::to_vec(&revisions).map_err(|_| "task_observation_encoding")?;
        let values = observed.into_iter().map(|file| file.value).collect();
        Ok((format!("sha256:{:x}", Sha256::digest(bytes)), values))
    }

    fn run_probe(
        &self,
        snapshot: &Snapshot,
        directory: &str,
        probe: &Probe<'_>,
        policy: Option<&str>,
    ) -> Result<Measured, ProbeFailure> {
        if self.stopped() {
            return Err("task_time_limit".into());
        }
        let command = CommandSummary {
            id: 0,
            argv: probe_command(probe),
            directory: directory.into(),
            snapshot: snapshot.stamp().into(),
            policy: policy.unwrap_or(sandbox::AUTOMATIC_POLICY).into(),
            edit_id: None,
            state: CommandState::Approved,
            permission: None,
        };
        let (_, output) = sandbox::run_approved(snapshot, &command, false, &|| self.stopped())
            .map_err(|_| "task_probe_unavailable")?;
        if output.detail != "Command completed." && output.detail != sandbox::COMMAND_EXIT_ERROR {
            return Err(ProbeFailure::inconclusive(output.detail));
        }
        let exit_code = output.exit_code.ok_or_else(|| {
            ProbeFailure::inconclusive("The process did not return an exit status.")
        })?;
        let diagnostic = tail(&output.stderr, DIAGNOSTIC_TAIL).to_owned();
        let measured = |value| Measured {
            value,
            diagnostic: diagnostic.clone(),
        };
        if exit_code == 125 && !probe.build.is_empty() {
            let diagnostic: String = output.stderr.chars().take(512).collect();
            return Ok(measured(Value::BuildFailed { diagnostic }));
        }
        if matches!(exit_code, 125..=127) {
            return Err(ProbeFailure::inconclusive(format!(
                "The probe exited with status {exit_code} in the verification sandbox. stderr: {diagnostic}"
            )));
        }
        if probe.status_only {
            return Ok(measured(Value::Status { exit_code }));
        }
        let stderr = probe.stderr.then_some(output.stderr);
        if output.stdout.len() > super::MAX_VALUE
            || stderr
                .as_ref()
                .is_some_and(|stderr| stderr.len() > super::MAX_VALUE)
            || output.stdout.contains('\u{fffd}')
            || stderr
                .as_ref()
                .is_some_and(|stderr| stderr.contains('\u{fffd}'))
        {
            return Err(ProbeFailure::inconclusive(
                "The probe output exceeded the evidence limit or was not valid text.",
            ));
        }
        Ok(measured(Value::Process {
            exit_code,
            stdout: output.stdout,
            stderr,
        }))
    }
}

fn cached_failed_build(
    cache: &mut BTreeMap<BuildKey, Measured>,
    key: BuildKey,
    run: impl FnOnce() -> Result<Measured, ProbeFailure>,
) -> Result<Measured, ProbeFailure> {
    if let Some(failed) = cache.get(&key) {
        return Ok(failed.clone());
    }
    let measured = run()?;
    if matches!(measured.value, Value::BuildFailed { .. }) {
        cache.insert(key, measured.clone());
    }
    Ok(measured)
}

/// An observation failure, with a bounded diagnostic for public admission rules.
pub(super) struct ProbeFailure {
    pub code: &'static str,
    pub detail: Option<String>,
}

impl ProbeFailure {
    fn inconclusive(detail: impl Into<String>) -> Self {
        Self {
            code: "task_probe_inconclusive",
            detail: Some(detail.into()),
        }
    }
}

impl From<&'static str> for ProbeFailure {
    fn from(code: &'static str) -> Self {
        Self { code, detail: None }
    }
}

impl Collector for TaskCollector<'_> {
    fn identity(&self) -> CollectorId {
        CollectorId {
            id: SCHEMA.into(),
            version: "1".into(),
        }
    }

    fn observe(&mut self, subject: &Subject<'_>) -> Result<Observation, &'static str> {
        if let Some(reason) = self.review {
            return Err(reason);
        }
        let task = decode(subject)?;
        let (source_revision, observed) = self.measure(&task)?;
        let expected = task
            .rules
            .iter()
            .map(|rule| rule.predicate.expected())
            .collect();
        let serde_json::Value::Object(observations) =
            serde_json::to_value(Measurements { expected, observed })
                .map_err(|_| "task_observation_encoding")?
        else {
            return Err("task_observation_encoding");
        };
        Ok(Observation {
            evidence_schema: SCHEMA.into(),
            source_revision,
            observations,
        })
    }

    fn current_revision(&mut self, subject: &Subject<'_>) -> Result<String, &'static str> {
        if let Some(reason) = self.review {
            return Err(reason);
        }
        let task = decode(subject)?;
        if task.rules.iter().any(|rule| rule.predicate.needs_probe()) {
            return self.snapshot().map(|snapshot| snapshot.stamp().to_owned());
        }
        self.read_files(&task).map(|(revision, _)| revision)
    }
}

/// A rule's measured value and the probe output that explains it.
#[derive(Clone)]
pub(super) struct Measured {
    /// The value the rule compares.
    pub value: Value,
    /// Bounded tail of the probe's standard error; empty for file rules.
    pub diagnostic: String,
}

impl Measured {
    fn file(value: Value) -> Self {
        Self {
            value,
            diagnostic: String::new(),
        }
    }

    /// Keeps only which patterns matched, and moves the stdout tail into the
    /// diagnostic so a proposer can see why a pattern missed.
    fn matching(self, patterns: &[String]) -> Self {
        let Value::Process {
            exit_code, stdout, ..
        } = &self.value
        else {
            return self;
        };
        let mut diagnostic = format!("stdout: {}", tail(stdout, DIAGNOSTIC_TAIL));
        if !self.diagnostic.is_empty() {
            diagnostic.push_str("\nstderr: ");
            diagnostic.push_str(&self.diagnostic);
        }
        Self {
            value: patterns_matched(*exit_code, stdout, patterns),
            diagnostic,
        }
    }
}

/// Probe output kept to explain a result to the proposing model.
const DIAGNOSTIC_TAIL: usize = 600;

fn tail(text: &str, bytes: usize) -> &str {
    let mut start = text.len().saturating_sub(bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// A file rule's measurement and the file revision it was taken from.
struct FileObservation {
    /// Digest of the whole file, which binds the source revision.
    revision: Value,
    /// The value the rule compares.
    value: Value,
}

/// Observes one file rule.
fn read_rule(
    workspace: &Workspace,
    predicate: &Predicate,
) -> Result<FileObservation, &'static str> {
    let path = predicate.file_path().ok_or("invalid_file_task")?;
    let text = workspace
        .file_text(path)
        .map_err(crate::workspace::Error::code)?;
    let revision = Value::File {
        digest: crate::workspace::text_revision(&text),
    };
    let value = match predicate {
        Predicate::FileContains { fragments, .. } => fragments_found(&text, fragments),
        _ => revision.clone(),
    };
    Ok(FileObservation { revision, value })
}

fn decode(subject: &Subject<'_>) -> Result<Task, &'static str> {
    serde_json::from_slice(subject.request_payload).map_err(|_| "invalid_saved_task")
}

/// A sandboxed probe for one CLI rule.
struct Probe<'a> {
    argv: &'a [String],
    build: &'a [String],
    /// Text piped to the program's standard input.
    stdin: Option<&'a str>,
    /// Compare only the exit status.
    status_only: bool,
    /// Compare standard error, so build output must stay out of it.
    stderr: bool,
}

/// Only explicitly recognized inline interpreter forms are parsed; we never execute the
/// target script during this check. The trusted parser runs in the same isolated guest.
fn syntax_command(task: &Task) -> Option<Vec<String>> {
    let mut arguments = Vec::new();
    for (index, rule) in task.rules.iter().enumerate() {
        let (Predicate::Cli { argv, build, .. }
        | Predicate::CliStatus { argv, build, .. }
        | Predicate::CliMatches { argv, build, .. }) = &rule.predicate
        else {
            continue;
        };
        for (field, command) in [("argv", argv), ("build", build)] {
            if let [interpreter, flag, script, ..] = command.as_slice() {
                if flag == "-c"
                    && matches!(
                        interpreter.as_str(),
                        "python3"
                            | "python"
                            | "/usr/bin/python3"
                            | "sh"
                            | "bash"
                            | "/bin/sh"
                            | "/bin/bash"
                    )
                {
                    arguments.extend([
                        format!("rules[{index}].predicate.{field}"),
                        interpreter.clone(),
                        script.clone(),
                    ]);
                }
            }
        }
    }
    if arguments.is_empty() {
        return None;
    }
    let mut argv = vec![
        "/bin/sh".into(), "-c".into(),
        r#"while [ "$#" -gt 0 ]; do label=$1; interpreter=$2; source=$3; shift 3; command -v "$interpreter" >/dev/null || exit 127; case "$interpreter" in python*|/usr/bin/python3) "$interpreter" -I -c 'import sys; compile(sys.argv[1], "<rexy-probe>", "exec")' "$source" >&2 ;; *) "$interpreter" -n -c "$source" >&2 ;; esac; if [ "$?" -ne 0 ]; then printf 'Invalid or unavailable inline probe: %s
' "$label" >&2; exit 126; fi; done"#.into(),
        "rexy-probe-syntax".into(),
    ];
    argv.extend(arguments);
    Some(argv)
}

/// Tail of captured output kept on standard error for a status-only probe.
const STATUS_OUTPUT_TAIL: usize = 2048;

fn probe_command(probe: &Probe<'_>) -> Vec<String> {
    if probe.build.is_empty() && !probe.status_only && probe.stdin.is_none() {
        return probe.argv.to_vec();
    }

    // Quote each build argument as a shell literal. Probe arguments stay in argv,
    // and the input travels as the first argument, so neither needs quoting.
    let build = probe
        .build
        .iter()
        .map(|argument| format!("'{}'", argument.replace('\'', "'\"'\"'")))
        .collect::<Vec<_>>()
        .join(" ");
    let (take_input, run) = if probe.stdin.is_some() {
        ("input=$1; shift; ", "printf '%s' \"$input\" | \"$@\"")
    } else {
        ("", "exec \"$@\"")
    };
    let script = if probe.status_only {
        status_script(&build, run.trim_start_matches("exec "))
    } else if build.is_empty() {
        run.into()
    } else if probe.stderr {
        // The probe's stderr is compared, so the build reports only on failure.
        format!(
            "log=$(mktemp) || exit 125; if ! {build} >\"$log\" 2>&1; then tail -c {STATUS_OUTPUT_TAIL} \"$log\" >&2; exit 125; fi; {run}"
        )
    } else {
        format!("{build} >&2 || exit 125; {run}")
    };

    let mut command = vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("{take_input}{script}"),
        "rexy-task".into(),
    ];
    command.extend(probe.stdin.map(str::to_owned));
    command.extend_from_slice(probe.argv);
    command
}

/// Builds a shell script that reports only the probe's exit status.
///
/// Output goes to a private scratch file and only its tail reaches standard error,
/// so a verbose test run cannot hit the sandbox output limit. A failed build exits 125.
fn status_script(build: &str, run: &str) -> String {
    let tail = format!("tail -c {STATUS_OUTPUT_TAIL} \"$log\" >&2");
    let build = if build.is_empty() {
        String::new()
    } else {
        format!("if ! {build} >\"$log\" 2>&1; then {tail}; exit 125; fi; ")
    };
    format!(
        "log=$(mktemp) || exit 125; {build}{run} >\"$log\" 2>&1; status=$?; {tail}; exit $status"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_build_is_reused_only_for_the_same_preparation_key() -> Result<(), &'static str> {
        let mut cache = BTreeMap::new();
        let key = (
            ".".into(),
            vec!["go".into(), "build".into()],
            "guest".into(),
        );
        let failed = || {
            Ok(Measured {
                value: Value::BuildFailed {
                    diagnostic: "missing module".into(),
                },
                diagnostic: String::new(),
            })
        };
        let first = cached_failed_build(&mut cache, key.clone(), failed).map_err(|e| e.code)?;
        let second =
            cached_failed_build(&mut cache, key.clone(), || Err("should not rerun".into()))
                .map_err(|e| e.code)?;
        assert_eq!(first.value, second.value);
        let mut other = key;
        other.2 = "different guest".into();
        let success = || {
            Ok(Measured {
                value: Value::Status { exit_code: 0 },
                diagnostic: String::new(),
            })
        };
        cached_failed_build(&mut cache, other.clone(), success).map_err(|e| e.code)?;
        assert!(cached_failed_build(&mut cache, other, || Err("should rerun".into())).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn recognized_inline_probe_syntax_is_checked_without_executing_it(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let task = |script: &str| Task {
            source_sequence: 2,
            evaluator_digest: String::new(),
            probe_policy: None,
            private_rules: vec![0],
            coverage: Vec::new(),
            rules: vec![rexy_server::task_rules::Rule {
                condition: "A bounded local check".into(),
                source_sequence: 2,
                predicate: Predicate::CliStatus {
                    argv: vec!["python3".into(), "-c".into(), script.into()],
                    directory: ".".into(),
                    build: vec!["false".into()],
                    exit_code: 0,
                    stdin: None,
                },
                baseline: Some(rexy_server::task_rules::Baseline::Fails),
            }],
        };
        // An actual application build would fail for both drafts, so it cannot
        // establish that either script is valid.
        let valid = syntax_command(&task("raise RuntimeError('must not execute')"))
            .ok_or("missing parser")?;
        let invalid =
            syntax_command(&task("assert 'hello\r\n' == 'hello'")).ok_or("missing parser")?;
        assert_eq!(
            std::process::Command::new(&valid[0])
                .args(&valid[1..])
                .output()?
                .status
                .code(),
            Some(0)
        );
        let observed = std::process::Command::new(&invalid[0])
            .args(&invalid[1..])
            .output()?;
        assert_eq!(observed.status.code(), Some(126));
        assert!(String::from_utf8_lossy(&observed.stderr).contains("rules[0].predicate.argv"));
        Ok(())
    }

    fn argv(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn a_pattern_measurement_keeps_the_output_only_as_a_diagnostic() {
        let measured = Measured {
            value: Value::Process {
                exit_code: 0,
                stdout: "Top\nxPara\n".into(),
                stderr: None,
            },
            diagnostic: "warning: slow\n".into(),
        }
        .matching(&[r"x\s*\n\s*Para".into()]);
        assert_eq!(
            measured.value,
            Value::Matches {
                exit_code: 0,
                matched: vec![false]
            }
        );
        assert_eq!(
            measured.diagnostic,
            "stdout: Top\nxPara\n\nstderr: warning: slow\n"
        );
    }

    #[test]
    fn plain_probe_runs_the_command_directly() {
        let command = argv(&["./check", "a"]);
        let probe = Probe {
            argv: &command,
            build: &[],
            stdin: None,
            status_only: false,
            stderr: false,
        };
        assert_eq!(probe_command(&probe), command);
    }

    #[test]
    fn status_probe_keeps_output_out_of_the_sandbox_limit() -> Result<(), Box<dyn std::error::Error>>
    {
        let scratch = tempfile::tempdir()?;
        let noisy = argv(&["/bin/sh", "-c", "yes output | head -c 100000; exit 3"]);
        let probe = Probe {
            argv: &noisy,
            build: &[],
            stdin: None,
            status_only: true,
            stderr: false,
        };
        let command = probe_command(&probe);
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .env("TMPDIR", scratch.path())
            .output()?;
        assert_eq!(output.status.code(), Some(3));
        assert!(output.stdout.is_empty());
        assert!(output.stderr.len() <= STATUS_OUTPUT_TAIL);
        Ok(())
    }

    #[test]
    fn a_stderr_probe_keeps_build_output_out_of_the_compared_stderr(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let scratch = tempfile::tempdir()?;
        let check = argv(&["/bin/sh", "-c", "echo 'greet: cannot read x' >&2; exit 2"]);
        let build = argv(&["/bin/sh", "-c", "echo compiling >&2; echo done"]);
        let probe = Probe {
            argv: &check,
            build: &build,
            stdin: None,
            status_only: false,
            stderr: true,
        };
        let command = probe_command(&probe);
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .env("TMPDIR", scratch.path())
            .output()?;
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"greet: cannot read x\n");
        Ok(())
    }

    #[test]
    fn a_probe_gives_its_input_on_stdin_exactly() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = tempfile::tempdir()?;
        let echo = argv(&["/bin/cat"]);
        let build = argv(&["/bin/sh", "-c", "echo compiling"]);
        let input = "-n 'quoted' $HOME\nline two\n";
        for (build, status_only) in [(&[][..], false), (&build[..], false), (&[][..], true)] {
            let probe = Probe {
                argv: &echo,
                build,
                stdin: Some(input),
                status_only,
                stderr: false,
            };
            let command = probe_command(&probe);
            let output = std::process::Command::new(&command[0])
                .args(&command[1..])
                .env("TMPDIR", scratch.path())
                .output()?;
            assert_eq!(output.status.code(), Some(0));
            if !status_only {
                assert_eq!(String::from_utf8(output.stdout)?, input);
            }
        }
        Ok(())
    }

    #[test]
    fn status_probe_reports_a_failed_build_as_125() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = tempfile::tempdir()?;
        let check = argv(&["/bin/true"]);
        let build = argv(&["/bin/sh", "-c", "echo broken >&2; exit 1"]);
        let probe = Probe {
            argv: &check,
            build: &build,
            stdin: None,
            status_only: true,
            stderr: false,
        };
        let command = probe_command(&probe);
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .env("TMPDIR", scratch.path())
            .output()?;
        assert_eq!(output.status.code(), Some(125));
        assert!(String::from_utf8_lossy(&output.stderr).contains("broken"));
        Ok(())
    }
}
