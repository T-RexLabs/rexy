use rexy_protocol::{
    ActivityItem, ActivityPage, ActivityRecord, EditState, EditSummary, TaskStage,
    ToolCallActivity, ToolOutcome, WorkStep,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const LIVE_TOOL_ROWS: usize = 5;
const MAX_PENDING_EVENTS: usize = 64;

/// A tool result or applied edit that arrived after the history replay.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum LiveEvent {
    Tool { name: String, outcome: &'static str },
    Edit { files: Vec<String> },
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ToolVisibility {
    Hidden,
    #[default]
    Summary,
    Expanded,
}

impl ToolVisibility {
    pub(crate) fn cycle(self) -> Self {
        match self {
            Self::Hidden => Self::Summary,
            Self::Summary => Self::Expanded,
            Self::Expanded => Self::Hidden,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Hidden => "Hidden",
            Self::Summary => "Summary",
            Self::Expanded => "Expanded",
        }
    }
}

pub(crate) struct Activity {
    pub(crate) tools: ToolVisibility,
    pub(crate) notices: bool,
    pub(crate) position: Option<usize>,
    pub(crate) detail_offset: usize,
    pub(crate) output_request: Option<i64>,
    pub(crate) edit_notice: Option<String>,
    records: BTreeMap<i64, Record>,
    endings: BTreeMap<i64, TurnEnd>,
    updates: BTreeMap<i64, rexy_protocol::ModelUpdate>,
    expanded_summaries: BTreeSet<i64>,
    pub(crate) tool_events: usize,
    expanded: BTreeMap<i64, bool>,
    work: Option<WorkStep>,
    task_stage: Option<TaskStage>,
    summarizing: bool,
    pub(crate) started_at_ms: Option<i64>,
    pub(crate) paused_elapsed_ms: Option<u64>,
    edit_states: BTreeMap<i64, EditState>,
    applied: Option<BTreeSet<i64>>,
    /// Becomes true after the first complete history page for a session.
    pub(crate) live: bool,
    events: Vec<LiveEvent>,
}

enum Record {
    Dispatch(ToolCallActivity),
    Observation(ActivityRecord),
}

struct TurnEnd {
    anchor: i64,
    replied: bool,
}

impl Activity {
    pub(crate) fn new(tools: ToolVisibility, notices: bool) -> Self {
        Self {
            tools,
            notices,
            position: None,
            detail_offset: 0,
            output_request: None,
            edit_notice: None,
            records: BTreeMap::new(),
            endings: BTreeMap::new(),
            updates: BTreeMap::new(),
            expanded_summaries: BTreeSet::new(),
            tool_events: 0,
            expanded: BTreeMap::new(),
            work: None,
            task_stage: None,
            summarizing: false,
            started_at_ms: None,
            paused_elapsed_ms: None,
            edit_states: BTreeMap::new(),
            applied: None,
            live: false,
            events: Vec::new(),
        }
    }

    pub(crate) fn take_events(&mut self) -> Vec<LiveEvent> {
        std::mem::take(&mut self.events)
    }

    fn push_event(&mut self, event: LiveEvent) {
        // Older events are dropped if no view consumes them, such as in tests.
        if self.live && self.events.len() < MAX_PENDING_EVENTS {
            self.events.push(event);
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new(self.tools, self.notices);
    }

    pub(crate) fn ingest(&mut self, page: ActivityPage, after: i64, through: i64) {
        self.work = page.work;
        self.task_stage = page.task_stage;
        self.summarizing = page.summarizing;
        self.started_at_ms = page.work_started_at_ms;
        self.ingest_records(page.records, page.tool_calls, after, through);
    }

    pub(crate) fn ingest_records(
        &mut self,
        records: Vec<ActivityRecord>,
        calls: Vec<ToolCallActivity>,
        after: i64,
        through: i64,
    ) {
        for call in calls {
            if (after < call.sequence && call.sequence <= through)
                && (0 < call.turn && call.turn <= call.sequence)
            {
                self.records.insert(call.sequence, Record::Dispatch(call));
            }
        }
        for record in records {
            if (after < record.sequence && record.sequence <= through)
                && (0 < record.turn && record.turn <= record.sequence)
            {
                self.record(record);
            }
        }
    }

    pub(crate) fn ingest_updates(
        &mut self,
        updates: Vec<rexy_protocol::ModelUpdate>,
        through: i64,
    ) {
        for update in updates {
            if (1..=through).contains(&update.sequence) {
                self.updates.insert(update.sequence, update);
            }
        }
    }

    pub(crate) fn toggle_summary(&mut self, sequence: i64) {
        if !self.expanded_summaries.remove(&sequence) {
            self.expanded_summaries.insert(sequence);
        }
    }

    /// Keep adjacent summaries folded together until a progress message or turn boundary.
    pub(crate) fn progress(&self, through: i64) -> Vec<Progress<'_>> {
        let mut blocks: Vec<Progress<'_>> = Vec::new();
        for (&sequence, update) in self.updates.range(..=through) {
            let end = self.endings.range(sequence..=through).next();
            let reply = end.map(|(&seq, _)| seq);
            if let Some(last) = blocks.last_mut() {
                if last.reply == reply && last.commentary.is_empty() && update.commentary.is_empty()
                {
                    last.summaries.push(&update.summary);
                    continue;
                }
            }
            let summaries = (!update.summary.is_empty())
                .then_some(update.summary.as_str())
                .into_iter()
                .collect();
            blocks.push(Progress {
                sequence,
                anchor: end.map(|(_, end)| end.anchor),
                reply,
                commentary: &update.commentary,
                summaries,
                expanded: self.expanded_summaries.contains(&sequence),
            });
        }
        blocks
    }

    pub(crate) fn observe_reply(&mut self, sequence: i64, anchor: i64) {
        self.endings.insert(
            sequence,
            TurnEnd {
                anchor,
                replied: true,
            },
        );
    }

    pub(crate) fn observe_task_stop(&mut self, sequence: i64, anchor: i64) {
        self.endings.insert(
            sequence,
            TurnEnd {
                anchor,
                replied: false,
            },
        );
    }

    pub(crate) fn tool_turn(&self, sequence: i64) -> Option<i64> {
        match self.records.get(&sequence)? {
            Record::Observation(ActivityRecord {
                turn,
                item: ActivityItem::Tool { .. },
                ..
            }) => Some(*turn),
            _ => None,
        }
    }

    pub(crate) fn legacy_tool(&mut self, sequence: i64, name: String, outcome: ToolOutcome) {
        self.record(ActivityRecord {
            sequence,
            turn: sequence,
            item: ActivityItem::Tool {
                name,
                outcome,
                call_id: None,
                edit_id: None,
                summary: None,
            },
        });
    }

    fn record(&mut self, record: ActivityRecord) {
        let tool = match &record.item {
            ActivityItem::Tool { name, outcome, .. } => Some(LiveEvent::Tool {
                name: name.clone(),
                outcome: outcome_label(*outcome),
            }),
            _ => None,
        };
        let previous = self
            .records
            .insert(record.sequence, Record::Observation(record));
        if let (None, Some(event)) = (previous, tool) {
            self.tool_events += 1;
            self.push_event(event);
        }
    }

    pub(crate) fn work_label(&self, provider: Option<&str>) -> Option<String> {
        if self.summarizing {
            return Some("Summarizing conversation".into());
        }
        if let Some(stage) = self.task_stage {
            return Some(
                match stage {
                    TaskStage::Reviewing => "Reviewing task checks",
                    TaskStage::Verifying => "Verifying changes",
                }
                .into(),
            );
        }
        Some(match self.work.as_ref()? {
            WorkStep::Preparing => "Preparing next step".into(),
            WorkStep::WaitingForModel => provider.filter(|name| !name.is_empty()).map_or_else(
                || "Waiting for model".into(),
                |name| format!("Waiting for {name}"),
            ),
            WorkStep::WritingReply => "Writing reply".into(),
            WorkStep::Tool { name, id } => id
                .as_ref()
                .and_then(|id| {
                    self.records.values().rev().find_map(|record| match record {
                        Record::Dispatch(call) if &call.id == id => call.label.clone(),
                        _ => None,
                    })
                })
                .unwrap_or_else(|| active_tool_label(name)),
        })
    }

    pub(crate) fn observe_edits(&mut self, edits: &[EditSummary]) {
        self.edit_states
            .extend(edits.iter().map(|edit| (edit.id, edit.state)));
        let applied = edits.iter().filter(|edit| edit.state == EditState::Applied);
        let Some(known) = &mut self.applied else {
            self.applied = Some(applied.map(|edit| edit.id).collect());
            return;
        };
        let files: BTreeSet<_> = applied
            .filter(|edit| known.insert(edit.id))
            .map(|edit| &edit.path)
            .collect();
        if !files.is_empty() {
            self.edit_notice = Some(format!(
                "Applied changes to {}",
                count(files.len(), "file", "files")
            ));
            let files = files.into_iter().cloned().collect();
            self.push_event(LiveEvent::Edit { files });
        }
    }

    pub(crate) fn is_expanded(&self, turn: i64) -> bool {
        self.expanded
            .get(&turn)
            .copied()
            .unwrap_or(self.tools == ToolVisibility::Expanded)
    }

    pub(crate) fn toggle_turn(&mut self, turn: i64) {
        self.expanded.insert(turn, !self.is_expanded(turn));
    }

    pub(crate) fn turns(&self, through: i64) -> Vec<Turn<'_>> {
        let mut turns: Vec<Turn<'_>> = Vec::new();
        let mut calls = BTreeMap::new();
        let mut endings = self.endings.range(..=through).peekable();
        let mut commentary = self
            .updates
            .range(..=through)
            .filter(|(_, update)| !update.commentary.is_empty())
            .peekable();
        for (&sequence, record) in self.records.range(..=through) {
            // A queued prompt can be delivered between tool batches for the same reply.
            while endings.peek().is_some_and(|(&end, _)| end < sequence) {
                endings.next();
            }
            let end_sequence = endings.peek().map(|(end, _)| **end);
            let source = match record {
                Record::Dispatch(call) => call.turn,
                Record::Observation(record) => record.turn,
            };
            let mut split = false;
            while commentary.peek().is_some_and(|(&at, _)| at < sequence) {
                commentary.next();
                split = true;
            }
            if split || turns.last().is_none_or(|turn| turn.end != end_sequence) {
                calls.clear();
                turns.push(Turn {
                    id: sequence,
                    anchor: endings.peek().map_or(source, |(_, end)| end.anchor),
                    reply: endings
                        .peek()
                        .and_then(|(&end, info)| info.replied.then_some(end)),
                    end: end_sequence,
                    tools: Vec::new(),
                    saves: 0,
                    memories: 0,
                });
            }
            let Some(turn) = turns.last_mut() else {
                continue;
            };
            if end_sequence.is_none() {
                turn.anchor = turn.anchor.max(source);
            }
            match record {
                Record::Dispatch(call) => {
                    calls.insert(call.id.as_str(), turn.tools.len());
                    turn.tools.push(Tool {
                        failed_read: false,
                        name: &call.name,
                        label: call.label.as_deref(),
                        result: None,
                    });
                }
                Record::Observation(record) => match &record.item {
                    ActivityItem::Tool {
                        name,
                        outcome,
                        call_id,
                        edit_id,
                        summary,
                    } => {
                        if matches!(outcome, ToolOutcome::Failed) {
                            turn.link_failed_read(&calls, call_id.as_deref());
                        }
                        let result = Some(ToolResult {
                            sequence,
                            outcome: *outcome,
                            summary: edit_id
                                .and_then(|id| self.edit_states.get(&id))
                                .map(|state| state.label())
                                .or(summary.as_deref()),
                        });
                        if let Some(&index) = call_id.as_deref().and_then(|id| calls.get(id)) {
                            turn.tools[index].result = result;
                        } else {
                            turn.tools.push(Tool {
                                failed_read: false,
                                name,
                                label: None,
                                result,
                            });
                        }
                    }
                    ActivityItem::MemorySaved => turn.saves += 1,
                    ActivityItem::MemoryContext { count } => {
                        turn.memories = turn.memories.max(*count);
                    }
                },
            }
        }
        turns
    }

    pub(crate) fn missing_turn_start(&self, first_record: i64, earlier_through: i64) -> bool {
        earlier_through > 0
            && self
                .endings
                .range(..first_record)
                .next_back()
                .is_none_or(|(&end, _)| end <= earlier_through)
    }

    pub(crate) fn transcript(&self, turn: &Turn<'_>, partial: bool) -> Vec<Detail> {
        let mut lines = if self.tools == ToolVisibility::Hidden {
            turn.issues()
        } else if partial && !turn.tools.is_empty() {
            let mut lines = vec![Detail::text(
                "Earlier tool activity · Alt+T Load".into(),
                Tone::Summary,
            )];
            lines.extend(turn.recent());
            lines
        } else if turn.end.is_none()
            && turn.tools.len() == 1
            && !self.is_expanded(turn.id)
            && !self.expanded.contains_key(&turn.id)
        {
            turn.recent()
        } else if let Some(summary) = turn.tool_summary() {
            let expanded = self.is_expanded(turn.id);
            let marker = if expanded { "▾" } else { "▸" };
            let mut lines = vec![Detail::summary(
                format!("{marker} {summary}"),
                &turn.tools,
                "Alt+T Toggle",
            )];
            if expanded {
                lines.extend(turn.tools.iter().map(Tool::detail));
            } else if turn.end.is_none() {
                lines.extend(turn.issues());
            }
            lines
        } else {
            Vec::new()
        };
        if self.notices {
            lines.extend(
                turn.notices()
                    .into_iter()
                    .map(|text| Detail::text(text, Tone::Notice)),
            );
        }
        lines
    }

    pub(crate) fn can_toggle(&self, turn: &Turn<'_>) -> bool {
        self.tools != ToolVisibility::Hidden && !turn.tools.is_empty()
    }
}

pub(crate) struct Progress<'a> {
    pub(crate) sequence: i64,
    pub(crate) anchor: Option<i64>,
    reply: Option<i64>,
    pub(crate) commentary: &'a str,
    pub(crate) summaries: Vec<&'a str>,
    pub(crate) expanded: bool,
}

