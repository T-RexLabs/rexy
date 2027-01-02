//! Optional numeric diagnostics for the conversation loop.

use super::Outcome;
use crate::model::{Content, Request, Response, Usage};
use harness_store::ActionOutcome;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Operations reported without model text, tool parameters or outputs.
#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    /// One provider attempt, including streaming.
    Model,
    /// One compaction provider attempt.
    Summary,
    /// One synchronous adapter execution.
    Tool,
    /// One concurrent adapter execution.
    Read,
    /// A Code Mode program including nested calls.
    Program,
    /// Input preparation, including any nested compaction.
    Context,
    /// Enumerate available capabilities.
    Catalog,
    /// Import pending messages.
    Inbox,
    /// Session setup and provider routing.
    Route,
    /// Memory retrieval and capture.
    Memory,
    /// Model-based task classification.
    Classify,
    /// Record a request, result or response.
    Persist,
    /// Dispatch validation, policy and permission checks.
    Policy,
    /// Wait for a one-time operator decision.
    Permission,
    /// Wait before another provider attempt.
    Retry,
    /// Deferred provider retry.
    Requeue,
    /// A delegated worker activation.
    Child,
}

/// One completed operation. Only the host uses the sequence for local correlation.
pub struct Timing {
    /// Source or model input sequence.
    pub input: i64,
    /// Kind of work that completed.
    pub operation: Operation,
    /// Measured wall time.
    pub elapsed: Duration,
    /// Completion instant, independent of when parallel results are collected.
    pub ended: Instant,
    /// Whether this operation failed.
    pub failed: bool,
    /// Fixed keys and numeric values only.
    pub counts: BTreeMap<&'static str, u64>,
}

impl Timing {
    /// Finish an interval on the monotonic clock.
    #[must_use]
    pub fn new(input: i64, operation: Operation, start: Instant, failed: bool) -> Self {
        let ended = Instant::now();
        Self {
            input,
            operation,
            elapsed: ended.duration_since(start),
            ended,
            failed,
            counts: BTreeMap::new(),
        }
    }

    /// Attach only numeric usage from the completed provider call.
    pub fn usage(&mut self, usage: Usage) {
        self.counts
            .insert("input_tokens", usage.input_tokens.into());
        self.counts
            .insert("output_tokens", usage.output_tokens.into());
        self.counts
            .insert("cached_tokens", usage.cached_input_tokens.into());
        if let Some(write) = usage.cache_write_tokens {
            self.counts.insert("cache_write_tokens", write.into());
        }
        let micros = u64::try_from(self.elapsed.as_micros()).unwrap_or(u64::MAX);
        if micros > 0 {
            self.counts.insert(
                "tokens_per_second",
                u64::from(usage.output_tokens) * 1_000_000 / micros,
            );
        }
    }

    pub(crate) fn model(&mut self, request: &Request, response: Option<&Response>, window: u32) {
        let provider = match request.selection.provider.split(':').next() {
            Some("offline") => 1,
            Some("chatgpt-responses-v2") => 2,
            Some("openai-responses-v2") => 3,
            Some("anthropic-messages-v2") => 4,
            _ => 0,
        };
        let mut parts = request.selection.model.split(['-', '.']);
        let family = match (parts.next(), parts.next()) {
            (Some("gpt"), Some("6")) => 6,
            (Some("gpt"), Some("5")) => 5,
            (Some("gpt"), Some("4" | "4o")) => 4,
            (Some("claude"), _) => 1,
            _ => 0,
        };
        self.counts.insert("provider_kind", provider);
        self.counts.insert("model_family", family);
        self.counts.insert("context_window", window.into());
        self.counts.insert(
            "tools_offered",
            (request.turn_tools.len() + request.tools.len()) as u64,
        );
        let mut bytes = 0;
        let mut truncated = 0;
        for message in &request.messages {
            if message.kind == "tool_result" {
                bytes += message.text.len() as u64;
                truncated += u64::from(message.truncated);
            }
        }
        self.counts.insert("context_tool_bytes", bytes);
        self.counts.insert("truncated_results", truncated);
        let Some(response) = response else { return };
        self.usage(response.usage);
        let requested = match &response.content {
            Content::Tools { calls } => calls.len(),
            Content::TurnTools { calls } | Content::Work { calls, .. } => calls.len(),
            _ => 0,
        };
        self.counts.insert("tools_requested", requested as u64);
        if let Some(trace) = &response.cache_trace {
            // Older usage records default missing counts to zero. A live
            // Responses span must distinguish an omission from a cache miss.
            self.counts
                .insert("cache_read_reports", u64::from(trace.cache_read_reported));
            if !trace.cache_read_reported {
                self.counts.remove("cached_tokens");
            }
            self.counts.insert("wire_bytes", trace.wire_bytes as u64);
            self.counts.insert("input_items", trace.input_items as u64);
            if trace.previous_items > 0 {
                self.counts
                    .insert("previous_items", trace.previous_items as u64);
                self.counts
                    .insert("matching_items", trace.matching_items as u64);
                self.counts
                    .insert("same_configuration", u64::from(trace.same_configuration));
            }
            for (key, value) in [
                ("first_event_ms", trace.first_event_ms),
                ("first_delta_ms", trace.first_delta_ms),
                ("reasoning_tokens", trace.reasoning_tokens),
            ] {
                if let Some(n) = value {
                    self.counts.insert(key, n);
                }
            }
        }
    }

