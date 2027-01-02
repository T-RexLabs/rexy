use super::compaction::{CheckpointKind, Compaction, CONVERSATION_SUMMARY};
use super::{Error, Run, TurnRequest, MAX_RECORD_BYTES};
use crate::model::{
    Message, Provider, Request, Response, ResponseCache, Selection, ToolDefinition,
    TurnToolDefinition, SCHEMA,
};
use harness_store::{ContextRecord, ModelTurn};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const PAGE: u32 = 128;
const MAX_REPLAY_REQUEST_BYTES: usize = 2 * MAX_RECORD_BYTES;
const SUMMARY: &str = "context_summary";
pub(super) const OVERFLOW_RETRY: &str = "context_overflow_retry";
const DEADLINE_RETRY: &str = "model_deadline_retry";
pub(super) const OUTPUT_LIMIT_RETRY: &str = "output_limit_retry";

/// Recovery the next request performs for the preceding model call.
#[derive(Clone, Copy, Default)]
pub(super) struct Retry {
    /// Input whose request exceeded the provider context.
    pub(super) context: Option<i64>,
    /// Whether the preceding reply stopped at its output limit.
    pub(super) output_limit: bool,
}

#[derive(Deserialize, Serialize)]
struct Checkpoint {
    selection: Selection,
    through: i64,
    #[serde(default)]
    retry_input: Option<i64>,
    messages: Vec<Message>,
    /// How the saved messages were shrunk. Checkpoints saved before this field existed are excerpts.
    #[serde(default)]
    kind: CheckpointKind,
    /// The durable summary response, including one discarded for exceeding its budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary_response: Option<Response>,
    /// Why the model did not write a summary when one was due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fallback: Option<String>,
}

impl Checkpoint {
    fn reusable_for(&self, selection: &Selection) -> bool {
        // A clearing pass can inherit summary messages from an earlier pass.
        // Only a prefix of ordinary records and result stubs is model-independent.
        self.selection == *selection
            || (self.selection.provider == selection.provider
                && self.kind == CheckpointKind::Clearing
                && self.retry_input.is_none()
                && !self
                    .messages
                    .iter()
                    .any(|message| matches!(message.kind.as_str(), SUMMARY | CONVERSATION_SUMMARY)))
    }
}

/// How aggressively `compact` shrinks a request.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Mode {
    /// Only when the request outgrows the usable window; bounds memory while paging.
    Guard,
    /// When the request passes seven eighths of the usable window.
    Threshold,
    /// Always, down to half the request or the threshold.
    Force,
}

impl Retry {
    /// Tells the model why this request repeats the preceding one.
    fn explain(self, request: &mut Request, delivered: i64) {
        if self.context.is_some() {
            request.messages.push(note(
                delivered, OVERFLOW_RETRY,
                "The preceding request exceeded the provider context. Continue with the reduced conversation.",
            ));
        }
        if self.output_limit {
            request.messages.push(note(
                delivered, OUTPUT_LIMIT_RETRY,
                "The preceding reply reached the output limit and was discarded, so none of it took effect. Take a smaller step, for example by splitting a large patch into several edits.",
            ));
        }
    }
}

/// The store shares immutable history chunks across requests. Allow up to
/// one extra record for encrypted replay items only. Charge all other bytes
/// in full and always bound the complete serialized request.
fn record_charge(request: &Request, bytes: usize) -> usize {
    if !request
        .response_cache
        .is_some_and(ResponseCache::retains_native_history)
    {
        return bytes;
    }
    let opaque = request
        .messages
        .iter()
        .filter(|m| {
            m.kind == "model_output" && !m.truncated && m.text.contains("encrypted_content")
        })
        .filter_map(|m| {
            serde_json::from_str::<Response>(&m.text)
                .ok()?
                .native_output
        })
        .filter(|native| native.selection.as_ref() == Some(&request.selection))
        .flat_map(|native| native.items)
        .filter(|item| item["type"] == "reasoning")
        .filter_map(|item| item["encrypted_content"].as_str().map(str::len))
        .sum::<usize>();
    bytes.saturating_sub(opaque).max(bytes.div_ceil(2))
}

fn fits_record(request: &Request, bytes: usize) -> bool {
    bytes <= MAX_RECORD_BYTES
        || (bytes <= MAX_REPLAY_REQUEST_BYTES && record_charge(request, bytes) <= MAX_RECORD_BYTES)
}

fn encode(request: &Request) -> Result<Option<Vec<u8>>, Error> {
    let bytes = serde_json::to_vec(request)?;
    Ok(fits_record(request, bytes.len()).then_some(bytes))
}

impl Run<'_, '_> {
    pub(super) fn read_request(&self, sequence: i64) -> Result<Request, Error> {
        let bytes = self.store.event_payload(self.lease.session(), sequence)?;
        if bytes.len() > MAX_REPLAY_REQUEST_BYTES {
            return Err(Error::Protocol);
        }
        let request = serde_json::from_slice(&bytes)?;
        if !fits_record(&request, bytes.len()) {
            return Err(Error::Protocol);
        }
        Ok(request)
    }

    /// Memory, retry instructions or a different model can grow a request after
    /// compaction. Retry locally before saving a turn or calling the provider.
    pub(super) fn encode_request(&self, request: &mut Request) -> Result<Option<Vec<u8>>, Error> {
        let payload = encode(request)?;
        if payload.is_some() {
            return Ok(payload);
        }
        while request.memory.pop().is_some() {
            if let Some(bytes) = encode(request)? {
                return Ok(Some(bytes));
            }
        }
        let mut protected: Vec<_> = request
            .messages
            .iter()
            .filter(|item| {
                transient(item)
                    || super::projection::delivery(&item.kind)
                    || item.kind == "related_finding"
            })
            .map(|item| item.sequence)
            .collect();
        if let Some(latest) = request.messages.iter().rev().find(|item| !transient(item)) {
            protected.push(latest.sequence);
        }
        let window = self.context_window();
        if !matches!(
            compact(self.provider, request, window, &protected, Mode::Guard),
            Ok(true)
        ) {
            return Ok(None);
        }
        encode(request)
    }

