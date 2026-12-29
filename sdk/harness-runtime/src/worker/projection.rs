use crate::model::{Message, Provider, Request};
use harness_store::{ContextRecord, ToolObservation};
use std::fmt::Write as _;

/// Largest reply requested in interactive work, even from a model that allows more.
const INTERACTIVE_OUTPUT_CAP: u32 = 32_000;
/// Reply size assumed for a model whose limit is unknown.
const UNKNOWN_MODEL_OUTPUT: u32 = 16_384;
pub(super) const PROGRESS_BYTES: usize = 2_400;
pub(super) const HISTORY_INDEX_BYTES: usize = 3_200;
const PROGRESS_KIND: &str = "tool_progress";
const HISTORY_KIND: &str = "tool_history";

pub(super) fn tool_history(
    sequence: i64,
    observations: &[ToolObservation],
    cap: usize,
) -> Option<Message> {
    let heading = "Saved tool results from this session. Retrieve relevant output with session.tool_result and its sequence before repeating work. Check the live source when current state matters.\n";
    let mut text = heading.to_owned();
    let mut clipped = false;
    for observation in observations {
        let arguments = String::from_utf8_lossy(&observation.arguments);
        let suffix = if observation.arguments_clipped {
            "…"
        } else {
            ""
        };
        let line = format!(
            "{} {} ({}) {}{suffix}\n",
            observation.sequence, observation.tool, observation.state, arguments
        );
        if text.len() + line.len() > cap {
            clipped = true;
            continue;
        }
        text.push_str(&line);
    }
    (text.len() > heading.len()).then_some(Message {
        sequence,
        kind: HISTORY_KIND.to_owned(),
        goal_id: None,
        text,
        truncated: clipped,
        action_id: None,
        action_state: None,
    })
}

/// How the worker decides a model's context window and reply size.
#[derive(Clone, Copy, Default)]
pub struct WindowPolicy {
    /// Operator cap on one request; a smaller model window still wins.
    pub(super) cap: Option<u32>,
    /// Window to assume when the provider does not report one.
    pub(super) unknown_window: Option<u32>,
    /// Reply limit to assume when the provider does not report one.
    pub(super) unknown_output: Option<u32>,
}

impl WindowPolicy {
    /// The window to budget against, or `None` when nothing bounds it.
    pub(super) fn window(self, provider: &dyn Provider) -> Option<u32> {
        self.window_for(provider.context_window())
    }

    fn window_for(self, reported: Option<u32>) -> Option<u32> {
        self.cap
            .into_iter()
            .chain(reported.or(self.unknown_window))
            .min()
    }

    /// Effective total window of a continuous request, including the reply.
    #[must_use]
    pub fn effective_window(self, reported: Option<u32>) -> u32 {
        self.window_for(reported).unwrap_or(32_768)
    }

    fn model_output(self, provider: &dyn Provider) -> Option<u32> {
        provider.max_output_tokens().or(self.unknown_output)
    }

    /// Reply tokens a request asks for before the window is considered: the
    /// model limit up to the interactive cap, or a conservative size for an
    /// unknown model.
    pub(super) fn reply_limit(self, provider: &dyn Provider) -> u32 {
        self.model_output(provider)
            .map_or(UNKNOWN_MODEL_OUTPUT, |limit| {
                limit.min(INTERACTIVE_OUTPUT_CAP)
            })
    }

    /// Reply tokens to request first, never above a quarter of the window.
    pub(super) fn output_cap(self, provider: &dyn Provider, window: u32) -> u32 {
        self.reply_limit(provider).min((window / 4).max(1))
    }

    /// Reply tokens for the retry after a reply hit its limit. It exceeds the
    /// first request whenever the window leaves room: the model limit when
    /// known, otherwise double, and up to half the window.
    pub(super) fn retry_output_cap(self, provider: &dyn Provider, window: u32) -> u32 {
        let first = self.output_cap(provider, window);
        self.model_output(provider)
            .unwrap_or_else(|| first.saturating_mul(2))
            .max(first)
            .min((window / 2).max(1))
    }
}

pub(super) struct Budget {
    pub run_tokens: u32,
    pub remaining: u32,
    pub window: WindowPolicy,
}