    pub(crate) fn dispatch_delay(&mut self, queued: Option<Instant>) {
        if let Some(queued) = queued {
            let delay = self
                .ended
                .saturating_duration_since(queued)
                .saturating_sub(self.elapsed);
            self.counts.insert(
                "dispatch_us",
                u64::try_from(delay.as_micros()).unwrap_or(u64::MAX),
            );
        }
    }

    pub(crate) fn tool(&mut self, name: &str, bytes: usize, nested: bool) {
        self.counts.insert("tool_kind", tool_kind(name));
        self.counts.insert("argument_bytes", bytes as u64);
        self.counts.insert("nested", nested.into());
    }
}

// Stable categories. Never forward dynamic adapter names, provider revisions or model IDs.
fn tool_kind(name: &str) -> u64 {
    match name {
        "workspace.read" => 1,
        "workspace.list" => 2,
        "workspace.search" => 3,
        "workspace.git" => 4,
        "workspace.edit" | "workspace.replace" | "workspace.apply_patch" => 5,
        "workspace.command" | "workspace.command_result" | "workspace.command_stop" => 6,
        "web.search" => 7,
        "web.fetch" => 8,
        "library.query" => 9,
        "library.write" => 10,
        "knowledge.find" | "knowledge.search" | "knowledge.open" | "knowledge.list"
        | "knowledge.read" | "knowledge.discover" | "knowledge.outline" => 11,
        "knowledge.save" | "knowledge.edit" | "knowledge.init" => 12,
        "session.tool_result" => 13,
        "ask_user" => 14,
        "program" => 15,
        "subagent.spawn" | "subagent.explore" => 16,
        "subagent.wait" | "subagent.steer" | "subagent.cancel" => 17,
        "external.read" => 18,
        "external.replace" => 19,
        _ => 0,
    }
}

pub(super) type Observer = Arc<dyn Fn(&str, Timing) + Send + Sync>;

#[derive(Default, Clone)]
pub(crate) struct Timings(pub(super) Option<Observer>);

impl Timings {
    pub(crate) fn start(&self) -> Option<Instant> {
        self.0.as_ref().map(|_| Instant::now())
    }

    pub(crate) fn report(&self, session: &str, sample: Timing) {
        if let Some(observer) = &self.0 {
            observer(session, sample);
        }
    }

    pub(crate) fn finish(
        &self,
        session: &str,
        input: i64,
        operation: Operation,
        start: Option<Instant>,
        failed: bool,
    ) {
        if let Some(start) = start {
            self.report(session, Timing::new(input, operation, start, failed));
        }
    }

    pub(crate) fn execute(
        &self,
        input: i64,
        operation: Operation,
        call: impl FnOnce() -> Outcome,
    ) -> (Outcome, Option<Timing>) {
        let start = self.start();
        let result = call();
        let sample = start.map(|start| {
            Timing::new(
                input,
                operation,
                start,
                !matches!(result, Outcome::Succeeded(_)),
            )
        });
        (result, sample)
    }

    pub(crate) fn result(
        &self,
        session: &str,
        sample: Option<Timing>,
        bytes: usize,
        record: ActionOutcome<'_>,
    ) {
        if let Some(mut sample) = sample {
            let saved = match record {
                ActionOutcome::Succeeded(b)
                | ActionOutcome::Failed(b)
                | ActionOutcome::Unknown(b) => b.len(),
            };
            sample.failed = !matches!(record, ActionOutcome::Succeeded(_));
            sample.counts.insert("result_bytes", bytes as u64);
            sample.counts.insert("saved_bytes", saved as u64);
            self.report(session, sample);
        }
    }
}
