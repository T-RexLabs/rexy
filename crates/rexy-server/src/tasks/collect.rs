use crate::{
    now_ms, sandbox,
    workspace::{Snapshot, Workspace},
};
use harness_store::verification::{Collector, CollectorId, Observation, Subject};
use rexy_protocol::{CommandState, CommandSummary};
use rexy_server::task_rules::{Measurements, Predicate, Task, Value, SCHEMA};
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
        if task
            .rules
            .iter()
            .all(|rule| matches!(rule.predicate, Predicate::FileText { .. }))
        {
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
                Predicate::FileText { path, .. } => read_file(&staged, path),
                Predicate::Cli {
                    argv,
                    directory,
                    build,
                    ..
                } => self.run_probe(
                    &snapshot,
                    directory,
                    argv,
                    build,
                    task.probe_policy.as_deref(),
                ),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((snapshot.stamp().into(), values))
    }

    fn read_files(&self, task: &Task) -> Result<(String, Vec<Value>), &'static str> {
        let values = task
            .rules
            .iter()
            .map(|rule| match &rule.predicate {
                Predicate::FileText { path, .. } => read_file(self.workspace, path),
                Predicate::Cli { .. } => Err("invalid_file_task"),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let bytes = serde_json::to_vec(&values).map_err(|_| "task_observation_encoding")?;
        Ok((format!("sha256:{:x}", Sha256::digest(bytes)), values))
    }

    fn run_probe(
        &self,
        snapshot: &Snapshot,
        directory: &str,
        argv: &[String],
        build: &[String],
        policy: Option<&str>,
    ) -> Result<Value, &'static str> {
        if self.stopped() {
            return Err("task_time_limit");
        }
        let command = CommandSummary {
            id: 0,
            argv: probe_command(argv, build),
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
        if exit_code == 125 && !build.is_empty() {
            let diagnostic: String = output.stderr.chars().take(512).collect();
            return Ok(Value::BuildFailed { diagnostic });
        }
        if matches!(exit_code, 125..=127)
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
        if task
            .rules
            .iter()
            .any(|rule| matches!(rule.predicate, Predicate::Cli { .. }))
        {
            return self.snapshot().map(|snapshot| snapshot.stamp().to_owned());
        }
        self.read_files(&task).map(|(revision, _)| revision)
    }
}

fn read_file(workspace: &Workspace, path: &str) -> Result<Value, &'static str> {
    let digest = workspace
        .file_digest(path)
        .map_err(crate::workspace::Error::code)?;
    Ok(Value::File { digest })
}

fn decode(subject: &Subject<'_>) -> Result<Task, &'static str> {
    serde_json::from_slice(subject.request_payload).map_err(|_| "invalid_saved_task")
}

fn probe_command(argv: &[String], build: &[String]) -> Vec<String> {
    if build.is_empty() {
        return argv.to_vec();
    }

    // Quote each build argument as a shell literal. Probe arguments stay in argv.
    let quoted: Vec<_> = build
        .iter()
        .map(|argument| format!("'{}'", argument.replace('\'', "'\"'\"'")))
        .collect();
    let script = format!("{} >&2 || exit 125; exec \"$@\"", quoted.join(" "));
    let mut command = vec!["/bin/sh".into(), "-c".into(), script, "rexy-task".into()];
    command.extend_from_slice(argv);
    command
}
