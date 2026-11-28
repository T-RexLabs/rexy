//! Dispatches verification to collectors registered by the host.

use crate::worker::{Error, Finalizer};
use harness_store::{
    verification::{self, Collector, CollectorId, Coordinator, Observation, Registry, Subject},
    ContractPin, Lease, Store,
};
use std::time::Duration;

/// Verifies ready goals using the collector pinned by each approved contract.
pub struct ContractFinalizer<'a> {
    registry: &'a Registry,
    checker_timeout: Duration,
    collectors: Vec<(CollectorId, Box<dyn Collector + 'a>)>,
}

impl<'a> ContractFinalizer<'a> {
    /// Creates a host finalizer with a limit for each checker process.
    #[must_use]
    pub fn new(registry: &'a Registry, checker_timeout: Duration) -> Self {
        Self {
            registry,
            checker_timeout,
            collectors: Vec::new(),
        }
    }

    /// Registers a trusted collector by its name and revision.
    ///
    /// # Errors
    ///
    /// Rejects an empty or already registered identity.
    pub fn register(&mut self, collector: impl Collector + 'a) -> Result<(), &'static str> {
        let identity = collector.identity();
        if identity.id.trim().is_empty() || identity.version.trim().is_empty() {
            return Err("invalid_collector_identity");
        }
        if self
            .collectors
            .iter()
            .any(|(registered, _)| *registered == identity)
        {
            return Err("duplicate_collector_identity");
        }
        self.collectors.push((identity, Box::new(collector)));
        Ok(())
    }
}

impl Finalizer for ContractFinalizer<'_> {
    fn finish(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        clock: &dyn Fn() -> i64,
        deadline_ms: i64,
    ) -> Result<bool, Error> {
        for id in store.pending_verifications(lease.session())? {
            let Ok(remaining) = u64::try_from(deadline_ms.saturating_sub(clock())) else {
                return Ok(false);
            };
            if remaining == 0 {
                return Ok(false);
            }
            let goal = store
                .goal(id)?
                .ok_or(harness_store::Error::GoalUnavailable)?;
            let pin = ContractPin {
                id: &goal.contract_id,
                digest: &goal.contract_digest,
            };
            let identity = self.registry.contract_for_pin(pin).map_or_else(
                || CollectorId {
                    id: String::new(),
                    version: String::new(),
                },
                |contract| contract.collector.clone(),
            );
            let mut unavailable = Unavailable(identity.clone());
            let collector = self
                .collectors
                .iter_mut()
                .find(|(registered, _)| *registered == identity)
                .map_or(&mut unavailable as &mut dyn Collector, |(_, collector)| {
                    collector.as_mut()
                });
            let timeout = self.checker_timeout.min(Duration::from_millis(remaining));
            match Coordinator::new(self.registry, timeout)
                .verify(store, lease, id, collector, clock)
            {
                Ok(_) => {}
                Err(verification::Error::Store(harness_store::Error::GoalInactive)) => {
                    store.finish_cancellations(lease, clock())?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(true)
    }
}

struct Unavailable(CollectorId);

impl Collector for Unavailable {
    fn identity(&self) -> CollectorId {
        self.0.clone()
    }

    fn observe(&mut self, _: &Subject<'_>) -> Result<Observation, &'static str> {
        Err("collector_unavailable")
    }

    fn current_revision(&mut self, _: &Subject<'_>) -> Result<String, &'static str> {
        Err("collector_unavailable")
    }
}