    pub(super) fn continuous_request(
        &mut self,
        through: i64,
        followup: bool,
        retry: Retry,
        tools: Vec<ToolDefinition>,
        turn_tools: Vec<TurnToolDefinition>,
    ) -> Result<Result<Option<TurnRequest>, &'static str>, Error> {
        let retry_input = retry.context;
        let session = self.lease.session().to_owned();
        let session = session.as_str();
        let super::SelectedContext {
            delivered,
            records,
            conversation,
            required,
        } = self.select_context(through)?;
        if delivered == through && !followup {
            return Ok(Ok(None));
        }
        if delivered == through && self.repeated_work(through)? {
            return Ok(Err("repeated_work"));
        }
        // A fresh rejection must reach the first repair request verbatim.
        // On later calls the saved diagnostic in work_state can take its place.
        let previous_input = self
            .store
            .latest_model_turn(session)?
            .map_or(0, |turn| turn.input_sequence);
        let mut protected: Vec<_> = records
            .into_iter()
            .filter(|record| {
                required.contains(&record.sequence)
                    || conversation.contains(&record.sequence)
                    || (record.kind == "goal_proposal_rejected" && record.sequence > previous_input)
            })
            .collect();
        let selection = self.provider.selection();
        let checkpoint = self
            .store
            .context_checkpoint(session)?
            .map(|payload| serde_json::from_slice::<Checkpoint>(&payload))
            .transpose()?
            .filter(|checkpoint| checkpoint.reusable_for(&selection));
        let force = retry_input.is_some()
            && checkpoint
                .as_ref()
                .is_none_or(|saved| saved.retry_input != retry_input);
        let (cursor, messages) =
            checkpoint.map_or_else(|| (0, Vec::new()), |value| (value.through, value.messages));
        let window = self.context_window();
        let output_limit = if retry.output_limit {
            self.window.retry_output_cap(self.provider, window)
        } else {
            self.window.output_cap(self.provider, window)
        };
        let mut request = Request {
            schema: SCHEMA,
            session: session.to_owned(),
            selection,
            messages,
            tools,
            turn_tools,
            memory: Vec::new(),
            max_output_tokens: output_limit,
            images: std::collections::BTreeMap::new(),
            response_cache: self.provider.response_cache(),
        };
        let work = self.work_state(&request, delivered)?;
        if let Some(source) = work.scope_source {
            let mut budget = (window / 2).min(64 * 1024);
            let limit = budget.min(self.limits.context_bytes_per_record);
            for record in self.store.roadmap_dialogue(session, source, limit)? {
                let size = u32::try_from(record.bytes.len()).unwrap_or(u32::MAX);
                if size <= budget {
                    budget -= size;
                    protected.push(record);
                }
            }
        }
        let compaction = match self.extend_conversation(
            cursor,
            delivered,
            protected,
            &mut request,
            force,
            work,
        )? {
            Ok(compaction) => compaction,
            Err(reason) => return Ok(Err(reason)),
        };
        if let Some(compaction) = compaction {
            self.save_checkpoint(&request, compaction, retry_input, delivered)?;
        }
        retry.explain(&mut request, delivered);
        Ok(Ok(Some(TurnRequest {
            through: delivered,
            request,
            required: Vec::new(),
            conversation: Vec::new(),
            progress: Vec::new(),
            progress_bytes: 0,
        })))
    }

    /// Retains the last delivered request as a prefix when the projected records
    /// still agree. Compaction, provider changes and changed retrieved memory
    /// deliberately establish a new prefix.
    pub(super) fn append_saved_context(&self, request: &mut Request) -> Result<(), Error> {
        if prepare_desktop_context(request) {
            return Ok(());
        }
        if !request
            .response_cache
            .is_some_and(ResponseCache::retains_native_history)
        {
            return Ok(());
        }
        // The fresh projection starts with its synthetic work state. Place the
        // state after the records it describes, including on the first call.
        let mut current = request.clone();
        current
            .messages
            .sort_by_key(|item| item.kind == super::work::WORK_STATE);
        if let Some(previous) = self.store.latest_model_turn(self.lease.session())? {
            let saved: Request = self.read_request(previous.input_sequence)?;
            if previous.output_sequence.is_some() {
                append_context(&saved, &mut current);
            }
        }
        // History is useful only while it fits within the same bounded request.
        // The fresh projection remains authoritative if retaining it would
        // exceed either the model window or the durable record limit.
        if fits_window(self.provider, &current, self.context_window())
            && encode(&current)?.is_some()
        {
            *request = current;
        }
        Ok(())
    }

    /// On a successful deadline retry, keep the reduced history for the next
    /// tool call. Use only records present in that request. Events appended
    /// while the provider was unavailable must still be delivered.
    pub(super) fn checkpoint_deadline_retry(
        &mut self,
        turn: &ModelTurn,
        request: &Request,
    ) -> Result<(), Error> {
        if !request
            .messages
            .iter()
            .any(|message| message.kind == DEADLINE_RETRY)
        {
            return Ok(());
        }
        // A crash during tool dispatch can bring the same saved response here again.
        if let Some(bytes) = self.store.context_checkpoint(self.lease.session())? {
            let checkpoint: Checkpoint = serde_json::from_slice(&bytes)?;
            if checkpoint.retry_input == Some(turn.input_sequence) {
                return Ok(());
            }
        }
        let through = request
            .messages
            .iter()
            .filter(|message| !transient(message))
            .map(|message| message.sequence)
            .max()
            .unwrap_or_default();
        let compaction = Compaction {
            through,
            kind: CheckpointKind::Excerpt,
            summary: None,
            fallback: None,
        };
        self.save_checkpoint(
            request,
            compaction,
            Some(turn.input_sequence),
            turn.source_through,
        )
    }

    /// Saves the shrunk request as the session's checkpoint so later requests
    /// append to it instead of rebuilding from the log.
    fn save_checkpoint(
        &mut self,
        request: &Request,
        compaction: Compaction,
        retry_input: Option<i64>,
        delivered: i64,
    ) -> Result<(), Error> {
        let through = compaction.through;
        if self
            .store
            .has_undelivered_context(self.lease.session(), delivered, through)?
        {
            return Ok(());
        }
        // The checkpoint covers only the items present at that compaction.
        let messages = request
            .messages
            .iter()
            .filter(|message| message.sequence <= through && !transient(message))
            .cloned()
            .collect();
        let checkpoint = Checkpoint {
            selection: request.selection.clone(),
            through,
            retry_input,
            messages,
            kind: compaction.kind,
            summary_response: compaction.summary,
            fallback: compaction.fallback.map(str::to_owned),
        };
        self.store.save_context_checkpoint(
            &self.lease,
            &serde_json::to_vec(&checkpoint)?,
            (self.clock)(),
        )?;
        Ok(())
    }

    fn extend_conversation(
        &mut self,
        mut cursor: i64,
        delivered: i64,
        mut protected_records: Vec<ContextRecord>,
        request: &mut Request,
        force: bool,
        work: super::work::WorkState,
    ) -> Result<Result<Option<Compaction>, &'static str>, Error> {
        let window = self.context_window();
        request.messages.push(work.message);
        let mut protected: Vec<_> = protected_records
            .iter()
            .map(|record| record.sequence)
            .collect();
        let mut guarded = false;
        loop {
            let mut page = self.store.conversation_records(
                self.lease.session(),
                cursor,
                delivered,
                PAGE,
                self.limits.context_bytes_per_record,
            )?;
            let page_len = page.len();
            if let Some(last) = page.last() {
                cursor = last.sequence;
            }
            for record in &mut page {
                super::saved_context::project(
                    self.store,
                    self.lease.session(),
                    &request.turn_tools,
                    record,
                )?;
            }
            request.messages.extend(page.into_iter().map(to_message));
            let last_page = page_len < PAGE as usize;
            if last_page {
                // Keep active deliveries and the recent conversation even if a
                // previous checkpoint compacted them for another request.
                for mut record in protected_records.drain(..) {
                    if !record.truncated {
                        request.messages.retain(|item| {
                            !(item.truncated
                                && item.sequence == record.sequence
                                && item.kind == record.kind)
                        });
                    }
                    if !request.messages.iter().any(|message| {
                        message.sequence == record.sequence
                            && message.kind != SUMMARY
                            && message.kind != CONVERSATION_SUMMARY
                    }) {
                        super::saved_context::project(
                            self.store,
                            self.lease.session(),
                            &request.turn_tools,
                            &mut record,
                        )?;
                        request.messages.push(to_message(record));
                    }
                }
                request.messages.sort_by_key(|message| {
                    (
                        message.kind != SUMMARY && message.kind != CONVERSATION_SUMMARY,
                        message.sequence,
                    )
                });
                protect_sources(
                    self.store,
                    request,
                    &mut protected,
                    &work.keep,
                    window,
                    self.limits.context_bytes_per_record,
                )?;
                let shrunk = match self.shrink_request(request, window, &protected, force)? {
                    Ok(shrunk) => shrunk,
                    Err(reason) => return Ok(Err(reason)),
                };
                let mut done = shrunk;
                if guarded {
                    let excerpted = done.get_or_insert(Compaction {
                        through: cursor,
                        kind: CheckpointKind::Excerpt,
                        summary: None,
                        fallback: None,
                    });
                    excerpted.kind = excerpted.kind.max(CheckpointKind::Excerpt);
                }
                if let Some(done) = &mut done {
                    done.through = cursor;
                }
                return Ok(Ok(done));
            }
            match compact(self.provider, request, window, &protected, Mode::Guard) {
                Ok(compacted) => guarded |= compacted,
                Err(reason) => return Ok(Err(reason)),
            }
        }
    }

    pub(super) fn context_window(&self) -> u32 {
        self.window.effective_window(self.provider.context_window())
    }
}

