//! Timing and volume counters for one settled user request, derived from event kinds,
//! timestamps and payloads alone so the same figures can be checked without a store.

use harness_store::EventKind;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Measurements from the request through its settling event.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Trajectory {
    start_ms: i64,
    first_model_output: Option<i64>,
    first_reply: Option<i64>,
    first_tool_call: Option<i64>,
    first_applied_edit: Option<i64>,
    model_calls: u64,
    input_tokens: u64,
    output_tokens: u64,
    cached_input_tokens: u64,
    tool_calls: u64,
    compactions: u64,
    suspensions: BTreeMap<String, u64>,
}

impl Trajectory {
    /// Start measuring from the user request's timestamp.
    pub(crate) fn starting_at(start_ms: i64) -> Self {
        Self {
            start_ms,
            ..Self::default()
        }
    }

    /// Account for one committed event. A suspension's payload is its reason as a JSON
    /// string; every other payload is JSON, or null when it was not JSON.
    pub(crate) fn observe(&mut self, kind: EventKind, at_ms: i64, payload: &Value) {
        let elapsed = at_ms.saturating_sub(self.start_ms);
        match kind {
            EventKind::ModelOutput => self.model_output(elapsed, payload),
            EventKind::ToolIntent => {
                self.tool_calls += 1;
                self.first_tool_call.get_or_insert(elapsed);
            }
            EventKind::ToolResult if payload["state"] == "applied" => {
                self.first_applied_edit.get_or_insert(elapsed);
            }
            EventKind::ContextCompacted => self.compactions += 1,
            EventKind::RunSuspended => {
                let reason = payload.as_str().unwrap_or("unrecorded").to_owned();
                *self.suspensions.entry(reason).or_default() += 1;
            }
            _ => {}
        }
    }

    fn model_output(&mut self, elapsed: i64, payload: &Value) {
        self.model_calls += 1;
        self.first_model_output.get_or_insert(elapsed);
        if carries_reply_text(&payload["content"]) {
            self.first_reply.get_or_insert(elapsed);
        }
        let usage = &payload["usage"];
        self.input_tokens = self
            .input_tokens
            .saturating_add(usage["input_tokens"].as_u64().unwrap_or_default());
        self.output_tokens = self
            .output_tokens
            .saturating_add(usage["output_tokens"].as_u64().unwrap_or_default());
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(usage["cached_input_tokens"].as_u64().unwrap_or_default());
    }

    /// Add the measurements to an assessment object. The caller supplies the settle time
    /// because only it knows which event settled the request.
    pub(crate) fn write_into(&self, target: &mut Map<String, Value>, settle_ms: i64) {
        let fields = json!({
            "first_model_output_ms": self.first_model_output,
            "first_reply_ms": self.first_reply,
            "first_tool_call_ms": self.first_tool_call,
            "first_applied_edit_ms": self.first_applied_edit,
            "settle_ms": settle_ms,
            "model_calls": self.model_calls,
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "cached_input_tokens": self.cached_input_tokens,
            "tool_calls": self.tool_calls,
            "compactions": self.compactions,
            "suspensions": self.suspensions,
        });
        if let Value::Object(fields) = fields {
            target.extend(fields);
        }
    }
}

fn carries_reply_text(content: &Value) -> bool {
    content["finish"] == "reply"
        || content["text"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(content: &Value, usage: &Value) -> Value {
        json!({"content": content, "usage": usage})
    }

    fn render(trajectory: &Trajectory, settle_ms: i64) -> Value {
        let mut target = Map::new();
        trajectory.write_into(&mut target, settle_ms);
        Value::Object(target)
    }

    #[test]
    fn reply_after_a_tool_call_keeps_each_first_time() {
        let mut trajectory = Trajectory::starting_at(1_000);
        let tools = output(
            &json!({"finish": "tools", "calls": []}),
            &json!({"input_tokens": 100, "output_tokens": 10, "cached_input_tokens": 40}),
        );
        let reply = output(
            &json!({"finish": "reply", "text": "Done."}),
            &json!({"input_tokens": 150, "output_tokens": 5, "cached_input_tokens": 90}),
        );
        trajectory.observe(EventKind::ModelOutput, 1_300, &tools);
        trajectory.observe(EventKind::ToolIntent, 1_350, &Value::Null);
        trajectory.observe(EventKind::ToolResult, 1_400, &json!({"state": "applied"}));
        trajectory.observe(EventKind::ModelOutput, 2_000, &reply);

        let report = render(&trajectory, 2_100);

        assert_eq!(report["first_model_output_ms"], 300);
        assert_eq!(report["first_tool_call_ms"], 350);
        assert_eq!(report["first_applied_edit_ms"], 400);
        assert_eq!(report["first_reply_ms"], 1_000);
        assert_eq!(report["settle_ms"], 2_100);
        assert_eq!(report["model_calls"], 2);
        assert_eq!(report["tool_calls"], 1);
        assert_eq!(report["input_tokens"], 250);
        assert_eq!(report["output_tokens"], 15);
        assert_eq!(report["cached_input_tokens"], 130);
    }

    #[test]
    fn a_tool_only_response_is_not_a_reply() {
        let mut trajectory = Trajectory::starting_at(0);
        let tools = output(&json!({"finish": "tools", "calls": []}), &json!({}));
        trajectory.observe(EventKind::ModelOutput, 50, &tools);

        let report = render(&trajectory, 60);

        assert_eq!(report["first_model_output_ms"], 50);
        assert!(report["first_reply_ms"].is_null());
        assert_eq!(report["cached_input_tokens"], 0);
    }

    #[test]
    fn text_in_a_waiting_response_counts_as_visible_reply() {
        let mut trajectory = Trajectory::starting_at(0);
        let waiting = output(
            &json!({"finish": "waiting", "text": "Need a path.", "prerequisite": "path"}),
            &json!({}),
        );
        trajectory.observe(EventKind::ModelOutput, 70, &waiting);

        assert_eq!(render(&trajectory, 80)["first_reply_ms"], 70);
    }

    #[test]
    fn suspensions_and_compactions_are_counted_by_reason() {
        let mut trajectory = Trajectory::starting_at(0);
        trajectory.observe(EventKind::RunSuspended, 10, &json!("model_limit"));
        trajectory.observe(EventKind::ContextCompacted, 20, &Value::Null);
        trajectory.observe(EventKind::RunSuspended, 30, &json!("shutdown_requested"));
        trajectory.observe(EventKind::RunSuspended, 40, &json!("model_limit"));

        let report = render(&trajectory, 50);

        assert_eq!(
            report["suspensions"],
            json!({"model_limit": 2, "shutdown_requested": 1})
        );
        assert_eq!(report["compactions"], 1);
    }
}
