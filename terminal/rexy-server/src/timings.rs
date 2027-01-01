//! Best-effort transport on the private desktop pipe. No network or durable writes.
use harness_runtime::gateway::{Operation, Timing};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Default)]
pub(crate) struct Samples(Arc<Mutex<HashMap<String, Observation>>>);

struct Observation {
    touched: Instant,
    samples: Vec<(Timing, Duration)>,
}

impl Samples {
    pub(crate) fn record(&self, session: &str, call: Timing) {
        let Ok(end) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return;
        };
        // Serialize only in-memory updates. Concurrent reads can finish together.
        let Ok(mut active) = self.0.lock() else {
            return;
        };
        let Some(slot) = active.get_mut(session) else {
            return;
        };
        if slot.samples.len() >= 128 || slot.touched.elapsed() > Duration::from_secs(1800) {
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
        if finish {
            active.remove(session);
        }
        drop(active);
        Value::Array(
            rows.into_iter()
                .map(|(call, end)| {
                    let operation = match call.operation {
                        Operation::Model => "model",
                        Operation::Summary => "summary",
                        Operation::Tool => "tool",
                        Operation::Read => "read",
                        Operation::Program => "program",
                    };
                    json!({
                        "input": call.input, "operation": operation, "failed": call.failed,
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
    }
}
