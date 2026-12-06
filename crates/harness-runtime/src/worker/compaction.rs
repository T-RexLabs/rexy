//! Shrinks a long conversation in two stages before the provider's window fills.
//!
//! Clearing replaces the text of old tool results with a stub and keeps the request
//! shape. Summarizing asks the model to write the earlier conversation down and
//! replaces the summarized records with that text. The durable event log keeps every
//! record; only the request the model receives shrinks.

use super::conversation::{compact, estimate, fits_window, note, Mode};
use super::work::WORK_STATE;
use super::{Error, Run};
use crate::model::{Content, Message, Request, Response};
use serde::Deserialize;
use std::{collections::HashMap, time::Duration};

/// Kind of the model-written summary that stands in for summarized records.
pub(super) const CONVERSATION_SUMMARY: &str = "conversation_summary";
/// Kind of the instruction that asks the model for a summary.
pub(crate) const SUMMARY_REQUEST: &str = "context_summary_request";
const EXCERPT_SUMMARY: &str = "context_summary";
const STUB_PREFIX: &str = "[output cleared to save context";
const FILES_LABEL: &str = "Files touched: ";

/// Share of the usable window at which old tool results are cleared.
const CLEAR_START_PERCENT: u32 = 60;
/// Share of the usable window that clearing aims for.
const CLEAR_TARGET_PERCENT: u32 = 40;
/// Share of the usable window at which the model summarizes the conversation.
const SUMMARY_PERCENT: u32 = 85;
/// Most recent tool results that stay in full, within their share of the window.
const KEEP_RECENT_RESULTS: usize = 8;
/// Fewest recent tool results that stay in full whatever their size.
const KEEP_MINIMUM_RESULTS: usize = 2;
/// Share of the usable window the recent results may take. Without it a small
/// window could never reach the clearing target and would clear on every turn,
/// which rewrites the cached prefix each time.
const RECENT_RESULTS_PERCENT: u32 = 25;
/// Tokens of the most recent records that stay verbatim after a summary.
const RECENT_TOKENS: u32 = 20_000;
/// Largest summary the model is asked to write.
const SUMMARY_OUTPUT_TOKENS: u32 = 8_192;
/// Most file paths carried in a summary.
const FILE_LIMIT: usize = 40;

const INSTRUCTION: &str = "Your next reply is not a work step. Do not call tools. Write a summary of the conversation so far that you can continue from after the earlier records are removed. Cover: the user's goals and constraints; decisions and why; findings with file paths and the sequence numbers of the records that hold them; what is done and the current state; unresolved problems; next steps. Name saved results by sequence so they can be fetched with session.tool_result. The most recent records stay in context verbatim, so spend your words on what came before them. Reply with the summary text only.";

/// The strongest way a request was shrunk, ordered by how much it replaced.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, serde::Serialize,
)]
#[serde(rename_all = "snake_case")]
pub(super) enum CheckpointKind {
    /// Old tool results became stubs.
    Clearing,
    /// Older records became excerpts. Checkpoints saved before kinds existed are this kind.
    #[default]
    Excerpt,
    /// The model summarized the earlier conversation.
    Summary,
}

/// What shrinking a request changed, saved with the checkpoint.
pub(super) struct Compaction {
    /// Last record the checkpoint covers; its cursor is set where it is saved.
    pub(super) through: i64,
    pub(super) kind: CheckpointKind,
    /// The model response that produced the summary.
    pub(super) summary: Option<Response>,
    /// Why a summary was not written when one was due.
    pub(super) fallback: Option<&'static str>,
}

impl Compaction {
    /// Records that a stage ran, keeping the strongest kind seen so far.
    fn record(slot: &mut Option<Self>, kind: CheckpointKind) -> &mut Self {
        let compaction = slot.get_or_insert(Self {
            through: 0,
            kind,
            summary: None,
            fallback: None,
        });
        compaction.kind = compaction.kind.max(kind);
        compaction
    }
}

