use rexy_protocol::{
    ActivityItem, ActivityPage, ActivityRecord, EditState, EditSummary, ToolOutcome, WorkStep,
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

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
    pub(crate) edit_notice: Option<String>,
    records: BTreeMap<i64, ActivityRecord>,
    pub(crate) tool_events: usize,
    expanded: BTreeMap<i64, bool>,
    work: Option<WorkStep>,
    applied: Option<BTreeSet<i64>>,
}

impl Activity {
    pub(crate) fn new(tools: ToolVisibility, notices: bool) -> Self {
        Self {
            tools,
            notices,
            position: None,
            detail_offset: 0,
            edit_notice: None,
            records: BTreeMap::new(),
            tool_events: 0,
            expanded: BTreeMap::new(),
            work: None,
            applied: None,
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new(self.tools, self.notices);
    }

    pub(crate) fn ingest(&mut self, page: ActivityPage, after: i64, through: i64) {
        self.work = page.work;
        for record in page.records {
            if (after < record.sequence && record.sequence <= through)
                && (0 < record.turn && record.turn <= record.sequence)
            {
                self.record(record);
            }
        }
    }

    pub(crate) fn legacy_tool(&mut self, sequence: i64, name: String, outcome: ToolOutcome) {
        self.record(ActivityRecord {
            sequence,
            turn: sequence,
            item: ActivityItem::Tool { name, outcome },
        });
    }

    fn record(&mut self, record: ActivityRecord) {
        let tool = matches!(record.item, ActivityItem::Tool { .. });
        if self.records.insert(record.sequence, record).is_none() && tool {
            self.tool_events += 1;
        }
    }

    pub(crate) fn work_label(&self) -> Option<String> {
        Some(match self.work.as_ref()? {
            WorkStep::Preparing => "Preparing next step".into(),
            WorkStep::WaitingForModel => "Waiting for model".into(),
            WorkStep::WritingReply => "Writing reply".into(),
            WorkStep::Tool { name } => match name.as_str() {
                "workspace.list" | "workspace.read" => "Reading workspace".into(),
                "workspace.search" => "Searching workspace".into(),
                "workspace.edit" | "workspace.replace" => "Working on edit".into(),
                "workspace.command" => "Running command".into(),
                "workspace.command_result" => "Reading command result".into(),
                _ => format!("Running {name}"),
            },
        })
    }

    pub(crate) fn observe_edits(&mut self, edits: &[EditSummary]) {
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
        let mut turns = BTreeMap::new();
        for (_, record) in self.records.range(..=through) {
            let turn = turns.entry(record.turn).or_insert_with(|| Turn {
                id: record.turn,
                first: record.sequence,
                tools: Vec::new(),
                saves: 0,
                memories: 0,
            });
            match &record.item {
                ActivityItem::Tool { name, outcome } => turn.tools.push((name.as_str(), *outcome)),
                ActivityItem::MemorySaved => turn.saves += 1,
                ActivityItem::MemoryContext { count } => turn.memories = turn.memories.max(*count),
            }
        }
        turns.into_values().collect()
    }

    pub(crate) fn transcript(&self, through: i64) -> Vec<(i64, i64, String)> {
        self.turns(through)
            .into_iter()
            .filter_map(|turn| {
                let mut lines = if self.tools != ToolVisibility::Hidden && self.is_expanded(turn.id)
                {
                    turn.tool_details()
                } else {
                    let mut lines = Vec::new();
                    if self.tools != ToolVisibility::Hidden {
                        if let Some(summary) = turn.successes() {
                            lines.push(summary);
                        }
                    }
                    lines.extend(
                        turn.tools
                            .iter()
                            .filter(|(_, outcome)| !matches!(outcome, ToolOutcome::Succeeded))
                            .map(|&(name, outcome)| tool_label(name, outcome)),
                    );
                    lines
                };
                if self.notices {
                    lines.extend(turn.notices());
                }
                (!lines.is_empty()).then(|| (turn.id, turn.first, lines.join("\n")))
            })
            .collect()
    }
}

pub(crate) struct Turn<'a> {
    pub(crate) id: i64,
    first: i64,
    tools: Vec<(&'a str, ToolOutcome)>,
    saves: usize,
    memories: usize,
}

impl Turn<'_> {
    fn successes(&self) -> Option<String> {
        let mut counts = BTreeMap::new();
        for &(name, outcome) in &self.tools {
            if matches!(outcome, ToolOutcome::Succeeded) {
                *counts.entry(name).or_insert(0) += 1;
            }
        }
        let lines: Vec<_> = counts
            .into_iter()
            .map(|(name, amount)| match name {
                "workspace.read" => count(amount, "file read", "file reads"),
                "workspace.list" => count(amount, "directory listing", "directory listings"),
                "workspace.search" => count(amount, "Workspace search", "Workspace searches"),
                "workspace.command" => count(
                    amount,
                    "Command review requested",
                    "Command reviews requested",
                ),
                "workspace.edit" => count(amount, "Edit proposed", "Edits proposed"),
                "workspace.command_result" => format!(
                    "Checked {}",
                    count(amount, "command result", "command results")
                ),
                _ => format!("{name} ×{amount}"),
            })
            .collect();
        (!lines.is_empty()).then(|| lines.join(" · "))
    }

    pub(crate) fn title(&self) -> String {
        let mut parts = self.successes().into_iter().collect::<Vec<_>>();
        let failed = self
            .tools
            .iter()
            .filter(|(_, state)| !matches!(state, ToolOutcome::Succeeded))
            .count();
        if failed != 0 {
            parts.push(count(failed, "tool issue", "tool issues"));
        }
        parts.extend(self.notices());
        parts.join(" · ")
    }

    pub(crate) fn details(&self) -> Vec<String> {
        let mut details = self.tool_details();
        details.extend(self.notices());
        details
    }

    fn tool_details(&self) -> Vec<String> {
        self.tools
            .iter()
            .map(|&(name, outcome)| tool_label(name, outcome))
            .collect()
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

fn tool_label(name: &str, outcome: ToolOutcome) -> String {
    let text = match name {
        "workspace.read" => "Read workspace file",
        "workspace.list" => "Listed workspace files",
        "workspace.search" => "Searched workspace files",
        "workspace.command" => "Requested command approval",
        "workspace.edit" => "Proposed workspace edit",
        "workspace.command_result" => "Read command outcome",
        "session.tool_result" => "Retrieved saved tool result",
        _ => name,
    };
    match outcome {
        ToolOutcome::Succeeded => text.into(),
        ToolOutcome::Failed => format!("{text} (failed)"),
        ToolOutcome::Unknown => format!("{text} (outcome unknown)"),
    }
}

fn count(value: usize, singular: &str, plural: &str) -> String {
    format!("{value} {}", if value == 1 { singular } else { plural })
}