// A finding can cite a read that a previous checkpoint already cleared.
// Restore only its original bytes, after checking the host's current revision.
fn protect_sources(
    store: &harness_store::Store,
    request: &mut Request,
    protected: &mut Vec<i64>,
    keep: &[i64],
    window: u32,
    record_limit: u32,
) -> Result<(), Error> {
    let mut budget = (window / 4).min(32 * 1024);
    for item in request.messages.iter_mut().rev() {
        if item.kind != "tool_result" || !keep.contains(&item.sequence) {
            continue;
        }
        let Some((bytes, false)) = store.recorded_tool_output(
            &request.session,
            item.sequence,
            budget.min(record_limit),
        )?
        else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        budget = budget.saturating_sub(u32::try_from(text.len()).unwrap_or(budget));
        item.text = text;
        item.truncated = false;
        protected.push(item.sequence);
    }
    Ok(())
}

/// Synthetic notes are not durable conversation records. Preserve their last
/// rendered occurrence and append a new snapshot only when it changes.
fn transient(message: &Message) -> bool {
    matches!(
        message.kind.as_str(),
        "work_state"
            | "model_triage"
            | "context_overflow_retry"
            | "output_limit_retry"
            | "model_deadline_retry"
            | "tool_progress"
            | "tool_history"
    )
}

// Keep the current desktop file checks after the question they apply to.
// Replaying old host snapshots can associate a check with the wrong turn.
fn prepare_desktop_context(request: &mut Request) -> bool {
    let Some(state) = crate::model::work_state(request) else {
        return false;
    };
    if !matches!(
        state["host"]["desktop"].as_str(),
        Some("project" | "no_project")
    ) {
        return false;
    }
    // Keep the entire prior input eligible for implicit cache reuse.
    // A trailing host note moves that boundary on every follow-up. Put only
    // static desktop capabilities first. New fields, checks and continuations
    // stay with the latest question, and we never replay an old snapshot.
    let static_host = request.response_cache == Some(ResponseCache::AppendOnly)
        && request.selection.is_chatgpt_plan()
        && state.as_object().is_some_and(|fields| {
            fields
                .keys()
                .all(|key| matches!(key.as_str(), "host" | "goal_proposals_available"))
        })
        && state["host"].as_object().is_some_and(|fields| {
            fields
                .keys()
                .all(|key| matches!(key.as_str(), "desktop" | "workspace_mode"))
        });
    request
        .messages
        .sort_by_key(|item| (item.kind == super::work::WORK_STATE) != static_host);
    super::compaction::project_desktop_results(
        &mut request.messages,
        state["continuation"].is_object(),
    );
    true
}

