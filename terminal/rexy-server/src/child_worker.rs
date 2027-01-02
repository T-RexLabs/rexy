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

enum Policy {
    Advisory,
    Explorer(Arc<ExplorerScope>),
    Implementation(Arc<crate::implementation::Policy>),
}

struct Role {
    worker: Worker,
    provider: Box<dyn Provider + Send>,
    gateway: Gateway<'static>,
    policy: Policy,
}

impl Role {
    fn new(
        worker: Worker,
        provider: Box<dyn Provider + Send>,
        policy: Policy,
    ) -> Result<Self, harness_runtime::gateway::Error> {
        let mut gateway = Gateway::new();
        let scope = match &policy {
            Policy::Advisory => ClaimScope::Advisory,
            Policy::Explorer(scope) => {
                crate::workspace_tools::register_explorer(&mut gateway, Some(scope))?;
                ClaimScope::Explorer
            }
            Policy::Implementation(policy) => {
                crate::implementation::register(&mut gateway, policy)?;
                ClaimScope::Implementation
            }
        };
        Ok(Self {
            worker: worker.with_claim_scope(scope),
            provider,
            gateway,
            policy,
        })
    }

    fn run(
        &mut self,
        store: &mut Store,
        stopping: &dyn Fn() -> bool,
        timings: Option<&crate::timings::Samples>,
    ) -> Result<Outcome, Error> {
        let mut implementation;
        let finalizer: &mut dyn Finalizer = match &self.policy {
            Policy::Implementation(policy) => {
                implementation = crate::implementation::Reply(policy.clone());
                &mut implementation
            }
            _ => &mut ChildReplyFinalizer,
        };
        // A fresh link per claim keeps a reused worker from attributing a later
        // assignment to its previous parent. Idle polls allocate no link.
        let link = std::cell::OnceCell::<crate::timings::ChildLink>::new();
        let outcome = self.worker.run_next_configured_gateway(
            store,
            |store, session| {
                let allowed = match &self.policy {
                    Policy::Advisory => true,
                    Policy::Explorer(scope) => {
                        crate::workspace_tools::explorer_scope_authorized(store, session, scope)?
                    }
                    Policy::Implementation(policy) => policy.authorizes(store, session)?,
                };
                if !allowed {
                    return Err(Error::SessionPolicyUnavailable);
                }
                if let Some(link) = link.get() {
                    link.bind(store, session);
                }
                Ok(self.provider.as_mut())
            },
            &mut self.gateway,
            &super::now_ms,
            RunOptions {
                finalizer: Some(finalizer),
                stopping,
                on_draft: None,
            },
            ContextOptions::default(),
            |_, gateway| {
                if let Some(samples) = timings.filter(|samples| samples.active()) {
                    link.get_or_init(|| samples.observe_child(gateway));
                } else {
                    gateway.clear_timing_observer();
                }
                Ok(())
            },
        );
        if let Some(link) = link.get() {
            link.finish(!matches!(outcome, Ok(Outcome::Finished)));
        }
        if !matches!(outcome, Ok(Outcome::Idle)) {
            if let Policy::Implementation(policy) = &self.policy {
                policy.release_finished(store);
            }
        }
        outcome
    }
}

// A busy role gets one turn before the others get a chance. Skip idle roles
// in the same pass so an empty queue never delays a ready assignment.
fn run_ready<T>(
    roles: &mut [T],
    mut run: impl FnMut(&mut T) -> Result<Outcome, Error>,
) -> Result<Outcome, Error> {
    for _ in 0..roles.len() {
        let result = run(&mut roles[0]);
        roles.rotate_left(1);
        if !matches!(result, Ok(Outcome::Idle)) {
            return result;
        }
    }
    Ok(Outcome::Idle)
}

impl ChildWorker {
    pub(crate) fn start(
        (worker, explorer): (Worker, Worker),
        timings: Option<crate::timings::Samples>,
        mut store: Store,
        enabled: Arc<AtomicBool>,
        providers: crate::config::SubAgentProviders,
        scope: Option<Arc<ExplorerScope>>,
        implementation: Option<(Worker, Arc<crate::implementation::Policy>)>,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = thread::Builder::new()
            .name("rexy-sub-agent-worker".into())
            .spawn(move || {
                let configure = || {
                    let mut roles = vec![Role::new(worker, providers.advisory, Policy::Advisory)?];
                    if let (Some(provider), Some(scope)) = (providers.explorer, scope) {
                        roles.push(Role::new(explorer, provider, Policy::Explorer(scope))?);
                    }
                    if let (Some(provider), Some((worker, policy))) =
                        (providers.implementation, implementation)
                    {
                        roles.push(Role::new(worker, provider, Policy::Implementation(policy))?);
                    }
                    Ok::<_, harness_runtime::gateway::Error>(roles)
                };
                let mut roles = match configure() {
                    Ok(roles) => roles,
                    Err(error) => {
                        eprintln!("Sub-agent gateway could not start: {error}");
                        return;
                    }
                };
                let stopping = || stopping.load(Ordering::Relaxed);
                while !stopping() {
                    if !enabled.load(Ordering::Relaxed) {
                        thread::park_timeout(Duration::from_millis(125));
                        continue;
                    }
                    match run_ready(&mut roles, |role| {
                        role.run(&mut store, &stopping, timings.as_ref())
                    }) {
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

#[cfg(test)]
mod tests {
    use super::{run_ready, Error, Outcome};

    #[test]
    fn busy_roles_take_turns_and_skip_idle_queues() -> Result<(), Error> {
        let mut roles = ["advisory", "explorer", "implementation"];
        let mut order = Vec::new();
        for _ in 0..6 {
            run_ready(&mut roles, |role| {
                order.push(*role);
                Ok(Outcome::Finished)
            })?;
        }
        assert_eq!(order, ["advisory", "explorer", "implementation"].repeat(2));
        let result = run_ready(&mut roles, |role| {
            Ok(if *role == "explorer" {
                Outcome::Finished
            } else {
                Outcome::Idle
            })
        })?;
        assert_eq!(result, Outcome::Finished);
        assert_eq!(roles[0], "implementation");
        let mut visits = 0;
        assert_eq!(
            run_ready(&mut roles, |_| {
                visits += 1;
                Ok(Outcome::Idle)
            })?,
            Outcome::Idle
        );
        assert_eq!(visits, roles.len());
        Ok(())
    }
}
