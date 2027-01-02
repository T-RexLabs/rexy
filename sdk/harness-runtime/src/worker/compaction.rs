//! Shrinks a long conversation before its token window or serialized record fills.
//!
//! Clearing replaces the text of old tool results with a stub and keeps the request
//! shape. Summarizing asks the model to write the earlier conversation down and
//! replaces the summarized records with that text. The durable event log keeps every
//! record; only the request the model receives shrinks.

use super::conversation::{compact, compaction_load, compaction_pressure, fits_window, note, Mode};
use super::work::WORK_STATE;
use super::{Error, Run};
use crate::model::{Content, Message, Request, Response};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

/// Kind of the model-written summary that stands in for summarized records.
pub(super) const CONVERSATION_SUMMARY: &str = "conversation_summary";
/// Kind of the instruction that asks the model for a summary.
pub(crate) const SUMMARY_REQUEST: &str = "context_summary_request";
const EXCERPT_SUMMARY: &str = "context_summary";
const STUB_PREFIX: &str = "[output cleared to save context";
const FILES_LABEL: &str = "Files touched: ";

/// Share of the usable window at which old tool results are cleared.
const CLEAR_START_PERCENT: u32 = 60;
/// The full token estimate includes opaque replay bytes. Leave the cached
/// prefix intact longer when that estimate includes encrypted reasoning.
const REPLAY_CLEAR_PERCENT: u32 = 80;
/// Share of the usable window that clearing aims for.
const CLEAR_TARGET_PERCENT: u32 = 40;
/// Avoid another prefix rewrite immediately after a marginal clearing pass.
const CLEAR_HEADROOM_PERCENT: u32 = 5;
/// Share of the usable window at which the model summarizes the conversation.
const SUMMARY_PERCENT: u32 = 85;
/// A summary must leave room below the trigger for new work.
const SUMMARY_TARGET_PERCENT: u32 = 70;
/// Even a forced reduction must save a meaningful share before calling the model.
const SUMMARY_MIN_SAVINGS_PERCENT: u32 = 10;
/// A small window cannot afford a summary that grows to the ordinary reply limit.
const SUMMARY_OUTPUT_DIVISOR: u32 = 16;
const MIN_SUMMARY_OUTPUT_TOKENS: u32 = 128;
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
const SUMMARY_TARGET_TOKENS: u32 = 1_500;
const SUMMARY_OUTPUT_TOKENS: u32 = 2_048;
/// A provider without a hard output cap may exceed the requested length.
/// Keep a useful answer if it still fits the original safety budget.
const SUMMARY_ACCEPT_TOKENS: u32 = 8_192;
/// Most file paths carried in a summary.
const FILE_LIMIT: usize = 40;

const INSTRUCTION: &str = "Your next reply is not a work step. Do not call tools. Write a short handoff for continuing the work. Follow the latest user request if an earlier plan or objective conflicts. Preserve unresolved user requests, constraints, decisions and their reasons, blockers and the next step. Add only facts missing from the work notes and recent records, which stay available. Cite original result numbers and relevant paths. Keep command outcomes, exit codes, empty test runs and blocked checks. A successful command alone does not establish test coverage. Use session.tool_result only for missing details. Compress earlier summaries. Omit completed task lists, implementation inventories and tool output. Reply with the summary text only.";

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
    /// The summary response, including its usage if the result was discarded.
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
    Failed {
        code: &'static str,
        response: Option<Response>,
    },
}

impl Summarized {
    fn failed(code: &'static str) -> Self {
        Self::Failed {
            code,
            response: None,
        }
    }