fn append_context(saved: &Request, current: &mut Request) {
    if saved.selection != current.selection
        || saved.response_cache != current.response_cache
        || saved.tools != current.tools
        || saved.turn_tools != current.turn_tools
        || !saved.memory.is_empty()
        || !current.memory.is_empty()
    {
        return;
    }
    // Keep a single authoritative plan. Reuse an unchanged prefix, but never
    // carry older roadmap snapshots across a revision or a recovered session.
    let mut previous = saved
        .messages
        .iter()
        .filter(|item| item.kind == super::work::WORK_STATE);
    if let Some(state) = current
        .messages
        .iter()
        .find(|item| item.kind == super::work::WORK_STATE)
    {
        if (previous.next() != Some(state) || previous.next().is_some())
            && serde_json::from_str::<serde_json::Value>(&state.text)
                .is_ok_and(|value| value["roadmap"].is_object())
        {
            return;
        }
    }
    // Retry and triage notes are scoped to the request that supplied them. Do
    // not resurrect a removed note to get a cache hit.
    let other_notes = |item: &&Message| transient(item) && item.kind != super::work::WORK_STATE;
    if !saved
        .messages
        .iter()
        .filter(other_notes)
        .eq(current.messages.iter().filter(other_notes))
    {
        return;
    }
    let mut records = current.messages.iter().filter(|item| !transient(item));
    if !saved
        .messages
        .iter()
        .filter(|item| !transient(item))
        .all(|item| records.next() == Some(item))
    {
        return;
    }
    let mut messages = saved.messages.clone();
    messages.extend(records.cloned());
    for note in current.messages.iter().filter(|item| transient(item)) {
        if messages.iter().rev().find(|item| item.kind == note.kind) != Some(note) {
            messages.push(note.clone());
        }
    }
    current.messages = messages;
}

fn to_message(record: ContextRecord) -> Message {
    Message {
        sequence: record.sequence,
        kind: record.kind,
        goal_id: record.goal_id,
        text: String::from_utf8_lossy(&record.bytes).into_owned(),
        truncated: record.truncated,
        action_id: record.action_id,
        action_state: record.action_state,
    }
}

pub(super) fn note(sequence: i64, kind: &str, text: &str) -> Message {
    Message {
        sequence,
        kind: kind.to_owned(),
        goal_id: None,
        text: text.to_owned(),
        truncated: false,
        action_id: None,
        action_state: None,
    }
}

pub(super) fn estimate(provider: &dyn Provider, request: &Request) -> u32 {
    provider.estimate_input_tokens(request).unwrap_or_else(|| {
        serde_json::to_vec(request)
            .map_or(u32::MAX, |bytes| crate::model::estimate_tokens(bytes.len()))
    })
}

/// Express both limits on the same scale for compaction only. At the record
/// limit the byte share consumes the entire usable window, even for a provider
/// that bills few tokens for opaque response items.
pub(super) fn compaction_load(provider: &dyn Provider, request: &Request, window: u32) -> u32 {
    compaction_pressure(provider, request, window).load
}

/// Both loads use units of the usable token window. The provider estimate
/// still includes all encrypted history, even when the record charge is lower.
pub(super) struct Pressure {
    pub(super) load: u32,
    pub(super) record: u32,
    pub(super) opaque: bool,
}

pub(super) fn compaction_pressure(
    provider: &dyn Provider,
    request: &Request,
    window: u32,
) -> Pressure {
    let Ok(len) = serde_json::to_vec(request).map(|bytes| bytes.len()) else {
        return Pressure {
            load: u32::MAX,
            record: u32::MAX,
            opaque: false,
        };
    };
    let usable = window.saturating_sub(request.max_output_tokens);
    let charge = record_charge(request, len);
    let byte_share = (charge as u64)
        .saturating_mul(u64::from(usable))
        .div_ceil(MAX_RECORD_BYTES as u64);
    let tokens = provider
        .estimate_input_tokens(request)
        .unwrap_or_else(|| crate::model::estimate_tokens(len));
    let record = u32::try_from(byte_share).unwrap_or(u32::MAX);
    Pressure {
        load: tokens.max(record),
        record,
        opaque: charge < len,
    }
}

pub(super) fn fits_window(provider: &dyn Provider, request: &Request, window: u32) -> bool {
    estimate(provider, request).saturating_add(request.max_output_tokens) <= window
}

/// Keep the latest distinct observations and the selections that would cost
/// the most reads to rebuild. Compaction also protects the matching intents.
fn retry_results(messages: &[Message]) -> Vec<i64> {
    #[derive(Deserialize)]
    struct ProgramSelection {
        reads: Vec<i64>,
        #[serde(rename = "result")]
        _result: serde::de::IgnoredAny,
    }

    let mut seen = HashSet::new();
    let mut recent = Vec::new();
    let mut scans = Vec::new();
    for item in messages
        .iter()
        .rev()
        .filter(|item| item.kind == "tool_result")
    {
        if !seen.insert(&item.text) {
            continue;
        }
        if recent.len() < 4 {
            recent.push(item.sequence);
        } else if let Ok(selection) = serde_json::from_str::<ProgramSelection>(&item.text) {
            if selection.reads.len() > 1 {
                scans.push((selection.reads.len(), item.sequence));
            }
        }
    }
    scans.sort_unstable();
    recent.extend(
        scans
            .into_iter()
            .rev()
            .take(4)
            .map(|(_, sequence)| sequence),
    );
    recent
}

pub(super) fn reduce_timed_out_request(
    provider: &dyn Provider,
    request: &mut Request,
    window: u32,
) -> Result<bool, Error> {
    if request
        .messages
        .iter()
        .any(|message| message.kind == DEADLINE_RETRY)
    {
        return Ok(false);
    }
    let mut protected: Vec<_> = request
        .messages
        .iter()
        .filter(|message| {
            matches!(
                message.kind.as_str(),
                "request"
                    | "message"
                    | "model_output"
                    | "timer"
                    | "goal_retry"
                    | "child_result"
                    | "model_triage"
            )
        })
        .map(|message| message.sequence)
        .collect();
    protected.extend(retry_results(&request.messages));
    let mut reduced = request.clone();
    if let Some(latest) = reduced
        .messages
        .iter()
        .rposition(|item| item.kind == super::work::WORK_STATE)
    {
        let mut index = 0;
        reduced.messages.retain(|item| {
            let keep = item.kind != super::work::WORK_STATE || index == latest;
            index += 1;
            keep
        });
    }
    if !matches!(
        compact(provider, &mut reduced, window, &protected, Mode::Force),
        Ok(true)
    ) {
        return Ok(false);
    }
    reduced.messages.push(note(
        0,
        DEADLINE_RETRY,
        "The model call timed out. Continue from the latest results and working notes. Retrieve missing details by result sequence with session.tool_result. Avoid repeating completed scans.",
    ));
    if serde_json::to_vec(&reduced)?.len() >= serde_json::to_vec(request)?.len()
        || !fits_window(provider, &reduced, window)
    {
        return Ok(false);
    }
    *request = reduced;
    Ok(true)
}

