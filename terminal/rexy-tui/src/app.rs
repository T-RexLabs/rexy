//! The TUI application state machine: session state, phases, and the types the view reads.

use crate::{
    actions::Palette,
    activity::Activity,
    commands::CommandPanel,
    composer::Composer,
    connection::Connection,
    diff::Preview,
    drafts,
    edits::Edits,
    follow::Following,
    history::{Context, Jump, Search},
    models,
    pacing::Pacer,
    queue::Queue,
    references::{self, Target},
    sessions::{self, Picker},
    theme::MarkdownColors,
    ui::Ui,
    view::Viewport,
};
use crossterm::event::KeyEvent;
use rexy_protocol::{Call, Generation, ServerInfo, VERSION};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    io,
    path::PathBuf,
    rc::Rc,
    time::Instant,
};

pub(crate) enum Input {
    Key(KeyEvent),
    Paste(String),
}

pub(crate) const HISTORY_RESULTS_TITLE: &str = "Workspace history";

pub(crate) struct App {
    pub(crate) history_findings: Vec<rexy_protocol::HistoryFinding>,
    pub(crate) work_goal: Option<rexy_protocol::WorkGoal>,
    pub(crate) pending_findings: u32,
    pub(crate) info: Option<ServerInfo>,
    pub(crate) session: Option<String>,
    pub(crate) transcript: Vec<Line>,
    tasks: BTreeMap<i64, crate::task_result::History>,
    draft: Option<Rc<Draft>>,
    pub(crate) mode: ConnectionMode,
    pub(crate) composer: Composer,
    composer_width: u16,
    queue_editor_width: u16,
    pub(crate) draft_store: Option<drafts::Store>,
    pub(crate) recent_workspaces: Option<crate::recent_workspaces::Store>,
    saved_composer: Option<drafts::Saved>,
    pub(crate) phase: Phase,
    /// The provider's explanation recorded with the latest suspension.
    pub(crate) suspension_detail: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) scroll: usize,
    pub(crate) scroll_through: i64,
    pub(crate) scroll_height: Option<u16>,
    scroll_draft: Option<Rc<Draft>>,
    pub(crate) viewport: Viewport,
    pub(crate) open_file: Option<String>,
    pub(crate) jump: Option<Jump>,
    pub(crate) search: Option<Search>,
    pub(crate) context: Option<Context>,
    pub(crate) queue: Option<Queue>,
    interrupted_queue: Option<(String, Queue)>,
    pub(crate) title: Option<String>,
    pub(crate) fallback_title: Option<String>,
    pub(crate) conversation: Option<rexy_protocol::Conversation>,
    pub(crate) result: Option<ResultView>,
    pub(crate) status: Option<String>,
    pub(crate) submission: Submission,
    command_draft: Option<Composer>,
    return_palette: Option<Palette>,
    result_stack: Vec<ResultView>,
    session_drafts: BTreeMap<String, SessionDraft>,
    pub(crate) picker: Option<Picker>,
    pub(crate) session_editor: Option<sessions::Editor>,
    pub(crate) palette: Option<Palette>,
    pub(crate) slash: Option<usize>,
    pub(crate) models: Option<models::Picker>,
    model_catalog_generation: u64,
    pub(crate) theme_picker: Option<theme_picker::ThemePicker>,
    pub(crate) current_model: Option<String>,
    pub(crate) context_window_tokens: Option<u32>,
    pub(crate) current_provider: Option<String>,
    pub(crate) suspended_children: usize,
    pub(crate) child_reviews: Vec<rexy_protocol::ChildReview>,
    pub(crate) inline: Option<inline::Review>,
    presented: Vec<inline::Target>,
    access_sending: Option<String>,
    pub(crate) question: Option<rexy_protocol::Question>,
    answer_draft: Composer,
    presented_question: Option<i64>,
    delegation: Option<rexy_protocol::DelegationMode>,
    verification: Option<bool>,
    pub(crate) access: Option<rexy_protocol::AccessRequest>,
    pub(crate) access_review: Option<(String, u16)>,
    pub(crate) permission_profile: Option<rexy_protocol::PermissionProfile>,
    pub(crate) workspace_mode: Option<rexy_protocol::WorkspaceMode>,
    pub(crate) references: Option<references::Picker>,
    pub(crate) lua_dialog: Option<crate::lua_dialog::Dialog>,
    pub(crate) switch: Option<Switch>,
    reference_target: Option<Target>,
    pub(crate) ui: Ui,
    pub(crate) show_workspace: bool,
    pub(crate) workspace_scroll: u16,
    pub(crate) commands: CommandPanel,
    pub(crate) edits: Edits,
    pub(crate) activity: Activity,
    pub(crate) improvement_suggestion: Option<i64>,
    improvement_poll: Option<(String, i64)>,
    training_poll: Option<(String, i64)>,
    training_export: Option<(String, i64, std::path::PathBuf)>,
    opening_training_profile: Option<(String, i64)>,
    next_improvement_poll: Instant,
    pacer: Pacer,
    following: Following,
    requested_session: Option<String>,
    cursor: i64,
    older: older::Older,
    pub(crate) replaying: bool,
    unanswered: BTreeSet<Unanswered>,
    pending_send: Option<(String, String)>,
    paused: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Submission {
    Idle,
    Sending,
    Acknowledged,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Unanswered {
    History,
    Open,
    List,
    SessionEdit,
    ModelCatalog,
    ModelSelect,
    PermissionChange,
}

#[derive(Eq, PartialEq)]
pub(crate) enum ConnectionMode {
    Stdio,
    Offline,
    Attached,
}

struct SessionDraft {
    composer: Composer,
    pending: Option<(String, String)>,
    saved: Option<drafts::Saved>,
}

pub(crate) struct ResultView {
    pub(crate) choices: Option<choices::Panel>,
    pub(crate) proposal: Option<delegation::ProposalReview>,
    pub(crate) title: &'static str,
    pub(crate) text: String,
    pub(crate) scroll: u16,
    pub(crate) profile_cursor: Option<usize>,
    pub(crate) shares: Vec<rexy_protocol::SessionShare>,
    pub(crate) suggestion: Option<crate::improvements::SuggestionReview>,
    pub(crate) improvement_actions: crate::improvements::Actions,
    pub(crate) task_source: Option<i64>,
    pub(crate) task_edits: Option<results::TaskEditPage>,
}

pub(crate) enum Switch {
    Workspace(PathBuf),
    Endpoint(PathBuf),
}

pub(crate) struct Line {
    pub(crate) kind: LineKind,
    pub(crate) text: String,
    pub(crate) sequence: i64,
    pub(crate) anchor: i64,
    pub(crate) metadata: MessageMetadata,
    pub(crate) edit: Option<Preview>,
    pub(crate) delegated_edit: Option<i64>,
    pub(crate) command_expanded: Option<bool>,
    markdown: OnceCell<crate::markdown::Document>,
}

pub(crate) struct Draft {
    text: String,
    pub(crate) markdown: crate::markdown::Document,
}

impl Draft {
    pub(crate) fn new(text: String, colors: MarkdownColors) -> Self {
        let markdown = crate::markdown::Document::parse(&text, colors);
        Self { text, markdown }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct MessageMetadata {
    pub(crate) at_ms: Option<i64>,
    pub(crate) generation: Option<Generation>,
    pub(crate) turn_elapsed_ms: Option<u64>,
}

impl Line {
    pub(crate) fn message(
        sequence: i64,
        anchor: i64,
        kind: LineKind,
        text: String,
        metadata: MessageMetadata,
    ) -> Self {
        Self {
            kind,
            text,
            sequence,
            anchor,
            metadata,
            edit: None,
            delegated_edit: None,
            markdown: OnceCell::new(),
            command_expanded: None,
        }
    }

    pub(crate) fn markdown(&self, colors: MarkdownColors) -> Option<&crate::markdown::Document> {
        (self.kind == LineKind::Assistant).then(|| {
            self.markdown
                .get_or_init(|| crate::markdown::Document::parse(&self.text, colors))
        })
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum LineKind {
    User,
    Assistant,
    Tool,
    AppliedEdit,
}

impl LineKind {
    /// The role `ui.lua` sees for a transcript line.
    pub(crate) fn lua_role(self) -> crate::ui::conversation::Role {
        use crate::ui::conversation::Role;
        match self {
            Self::User => Role::User,
            Self::Assistant => Role::Assistant,
            Self::Tool => Role::Tool,
            Self::AppliedEdit => Role::Edit,
        }
    }
}

#[derive(Eq, PartialEq)]
pub(crate) enum Phase {
    Connecting,
    Ready,
    Starting,
    Queued,
    WaitingForAgent,
    Running,
    Pausing,
    Paused,
    Stopped(String),
    Disconnected,
}

impl Phase {
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Connecting => "Connecting",
            Self::Ready => "Ready",
            Self::Starting => "Starting…",
            Self::Queued => "Queued",
            Self::WaitingForAgent => "Waiting for sub-agent results",
            Self::Running => "Working",
            Self::Pausing => "Pausing",
            Self::Paused => "Paused",
            Self::Stopped(_) => "Stopped",
            Self::Disconnected => "Disconnected",
        }
    }

    pub(crate) fn can_pause(&self) -> bool {
        matches!(self, Self::Starting | Self::Queued | Self::Running)
    }
}

mod activity;
pub(crate) mod choices;
mod commands;
mod compose;
mod delegation;
mod events;
mod history;
pub(crate) mod inline;
mod input;
mod learning;
mod lua;
mod model_picker;
mod navigation;
mod notices;
mod older;
mod queue;
mod replies;
mod results;
mod review;
mod roadmap;
mod session;
mod session_info;
#[cfg(test)]
mod tests;
mod theme_picker;

impl App {
    pub(crate) fn new(requested_session: Option<String>, ui: Ui) -> Self {
        Self {
            info: None,
            history_findings: Vec::new(),
            work_goal: None,
            pending_findings: 0,
            session: None,
            transcript: Vec::new(),
            tasks: BTreeMap::new(),
            draft: None,
            mode: ConnectionMode::Stdio,
            composer: Composer::default(),
            composer_width: 76,
            queue_editor_width: crate::view::queue_editor_width(80),
            draft_store: None,
            recent_workspaces: None,
            saved_composer: None,
            phase: Phase::Connecting,
            suspension_detail: None,
            error: None,
            scroll: 0,
            scroll_height: None,
            scroll_draft: None,
            viewport: Viewport::default(),
            open_file: None,
            scroll_through: 0,
            jump: None,
            search: None,
            context: None,
            queue: None,
            interrupted_queue: None,
            command_draft: None,
            return_palette: None,
            result_stack: Vec::new(),
            title: None,
            fallback_title: None,
            conversation: None,
            result: None,
            status: None,
            submission: Submission::Idle,
            session_drafts: BTreeMap::new(),
            picker: None,
            session_editor: None,
            palette: None,
            slash: None,
            models: None,
            model_catalog_generation: 0,
            theme_picker: None,
            current_model: None,
            context_window_tokens: None,
            current_provider: None,
            workspace_mode: None,
            permission_profile: None,
            suspended_children: 0,
            child_reviews: Vec::new(),
            inline: None,
            presented: Vec::new(),
            access_sending: None,
            question: None,
            answer_draft: Composer::default(),
            presented_question: None,
            delegation: None,
            verification: None,
            access: None,
            access_review: None,
            references: None,
            lua_dialog: None,
            switch: None,
            reference_target: None,
            activity: Activity::new(ui.tools, ui.activity_notices),
            improvement_suggestion: None,
            improvement_poll: None,
            training_poll: None,
            training_export: None,
            opening_training_profile: None,
            next_improvement_poll: Instant::now(),
            pacer: Pacer::default(),
            following: Following::default(),
            ui,
            show_workspace: false,
            workspace_scroll: 0,
            commands: CommandPanel::default(),
            edits: Edits::default(),
            requested_session,
            cursor: 0,
            older: older::Older::default(),
            replaying: false,
            unanswered: BTreeSet::new(),
            pending_send: None,
            paused: false,
        }
    }

    pub(crate) fn initialize(connection: &Connection) -> io::Result<()> {
        connection.send(Call::Initialize { version: VERSION })
    }

    pub(crate) fn reconnect(&mut self, connection: &Connection) -> io::Result<()> {
        if let Some(session) = self.park_draft() {
            self.requested_session = Some(session);
        }
        self.unanswered.clear();
        self.improvement_poll = None;
        self.training_poll = None;
        self.training_export = None;
        self.error = None;
        self.replaying = false;
        self.phase = Phase::Connecting;
        Self::initialize(connection)
    }

    /// Shows the reconnect prompt after the client could not use a server reply.
    ///
    /// The session and composer draft stay as they were, so Ctrl+R reopens the
    /// same session with a fresh history replay.
    pub(crate) fn lose_sync(&mut self, error: &io::Error) {
        self.disconnected();
        self.error = Some(format!(
            "Rexy lost sync with the server: {error}. Press Ctrl+R to reconnect."
        ));
    }

    fn disconnected(&mut self) {
        self.cancel_theme();
        self.inline = None;
        self.access_review = None;
        self.phase = Phase::Disconnected;
        self.submission = Submission::Idle;
        self.replaying = false;
        self.older = older::Older::default();
        self.result = None;
        self.return_palette = None;
        self.clear_draft();
        self.commands.visible = false;
        self.edits.visible = false;
        self.activity.position = None;
        self.activity.output_request = None;
        self.show_workspace = false;
        self.workspace_scroll = 0;
        self.picker = None;
        self.session_editor = None;
        self.palette = None;
        self.slash = None;
        self.models = None;
        self.search = None;
        self.context = None;
        if let (Some(session), Some(queue)) = (&self.session, self.queue.take()) {
            self.interrupted_queue = Some((session.clone(), queue));
        }
        self.references = None;
        self.reference_target = None;
    }

    pub(crate) fn sending_prompt(&self) -> bool {
        self.submission == Submission::Sending
    }
}

fn usage_text(usage: &rexy_protocol::UsageReport) -> String {
    let measurement = |tokens: u64, count: u64| {
        if count == 0 {
            "Not reported".to_owned()
        } else {
            let partial = if count < usage.responses {
                " (partial)"
            } else {
                ""
            };
            format!(
                "{tokens} tokens{partial}; {count}/{} responses measured",
                usage.responses
            )
        }
    };
    format!("Saved conversation responses: {}\nInput: {}\nOutput: {}\nCache reads: {}\nCache writes: {}\n\nIncludes saved routing, compaction and tool-proposal responses. Excludes inherited history, unsaved calls and separate evaluator requests. No cost or quota estimate.",
        usage.responses,
        measurement(usage.input_tokens, usage.input_measurements),
        measurement(usage.output_tokens, usage.output_measurements),
        measurement(usage.cached_input_tokens, usage.cached_input_measurements),
        measurement(usage.cache_write_tokens, usage.cache_write_measurements))
}

pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .filter_map(|ch| match ch {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            ch if ch.is_control() => None,
            ch => Some(ch),
        })
        .collect()
}

fn identifier(length: usize) -> io::Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes[..length]).map_err(|error| io::Error::other(error.to_string()))?;
    let mut id = String::with_capacity(length * 2);
    for byte in &bytes[..length] {
        write!(id, "{byte:02x}").map_err(io::Error::other)?;
    }
    Ok(id)
}