    fn discarded(code: &'static str, response: Response) -> Self {
        Self::Failed {
            code,
            response: Some(response),
        }
    }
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

const LARGE_READ: usize = 2 * 1024;

struct CompletedExchange {
    end: usize,
    large_bytes: usize,
    cache_hit: bool,
    zero_writes_without_hit: bool,
}

/// Count only complete replies. Commentary and intermediate tool calls belong
/// to the same exchange, including when a single reply uses several tools.
fn completed_exchanges(messages: &[Message]) -> Vec<CompletedExchange> {
    #[derive(Deserialize)]
    struct Output<'a> {
        #[serde(borrow)]
        content: Finish<'a>,
        #[serde(default)]
        usage: crate::model::Usage,
    }
    #[derive(Deserialize)]
    struct Finish<'a> {
        finish: &'a str,
    }

    let mut replies = Vec::new();
    let mut large_bytes = 0;
    for (index, message) in messages.iter().enumerate() {
        if message.truncated {
            continue;
        }
        if message.kind == "tool_result"
            && message.action_state.as_deref() == Some("succeeded")
            && message.text.len() >= LARGE_READ
        {
            large_bytes += message.text.len();
        }
        if message.kind != "model_output" {
            continue;
        }
        let Ok(output) = serde_json::from_str::<Output>(&message.text) else {
            continue;
        };
        if output.content.finish == "reply" {
            let usage = output.usage;
            replies.push(CompletedExchange {
                end: index,
                large_bytes,
                cache_hit: usage.cached_input_tokens > usage.input_tokens / 2,
                zero_writes_without_hit: usage.input_tokens > 0
                    && usage.cache_write_tokens == Some(0)
                    && usage.cached_input_tokens == 0,
            });
            large_bytes = 0;
        }
    }
    replies
}

/// Keep the latest two completed exchanges and ongoing work intact. Rebuild
/// each decision from its original two followers so later replies cannot
/// move the cutoff backwards or restore an already shortened result.
fn archived_prefix(messages: &[Message]) -> usize {
    const GROUP: usize = 3;
    const MAX_DEFERRED_BYTES: usize = 24 * 1024;

    let replies = completed_exchanges(messages);
    let mut cutoff = 0;
    let mut pending = 0;
    let mut bytes = 0;
    for (i, exchange) in replies.iter().enumerate().skip(2) {
        let eligible = &replies[i - 2];
        let recent = &replies[i - 1];
        pending += 1;
        bytes += eligible.large_bytes;

        // Finish a batch once two quiet replies follow the last large read.
        // Before the first batch, keep the prefix intact unless both quiet
        // replies report zero writes and neither shows a hit. Missing write
        // counts and cold writes do not establish that pattern.
        let settled =
            eligible.large_bytes > 0 && recent.large_bytes == 0 && exchange.large_bytes == 0;
        let inactive = recent.zero_writes_without_hit && exchange.zero_writes_without_hit;
        if pending < GROUP && !(settled && (cutoff > 0 || inactive)) {
            continue;
        }
        // A final large read becomes eligible one turn later. When most of
        // the input was cached, combine the two rewrites for modest batches.
        if pending == GROUP
            && exchange.cache_hit
            && recent.large_bytes > 0
            && exchange.large_bytes == 0
            && bytes <= MAX_DEFERRED_BYTES
        {
            continue;
        }
        cutoff = eligible.end;
        pending = 0;
        bytes = 0;
    }
    cutoff
}

/// A request that names a file or cites its result retains the original
/// observation, even if the file no longer exists. Never infer freshness.
fn archived_read(text: &str, question: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Page {
        path: String,
        first: u64,
        last: u64,
        truncated: bool,
        next: Option<serde::de::IgnoredAny>,
        #[serde(rename = "text")]
        _body: serde::de::IgnoredAny,
    }

    let page = serde_json::from_str::<Page>(text).ok()?;
    let filename = page.path.rsplit('/').next()?;
    if page.truncated || page.next.is_some() || question.contains(filename) {
        return None;
    }
    let reference = serde_json::json!({
        "path": page.path, "first": page.first, "last": page.last,
        "omitted": "Historical text. Reread for current content. A user message naming the file or #result restores the original."
    }).to_string();
    (reference.len() < text.len()).then_some(reference)
}