pub(super) fn compact(
    provider: &dyn Provider,
    request: &mut Request,
    window: u32,
    protected: &[i64],
    mode: Mode,
) -> Result<bool, &'static str> {
    let force = mode == Mode::Force;
    let initial = compaction_load(provider, request, window);
    let usable = window.saturating_sub(request.max_output_tokens);
    let threshold = usable - usable / 8;
    let trigger = if mode == Mode::Guard {
        usable
    } else {
        threshold
    };
    if !force && initial <= trigger {
        return Ok(false);
    }
    let target = if force {
        (initial / 2).min(threshold)
    } else {
        threshold - threshold / 4
    };
    // A protected result also protects its intent, and vice versa.
    let protected_actions: HashSet<_> = request
        .messages
        .iter()
        .filter(|message| protected.contains(&message.sequence))
        .filter_map(|message| message.action_id.clone())
        .collect();
    // The target is a preference. Once the request fits, keep the newest
    // call and result together so the next step can cite the observation.
    let latest_result = request
        .messages
        .iter()
        .rev()
        .find(|message| message.kind == "tool_result")
        .and_then(|message| message.action_id.clone());
    let mut recent = request.messages.clone();
    let mut older = Vec::new();
    let summary_bytes = (target as usize / 2).min(2_400);
    loop {
        let Some(index) = recent.iter().position(|message| {
            message.kind == SUMMARY
                || (message.kind != super::work::WORK_STATE
                    && message.kind != CONVERSATION_SUMMARY
                    && !protected.contains(&message.sequence)
                    && !message
                        .action_id
                        .as_ref()
                        .is_some_and(|id| protected_actions.contains(id)))
        }) else {
            let remaining = compaction_load(provider, request, window);
            return if remaining > usable && fits_window(provider, request, window) {
                Err("projection_size_limit")
            } else if remaining > usable || (force && remaining >= initial) {
                Err("model_context_limit")
            } else {
                Ok(!older.is_empty())
            };
        };
        if latest_result.is_some() && recent[index].action_id == latest_result {
            let load = compaction_load(provider, request, window);
            if load <= threshold && (!force || load < initial) {
                return Ok(!older.is_empty());
            }
        }
        let removed = recent.remove(index);
        if let Some(id) = &removed.action_id {
            recent.retain(|item| {
                if item.action_id.as_ref() == Some(id) {
                    older.push(item.clone());
                    false
                } else {
                    true
                }
            });
        }
        older.push(removed);
        request.messages.clone_from(&recent);
        let summary = summarize(&older, summary_bytes);
        if !summary.text.is_empty() {
            request.messages.insert(0, summary);
        }
        if compaction_load(provider, request, window) <= target {
            return Ok(true);
        }
    }
}

fn summarize(messages: &[Message], cap: usize) -> Message {
    const HEADER: &str = "Earlier work. These excerpts refer to saved observations and decisions.";
    let mut text = String::from(HEADER);
    let sequence = messages
        .iter()
        .map(|message| message.sequence)
        .max()
        .unwrap_or_default();
    let calls: HashMap<_, _> = messages
        .iter()
        .filter(|item| item.kind == "tool_intent")
        .filter_map(|item| Some((item.action_id.as_deref()?, item.text.as_str())))
        .collect();
    let mut ordered: Vec<_> = messages
        .iter()
        .filter(|item| item.kind != "tool_intent")
        .collect();
    ordered.sort_by_key(|item| {
        (
            summary_priority(&item.kind),
            std::cmp::Reverse(item.sequence),
        )
    });
    let mut operations = HashSet::new();
    let mut entries = HashSet::new();
    for message in ordered {
        if message.kind == SUMMARY {
            for line in message.text.lines().skip(1) {
                append_excerpt(&mut text, &mut entries, line, cap);
            }
            continue;
        }
        let detail = if let Some(call) = message.action_id.as_deref().and_then(|id| calls.get(id)) {
            if !operations.insert(*call) {
                continue;
            }
            format!("{} → {}", excerpt(call, 100), excerpt(&message.text, 100))
        } else {
            excerpt(&message.text, 190)
        };
        let line = format!("{} {}: {detail}", message.sequence, message.kind);
        append_excerpt(&mut text, &mut entries, &line, cap);
    }
    if text.len() == HEADER.len() {
        text.clear();
    }
    note(sequence, SUMMARY, &text)
}

fn summary_priority(kind: &str) -> u8 {
    match kind {
        "request" | "message" | "model_output" => 0,
        SUMMARY => 2,
        _ => 1,
    }
}

fn excerpt(value: &str, limit: usize) -> String {
    value
        .chars()
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .take(limit)
        .collect()
}

fn append_excerpt(text: &mut String, entries: &mut HashSet<i64>, line: &str, cap: usize) {
    if text.len() + line.len() < cap
        && line
            .split_whitespace()
            .next()
            .and_then(|id| id.parse().ok())
            .is_some_and(|id| entries.insert(id))
    {
        text.push('\n');
        text.push_str(line);
    }
}

#[cfg(test)]
mod tests {
    use super::{append_context, note, Checkpoint, CheckpointKind};
    use crate::model::{Request, ResponseCache, Selection, SCHEMA};

    fn request(messages: Vec<crate::model::Message>) -> Request {
        Request {
            schema: SCHEMA,
            session: "session".to_owned(),
            selection: Selection {
                provider: "fixture".to_owned(),
                model: "model".to_owned(),
                reasoning_effort: None,
            },
            messages,
            tools: Vec::new(),
            turn_tools: Vec::new(),
            memory: Vec::new(),
            max_output_tokens: 100,
            images: std::collections::BTreeMap::new(),
            response_cache: Some(ResponseCache::AppendOnly),
        }
    }

