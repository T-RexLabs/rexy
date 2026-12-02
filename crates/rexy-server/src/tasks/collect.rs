use crate::{
    now_ms, sandbox,
    workspace::{Snapshot, Workspace},
};
use harness_store::verification::{Collector, CollectorId, Observation, Subject};
use rexy_protocol::{CommandState, CommandSummary};
use rexy_server::task_rules::{fragments_found, Measurements, Predicate, Task, Value, SCHEMA};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct TaskCollector<'a> {
    pub workspace: &'a Workspace,
    pub readiness: Option<&'a sandbox::Readiness>,
    pub review: Option<&'static str>,
    pub stopping: &'a AtomicBool,
    pub deadline_ms: i64,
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
        if !task.rules.iter().any(|rule| rule.predicate.needs_probe()) {
            return self.read_files(task);
        }

        self.readiness
            .ok_or("task_sandbox_unavailable")?
            .wait_bound_probe(task.probe_policy.as_deref(), &|| self.stopped())?;
        let snapshot = self.snapshot()?;
        let staged = Workspace::open(snapshot.path()).map_err(|_| "task_snapshot_unavailable")?;
        let values = task
            .rules
            .iter()
            .map(|rule| match &rule.predicate {
                Predicate::FileText { .. } | Predicate::FileContains { .. } => {
                    read_rule(&staged, &rule.predicate).map(|observed| observed.value)
                }
                Predicate::Cli {
                    argv,
                    directory,
                    build,
                    ..
                } => self.run_probe(
                    &snapshot,
                    directory,
                    &Probe {
                        argv,
                        build,
                        status_only: false,
                    },
                    task.probe_policy.as_deref(),
                ),
                Predicate::CliStatus {
                    argv,
                    directory,
                    build,
                    ..
                } => self.run_probe(
                    &snapshot,
                    directory,
                    &Probe {
                        argv,
                        build,
                        status_only: true,
                    },
                    task.probe_policy.as_deref(),
                ),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((snapshot.stamp().into(), values))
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
    ) -> Result<Value, &'static str> {
        if self.stopped() {
            return Err("task_time_limit");
        }
        let command = CommandSummary {
            id: 0,
            argv: probe_command(probe),
            directory: directory.into(),
            snapshot: snapshot.stamp().into(),
            policy: policy.unwrap_or(sandbox::AUTOMATIC_POLICY).into(),
            edit_id: None,
            state: CommandState::Approved,
        };
        let (_, output) = sandbox::run_approved(snapshot, &command, false, &|| self.stopped())
            .map_err(|_| "task_probe_unavailable")?;
        if output.detail != "Command completed." && output.detail != sandbox::COMMAND_EXIT_ERROR {
            return Err("task_probe_inconclusive");
        }
        let exit_code = output.exit_code.ok_or("task_probe_inconclusive")?;
        if exit_code == 125 && !probe.build.is_empty() {
            let diagnostic: String = output.stderr.chars().take(512).collect();
            return Ok(Value::BuildFailed { diagnostic });
        }
        if matches!(exit_code, 125..=127) {
            return Err("task_probe_inconclusive");
        }
        if probe.status_only {
            return Ok(Value::Status { exit_code });
        }
        if output.stdout.len() > super::MAX_VALUE
            || output.stdout.len() > super::MAX_VALUE
            || output.stdout.contains('\u{fffd}')
        {
            return Err("task_probe_inconclusive");
        }
        Ok(Value::Process {
            exit_code,
            stdout: output.stdout,
        })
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
    /// Compare only the exit status.
    status_only: bool,
}

/// Tail of captured output kept on standard error for a status-only probe.
const STATUS_OUTPUT_TAIL: usize = 2048;

fn probe_command(probe: &Probe<'_>) -> Vec<String> {
    if probe.build.is_empty() && !probe.status_only {
        return probe.argv.to_vec();
    }

    // Quote each build argument as a shell literal. Probe arguments stay in argv.
    let build = probe
        .build
        .iter()
        .map(|argument| format!("'{}'", argument.replace('\'', "'\"'\"'")))
        .collect::<Vec<_>>()
        .join(" ");
    let script = if probe.status_only {
        status_script(&build)
    } else {
        format!("{build} >&2 || exit 125; exec \"$@\"")
    };

    let mut command = vec!["/bin/sh".into(), "-c".into(), script, "rexy-task".into()];
    command.extend_from_slice(probe.argv);
    command
}

/// Builds a shell script that reports only the probe's exit status.
///
/// Output goes to a private scratch file and only its tail reaches standard error,
/// so a verbose test run cannot hit the sandbox output limit. A failed build exits 125.
fn status_script(build: &str) -> String {
    let tail = format!("tail -c {STATUS_OUTPUT_TAIL} \"$log\" >&2");
    let build = if build.is_empty() {
        String::new()
    } else {
        format!("if ! {build} >\"$log\" 2>&1; then {tail}; exit 125; fi; ")
    };
    format!(
        "log=$(mktemp) || exit 125; {build}\"$@\" >\"$log\" 2>&1; status=$?; {tail}; exit $status"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn plain_probe_runs_the_command_directly() {
        let command = argv(&["./check", "a"]);
        let probe = Probe {
            argv: &command,
            build: &[],
            status_only: false,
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
            status_only: true,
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
    fn status_probe_reports_a_failed_build_as_125() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = tempfile::tempdir()?;
        let check = argv(&["/bin/true"]);
        let build = argv(&["/bin/sh", "-c", "echo broken >&2; exit 1"]);
        let probe = Probe {
            argv: &check,
            build: &build,
            status_only: true,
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
