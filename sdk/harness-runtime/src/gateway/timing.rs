//! Optional host timings for the continuous conversation loop.

use super::Outcome;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Operations reported without any model text, tool parameters or outputs.
#[derive(Clone, Copy, Debug)]
pub enum Operation {
    /// One attempt to call the selected model, including streaming.
    Model,
    /// One context compaction call before the next model input.
    Summary,
    /// One synchronous turn adapter.
    Tool,
    /// One read on a concurrent adapter thread.
    Read,
    /// One tool program, including any nested calls.
    Program,
}

/// A completed operation. The sequence identifies its input within the session.
pub struct Timing {
    /// Model input sequence, or the latest source sequence when preparing a summary.
    pub input: i64,
    /// Kind of work that completed.
    pub operation: Operation,
    /// Wall time measured by a monotonic clock.
    pub elapsed: Duration,
    /// Whether the provider or adapter returned an error or unknown outcome.
    pub failed: bool,
}

pub(super) type Observer = Arc<dyn Fn(&str, Timing) + Send + Sync>;

#[derive(Default)]
pub(crate) struct Timings(pub(super) Option<Observer>);

impl Timings {
    pub(crate) fn start(&self) -> Option<Instant> {
        self.0.as_ref().map(|_| Instant::now())
    }

    pub(crate) fn finish(
        &self,
        session: &str,
        input: i64,
        operation: Operation,
        start: Option<Instant>,
        failed: bool,
    ) {
        if let (Some(observer), Some(start)) = (&self.0, start) {
            observer(
                session,
                Timing {
                    input,
                    operation,
                    elapsed: start.elapsed(),
                    failed,
                },
            );
        }
    }

    pub(crate) fn tool(
        &self,
        session: &str,
        input: i64,
        operation: Operation,
        call: impl FnOnce() -> Outcome,
    ) -> Outcome {
        let start = self.start();
        let result = call();
        self.finish(
            session,
            input,
            operation,
            start,
            !matches!(result, Outcome::Succeeded(_)),
        );
        result
    }
}