enum Summarized {
    Nothing,
    Written(Response),
    Failed(&'static str),
}

fn percent(tokens: u32, share: u32) -> u32 {
    u32::try_from(u64::from(tokens) * u64::from(share) / 100).unwrap_or(u32::MAX)
}

fn usable(window: u32, request: &Request) -> u32 {
    window.saturating_sub(request.max_output_tokens)
}

fn tokens_of(bytes: usize) -> u32 {
    u32::try_from(bytes.saturating_mul(4).div_ceil(13)).unwrap_or(u32::MAX)
}

#[derive(Deserialize)]
struct SavedIntent {
    name: String,
    #[serde(default)]
    arguments: String,
}

fn tool_names(messages: &[Message]) -> HashMap<&str, String> {
    messages
        .iter()
        .filter(|message| message.kind == "tool_intent")
        .filter_map(|message| {
            let id = message.action_id.as_deref()?;
            let intent: SavedIntent = serde_json::from_str(&message.text).ok()?;
            Some((id, intent.name))
        })
        .collect()
}

fn stub(message: &Message, tool: Option<&String>) -> String {
    let name = tool.map_or("tool", String::as_str);
    format!(
        "{STUB_PREFIX}: {name} result #{seq}. Retrieve it with session.tool_result and sequence {seq} if it is needed again.]",
        seq = message.sequence
    )
}

/// Counts the newest results that stay in full: at most `KEEP_RECENT_RESULTS`,
/// within `budget` tokens, and never fewer than `KEEP_MINIMUM_RESULTS`.
fn recent_results(messages: &[Message], results: &[usize], budget: u32) -> usize {
    let mut spent = 0_u32;
    let mut kept = 0;
    for &index in results.iter().rev().take(KEEP_RECENT_RESULTS) {
        spent = spent.saturating_add(tokens_of(messages[index].text.len()));
        if kept >= KEEP_MINIMUM_RESULTS && spent > budget {
            break;
        }
        kept += 1;
    }
    kept
}

/// Replaces the text of the oldest clearable tool results until `free` tokens are
/// saved. The most recent results, protected records and results already cleared
/// stay as they are. Returns whether anything changed.
pub(super) fn clear_old_results(
    messages: &mut [Message],
    protected: &[i64],
    free: u32,
    recent_budget: u32,
) -> bool {
    let names = tool_names(messages);
    let results: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.kind == "tool_result")
        .map(|(index, _)| index)
        .collect();
    let older = results.len() - recent_results(messages, &results, recent_budget);
    let mut freed = 0_u32;
    let mut stubs = Vec::new();
    for &index in &results[..older] {
        if freed >= free {
            break;
        }
        let message = &messages[index];
        if protected.contains(&message.sequence) || message.text.starts_with(STUB_PREFIX) {
            continue;
        }
        let text = stub(
            message,
            message.action_id.as_deref().and_then(|id| names.get(id)),
        );
        let Some(saved) = message
            .text
            .len()
            .checked_sub(text.len())
            .filter(|bytes| *bytes > 0)
        else {
            continue;
        };
        freed = freed.saturating_add(tokens_of(saved));
        stubs.push((index, text));
    }
    let changed = !stubs.is_empty();
    for (index, text) in stubs {
        messages[index].text = text;
        messages[index].truncated = false;
    }
    changed
}

/// Splits a request into the records a summary replaces and the records that stay
/// verbatim: protected records and the newest records within `budget` tokens.
/// A tool call and its result stay together.
fn split_recent(
    messages: &[Message],
    protected: &[i64],
    budget: u32,
) -> (Vec<Message>, Vec<Message>) {
    let mut keep = vec![false; messages.len()];
    let mut remaining = budget;
    let mut exhausted = false;
    for (index, message) in messages.iter().enumerate().rev() {
        let summary = message.kind == EXCERPT_SUMMARY || message.kind == CONVERSATION_SUMMARY;
        let cost = tokens_of(message.text.len());
        if message.kind == WORK_STATE || (!summary && protected.contains(&message.sequence)) {
            keep[index] = true;
        } else if !summary && !exhausted && cost <= remaining {
            keep[index] = true;
            remaining -= cost;
        } else if !summary {
            exhausted = true;
        }
    }
    let kept_actions: Vec<&str> = messages
        .iter()
        .zip(&keep)
        .filter(|(_, kept)| **kept)
        .filter_map(|(message, _)| message.action_id.as_deref())
        .collect();
    let pairs: Vec<bool> = messages
        .iter()
        .map(|message| {
            message
                .action_id
                .as_deref()
                .is_some_and(|id| kept_actions.contains(&id))
        })
        .collect();
    let mut older = Vec::new();
    let mut recent = Vec::new();
    for ((message, kept), paired) in messages.iter().zip(keep).zip(pairs) {
        if kept || paired {
            recent.push(message.clone());
        } else {
            older.push(message.clone());
        }
    }
    (older, recent)
}

fn files_in_arguments(arguments: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(arguments) else {
        return Vec::new();
    };
    let mut files: Vec<String> = ["path", "file"]
        .into_iter()
        .filter_map(|key| value[key].as_str().map(str::to_owned))
        .collect();
    if let Some(paths) = value["paths"].as_array() {
        files.extend(
            paths
                .iter()
                .filter_map(|path| path.as_str().map(str::to_owned)),
        );
    }
    files
}

fn files_in_record(message: &Message) -> Vec<String> {
    if message.kind == CONVERSATION_SUMMARY {
        return message
            .text
            .lines()
            .find_map(|line| line.strip_prefix(FILES_LABEL))
            .map(|list| list.split(", ").map(str::to_owned).collect())
            .unwrap_or_default();
    }
    if message.kind == "tool_intent" {
        return serde_json::from_str::<SavedIntent>(&message.text)
            .map(|intent| files_in_arguments(&intent.arguments))
            .unwrap_or_default();
    }
    Vec::new()
}