pub(crate) struct Turn<'a> {
    pub(crate) id: i64,
    pub(crate) anchor: i64,
    pub(crate) reply: Option<i64>,
    end: Option<i64>,
    tools: Vec<Tool<'a>>,
    saves: usize,
    memories: usize,
}

struct Tool<'a> {
    failed_read: bool,
    name: &'a str,
    label: Option<&'a str>,
    result: Option<ToolResult<'a>>,
}

struct ToolResult<'a> {
    sequence: i64,
    outcome: ToolOutcome,
    summary: Option<&'a str>,
}

pub(crate) struct Detail {
    pub(crate) text: String,
    pub(crate) output: Option<i64>,
    pub(crate) tone: Tone,
    pub(crate) suffix: Vec<(String, Tone)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Working,
    Success,
    Warning,
    Error,
    Summary,
    Notice,
}

impl Detail {
    fn text(text: String, tone: Tone) -> Self {
        Self {
            text,
            tone,
            output: None,
            suffix: Vec::new(),
        }
    }

    fn summary(text: String, tools: &[Tool<'_>], shortcut: &str) -> Self {
        let mut row = Self::text(text, Tone::Summary);
        row.suffix = issue_counts(tools);
        row.suffix.push((shortcut.into(), Tone::Summary));
        row
    }
}

impl Tool<'_> {
    fn delegation_declined(&self) -> bool {
        matches!(
            self.name,
            "subagent.spawn" | "subagent.implement" | "subagent.explore"
        ) && matches!(
            &self.result,
            Some(ToolResult {
                outcome: ToolOutcome::Failed,
                summary: Some("Declined"),
                ..
            })
        )
    }

