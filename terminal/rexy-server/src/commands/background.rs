//! Host commands that keep running after their tool call returns.
//!
//! A background command is recorded and claimed like any direct host command,
//! then runs on a thread of its own. Its output so far is saved while it runs,
//! and the ledger wakes the session when it settles.

use super::{detail, stopped, Ledger};
use rexy_protocol::{CommandOutput, CommandState, CommandSummary};
use std::{
    cell::Cell,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Threads of the background commands that have not been joined yet.
static RUNNING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Identifies this process, so a later process can tell which running
/// background commands an earlier one abandoned.
pub(super) fn owner() -> &'static str {
    static OWNER: OnceLock<String> = OnceLock::new();
    OWNER.get_or_init(|| format!("{}-{}", std::process::id(), crate::now_ms()))
}

/// Where and how a background command runs.
pub(super) struct Launch {
    pub(super) workspace: PathBuf,
    pub(super) network: bool,
    pub(super) tools: Arc<super::user_config::Tools>,
    pub(super) access: Arc<crate::access::Access>,
}

/// Starts a claimed command on its own thread.
pub(super) fn start(
    ledger: &Ledger,
    command: CommandSummary,
    launch: Launch,
) -> Result<(), crate::Failure> {
    let id = command.id;
    let worker = ledger.reopen()?;
    let spawned = thread::Builder::new()
        .name("rexy-background-command".into())
        .spawn(move || run(worker, &command, &launch));
    match spawned {
        Ok(handle) => {
            let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
            running.retain(|handle| !handle.is_finished());
            running.push(handle);
            Ok(())
        }
        Err(error) => {
            let mut ledger = ledger.reopen()?;
            ledger.finish(
                id,
                "failed",
                &detail("The background command could not start."),
            )?;
            Err(error.into())
        }
    }
}

/// Waits for the background commands to settle once the server stops them.
pub(super) fn join_all() {
    let handles = std::mem::take(&mut *RUNNING.lock().unwrap_or_else(PoisonError::into_inner));
    for handle in handles {
        if handle.join().is_err() {
            eprintln!("A background command thread stopped unexpectedly");
        }
    }
}

