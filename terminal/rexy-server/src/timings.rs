//! Best-effort transport on the private desktop pipe. No network or durable writes.
use harness_runtime::gateway::{Gateway, Operation, Timing};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Default)]
pub(crate) struct Samples(Arc<Mutex<HashMap<String, Observation>>>);

struct Observation {
    touched: Instant,
    samples: Vec<(Timing, Duration)>,
    dropped: usize,
}

pub(crate) struct ChildLink {
    samples: Samples,
    start: Instant,
    owner: Arc<std::sync::OnceLock<(String, i64)>>,
}

impl ChildLink {
    pub(crate) fn bind(&self, store: &harness_store::Store, session: &str) {
        if let Ok(Some(parent)) = store.delegating_message(session) {
            let _ = self.owner.set(parent);
        }
    }

    pub(crate) fn finish(&self, failed: bool) {
        if let Some((parent, source)) = self.owner.get() {
            self.samples.record(
                parent,
                Timing::new(*source, Operation::Child, self.start, failed),
            );
        }
    }
}

impl Samples {
    pub(crate) fn active(&self) -> bool {
        self.0.lock().is_ok_and(|active| !active.is_empty())
    }

    pub(crate) fn observe(&self, session: &str, gateway: &mut Gateway<'_>) {
        if self
            .0
            .lock()
            .is_ok_and(|active| active.contains_key(session))
        {
            let samples = self.clone();
            gateway.set_timing_observer(move |session, call| samples.record(session, call));
        } else {
            gateway.clear_timing_observer();
        }
    }

    pub(crate) fn observe_child(&self, gateway: &mut Gateway<'_>) -> ChildLink {
        let link = ChildLink {
            samples: self.clone(),
            start: Instant::now(),
            owner: Arc::default(),
        };
        let owner = link.owner.clone();
        let samples = self.clone();
        gateway.set_timing_observer(move |_, mut call| {
            if let Some((session, source)) = owner.get() {
                call.input = *source;
                call.counts.insert("delegated", 1);
                samples.record(session, call);
            }
        });
        link
    }

    pub(crate) fn record(&self, session: &str, call: Timing) {
        let Ok(end) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return;
        };
        let end = end.saturating_sub(call.ended.elapsed());
        // Serialize only in-memory updates. Concurrent reads can finish together.
        let Ok(mut active) = self.0.lock() else {
            return;
        };
        let Some(slot) = active.get_mut(session) else {
            return;
        };
        if slot.samples.len() >= 128 || slot.touched.elapsed() > Duration::from_secs(1800) {
            slot.dropped = slot.dropped.saturating_add(1);
            return;
        }
        slot.samples.push((call, end));
    }

    pub(crate) fn take(&self, session: &str, through: i64, finish: bool) -> Value {
        let Ok(mut active) = self.0.lock() else {
            return json!([]);
        };
        if through == 0 && !finish {
            active.retain(|_, entry| entry.touched.elapsed() < Duration::from_secs(1800));
            if active.len() < 32 {
                active
                    .entry(session.to_owned())
                    .or_insert_with(|| Observation {
                        touched: Instant::now(),
                        samples: Vec::new(),
                        dropped: 0,
                    });
            }
        }
        let Some(slot) = active.get_mut(session) else {
            return json!([]);
        };
        slot.touched = Instant::now();
        let mut rows = Vec::new();
        let mut later = Vec::new();
        for sample in slot.samples.drain(..) {
            if sample.0.input > through {
                later.push(sample);
            } else {
                rows.push(sample);
            }
        }
        slot.samples = later;
        if slot.dropped > 0 {
            if let Some((last, _)) = rows.last_mut() {
                last.counts
                    .insert("samples_dropped", std::mem::take(&mut slot.dropped) as u64);
            }
        }
        if finish {
            active.remove(session);
        }
        drop(active);
        Value::Array(
            rows.into_iter()
                .map(|(call, end)| {
                    json!({
                        "input": call.input, "operation": call.operation, "counts": call.counts, "failed": call.failed,
                        "end": end.as_nanos(), "duration": call.elapsed.as_nanos()
                    })
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(input: i64) -> Timing {
        Timing {
            input,
            operation: Operation::Model,
            elapsed: Duration::from_micros(42),
            ended: Instant::now(),
            counts: std::collections::BTreeMap::new(),
            failed: false,
        }
    }

    #[test]
    fn only_observed_sessions_report_once_within_the_cursor() {
        let samples = Samples::default();
        samples.record("private", model(1));
        samples.take("private", 0, false);
        samples.record("private", model(3));
        samples.record("private", model(7));
        assert_eq!(samples.take("other", 9, false), json!([]));
        assert_eq!(samples.take("private", 2, false), json!([]));
        let result = samples.take("private", 3, false);
        assert_eq!(result[0]["duration"], 42000);
        assert_eq!(result[0]["operation"], "model");
        assert!(!result.to_string().contains("private"));
        assert_eq!(samples.take("private", 3, false), json!([]));
        assert_eq!(samples.take("private", 7, true)[0]["input"], 7);
        samples.record("private", model(8));
        assert_eq!(samples.take("private", 9, false), json!([]));
    }

    #[test]
    fn slow_consumer_cannot_grow_the_buffer() {
        let samples = Samples::default();
        samples.take("chat", 0, false);
        for i in 1..=150 {
            samples.record("chat", model(i));
        }
        let result = samples.take("chat", 150, true);
        assert_eq!(result.as_array().map(Vec::len), Some(128));
        assert_eq!(result[127]["counts"]["samples_dropped"], 22);
    }
}