/// Shorten only the desktop model input. The durable ledger and normal
/// checkpoints keep their original observations for later questions.
pub(super) fn project_desktop_results(messages: &mut [Message], protect_sources: bool) {
    let cutoff = if !protect_sources
        && messages
            .iter()
            .any(|m| m.kind == "tool_result" && m.text.len() >= LARGE_READ)
    {
        archived_prefix(messages)
    } else {
        0
    };
    let question = messages
        .iter()
        .rev()
        .find(|m| matches!(m.kind.as_str(), "message" | "user_answer"))
        .map_or("", |m| m.text.as_str());
    let cited: HashSet<i64> = question
        .split('#')
        .skip(1)
        .filter_map(|suffix| {
            suffix
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        })
        .collect();
    let names = tool_names(messages);
    let mut latest = HashMap::new();
    let mut replacements = Vec::new();
    for (index, message) in messages.iter().enumerate().rev() {
        if message.kind != "tool_result"
            || message.action_state.as_deref() != Some("succeeded")
            || message.truncated
            || !message.text.starts_with('{')
        {
            continue;
        }
        let name = message.action_id.as_deref().and_then(|id| names.get(id));
        // An explicitly cited copy may itself precede another archived copy.
        if cited.contains(&message.sequence) {
            continue;
        }
        let large_history = index < cutoff && message.text.len() >= LARGE_READ;
        let Some(tool) = name.map(String::as_str) else {
            continue;
        };
        if tool != "workspace.read" {
            if large_history && matches!(tool, "web.search" | "web.fetch" | "tools.execute") {
                if let Some(card) =
                    super::saved_context::desktop_card(tool, &message.text, question)
                {
                    replacements.push((index, card));
                }
            }
            continue;
        }
        if let Some(sequence) = latest.get(message.text.as_str()) {
            let reference = format!("[Identical file read to tool_result #{sequence}]");
            if reference.len() < message.text.len() {
                replacements.push((index, reference));
            }
        } else {
            latest.insert(message.text.as_str(), message.sequence);
            if large_history {
                if let Some(reference) = archived_read(&message.text, question) {
                    replacements.push((index, reference));
                }
            }
        }
    }
    for (index, reference) in replacements {
        messages[index].text = reference;
    }
}

#[derive(Deserialize)]
struct SavedPage {
    sequence: i64,
    tool: String,
    offset: u32,
    text: String,
    historical: bool,
}

/// Retain only counts and fixed labels from reported output. Command text is
/// untrusted and cannot establish a verification verdict.
fn check_summary(output: &serde_json::Value) -> String {
    if output["truncated"] == true || output.get("stream").is_some() {
        return " Partial output. Check the original before reporting results.".into();
    }
    let lines = ["stdout", "stderr"]
        .into_iter()
        .filter_map(|key| output[key].as_str())
        .flat_map(str::lines);
    let mut totals = None;
    let mut empty_package = false;
    let mut build = false;
    for line in lines {
        if let Some((passed, failed, ignored)) = rust_counts(line) {
            let counts = totals.get_or_insert((0_u64, 0_u64, 0_u64));
            counts.0 += u64::from(passed);
            counts.1 += u64::from(failed);
            counts.2 += u64::from(ignored);
        }
        empty_package |= line.ends_with("[no tests to run]") || line.ends_with("[no test files]");
        build |= line.trim_start().starts_with("Finished `") && line.contains(" profile ");
    }
    let mut summary = match totals {
        Some((passed, failed, ignored)) => {
            format!(" Rust reports {passed} passed, {failed} failed, {ignored} ignored.")
        }
        None if build => " Cargo reported a finished build. Test execution unconfirmed.".into(),
        None => String::new(),
    };
    if empty_package {
        summary.push_str(" At least one package reported no tests to run.");
    }
    summary
}

fn rust_counts(line: &str) -> Option<(u32, u32, u32)> {
    let counts = line
        .strip_prefix("test result: ok. ")
        .or_else(|| line.strip_prefix("test result: FAILED. "))?;
    let (passed, rest) = counts.split_once(" passed; ")?;
    let (failed, rest) = rest.split_once(" failed; ")?;
    let (ignored, _) = rest.split_once(" ignored;")?;
    Some((
        passed.parse().ok()?,
        failed.parse().ok()?,
        ignored.parse().ok()?,
    ))
}

/// A successful tool call can report a failed process.
fn command_status(tool: &str, body: &str) -> Option<String> {
    if !matches!(
        tool,
        "workspace.command" | "workspace.command_result" | "workspace.command_stop"
    ) {
        return None;
    }
    let result: serde_json::Value = serde_json::from_str(body).ok()?;
    let state = result["state"].as_str()?;
    if !matches!(
        state,
        "failed" | "succeeded" | "running" | "cancelled" | "rejected" | "interrupted" | "pending"
    ) {
        return None;
    }
    let output = &result["output"];
    let mut status = match output["exit_code"].as_i64() {
        Some(code) => format!(" Command {state}, exit code {code}."),
        None => format!(" Command {state}, no exit code recorded."),
    };
    if matches!(state, "succeeded" | "failed") {
        status.push_str(&check_summary(output));
    }
    Some(status)
}