    #[test]
    fn only_matching_encrypted_reasoning_earns_replay_space() -> Result<(), serde_json::Error> {
        use super::{fits_record, record_charge, MAX_RECORD_BYTES, MAX_REPLAY_REQUEST_BYTES};
        use crate::model::{Content, NativeOutput, Response, Usage};
        let mut input = request(Vec::new());
        let mut response = Response::new("id", "model", Content::Commentary, Usage::default());
        response.native_output = Some(NativeOutput {
            selection: Some(input.selection.clone()),
            items: vec![
                serde_json::json!({"type":"reasoning","encrypted_content":"abcd"}),
                serde_json::json!({"type":"message","encrypted_content":"no"}),
            ],
        });
        let saved = serde_json::to_string(&response)?;
        input.messages.push(note(1, "model_output", &saved));
        input.messages.push(note(2, "tool_result", &saved));
        input.messages.push(note(3, "message", &saved));
        assert!(fits_record(&input, MAX_RECORD_BYTES + 4));
        assert!(!fits_record(&input, MAX_RECORD_BYTES + 5));
        assert_eq!(record_charge(&input, 6), 3);
        assert!(!fits_record(&input, MAX_REPLAY_REQUEST_BYTES + 1));
        input.messages[0].truncated = true;
        assert!(!fits_record(&input, MAX_RECORD_BYTES + 1));
        input.messages[0].truncated = false;
        input.selection.model = "other".into();
        assert!(!fits_record(&input, MAX_RECORD_BYTES + 1));
        Ok(())
    }