    fn tone(&self) -> Tone {
        match self.result.as_ref().map(|result| result.outcome) {
            Some(ToolOutcome::Succeeded) => Tone::Success,
            Some(ToolOutcome::Failed) if self.delegation_declined() => Tone::Notice,
            Some(ToolOutcome::Failed) => Tone::Error,
            Some(ToolOutcome::Unknown) => Tone::Warning,
            None => Tone::Working,
        }
    }

    fn has_issue(&self) -> bool {
        self.result
            .as_ref()
            .is_some_and(|result| match result.outcome {
                ToolOutcome::Succeeded => false,
                ToolOutcome::Failed => !self.failed_read && !self.delegation_declined(),
                ToolOutcome::Unknown => true,
            })
    }

    fn text(&self) -> String {
        let label = self.label.unwrap_or_else(|| tool_label(self.name));
        let Some(result) = &self.result else {
            return format!("{label} · Result pending");
        };
        match (result.outcome, result.summary) {
            (ToolOutcome::Succeeded, Some(summary)) => format!("{label} · {summary}"),
            (ToolOutcome::Succeeded, None) if self.label.is_some() => format!("{label} · Done"),
            (ToolOutcome::Succeeded, None) => label.into(),
            (ToolOutcome::Failed, Some(summary)) if self.delegation_declined() => {
                format!("{label} · {summary}")
            }
            (ToolOutcome::Failed, Some(summary)) => format!("{label} · Failed: {summary}"),
            (ToolOutcome::Failed, None) => format!("{label} (failed)"),
            (ToolOutcome::Unknown, Some(summary)) => {
                format!("{label} · Outcome unknown: {summary}")
            }
            (ToolOutcome::Unknown, None) => format!("{label} (outcome unknown)"),
        }
    }