impl Budget {
    /// Fits a new request within a full run first, then checks the current run.
    pub fn fit(
        &self,
        provider: &dyn Provider,
        request: &mut Request,
        required: &[i64],
        conversation: &[i64],
        progress: &[ContextRecord],
        progress_bytes: usize,
    ) -> Result<(), &'static str> {
        let context = self.context_limit(provider);
        let full = context.min(self.run_tokens);
        let reserve = (full / 8).clamp(1, 1_024);
        let reply_limit = self.window.reply_limit(provider);
        loop {
            let estimate = provider.estimate_input_tokens(request);
            let input = estimate.unwrap_or(0);
            if input.saturating_add(reserve) <= full {
                let output = context.min(self.remaining).saturating_sub(input);
                if output < reserve && estimate.is_some() {
                    return Err("token_limit");
                }
                request.max_output_tokens = output.min(reply_limit);
                return Ok(());
            }
            let removed = request
                .messages
                .iter()
                .enumerate()
                .filter(|(_, message)| {
                    message.kind != PROGRESS_KIND
                        && !required.contains(&message.sequence)
                        && message.kind != "model_triage"
                })
                .min_by_key(|(_, message)| {
                    message.kind == HISTORY_KIND || conversation.contains(&message.sequence)
                })
                .map(|(index, _)| index);
            if let Some(index) = removed {
                request.messages.remove(index);
                add_progress(&mut request.messages, progress, progress_bytes);
                continue;
            }
            let len = request.messages.len();
            request
                .messages
                .retain(|message| message.kind != PROGRESS_KIND);
            if request.messages.len() == len {
                return Err(self.limit_reason(context));
            }
        }
    }

    /// Tests a recorded request without changing the contents that were saved.
    pub fn check_replay(
        &self,
        provider: &dyn Provider,
        request: &Request,
    ) -> Result<(), &'static str> {
        let context = self.context_limit(provider);
        let input = provider.estimate_input_tokens(request).unwrap_or(0);
        let needed = input.saturating_add(request.max_output_tokens);
        if needed > context.min(self.run_tokens) {
            return Err(self.limit_reason(context));
        }
        if needed > self.remaining {
            return Err("token_limit");
        }
        Ok(())
    }

    fn context_limit(&self, provider: &dyn Provider) -> u32 {
        self.window.window(provider).unwrap_or(u32::MAX)
    }

    fn limit_reason(&self, context: u32) -> &'static str {
        if context <= self.run_tokens {
            "model_context_limit"
        } else {
            "model_request_budget"
        }
    }
}

pub(super) fn cap_history(
    records: &mut Vec<ContextRecord>,
    conversation: &[i64],
    mut remaining: usize,
) {
    records.sort_unstable_by_key(|record| {
        std::cmp::Reverse((conversation.contains(&record.sequence), record.sequence))
    });
    records.retain(|item| {
        if item.delivery {
            return true;
        }
        let Some(available) = remaining.checked_sub(item.bytes.len()) else {
            return false;
        };
        remaining = available;
        true
    });
    records.sort_unstable_by_key(|record| record.sequence);
}

pub(super) fn add_progress(messages: &mut Vec<Message>, progress: &[ContextRecord], cap: usize) {
    messages.retain(|message| message.kind != PROGRESS_KIND);
    let omitted: Vec<_> = progress
        .iter()
        .filter(|record| {
            messages
                .iter()
                .all(|message| message.kind == HISTORY_KIND || message.sequence != record.sequence)
        })
        .collect();
    let Some(first) = omitted.first() else {
        return;
    };
    let heading = "Earlier tool outcomes. Excerpts refer to saved session events.\n";
    let mut text = heading.to_owned();
    for item in omitted
        .iter()
        .take(4)
        .chain(omitted.iter().skip(4.max(omitted.len().saturating_sub(4))))
    {
        let excerpt = String::from_utf8_lossy(&item.bytes);
        let state = item.action_state.as_deref().unwrap_or(&item.kind);
        let line = format!(
            "Event {} ({state}): {}{}",
            item.sequence,
            excerpt,
            if item.truncated { "…" } else { "" }
        );
        if text.len().saturating_add(line.len()).saturating_add(1) <= cap {
            let _ = writeln!(text, "{line}");
        }
    }
    if text.len() == heading.len() {
        return;
    }
    let index = messages.partition_point(|message| message.sequence < first.sequence);
    messages.insert(
        index,
        Message {
            sequence: first.sequence,
            kind: PROGRESS_KIND.to_owned(),
            goal_id: None,
            text,
            truncated: true,
            action_id: None,
            action_state: None,
        },
    );
}

pub(super) fn delivery(kind: &str) -> bool {
    matches!(
        kind,
        "request" | "message" | "user_answer" | "timer" | "goal_retry" | "child_result"
    )
}
