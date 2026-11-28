use crate::{now_ms, openai, release, Cli, Error};
use clap::Args;
use harness_runtime::{
    gateway::Gateway,
    model::Provider,
    worker::{Limits, Outcome, Worker, SHUTDOWN_REQUESTED},
};
use harness_store::Store;
use serde_json::{json, Value};
use std::{
    num::NonZeroUsize,
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

const POLL_INTERVAL: Duration = Duration::from_millis(125);

#[derive(Args)]
pub(super) struct Command {
    #[arg(long)]
    once: bool,
    #[arg(long)]
    model: Option<String>,
    /// Maximum number of sessions that can run at the same time.
    #[arg(long, default_value = "1")]
    workers: NonZeroUsize,
}

impl Command {
    pub(super) fn run(&self, cli: &Cli) -> Result<ExitCode, Error> {
        if self.once && self.workers.get() != 1 {
            return Err("--once requires a single worker".into());
        }
        let provider = || -> Result<Box<dyn Provider>, Error> {
            let model = self.model.as_deref().ok_or("serve requires --model")?;
            Ok(Box::new(openai(model)?))
        };
        let mut first_provider = provider()?;
        let control = Control::new()?;
        control.handle_signals()?;
        if control.check()? {
            return control.report_stop(cli, false);
        }

        let host = Host { cli };
        let mut scheduler = cli.open_store()?;
        if control.check()? {
            return control.report_stop(cli, false);
        }
        scheduler.fire_due_timers(now_ms(), 64)?;
        if self.once {
            let outcome = host.consume(&mut scheduler, first_provider.as_mut(), &control, true)?;
            if outcome == Outcome::Idle && control.stopping() {
                return control.report_stop(cli, false);
            }
            cli.emit(&report(&outcome))?;
            return Ok(match outcome {
                Outcome::Suspended(reason) if reason != SHUTDOWN_REQUESTED => ExitCode::FAILURE,
                _ => ExitCode::SUCCESS,
            });
        }

        let suspended = run_pool(&host, &mut scheduler, &control, self.workers, &provider)?;
        control.report_stop(cli, suspended)
    }
}

struct Control {
    stop: Arc<AtomicBool>,
    changed: AtomicBool,
    release: release::Selection,
}

impl Control {
    fn new() -> Result<Self, Error> {
        Ok(Self {
            stop: Arc::new(AtomicBool::new(false)),
            changed: AtomicBool::new(false),
            release: release::Selection::from_environment()?,
        })
    }

    fn handle_signals(&self) -> Result<(), Error> {
        #[cfg(unix)]
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            signal_hook::flag::register(signal, Arc::clone(&self.stop))?;
        }
        Ok(())
    }

    fn check(&self) -> Result<bool, Error> {
        if !self.stopping() && !self.release.current()? {
            self.changed.store(true, Ordering::Relaxed);
            self.stop.store(true, Ordering::Relaxed);
        }
        Ok(self.stopping())
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn report_stop(&self, cli: &Cli, suspended: bool) -> Result<ExitCode, Error> {
        if self.changed.load(Ordering::Relaxed) {
            return cli.reply(&json!({"schema": 1, "outcome": "release_changed"}));
        }
        if suspended {
            return Ok(ExitCode::SUCCESS);
        }
        cli.reply(&json!({"schema": 1, "outcome": "shutdown"}))
    }
}

struct Host<'a> {
    cli: &'a Cli,
}

impl Host<'_> {
    fn consume(
        &self,
        store: &mut Store,
        provider: &mut dyn Provider,
        control: &Control,
        once: bool,
    ) -> Result<Outcome, Error> {
        let mut gateway = Gateway::new();
        let worker = Worker::new(Limits::default())?;
        let stopping = || control.stopping();

        while !control.check()? {
            let outcome =
                worker.run_next_until(store, provider, &mut gateway, &now_ms, None, &stopping)?;
            if once {
                return Ok(outcome);
            }
            if outcome != Outcome::Idle {
                self.cli.emit(&report(&outcome))?;
            }
            if stopping() {
                return Ok(outcome);
            }
            if outcome == Outcome::Idle {
                thread::sleep(POLL_INTERVAL);
            }
        }
        Ok(Outcome::Idle)
    }
}

fn report(outcome: &Outcome) -> Value {
    match outcome {
        Outcome::Idle => json!({"schema": 1, "outcome": "idle"}),
        Outcome::Finished => json!({"schema": 1, "outcome": "finished"}),
        Outcome::Suspended(reason) => {
            json!({"schema": 1, "outcome": "suspended", "reason": reason})
        }
    }
}

fn run_pool(
    host: &Host<'_>,
    scheduler: &mut Store,
    control: &Control,
    workers: NonZeroUsize,
    provider: &(impl Fn() -> Result<Box<dyn Provider>, Error> + Sync),
) -> Result<bool, Error> {
    thread::scope(|scope| {
        let mut threads = Vec::new();
        let supervised = (|| -> Result<(), Error> {
            for _ in 0..workers.get() {
                if control.stopping() {
                    return Ok(());
                }
                threads.push(thread::Builder::new().spawn_scoped(scope, || {
                    let _stop_on_exit = StopOnExit(&control.stop);
                    let consume = || {
                        let mut provider = provider()?;
                        let mut store = host.cli.open_store()?;
                        host.consume(&mut store, &mut *provider, control, false)
                    };
                    consume().map_err(|error| error.to_string())
                })?);
            }
            loop {
                thread::sleep(POLL_INTERVAL);
                if control.check()? {
                    return Ok(());
                }
                scheduler.fire_due_timers(now_ms(), 64)?;
            }
        })();
        control.stop.store(true, Ordering::Relaxed);

        let mut failure = supervised.err();
        let mut suspended = false;
        for worker in threads {
            match worker.join() {
                Ok(Ok(outcome)) => suspended |= outcome == Outcome::Suspended(SHUTDOWN_REQUESTED),
                Ok(Err(error)) => {
                    failure.get_or_insert_with(|| error.into());
                }
                Err(_) => {
                    failure.get_or_insert_with(|| "worker thread failed".into());
                }
            }
        }
        failure.map_or(Ok(suspended), Err)
    })
}

struct StopOnExit<'a>(&'a AtomicBool);

impl Drop for StopOnExit<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}
