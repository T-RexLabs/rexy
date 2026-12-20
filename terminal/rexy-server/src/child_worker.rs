use crate::workspace_tools::ExplorerScope;
use harness_runtime::{
    gateway::Gateway,
    model::Provider,
    worker::{ContextOptions, Error, Finalizer, Outcome, RunOptions, Worker},
};
use harness_store::{ClaimScope, Lease, Store};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub(crate) struct ChildWorker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct ChildReplyFinalizer;

impl Finalizer for ChildReplyFinalizer {
    fn finish(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        clock: &dyn Fn() -> i64,
        _deadline_ms: i64,
    ) -> Result<bool, Error> {
        store.complete_child_reply(lease, clock())?;
        Ok(true)
    }
}

impl ChildWorker {
    pub(crate) fn start(
        worker: Worker,
        explorer: Worker,
        mut store: Store,
        mut providers: crate::config::SubAgentProviders,
        scope: Option<Arc<ExplorerScope>>,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = thread::Builder::new()
            .name("rexy-sub-agent-worker".into())
            .spawn(move || {
                let advisory = worker.with_claim_scope(ClaimScope::Advisory);
                let explorer = explorer.with_claim_scope(ClaimScope::Explorer);
                // Separate exact claim scopes keep advisory sessions tool-free.
                let mut advisory_gateway = Gateway::new();
                let mut explorer_gateway = Gateway::new();
                if let Err(error) =
                    crate::workspace_tools::register_explorer(&mut explorer_gateway, scope.as_ref())
                {
                    eprintln!("Sub-agent gateway could not start: {error}");
                    return;
                }
                let mut finalizer = ChildReplyFinalizer;
                let stopping = || stopping.load(Ordering::Relaxed);
                let mut prefer_explorer = false;
                while !stopping() {
                    let mut run =
                        |worker: &Worker,
                         gateway: &mut Gateway<'_>,
                         provider: &mut dyn Provider,
                         explorer_scope: Option<&ExplorerScope>| {
                            worker.run_next_configured_gateway(
                                &mut store,
                                |store, session| {
                                    if let Some(allowed) = explorer_scope {
                                        if !crate::workspace_tools::explorer_scope_authorized(
                                            store, session, allowed,
                                        )? {
                                            return Err(Error::SessionPolicyUnavailable);
                                        }
                                    }
                                    Ok(provider)
                                },
                                gateway,
                                &super::now_ms,
                                RunOptions {
                                    finalizer: Some(&mut finalizer),
                                    stopping: &stopping,
                                    on_draft: None,
                                },
                                ContextOptions::default(),
                                |_, _| Ok(()),
                            )
                        };
                    let result = match (providers.explorer.as_deref_mut(), scope.as_deref()) {
                        (Some(provider), Some(allowed)) if prefer_explorer => {
                            run(&explorer, &mut explorer_gateway, provider, Some(allowed)).and_then(
                                |outcome| match outcome {
                                    Outcome::Idle if !stopping() => run(
                                        &advisory,
                                        &mut advisory_gateway,
                                        providers.advisory.as_mut(),
                                        None,
                                    ),
                                    _ => Ok(outcome),
                                },
                            )
                        }
                        (Some(provider), Some(allowed)) => run(
                            &advisory,
                            &mut advisory_gateway,
                            providers.advisory.as_mut(),
                            None,
                        )
                        .and_then(|outcome| match outcome {
                            Outcome::Idle if !stopping() => {
                                run(&explorer, &mut explorer_gateway, provider, Some(allowed))
                            }
                            _ => Ok(outcome),
                        }),
                        _ => run(
                            &advisory,
                            &mut advisory_gateway,
                            providers.advisory.as_mut(),
                            None,
                        ),
                    };
                    prefer_explorer = !prefer_explorer;
                    match result {
                        Ok(Outcome::Idle) => thread::park_timeout(Duration::from_millis(125)),
                        Ok(_) => {}
                        Err(error) => {
                            eprintln!("Sub-agent worker stopped a run: {error}");
                            thread::park_timeout(Duration::from_secs(1));
                        }
                    }
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

impl Drop for ChildWorker {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                eprintln!("Sub-agent worker thread stopped unexpectedly");
            }
        }
    }
}