fn stub(message: &Message, tool: Option<&String>) -> String {
    let name = tool.map_or("tool", String::as_str);
    // A history lookup is not itself a retrievable result or evidence. Keep
    // the original reference even when clearing a second copy of the page.
    if name == "session.tool_result" {
        if let Ok(page) = serde_json::from_str::<SavedPage>(&message.text) {
            if page.historical && page.sequence > 0 && page.sequence < message.sequence {
                let status = if page.offset == 0 {
                    command_status(&page.tool, &page.text).unwrap_or_default()
                } else {
                    String::new()
                };
                return format!(
                    "{STUB_PREFIX}: saved result #{}, offset {}.{status} Use the original #{} for references. Fetch only if more detail is needed.]",
                    page.sequence, page.offset, page.sequence
                );
            }
        }
        return format!(
            "{STUB_PREFIX}: history lookup. Refer to the original result, not this lookup.]"
        );
    }
    let status = command_status(name, &message.text).unwrap_or_default();
    format!(
        "{STUB_PREFIX}: {name} result #{seq}.{status} Use session.tool_result with sequence {seq} only for missing details.]",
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
    minimum: u32,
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
    if freed < minimum
        && results
            .iter()
            .any(|&i| messages[i].text.starts_with(STUB_PREFIX))
    {
        return false;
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
    let mut action_costs = HashMap::<&str, u32>::new();
    let mut protected_actions = HashSet::new();
    for message in messages {
        if let Some(id) = message.action_id.as_deref() {
            let cost = action_costs.entry(id).or_default();
            *cost = cost.saturating_add(tokens_of(message.text.len()));
            if protected.contains(&message.sequence) {
                protected_actions.insert(id);
            }
        }
    }

    let mut keep = vec![false; messages.len()];
    let mut kept_actions = protected_actions;
    let mut remaining = budget;
    let mut exhausted = false;
    for (index, message) in messages.iter().enumerate().rev() {
        let summary = message.kind == EXCERPT_SUMMARY || message.kind == CONVERSATION_SUMMARY;
        if summary {
            continue;
        }
        let action = message.action_id.as_deref();
        if message.kind == WORK_STATE
            || protected.contains(&message.sequence)
            || action.is_some_and(|id| kept_actions.contains(id))
        {
            keep[index] = true;
            continue;
        }
        // Pay for the entire call/result pair before retaining either record.
        let cost = action
            .and_then(|id| action_costs.get(id).copied())
            .unwrap_or_else(|| tokens_of(message.text.len()));
        if !exhausted && cost <= remaining {
            keep[index] = true;
            remaining -= cost;
            if let Some(id) = action {
                kept_actions.insert(id);
            }
        } else {
            exhausted = true;
        }
    }

    let mut older = Vec::new();
    let mut recent = Vec::new();
    for (message, kept) in messages.iter().zip(keep) {
        if kept
            || message
                .action_id
                .as_deref()
                .is_some_and(|id| kept_actions.contains(id))
        {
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
        let mut pressure = compaction_pressure(self.provider, request, window);
        let start = percent(
            usable,
            if pressure.opaque {
                REPLAY_CLEAR_PERCENT
            } else {
                CLEAR_START_PERCENT
            },
        );
        let mut done = None;
        if force || pressure.load > start {
            let target = percent(usable, CLEAR_TARGET_PERCENT);
            let free = pressure.load.saturating_sub(target);
            let recent_budget = percent(usable, RECENT_RESULTS_PERCENT);
            // A large fixed prompt can keep the request above the trigger
            // even with only the two newest results. After the first pass,
            // batch small savings until the usual margin returns or a limit nears.
            let minimum = if force
                || pressure.opaque
                || pressure.record > start
                || pressure.load >= percent(usable, SUMMARY_PERCENT)
            {
                0
            } else {
                start.saturating_sub(target)
            };
            if clear_old_results(
                &mut request.messages,
                protected,
                free,
                recent_budget,
                minimum,
            ) {
                Compaction::record(&mut done, CheckpointKind::Clearing);
                pressure = compaction_pressure(self.provider, request, window);
            }
        }
        // Clearing cannot shrink saved calls or encrypted reasoning. When
        // those bytes still nearly fill the record, summarize in this pass.
        let resume = start.saturating_sub(percent(usable, CLEAR_HEADROOM_PERCENT));
        let stalled = done.is_some()
            && (pressure.record > resume || (pressure.opaque && pressure.load > resume));
        if !force && !stalled && pressure.load <= percent(usable, SUMMARY_PERCENT) {
            return Ok(Ok(done));
        }
        let mut summarized = false;
        let mut fallback = None;
        match self.summarize_conversation(request, window, protected, force)? {
            Summarized::Written(response) => {
                summarized = true;
                Compaction::record(&mut done, CheckpointKind::Summary).summary = Some(response);
            }
            Summarized::Failed { code, response } => {
                fallback = Some(code);
                if let Some(response) = response {
                    Compaction::record(&mut done, CheckpointKind::Excerpt).summary = Some(response);
                }
            }
            Summarized::Nothing => {}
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
        force: bool,
    ) -> Result<Summarized, Error> {
        // A rejected request must shrink even when its local estimate is well
        // below the configured window. Protect active messages, not a second
        // large allocation for recent tool results that are already saved.
        let budget = if force {
            0
        } else {
            RECENT_TOKENS.min(usable(window, request) / 4)
        };
        let (older, recent) = split_recent(&request.messages, protected, budget);
        if older.is_empty() {
            return Ok(Summarized::Nothing);
        }
        let (target, output_budget) =
            summary_budget(self.provider, request, window, &older, &recent, force);
        if output_budget < MIN_SUMMARY_OUTPUT_TOKENS {
            return Ok(Summarized::failed("summary_insufficient_headroom"));
        }

        let mut call = request.clone();
        call.max_output_tokens = output_budget;
        let latest = request
            .messages
            .iter()
            .map(|message| message.sequence)
            .max()
            .unwrap_or_default();
        let length = call.max_output_tokens.min(SUMMARY_TARGET_TOKENS);
        let mut instruction = format!("{INSTRUCTION} Keep the summary under {length} tokens.");
        if !self.provider.enforces_output_limit() {
            instruction.push_str(" Use at most 12 short bullets. Combine repeated checks. Omit the history of earlier attempts unless it changes the next action.");
        }
        call.messages
            .push(note(latest, SUMMARY_REQUEST, &instruction));
        if !fits_window(self.provider, &call, window) {
            return Ok(Summarized::failed("summary_request_too_large"));
        }
        self.renew_operation(self.model_timeout_ms)?;
        let remaining = self.deadline.saturating_sub((self.clock)());
        let millis = u64::try_from(remaining.max(0)).map_err(|_| Error::Limits)?;
        if millis == 0 {
            return Ok(Summarized::failed("time_limit"));
        }
        // Streaming matches the worker's other calls; the summary has no draft to show.
        let timeout = Duration::from_millis(millis);
        if let Some(observe) = &self.summary_observer {
            observe(self.lease.session(), true);
        }
        let start = self.gateway.timings.start();
        let result = self
            .provider
            .complete_with_progress(&call, timeout, &mut |_| {});
        if let Some(start) = start {
            let mut sample = crate::gateway::Timing::new(
                latest,
                crate::gateway::Operation::Summary,
                start,
                result.is_err(),
            );
            sample.model(&call, result.as_ref().ok(), self.context_window());
            self.gateway.timings.report(self.lease.session(), sample);
        }
        if let Some(observe) = &self.summary_observer {
            observe(self.lease.session(), false);
        }
        let response = match result {
            Ok(response) => response,
            Err(error) => return Ok(Summarized::failed(error.code)),
        };
        let text = match &response.content {
            Content::Reply { text } if !text.trim().is_empty() => text,
            Content::Limit => return Ok(Summarized::discarded("summary_output_limit", response)),
            _ => return Ok(Summarized::discarded("summary_not_text", response)),
        };
        // Prefer measured usage. Token density varies with the model and text.
        // Independently check the full projection against both input limits.
        let output_tokens = match response.usage.output_tokens {
            0 => tokens_of(text.len()),
            measured => measured,
        };
        let summary = summary_message(&older, text);
        let mut reduced = request.clone();
        reduced.messages = std::iter::once(summary).chain(recent).collect();
        if output_tokens > output_budget
            || compaction_load(self.provider, &reduced, window) > target
        {
            return Ok(Summarized::discarded(
                "summary_insufficient_reduction",
                response,
            ));
        }
        *request = reduced;
        Ok(Summarized::Written(response))
    }
}

/// Budgets the summary against the complete request that remains after compaction.
/// A model call is not useful if its output cannot leave meaningful headroom.
fn summary_budget(
    provider: &dyn crate::model::Provider,
    request: &Request,
    window: u32,
    older: &[Message],
    recent: &[Message],
    force: bool,
) -> (u32, u32) {
    let usable = usable(window, request);
    let initial = compaction_load(provider, request, window);
    let mut reduced = request.clone();
    reduced.messages = std::iter::once(summary_message(older, ""))
        .chain(recent.iter().cloned())
        .collect();
    let retained = compaction_load(provider, &reduced, window);
    let savings = if force {
        // Only the removable history is available to shrink; fixed
        // instructions and tools cannot contribute to the requested savings.
        (initial.saturating_sub(retained) / 2).max(MIN_SUMMARY_OUTPUT_TOKENS)
    } else {
        percent(usable, SUMMARY_MIN_SAVINGS_PERCENT)
    };
    let target = percent(usable, SUMMARY_TARGET_PERCENT).min(initial.saturating_sub(savings));
    let budget = target
        .saturating_sub(retained)
        .min(usable / SUMMARY_OUTPUT_DIVISOR)
        .min(if provider.enforces_output_limit() {
            SUMMARY_OUTPUT_TOKENS
        } else {
            SUMMARY_ACCEPT_TOKENS
        })
        .min(request.max_output_tokens);
    (target, budget)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clearing_keeps_observed_test_counts_separate_from_exit_status() {
        let rust = "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s";
        let other = "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s";
        for (text, expected) in [
            (rust.to_owned(), "0 passed, 0 failed, 0 ignored"),
            (format!("{rust}\n{other}"), "3 passed, 0 failed, 1 ignored"),
            (
                "ok  \tapp/pkg\t0.3s [no tests to run]".into(),
                "no tests to run",
            ),
            (
                "    Finished `dev` profile [unoptimized] target(s) in 0.2s".into(),
                "build",
            ),
        ] {
            let body = json!({"state":"succeeded","output":{"exit_code":0,"stdout":text,"stderr":"private".repeat(90)}}).to_string();
            let saved = json!({"historical":true,"tool":"workspace.command_result","sequence":2,"offset":0,"text":body});
            let result = note(2, "tool_result", &body);
            let page = note(4, "tool_result", &saved.to_string());
            for text in [
                stub(&result, Some(&"workspace.command_result".into())),
                stub(&page, Some(&"session.tool_result".into())),
            ] {
                assert!(text.contains("result #2"));
                assert!(text.contains(expected), "{text}");
                assert!(!text.contains("private"));
            }
        }
    }

    #[test]
    fn partial_or_malformed_output_cannot_supply_test_totals() {
        let line = "test result: FAILED. 1 passed; 2 failed; 3 ignored; 0 measured";
        let mut output = json!({"stderr":line});
        assert!(check_summary(&output).contains("2 failed"));
        output["truncated"] = true.into();
        assert!(!check_summary(&output).contains("passed"));
        assert!(
            check_summary(&json!({"stdout":line.replace("1 passed", "private passed")})).is_empty()
        );
    }

    #[test]
    fn clearing_retains_process_failure_and_the_original_reference() {
        let mut messages = Vec::new();
        let body =
            json!({"state":"failed","output":{"exit_code":2,"stderr":"private".repeat(150)}})
                .to_string();
        let saved = json!({"historical":true,"tool":"workspace.command","sequence":2,"offset":0,"text":body});
        for (number, name, text) in [
            (2, "workspace.command", body),
            (4, "session.tool_result", saved.to_string()),
        ] {
            let mut intent = note(number - 1, "tool_intent", &json!({"name":name}).to_string());
            intent.action_id = Some(number.to_string());
            let mut result = note(number, "tool_result", &text);
            result.action_id = intent.action_id.clone();
            result.action_state = Some("succeeded".into());
            messages.extend([intent, result]);
        }
        messages.extend([
            note(5, "tool_result", "latest"),
            note(6, "tool_result", "last"),
        ]);
        assert!(clear_old_results(&mut messages, &[], u32::MAX, 0, 0));
        for index in [1, 3] {
            let text = &messages[index].text;
            assert!(text.contains("result #2"));
            assert!(text.contains("Command failed, exit code 2"));
            assert!(!text.contains("private"));
            assert!(!text.contains("sequence 4"));
        }
        assert!(!clear_old_results(&mut messages, &[], u32::MAX, 0, 0));
    }
}
