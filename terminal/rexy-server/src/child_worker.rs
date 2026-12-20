use harness_runtime::{
    gateway::Gateway,
    model::Provider,
    worker::{Error, Finalizer, Outcome, Worker},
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
        mut store: Store,
        mut provider: Box<dyn Provider + Send>,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = thread::Builder::new()
            .name("rexy-child-worker".into())
            .spawn(move || {
                let worker = worker.with_claim_scope(ClaimScope::Advisory);
                // Only the child's own session history is available. The root
                // gateway, router, memory, and hooks are never installed here.
                let mut gateway = Gateway::new();
                let mut finalizer = ChildReplyFinalizer;
                let stopping = || stopping.load(Ordering::Relaxed);
                while !stopping() {
                    match worker.run_next_until(
                        &mut store,
                        provider.as_mut(),
                        &mut gateway,
                        &super::now_ms,
                        Some(&mut finalizer),
                        &stopping,
                    ) {
                        Ok(Outcome::Idle) => thread::park_timeout(Duration::from_millis(125)),
                        Ok(_) => {}
                        Err(error) => {
                            eprintln!("Child worker stopped a run: {error}");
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
}

impl Drop for ChildWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            if thread.join().is_err() {
                eprintln!("Child worker thread stopped unexpectedly");
            }
        }
    }
}