    #[test]
    fn repeated_pages_do_not_displace_a_saved_multi_page_selection() {
        let mut results = vec![note(
            1,
            "tool_result",
            r#"{"reads":[1,2,3,4,5,6,7,8,9,10,11],"result":"headings"}"#,
        )];
        for i in 2..=6 {
            results.push(note(
                i,
                "tool_result",
                &format!(r#"{{"reads":[1,2],"result":{i}}}"#),
            ));
        }
        for (i, text) in (7..).zip(["a", "b", "c", "d", "d"]) {
            results.push(note(i, "tool_result", text));
        }
        assert_eq!(super::retry_results(&results), [11, 9, 8, 7, 1, 6, 5, 4]);
    }

    #[test]
    fn saved_state_is_retained_in_order_and_only_changes_are_appended() {
        let user = note(1, "message", "Build a project");
        let original = note(0, "work_state", "first");
        let latest = note(0, "work_state", "second");
        let result = note(4, "tool_result", "saved");
        let saved = request(vec![user.clone(), original.clone()]);
        let mut current = request(vec![user.clone(), result.clone(), latest.clone()]);
        append_context(&saved, &mut current);
        assert_eq!(
            current.messages,
            vec![user.clone(), original, result.clone(), latest.clone()]
        );
        let mut next = request(vec![user, result, latest]);
        append_context(&current, &mut next);
        assert_eq!(next, current);
    }

    fn desktop_history(turns: i64) -> Request {
        let mut history = vec![note(0, "work_state", r#"{"host":{"desktop":"project"}}"#)];
        for turn in 1..=turns {
            let seq = turn * 4;
            let mut intent = note(seq - 2, "tool_intent", r#"{"name":"workspace.read"}"#);
            intent.action_id = Some(turn.to_string());
            let mut page = note(
                seq - 1,
                "tool_result",
                &serde_json::json!({
                    "path": format!("src/file-{turn}.rs"), "first": 1, "last": 100,
                    "text": "source".repeat(900), "truncated": false, "next": null,
                    "revision": turn.to_string()
                })
                .to_string(),
            );
            page.action_id.clone_from(&intent.action_id);
            page.action_state = Some("succeeded".into());
            history.extend([
                note(seq - 3, "message", "Inspect next file"),
                intent,
                page,
                note(
                    seq,
                    "model_output",
                    r#"{"content":{"finish":"reply","text":"Done"}}"#,
                ),
            ]);
        }
        request(history)
    }

    fn mixed_history(scope: &str) -> Request {
        let mut input = desktop_history(5);
        input.messages[0].text = serde_json::json!({"host":{"desktop":scope}}).to_string();
        let hits = ["one", "two"]
            .map(|name| {
                format!(
                    "Title: {name}\nURL: https://example.org/{name}\nHighlights: {}\n",
                    "é".repeat(900)
                )
            })
            .join("\n");
        for (index, tool, value) in [
            (
                3,
                "web.fetch",
                serde_json::json!({"source":"web","text":format!("# Title\nURL: https://example.org/page\n\n{}needle", "é".repeat(2000)), "truncated":true}),
            ),
            (
                7,
                "web.search",
                serde_json::json!({"source":"web","text":hits,"truncated":false}),
            ),
            (
                11,
                "tools.execute",
                serde_json::json!({"reads":[8,9],"result":vec!["selected";400]}),
            ),
        ] {
            input.messages[index - 1].text = serde_json::json!({"name":tool}).to_string();
            input.messages[index].text = value.to_string();
        }
        input
    }

    #[test]
    fn desktop_shortens_old_web_and_program_results_without_losing_references(
    ) -> Result<(), serde_json::Error> {
        for scope in ["project", "no_project"] {
            let mut input = mixed_history(scope);
            let original = input.messages[1..].to_vec();
            assert!(super::prepare_desktop_context(&mut input));
            let fetch: serde_json::Value = serde_json::from_str(&input.messages[2].text)?;
            assert_eq!(fetch["truncated"], true);
            assert!(fetch["excerpt"]
                .as_str()
                .is_some_and(|s| s.contains("https://example.org/page") && !s.contains("needle")));
            let search: serde_json::Value = serde_json::from_str(&input.messages[6].text)?;
            assert_eq!(search["results"][0]["title"], "one");
            assert_eq!(search["results"][1]["url"], "https://example.org/two");
            let program: serde_json::Value = serde_json::from_str(&input.messages[10].text)?;
            assert_eq!(program["reads"], serde_json::json!([8, 9]));
            assert_eq!(program["items"], 400);
            assert!(program.get("result").is_none());
            for (index, (before, after)) in original.iter().zip(&input.messages).enumerate() {
                if [2, 6, 10].contains(&index) {
                    assert!(after.text.len() < 1024 && after.text.contains("omitted"));
                    assert_eq!(before.action_id, after.action_id);
                } else {
                    assert_eq!(before, after);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn desktop_cited_or_uncertain_tool_results_stay_intact() {
        let mut named = mixed_history("project");
        named.messages.push(note(
            21,
            "message",
            "Use https://example.org/page, #7 and #11",
        ));
        let mut warning = mixed_history("project");
        warning.messages[3].truncated = true;
        warning.messages[7].text = "bad search".repeat(350);
        warning.messages[11]
            .text
            .insert_str(1, r#""warning":"missing field","#);
        let mut pending = mixed_history("project");
        pending.messages[3].action_state = Some("failed".into());
        pending.messages[7].text = pending.messages[7].text.replace("Title: two", "Title: ");
        pending.messages[11]
            .text
            .insert_str(1, r#""pending_pages":[{}],"#);
        for mut input in [named, warning, pending] {
            let original = input.messages[1..].to_vec();
            super::prepare_desktop_context(&mut input);
            assert_eq!(&input.messages[..original.len()], &original);
        }
        let mut terminal = mixed_history("terminal");
        let before = terminal.clone();
        assert!(!super::prepare_desktop_context(&mut terminal));
        assert_eq!(before, terminal);
    }

    fn follow_up(history: &mut Request, cached: u32) {
        follow_up_with_writes(history, cached, None);
    }

    fn follow_up_with_writes(history: &mut Request, cached: u32, writes: Option<u32>) {
        let reply = serde_json::json!({
            "content": {"finish":"reply", "text":"Done"},
            "usage": {"input_tokens":10000, "output_tokens":10, "cached_input_tokens":cached, "cache_write_tokens":writes}
        });
        let sequence = history.messages.last().map_or(1, |m| m.sequence + 1);
        history.messages.extend([
            note(sequence, "message", "Tell me more"),
            note(sequence + 1, "model_output", &reply.to_string()),
        ]);
    }

    #[test]
    fn two_quiet_replies_without_cache_writes_release_a_standalone_result() {
        let mut history = desktop_history(1);
        let original = history.messages[3].clone();
        follow_up_with_writes(&mut history, 0, Some(0));
        for (reads, writes) in [(0, None), (0, Some(1)), (1, Some(0))] {
            let mut active = history.clone();
            follow_up_with_writes(&mut active, reads, writes);
            super::prepare_desktop_context(&mut active);
            assert!(active.messages.contains(&original));
        }
        follow_up_with_writes(&mut history, 0, Some(0));
        let mut compact = history.clone();
        super::prepare_desktop_context(&mut compact);
        assert!(compact.messages[2].text.contains("omitted"));
        assert_eq!(compact.messages[2].sequence, original.sequence);
        history.messages.push(note(9, "message", "Read #3 again"));
        super::prepare_desktop_context(&mut history);
        assert!(history.messages.contains(&original));
    }

    #[test]
    fn desktop_batches_a_cached_run_of_reads_without_reopening_the_prefix() {
        let mut history = desktop_history(4);
        follow_up(&mut history, 9800);
        let mut cached = history.clone();
        super::prepare_desktop_context(&mut cached);
        assert_eq!(&cached.messages[..18], &history.messages[1..]);

        // Replay the original observations with further replies and cache
        // misses. A past decision must not depend on the latest cache hit.
        for _ in 6..=12 {
            follow_up(&mut history, 0);
            let mut next = history.clone();
            super::prepare_desktop_context(&mut next);
            for index in [2, 6, 10, 14] {
                assert!(next.messages[index].text.contains("omitted"));
            }
        }
    }

    #[test]
    fn desktop_limits_deferral_and_shortens_uncached_results_promptly() {
        for cached in [0, 5000, 9800] {
            let mut history = desktop_history(4);
            if cached == 9800 {
                history.messages[3].text = history.messages[3]
                    .text
                    .replace("source", &"source".repeat(6));
            }
            follow_up(&mut history, cached);
            let mut first = history.clone();
            super::prepare_desktop_context(&mut first);
            assert!(first.messages[2].text.contains("omitted"));
            assert_eq!(first.messages[14], history.messages[15]);

            follow_up(&mut history, cached);
            super::prepare_desktop_context(&mut history);
            assert_eq!(&history.messages[..14], &first.messages[..14]);
            assert!(history.messages[14].text.contains("omitted"));
        }
    }

    #[test]
    fn desktop_long_reads_keep_recent_turns_and_restore_named_evidence() {
        let mut input = desktop_history(32);
        input.messages.push(note(
            129,
            "message",
            "Check file-1.rs and #7 from the original reads",
        ));
        let original = input.messages[1..].to_vec();
        assert!(super::prepare_desktop_context(&mut input));
        for (before, after) in original.iter().zip(&input.messages) {
            if before.kind != "tool_result" || before.sequence <= 7 || before.sequence > 120 {
                assert_eq!(before, after);
            } else {
                assert_eq!(before.sequence, after.sequence);
                assert_eq!(before.action_id, after.action_id);
                assert!(after.text.len() < 300 && after.text.contains("omitted"));
                assert!(after
                    .text
                    .contains(&format!("src/file-{}.rs", (before.sequence + 1) / 4)));
            }
        }
    }

    #[test]
    fn desktop_long_reads_respect_cited_duplicates_and_continuation() {
        let mut input = desktop_history(5);
        let mut continuing = input.clone();
        continuing.messages[0].text = r#"{"host":{"desktop":"project"},"continuation":{}}"#.into();
        let original = continuing.messages[1..].to_vec();
        super::prepare_desktop_context(&mut continuing);
        assert_eq!(&continuing.messages[..original.len()], &original);

        input.messages[7].text = input.messages[3].text.clone();
        input
            .messages
            .push(note(21, "message", "Check #3, then #110."));
        super::prepare_desktop_context(&mut input);
        assert_eq!(input.messages[2], original[2]);
        assert!(input.messages[6].text.contains("omitted"));
        assert!(input.messages[10].text.contains("omitted"));
    }

    #[test]
    fn desktop_long_reads_ignore_partial_failed_or_active_work() {
        let mut input = desktop_history(5);
        let mut pending = input.clone();
        pending.messages[20].text = r#"{"content":{"finish":"commentary"}}"#.into();
        let original = pending.messages[1..].to_vec();
        super::prepare_desktop_context(&mut pending);
        assert_eq!(&pending.messages[..original.len()], &original);

        input.messages[3].truncated = true;
        input.messages[7].action_state = Some("failed".into());
        input.messages[11].text = input.messages[11].text.replace("false", "true");
        let original = input.messages[1..].to_vec();
        super::prepare_desktop_context(&mut input);
        assert_eq!(&input.messages[..original.len()], &original);
    }

    #[test]
    fn chatgpt_desktop_preserves_the_previous_input_across_follow_ups() {
        let state = note(
            0,
            "work_state",
            r#"{"host":{"desktop":"no_project","workspace_mode":"read_only"},"goal_proposals_available":false}"#,
        );
        let mut input = request(vec![state.clone(), note(1, "message", "First")]);
        input.selection.provider = "chatgpt-responses-v2:fixture".into();
        let mut next = input.clone();
        next.messages.extend([
            note(2, "model_output", "Answer"),
            note(3, "message", "And then?"),
        ]);
        assert!(super::prepare_desktop_context(&mut input));
        assert!(super::prepare_desktop_context(&mut next));
        assert!(next.messages.starts_with(&input.messages));
        assert_eq!(next.messages.len(), 4);

        for text in [
            r#"{"host":{"desktop":"project","workspace_changes":{"partial":true}}}"#,
            r#"{"host":{"desktop":"project"},"continuation":{"step":2}}"#,
        ] {
            let current = note(0, "work_state", text);
            let mut changed = next.clone();
            changed.messages[0] = current.clone();
            super::prepare_desktop_context(&mut changed);
            assert_eq!(changed.messages.last(), Some(&current));
            assert!(!changed.messages.contains(&state));
        }
        next.response_cache = Some(ResponseCache::ExplicitAppendOnly);
        super::prepare_desktop_context(&mut next);
        assert_eq!(next.messages.last(), Some(&state));
    }

    #[test]
    fn desktop_checks_follow_the_question_and_keep_the_latest_complete_copy() {
        let state = note(
            0,
            "work_state",
            r#"{"host":{"desktop":"project","workspace_changes":{"partial":true}}}"#,
        );
        let mut messages = vec![state.clone()];
        for sequence in [2, 4, 6, 8, 10, 12] {
            let name = if sequence == 12 {
                "workspace.search"
            } else {
                "workspace.read"
            };
            let mut intent = note(
                sequence - 1,
                "tool_intent",
                &format!(r#"{{"name":"{name}"}}"#),
            );
            intent.action_id = Some(sequence.to_string());
            let mut read = note(
                sequence,
                "tool_result",
                &format!(r#"{{"text":"{}"}}"#, "content".repeat(90)),
            );
            read.action_id.clone_from(&intent.action_id);
            read.action_state = Some(if sequence == 8 { "failed" } else { "succeeded" }.into());
            read.truncated = sequence == 6;
            if sequence == 10 {
                read.text.push('!');
            }
            messages.extend([intent, read]);
        }
        messages.push(note(13, "message", "Now?"));
        let mut input = request(messages);
        let original = input.messages[1..].to_vec();
        assert!(super::prepare_desktop_context(&mut input));
        assert_eq!(input.messages.last(), Some(&state));
        assert_eq!(&input.messages[2..original.len()], &original[2..]);
        assert!(input.messages[1].text.contains("#4"));
        assert_eq!(input.messages[1].sequence, 2);
        assert!(input.messages[1].text.len() < original[1].text.len());
    }

    #[test]
    fn a_recovered_roadmap_has_one_current_state_and_keeps_saved_results() {
        let user = note(1, "message", "Build");
        let old = note(0, "work_state", r#"{"roadmap":{"next_step":"old"}}"#);
        let result = note(4, "tool_result", "saved");
        let latest = note(0, "work_state", r#"{"roadmap":{"next_step":"new"}}"#);
        let saved = request(vec![user.clone(), old, result.clone(), latest.clone()]);
        let mut current = request(vec![user, result, latest]);
        let expected = current.clone();
        append_context(&saved, &mut current);
        assert_eq!(current, expected);
    }

    #[test]
    fn a_changed_projection_does_not_restore_removed_records() {
        let saved = request(vec![
            note(1, "message", "old"),
            note(0, "work_state", "first"),
        ]);
        let mut current = request(vec![
            note(2, "message", "new"),
            note(0, "work_state", "second"),
        ]);
        let expected = current.clone();
        append_context(&saved, &mut current);
        assert_eq!(current, expected);
    }

    #[test]
    fn later_clearing_does_not_make_an_inherited_summary_portable() {
        let selection = request(Vec::new()).selection;
        let other_model = Selection {
            model: "other".into(),
            ..selection.clone()
        };
        for kind in [super::SUMMARY, super::CONVERSATION_SUMMARY] {
            let checkpoint = Checkpoint {
                selection: selection.clone(),
                through: 9,
                retry_input: None,
                messages: vec![
                    note(7, kind, "earlier compaction"),
                    note(9, "tool_result", "stub"),
                ],
                kind: CheckpointKind::Clearing,
                summary_response: None,
                fallback: None,
            };
            assert!(checkpoint.reusable_for(&selection));
            assert!(!checkpoint.reusable_for(&other_model));
        }
    }

    #[test]
    fn a_checkpoint_saved_before_summaries_loads_as_an_excerpt_checkpoint(
    ) -> Result<(), serde_json::Error> {
        let saved = br#"{"selection":{"provider":"scripted","model":"fixture-model"},"through":7,"retry_input":3,"messages":[{"sequence":5,"kind":"context_summary","goal_id":null,"text":"Earlier work. These excerpts refer to saved observations and decisions.\n4 message: hello","truncated":false,"action_id":null,"action_state":null}]}"#;
        let checkpoint = serde_json::from_slice::<Checkpoint>(saved)?;
        assert_eq!(checkpoint.kind, CheckpointKind::Excerpt);
        assert_eq!(checkpoint.through, 7);
        assert_eq!(checkpoint.retry_input, Some(3));
        assert_eq!(checkpoint.messages.len(), 1);
        assert!(checkpoint.summary_response.is_none() && checkpoint.fallback.is_none());
        Ok(())
    }
}