/// Runs the command to its end and records how it ended.
fn run(mut ledger: Ledger, command: &CommandSummary, launch: &Launch) {
    let id = command.id;
    let next = Cell::new(Instant::now());
    let cancelled = Cell::new(false);
    let stopping = || {
        let now = Instant::now();
        if now >= next.get() {
            next.set(now + Duration::from_millis(25));
            cancelled.set(ledger.cancelled(id).unwrap_or(true));
        }
        launch.access.stopping() || cancelled.get()
    };
    let progress = |stdout: &str, stderr: &str| {
        let partial = CommandOutput {
            exit_code: None,
            detail: "Running. This is the output so far.".into(),
            stdout: stdout.into(),
            stderr: stderr.into(),
        };
        if let Err(error) = ledger.record_progress(id, &partial) {
            eprintln!("Could not save background command output: {error}");
        }
    };
    let ran = crate::sandbox::run_on_host_with_progress(
        &launch.workspace,
        command,
        launch.network,
        Some(&launch.tools),
        &stopping,
        &progress,
    );
    let (state, output) = match ran {
        Ok((CommandState::Succeeded, output)) => ("succeeded", output),
        Ok((CommandState::Cancelled, output)) => {
            let (state, reason) = stopped(cancelled.get());
            (
                state,
                CommandOutput {
                    detail: reason.detail,
                    ..output
                },
            )
        }
        Ok((CommandState::Stale, output)) => ("stale", output),
        Ok((_, output)) => ("failed", output),
        Err(error) => {
            eprintln!("Rexy background command: {error}");
            ("failed", detail("The host command could not start."))
        }
    };
    if let Err(error) = ledger.finish(id, state, &output) {
        eprintln!("Could not record a background command result: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{Arguments, HOST_SNAPSHOT};
    use serde_json::json;

    struct Fixture {
        _root: tempfile::TempDir,
        workspace: PathBuf,
        ledger: Ledger,
        store: harness_store::Store,
    }

    impl Fixture {
        fn new() -> Result<Self, crate::Failure> {
            let root = tempfile::tempdir()?;
            let workspace = root.path().join("workspace");
            std::fs::create_dir(&workspace)?;
            let workspace = workspace.canonicalize()?;
            let database = root.path().join("fixture.sqlite3");
            let mut store = harness_store::Store::open(&database)?;
            store.open_session("session", crate::app::ACTOR)?;
            let ledger = Ledger::open(&database.with_extension("sqlite3-commands"))?;
            Ok(Self {
                _root: root,
                workspace,
                ledger,
                store,
            })
        }

        /// Records and claims a background command the way the tool does.
        fn claim(&mut self, action: &str, script: &str) -> Result<CommandSummary, crate::Failure> {
            let args = Arguments::parse(&json!({
                "argv":["/bin/sh","-c",script], "preview":false, "background":true,
            }))?;
            let id = self
                .ledger
                .request(
                    action,
                    "session",
                    &args,
                    HOST_SNAPSHOT,
                    None,
                    &crate::sandbox::host_policy(false, true),
                )?
                .ok_or("missing command")?;
            Ok(self
                .ledger
                .claim_automatic(id)?
                .ok_or("command not claimed")?)
        }

        fn launch(&self) -> Launch {
            Launch {
                workspace: self.workspace.clone(),
                network: false,
                tools: Arc::default(),
                access: Arc::new(crate::access::Access::new(
                    Arc::default(),
                    self.workspace.clone(),
                    false,
                )),
            }
        }

        fn state(&self, id: i64) -> Result<CommandState, crate::Failure> {
            Ok(self
                .ledger
                .get("session", id)?
                .ok_or("missing command")?
                .state)
        }

        fn stdout(&self, id: i64) -> Result<String, crate::Failure> {
            Ok(self
                .ledger
                .output("session", id)?
                .map(|output| output.stdout)
                .unwrap_or_default())
        }

        fn wait(
            &self,
            id: i64,
            until: impl Fn(CommandState, &str) -> bool,
        ) -> Result<(), crate::Failure> {
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                if until(self.state(id)?, &self.stdout(id)?) {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err("Timed out waiting for the background command".into())
        }
    }

    #[test]
    fn returns_before_finishing_shows_partial_output_and_wakes_the_session(
    ) -> Result<(), crate::Failure> {
        if crate::sandbox::host_unavailable().is_some() {
            return Ok(());
        }
        let mut fixture = Fixture::new()?;
        let command = fixture.claim("slow", "echo first; sleep 2; echo last")?;
        let id = command.id;
        let started = Instant::now();
        start(&fixture.ledger, command, fixture.launch())?;
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(fixture.state(id)?, CommandState::Running);

        fixture.wait(id, |_, stdout| stdout.contains("first"))?;
        assert_eq!(fixture.state(id)?, CommandState::Running);
        assert!(!fixture.stdout(id)?.contains("last"));

        fixture.wait(id, |state, _| state != CommandState::Running)?;
        assert_eq!(fixture.state(id)?, CommandState::Succeeded);
        assert!(fixture.stdout(id)?.contains("last"));
        assert_eq!(fixture.store.pending_findings("session")?, 0);
        fixture.ledger.dispatch_resumptions()?;
        assert_eq!(fixture.store.pending_findings("session")?, 1);
        join_all();
        Ok(())
    }

    #[test]
    fn a_stop_request_terminates_the_command_and_keeps_its_output() -> Result<(), crate::Failure> {
        if crate::sandbox::host_unavailable().is_some() {
            return Ok(());
        }
        let mut fixture = Fixture::new()?;
        let command = fixture.claim("server", "echo listening; sleep 60")?;
        let id = command.id;
        start(&fixture.ledger, command, fixture.launch())?;
        fixture.wait(id, |_, stdout| stdout.contains("listening"))?;

        assert!(!fixture.ledger.request_stop("another-session", id)?);
        assert_eq!(fixture.state(id)?, CommandState::Running);
        assert!(fixture.ledger.request_stop("session", id)?);
        fixture.wait(id, |state, _| state != CommandState::Running)?;
        assert_eq!(fixture.state(id)?, CommandState::Cancelled);
        assert!(fixture.stdout(id)?.contains("listening"));
        assert!(!fixture.ledger.request_stop("session", id)?);
        join_all();
        Ok(())
    }

    #[test]
    fn a_restart_marks_an_abandoned_background_command_interrupted() -> Result<(), crate::Failure> {
        let mut fixture = Fixture::new()?;
        let abandoned = fixture.claim("abandoned", "sleep 60")?.id;
        let live = fixture.claim("live", "sleep 60")?.id;
        // An earlier process started the first command and no longer exists.
        let connection = rusqlite::Connection::open(fixture.ledger.database())?;
        connection.execute(
            "UPDATE command_background SET owner = 'earlier-process' WHERE command = ?1",
            [abandoned],
        )?;
        fixture.ledger.interrupt_automatic(live)?;
        assert_eq!(fixture.state(live)?, CommandState::Running);

        fixture.ledger.recover_running()?;

        assert_eq!(fixture.state(abandoned)?, CommandState::Interrupted);
        assert_eq!(fixture.state(live)?, CommandState::Running);
        fixture.ledger.dispatch_resumptions()?;
        assert_eq!(fixture.store.pending_findings("session")?, 1);
        Ok(())
    }

    #[test]
    fn background_is_limited_to_commands_that_run_now_on_the_host() {
        let command = json!({"argv":["sleep","1"], "preview":false, "background":true});
        assert!(Arguments::parse(&command).is_ok());
        for (key, value) in [
            ("preview", json!(true)),
            ("edit_id", json!(1)),
            ("verification", json!(true)),
            ("outputs", json!(["result"])),
            ("external_input", json!("/tmp/data")),
            ("https_origin", json!("https://example.invalid")),
            ("resume", json!(false)),
        ] {
            let mut conflicting = command.clone();
            conflicting[key] = value;
            assert!(Arguments::parse(&conflicting).is_err(), "{key}");
        }
    }
}