/// Paths the summarized records touched, the most recently used last, cut to the
/// newest. Paths from an earlier summary carry forward.
fn touched_files(older: &[Message]) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for file in older.iter().flat_map(files_in_record) {
        files.retain(|seen| *seen != file);
        files.push(file);
    }
    let skip = files.len().saturating_sub(FILE_LIMIT);
    files.split_off(skip)
}

fn summary_message(older: &[Message], text: &str) -> Message {
    let through = older
        .iter()
        .map(|message| message.sequence)
        .max()
        .unwrap_or_default();
    let mut body = format!(
        "Summary of the earlier conversation through #{through}, written by the model. The records it covers stay saved in the session; fetch saved results with session.tool_result.\n{}",
        text.trim()
    );
    let files = touched_files(older);
    if !files.is_empty() {
        body.push('\n');
        body.push_str(FILES_LABEL);
        body.push_str(&files.join(", "));
    }
    note(through, CONVERSATION_SUMMARY, &body)
}

impl Run<'_, '_> {
    /// Brings a request under the window: clears old tool results, then has the model
    /// summarize the conversation, then falls back to excerpts. `force` skips the
    /// thresholds after the provider rejected the context.
    pub(super) fn shrink_request(
        &mut self,
        request: &mut Request,
        window: u32,
        protected: &[i64],
        force: bool,
    ) -> Result<Result<Option<Compaction>, &'static str>, Error> {
        let usable = usable(window, request);
        let initial = estimate(self.provider, request);
        let mut done = None;
        if force || initial > percent(usable, CLEAR_START_PERCENT) {
            let target = percent(usable, CLEAR_TARGET_PERCENT);
            let free = initial.saturating_sub(target);
            let recent_budget = percent(usable, RECENT_RESULTS_PERCENT);
            if clear_old_results(&mut request.messages, protected, free, recent_budget) {
                Compaction::record(&mut done, CheckpointKind::Clearing);
            }
        }
        let current = if done.is_some() {
            estimate(self.provider, request)
        } else {
            initial
        };
        let mut summarized = false;
        let mut fallback = None;
        if force || current > percent(usable, SUMMARY_PERCENT) {
            match self.summarize_conversation(request, window, protected)? {
                Summarized::Written(response) => {
                    summarized = true;
                    Compaction::record(&mut done, CheckpointKind::Summary).summary = Some(response);
                }
                Summarized::Failed(code) => fallback = Some(code),
                Summarized::Nothing => {}
            }
        }
        let mode = if fallback.is_some() || (force && !summarized) {
            Mode::Force
        } else {
            Mode::Threshold
        };
        match compact(self.provider, request, window, protected, mode) {
            Ok(true) => {
                Compaction::record(&mut done, CheckpointKind::Excerpt);
            }
            Ok(false) => {}
            Err(reason) => return Ok(Err(reason)),
        }
        if let (Some(compaction), Some(code)) = (&mut done, fallback) {
            compaction.fallback = Some(code);
        }
        Ok(Ok(done))
    }

    /// Asks the model to summarize the request, then replaces the summarized records
    /// with its answer. The call keeps the saved prefix so the provider's prompt
    /// cache serves it, and the instruction joins the changing tail.
    fn summarize_conversation(
        &mut self,
        request: &mut Request,
        window: u32,
        protected: &[i64],
    ) -> Result<Summarized, Error> {
        let budget = RECENT_TOKENS.min(usable(window, request) / 4);
        let (older, recent) = split_recent(&request.messages, protected, budget);
        if older.is_empty() {
            return Ok(Summarized::Nothing);
        }
        let mut call = request.clone();
        call.max_output_tokens = SUMMARY_OUTPUT_TOKENS.min(request.max_output_tokens);
        let latest = request
            .messages
            .iter()
            .map(|message| message.sequence)
            .max()
            .unwrap_or_default();
        call.messages
            .push(note(latest, SUMMARY_REQUEST, INSTRUCTION));
        if !fits_window(self.provider, &call, window) {
            return Ok(Summarized::Failed("summary_request_too_large"));
        }
        self.renew_operation(self.model_timeout_ms)?;
        let remaining = self.deadline.saturating_sub((self.clock)());
        let millis = u64::try_from(remaining.max(0)).map_err(|_| Error::Limits)?;
        if millis == 0 {
            return Ok(Summarized::Failed("time_limit"));
        }
        // Streaming matches the worker's other calls; the summary has no draft to show.
        let timeout = Duration::from_millis(millis);
        let response = match self
            .provider
            .complete_with_progress(&call, timeout, &mut |_| {})
        {
            Ok(response) => response,
            Err(error) => return Ok(Summarized::Failed(error.code)),
        };
        let text = match &response.content {
            Content::Reply { text } if !text.trim().is_empty() => text.clone(),
            Content::Limit => return Ok(Summarized::Failed("summary_output_limit")),
            _ => return Ok(Summarized::Failed("summary_not_text")),
        };
        let summary = summary_message(&older, &text);
        request.messages = std::iter::once(summary).chain(recent).collect();
        Ok(Summarized::Written(response))
    }
}