    fn detail(&self) -> Detail {
        let mut row = Detail::text(self.text(), self.tone());
        row.output = self.result.as_ref().map(|result| result.sequence);
        row
    }
}

impl Turn<'_> {
    /// Protocol 7 program read IDs append a read index to the dispatch ID.
    /// Keep the specific read failure in collapsed views, and both records in details.
    fn link_failed_read(&mut self, calls: &BTreeMap<&str, usize>, id: Option<&str>) {
        let Some((parent, _)) = id.and_then(|id| id.rsplit_once(":read:")) else {
            return;
        };
        if let Some(program) = calls
            .get(parent)
            .and_then(|index| self.tools.get_mut(*index))
        {
            if program.name == "tools.execute" {
                program.failed_read = true;
            }
        }
    }

    fn issues(&self) -> Vec<Detail> {
        let mut lines: Vec<Detail> = Vec::new();
        let mut groups = BTreeMap::new();
        for tool in self.tools.iter().filter(|tool| tool.has_issue()) {
            let detail = tool.detail();
            if tool.name != "tools.execute" || detail.tone != Tone::Error {
                lines.push(detail);
                continue;
            }
            let (index, repeats) = groups
                .entry(detail.text.clone())
                .or_insert((lines.len(), 0));
            *repeats += 1;
            if *repeats == 1 {
                lines.push(detail);
            } else {
                lines[*index] = Detail::text(format!("{} ×{repeats}", detail.text), Tone::Error);
            }
        }
        lines
    }

    pub(crate) fn tool_count(&self) -> usize {
        self.tools.len()
    }

    fn tool_summary(&self) -> Option<String> {
        let mut counts = BTreeMap::new();
        for tool in &self.tools {
            *counts.entry(tool.name).or_insert(0) += 1;
        }
        let parts: Vec<_> = counts
            .into_iter()
            .map(|(name, amount)| match name {
                "ask_user" => count(amount, "question", "questions"),
                "subagent.wait" => count(amount, "wait request", "wait requests"),
                "subagent.spawn" => count(amount, "advisory request", "advisory requests"),
                "subagent.implement" => count(amount, "patch request", "patch requests"),
                "subagent.explore" => count(amount, "explorer request", "explorer requests"),
                "tools.execute" => count(amount, "Lua program", "Lua programs"),
                "workspace.read" => count(amount, "file read", "file reads"),
                "workspace.list" => count(amount, "directory listing", "directory listings"),
                "workspace.search" => count(amount, "search", "searches"),
                "workspace.git" => count(amount, "Git inspection", "Git inspections"),
                "workspace.command" => count(amount, "command call", "command calls"),
                "workspace.edit" => count(amount, "file edit", "file edits"),
                "workspace.replace" => count(amount, "replacement", "replacements"),
                "workspace.apply_patch" => count(amount, "patch", "patches"),
                "workspace.command_result" => format!(
                    "Checked {}",
                    count(amount, "command result", "command results")
                ),
                "session.tool_result" => {
                    count(amount, "saved result lookup", "saved result lookups")
                }
                _ => format!("{name} ×{amount}"),
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    pub(crate) fn title(&self) -> String {
        let mut parts: Vec<_> = self.tool_summary().into_iter().collect();
        parts.extend(issue_counts(&self.tools).into_iter().map(|(text, _)| text));
        parts.extend(self.notices());
        parts.join(" · ")
    }

    pub(crate) fn details(&self) -> Vec<Detail> {
        let tools = self.tools.iter().map(Tool::detail);
        let notices = self
            .notices()
            .into_iter()
            .map(|text| Detail::text(text, Tone::Notice));
        tools.chain(notices).collect()
    }

    fn recent(&self) -> Vec<Detail> {
        let omitted = self.tools.len().saturating_sub(LIVE_TOOL_ROWS);
        let (earlier, recent) = self.tools.split_at(omitted);
        let mut lines = Vec::new();
        if omitted > 0 {
            lines.push(Detail::summary(
                count(omitted, "earlier call", "earlier calls"),
                earlier,
                "Ctrl+T for details",
            ));
        }
        lines.extend(recent.iter().map(Tool::detail));
        lines
    }

    fn notices(&self) -> Vec<String> {
        let mut notices = Vec::new();
        if self.saves != 0 {
            notices.push(format!(
                "Saved {}",
                count(self.saves, "workspace memory", "workspace memories")
            ));
        }
        if self.memories != 0 {
            notices.push(format!(
                "Added {} to context",
                count(self.memories, "memory", "memories")
            ));
        }
        notices
    }
}

fn issue_counts(tools: &[Tool<'_>]) -> Vec<(String, Tone)> {
    let mut failed = 0;
    let mut declined = 0;
    let mut unknown = 0;
    let mut pending = 0;
    for tool in tools {
        match tool.result.as_ref().map(|result| result.outcome) {
            Some(ToolOutcome::Succeeded) => {}
            Some(ToolOutcome::Failed) if tool.delegation_declined() => declined += 1,
            Some(ToolOutcome::Failed) => failed += usize::from(!tool.failed_read),
            Some(ToolOutcome::Unknown) => unknown += 1,
            None => pending += 1,
        }
    }
    [
        (declined, "declined", Tone::Notice),
        (failed, "failed", Tone::Error),
        (unknown, "unknown", Tone::Warning),
        (pending, "pending", Tone::Working),
    ]
    .into_iter()
    .filter(|(total, _, _)| *total > 0)
    .map(|(total, label, tone)| (format!("{total} {label}"), tone))
    .collect()
}

fn tool_label(name: &str) -> &str {
    match name {
        "ask_user" => "Asked a question",
        "subagent.wait" => "Wait for sub-agent results",
        "subagent.spawn" => "Advisory request",
        "subagent.implement" => "Private patch request",
        "subagent.explore" => "Explorer request",
        "tools.execute" => "Run Lua program",
        "workspace.read" => "Read workspace file",
        "workspace.list" => "Listed workspace files",
        "workspace.search" => "Searched workspace files",
        "knowledge.discover" => "Discovered knowledge directories",
        "knowledge.init" => "Workspace knowledge setup",
        "knowledge.list" => "Listed knowledge notes",
        "knowledge.find" | "knowledge.search" => "Searched knowledge notes",
        "knowledge.read" | "knowledge.open" => "Read knowledge note",
        "knowledge.outline" => "Outlined knowledge note",
        "knowledge.edit" => "Knowledge edit",
        "knowledge.save" => "Knowledge save",
        "web.search" => "Searched the web",
        "web.fetch" => "Read web page",
        "workspace.git" => "Inspected Git repository",
        "workspace.command" => "Workspace command",
        "workspace.edit" => "Workspace edit",
        "workspace.command_result" => "Read command outcome",
        "session.tool_result" => "Retrieved saved tool result",
        "session.search_context" => "Searched saved context",
        _ => name,
    }
}

fn active_tool_label(name: &str) -> String {
    match name {
        "subagent.wait" => "Waiting for sub-agent results".into(),
        "workspace.list" | "workspace.read" => "Reading workspace".into(),
        "workspace.search" => "Searching workspace".into(),
        "knowledge.discover" | "knowledge.list" => "Listing knowledge notes".into(),
        "knowledge.init" => "Setting up workspace knowledge".into(),
        "knowledge.find" | "knowledge.search" => "Searching knowledge notes".into(),
        "knowledge.read" | "knowledge.open" => "Reading knowledge note".into(),
        "knowledge.outline" => "Outlining knowledge note".into(),
        "knowledge.edit" => "Editing knowledge note".into(),
        "knowledge.save" => "Saving knowledge note".into(),
        "web.search" => "Searching the web".into(),
        "web.fetch" => "Reading web page".into(),
        "session.search_context" => "Searching saved context".into(),
        "workspace.git" => "Inspecting Git repository".into(),
        "workspace.edit" | "workspace.replace" => "Working on edit".into(),
        "workspace.command" => "Running command".into(),
        "workspace.command_result" => "Reading command result".into(),
        _ => format!("Running {name}"),
    }
}

fn outcome_label(outcome: ToolOutcome) -> &'static str {
    match outcome {
        ToolOutcome::Succeeded => "succeeded",
        ToolOutcome::Failed => "failed",
        ToolOutcome::Unknown => "unknown",
    }
}

fn count(value: usize, singular: &str, plural: &str) -> String {
    format!("{value} {}", if value == 1 { singular } else { plural })
}
