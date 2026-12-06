use crate::{
    actions::{self, Action, Palette, Priority},
    activity::Activity,
    commands::{Action as CommandAction, CommandPanel},
    composer::{self, Composer},
    connection::{Connection, Notice},
    diff::Preview,
    drafts,
    edits::{Action as EditAction, Edits},
    follow::Following,
    history::{Context, Jump, Search},
    keys, models,
    pacing::Pacer,
    queue::{Action as QueueAction, Queue},
    references::{self, Suggestion, Target},
    sessions::{self, Picker},
    theme::MarkdownColors,
    ui::{AnnotatedMessage, CommandResult, Effect, KeyOutcome, Level, Screen, State, Submit, Ui},
    view::Viewport,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use rexy_protocol::{
    Call, EventItem, EventPage, Generation, ImprovementCall, ModelChoices, Reference, ServerInfo,
    SessionSummary, VERSION,
};
use serde_json::Value;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    io,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) enum Input {
    Key(KeyEvent),
    Paste(String),
}

pub(crate) const HISTORY_RESULTS_TITLE: &str = "Workspace history";

pub(crate) struct App {
    pub(crate) history_findings: Vec<rexy_protocol::HistoryFinding>,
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
    return_result: Option<ResultView>,
    session_drafts: BTreeMap<String, SessionDraft>,
    pub(crate) picker: Option<Picker>,
    pub(crate) session_editor: Option<sessions::Editor>,
    pub(crate) palette: Option<Palette>,
    pub(crate) slash: Option<usize>,
    pub(crate) models: Option<models::Picker>,
    pub(crate) current_model: Option<String>,
    pub(crate) current_provider: Option<String>,
    pub(crate) access: Option<rexy_protocol::AccessRequest>,
    pub(crate) access_review: Option<(String, u16)>,
    pub(crate) workspace_mode: Option<rexy_protocol::WorkspaceMode>,
    pub(crate) references: Option<references::Picker>,
    pub(crate) lua_dialog: Option<crate::lua_dialog::Dialog>,
    pub(crate) switch: Option<Switch>,
    reference_target: Option<Target>,
    pub(crate) ui: Ui,
    pub(crate) show_workspace: bool,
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
    pub(crate) title: &'static str,
    pub(crate) text: String,
    pub(crate) scroll: u16,
    pub(crate) shares: Vec<rexy_protocol::SessionShare>,
    pub(crate) suggestion: Option<crate::improvements::SuggestionReview>,
    pub(crate) improvement_actions: crate::improvements::Actions,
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
            markdown: OnceCell::new(),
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
    Queued,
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
            Self::Queued => "Queued",
            Self::Running => "Working",
            Self::Pausing => "Pausing",
            Self::Paused => "Paused",
            Self::Stopped(_) => "Stopped",
            Self::Disconnected => "Disconnected",
        }
    }
}

impl App {
    pub(crate) fn new(requested_session: Option<String>, ui: Ui) -> Self {
        Self {
            info: None,
            history_findings: Vec::new(),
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
            saved_composer: None,
            phase: Phase::Connecting,
            suspension_detail: None,
            error: None,
            scroll: 0,
            scroll_height: None,
            scroll_draft: None,
            viewport: Viewport::default(),
            scroll_through: 0,
            jump: None,
            search: None,
            context: None,
            queue: None,
            interrupted_queue: None,
            command_draft: None,
            return_palette: None,
            return_result: None,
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
            current_model: None,
            current_provider: None,
            workspace_mode: None,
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
            commands: CommandPanel::default(),
            edits: Edits::default(),
            requested_session,
            cursor: 0,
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
        self.phase = Phase::Disconnected;
        self.submission = Submission::Idle;
        self.replaying = false;
        self.result = None;
        self.return_palette = None;
        self.clear_draft();
        self.commands.visible = false;
        self.edits.visible = false;
        self.activity.position = None;
        self.activity.output_request = None;
        self.show_workspace = false;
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

    /// Services the UI and fetches new events now.
    pub(crate) fn refresh(&mut self, connection: &Connection) -> io::Result<()> {
        self.refresh_with(connection, true)
    }

    /// The timer tick. While the server pushes progress, the event poll is
    /// only a fallback and runs less often.
    pub(crate) fn tick(&mut self, connection: &Connection) -> io::Result<()> {
        let poll = self.following.poll_due(Instant::now());
        self.refresh_with(connection, poll)
    }

    fn refresh_with(&mut self, connection: &Connection, poll_events: bool) -> io::Result<()> {
        // View callbacks run while drawing, so their effects wait for this tick.
        self.ui.run_timers(Instant::now());
        self.apply_ui_effects(connection)?;
        if poll_events {
            self.request_events(connection)?;
        }
        if let Some(session) = &self.session {
            if self.phase != Phase::Disconnected
                && self.improvement_poll.is_none()
                && self.training_poll.is_none()
                && Instant::now() >= self.next_improvement_poll
            {
                if let Some(id) = self.watched_draft() {
                    connection.send(Call::Improvement {
                        session: session.clone(),
                        request: ImprovementCall::DraftStatus { id },
                    })?;
                    self.improvement_poll = Some((session.clone(), id));
                    self.next_improvement_poll = Instant::now() + Duration::from_secs(1);
                } else if let Some(id) = self.watched_training() {
                    connection.send(Call::Improvement {
                        session: session.clone(),
                        request: ImprovementCall::TrainingStatus { id },
                    })?;
                    self.training_poll = Some((session.clone(), id));
                    self.next_improvement_poll = Instant::now() + Duration::from_secs(1);
                }
            }
        }
        Ok(())
    }

    /// Asks for events after the cursor unless a read is already in flight.
    fn request_events(&mut self, connection: &Connection) -> io::Result<()> {
        let Some(session) = &self.session else {
            return Ok(());
        };
        if self.phase != Phase::Disconnected
            && !self.unanswered.contains(&Unanswered::History)
            && !self.unanswered.contains(&Unanswered::Open)
        {
            connection.send(Call::Events {
                session: session.clone(),
                after: self.cursor,
            })?;
            self.unanswered.insert(Unanswered::History);
            self.following.polled(Instant::now());
        }
        Ok(())
    }

    fn subscribed(&mut self, session: &str) {
        if self.session.as_deref() == Some(session) {
            self.following.subscribed();
        }
    }

    /// An older server cannot push, so the timer poll stays at its full rate.
    #[allow(
        clippy::unnecessary_wraps,
        reason = "Matches the notice handler's result"
    )]
    fn subscription_rejected(&mut self) -> io::Result<()> {
        self.following.unsupported();
        Ok(())
    }

    /// Reads the change the server reported. A read in flight may have missed
    /// it, so the reply to that read triggers one more.
    fn progress(&mut self, session: &str, connection: &Connection) -> io::Result<()> {
        if self.session.as_deref() != Some(session) {
            return Ok(());
        }
        if self.unanswered.contains(&Unanswered::History)
            || self.unanswered.contains(&Unanswered::Open)
        {
            self.following.missed();
            return Ok(());
        }
        self.request_events(connection)
    }

    /// Advances the paced draft. Returns whether more text became visible.
    pub(crate) fn pace_draft(&mut self, now: Instant) -> bool {
        if !self.pacer.advance(now) {
            return false;
        }
        self.show_paced_draft();
        true
    }

    /// Returns how long until the paced draft reveals more text.
    pub(crate) fn pace_due(&self, now: Instant) -> Option<Duration> {
        self.pacer.next_due(now)
    }

    fn show_paced_draft(&mut self) {
        let text = self.pacer.visible();
        if self.draft.as_ref().map(|draft| draft.text.as_str()) != text {
            self.draft =
                text.map(|text| Rc::new(Draft::new(text.to_owned(), self.ui.theme.markdown)));
        }
    }

    fn clear_draft(&mut self) {
        self.pacer.target(None, Instant::now());
        self.draft = None;
    }

    fn watched_draft(&self) -> Option<i64> {
        self.result.as_ref()?.improvement_actions.watched_draft
    }

    fn watched_training(&self) -> Option<i64> {
        self.result.as_ref()?.improvement_actions.watched_training
    }

    fn take_training_poll(&mut self, session: &str, request: &ImprovementCall) -> Option<i64> {
        let ImprovementCall::TrainingStatus { id } = request else {
            return None;
        };
        if self
            .training_poll
            .as_ref()
            .is_some_and(|(owner, run)| owner == session && run == id)
        {
            self.training_poll = None;
            return Some(*id);
        }
        None
    }

    fn take_improvement_poll(&mut self, session: &str, request: &ImprovementCall) -> Option<i64> {
        let ImprovementCall::DraftStatus { id } = request else {
            return None;
        };
        if self
            .improvement_poll
            .as_ref()
            .is_some_and(|(owner, draft)| owner == session && draft == id)
        {
            self.improvement_poll = None;
            return Some(*id);
        }
        None
    }

    pub(crate) fn notice(&mut self, notice: Notice, connection: &Connection) -> io::Result<()> {
        let result = self.handle_notice(notice, connection);
        self.persist_draft();
        result
    }

    fn handle_notice(&mut self, notice: Notice, connection: &Connection) -> io::Result<()> {
        match notice {
            Notice::Reply(Call::Improvement { session, request }, result) => {
                self.receive_improvement(&session, &request, &result, connection)
            }
            Notice::Rejected(Call::Improvement { session, request }, error) => {
                self.improvement_rejected(&session, &request, error);
                Ok(())
            }
            Notice::Reply(Call::Goal { session, request }, result) => {
                if self.session.as_ref() == Some(&session) {
                    self.goal_reply(
                        serde_json::from_value(result)?,
                        matches!(request, rexy_protocol::GoalCall::Status { .. }),
                    );
                }
                Ok(())
            }
            Notice::Progress(session) => self.progress(&session, connection),
            Notice::Reply(call, result) => self.reply(call, result, connection),
            Notice::Rejected(Call::Subscribe { .. }, _) => self.subscription_rejected(),
            Notice::Rejected(Call::Goal { .. }, error) if error.code == -32601 => {
                self.error = Some("This Rexy server does not support file checks.".into());
                Ok(())
            }
            Notice::Rejected(Call::SessionCatalog, error) if error.code == -32601 => {
                connection.send(Call::List)
            }
            Notice::Rejected(call, error) => {
                match call {
                    Call::Events { .. } => {
                        self.unanswered.remove(&Unanswered::History);
                        self.disconnected();
                    }
                    Call::ToolOutput { session, sequence } => {
                        if !self.accept_tool_output(&session, sequence) {
                            return Ok(());
                        }
                    }
                    Call::Open { .. } | Call::SessionFork { .. } => {
                        self.unanswered.remove(&Unanswered::Open);
                        self.opening_training_profile = None;
                    }
                    Call::List | Call::SessionCatalog => {
                        self.unanswered.remove(&Unanswered::List);
                    }
                    Call::SessionRename { .. } | Call::SessionTag { .. } => {
                        self.unanswered.remove(&Unanswered::SessionEdit);
                    }
                    Call::SessionQueue { ref session } | Call::QueueRevise { ref session, .. }
                        if self.session.as_ref() == Some(session) =>
                    {
                        if let Some(queue) = &mut self.queue {
                            queue.waiting = false;
                            if queue.editor.is_some() {
                                queue.stale |= error.code == -32004
                                    || matches!(call, Call::SessionQueue { .. });
                            }
                            queue.failure = Some(error.message);
                            return Ok(());
                        }
                    }
                    Call::SharedRead { .. } if self.result.is_none() => {
                        self.result = self.return_result.take();
                    }
                    Call::CommandDecide { .. } => self.commands.deciding = false,
                    Call::EditDecide { .. } => self.edits.deciding = false,
                    Call::EditDiff { session, id } if self.session.as_deref() == Some(&session) => {
                        self.edits.save_diff(id, None);
                    }
                    Call::Send { .. } | Call::SendAfter { .. } => {
                        self.submission = Submission::Idle;
                    }
                    Call::ModelCatalog { .. } => {
                        self.unanswered.remove(&Unanswered::ModelCatalog);
                        self.models = None;
                    }
                    Call::ModelSelect { .. } => {
                        self.unanswered.remove(&Unanswered::ModelSelect);
                        if let Some(picker) = &mut self.models {
                            picker.saving = false;
                            picker.failure = Some(error.message);
                            return Ok(());
                        }
                    }
                    Call::References { .. } => self.reference_target = None,
                    Call::Initialize { .. } => {
                        self.disconnected();
                    }
                    _ => {}
                }
                self.error = Some(error.message);
                Ok(())
            }
            Notice::Closed(reason) => {
                self.disconnected();
                self.error = Some(reason);
                Ok(())
            }
        }
    }

    #[allow(clippy::too_many_lines, reason = "Route every reply in one match")]
    fn reply(&mut self, call: Call, result: Value, connection: &Connection) -> io::Result<()> {
        match call {
            Call::Goal { .. } | Call::Improvement { .. } => {}
            call @ (Call::HistorySearch { .. }
            | Call::HistoryRead { .. }
            | Call::HistorySend { .. }) => self.history_search_reply(&call, result)?,
            Call::Initialize { .. } => {
                self.accept_server(serde_json::from_value(result)?, connection)?;
            }
            Call::List => self.legacy_session_catalog(result, connection)?,
            Call::SessionCatalog => {
                self.session_catalog(serde_json::from_value(result)?, connection)?;
            }
            Call::SessionTag {
                session,
                tag,
                enabled,
            } => {
                self.tag_reply(&session, &tag, enabled, result["changed"] == true);
            }
            Call::ExtensionCatalog => {
                let entries: Vec<rexy_protocol::Extension> = serde_json::from_value(result)?;
                self.extension_catalog(&entries);
            }
            call @ (Call::Permissions | Call::PermissionsForget { .. }) => {
                self.permissions_reply(call, result)?;
            }
            Call::References { prefix } => {
                self.reference_reply(&prefix, serde_json::from_value(result)?);
            }
            Call::Open { session, .. } => {
                self.open_reply(session, connection)?;
                self.current_model = result["model"].as_str().map(str::to_owned);
                self.current_provider = result["model_provider"].as_str().map(str::to_owned);
            }
            Call::SessionFork { target, .. } => self.open_reply(target, connection)?,
            Call::SessionUsage { session } => {
                if self.session.as_deref() == Some(&session) && !self.has_surface() {
                    let usage: rexy_protocol::UsageReport = serde_json::from_value(result)?;
                    self.show_result("Session usage", usage_text(&usage));
                }
            }
            Call::SessionContext { session } => {
                self.context_reply(&session, result)?;
            }
            Call::SessionRename { session, .. } => self.rename_reply(&session, &result),
            Call::ModelCatalog { session } => {
                self.unanswered.remove(&Unanswered::ModelCatalog);
                let choices: ModelChoices = serde_json::from_value(result)?;
                if self.session.as_ref() == Some(&session) {
                    if let Some(picker) = self.models.as_mut() {
                        picker.load(choices);
                    }
                }
            }
            call @ (Call::AccessDecide { .. }
            | Call::SessionMode { .. }
            | Call::SessionVerification { .. }
            | Call::ModelSelect { .. }) => {
                self.session_policy_reply(call, result, connection)?;
            }
            Call::Send { .. } | Call::SendAfter { .. } => self.send_reply(&result, connection)?,
            call @ (Call::SessionQueue { .. } | Call::QueueRevise { .. }) => {
                self.queue_reply(call, result, connection)?;
            }
            Call::Events { .. } => self.history_reply(result, connection)?,
            Call::Subscribe { session } => self.subscribed(&session),
            Call::ToolOutput { session, sequence } => {
                self.tool_output_reply(&session, sequence, result)?;
            }
            call @ (Call::CommandDecide { .. }
            | Call::CommandOutput { .. }
            | Call::EditDecide { .. }
            | Call::EditRevert { .. }
            | Call::EditDiff { .. }) => self.review_reply(call, result, connection)?,
            call @ (Call::SessionShare { .. } | Call::SharedCatalog | Call::SharedRead { .. }) => {
                self.share_reply(&call, result)?;
            }
            Call::Interrupt { .. } => {
                if result["accepted"] == true {
                    self.paused = true;
                    self.phase = if self.phase == Phase::Running {
                        Phase::Pausing
                    } else {
                        Phase::Paused
                    };
                    self.refresh(connection)?;
                }
            }
            Call::Resume { .. } => {
                if result["accepted"] == true {
                    self.paused = false;
                    self.phase = Phase::Queued;
                    self.refresh(connection)?;
                }
            }
            call @ (Call::MemorySearch { .. }
            | Call::MemorySave { .. }
            | Call::MemoryForget { .. }
            | Call::MemoryShare { .. }) => self.memory_reply(call, result)?,
        }
        Ok(())
    }

    fn goal_reply(&mut self, reply: rexy_protocol::GoalReply, details: bool) {
        let goals = match reply {
            rexy_protocol::GoalReply::Capabilities { unavailable } => {
                self.show_result(
                    "File checks",
                    unavailable.unwrap_or_else(|| "Workspace file checks are available.".into()),
                );
                return;
            }
            rexy_protocol::GoalReply::List { goals } => goals,
            rexy_protocol::GoalReply::Status { goal } => vec![goal],
        };
        if goals.is_empty() {
            self.show_result("File checks", "No checks in this session.".into());
            return;
        }
        let mut text = String::new();
        for goal in goals {
            let status = match goal.status.as_str() {
                "completed" => "Pass",
                "failed" => "Fail",
                "needs_review" => "Needs review",
                status => status,
            };
            let revision = goal.revision.as_deref().unwrap_or(&goal.contract_digest);
            let _ = writeln!(
                text,
                "#{}  {}  {status}  ·  workspace.file {revision}",
                goal.id, goal.path
            );
            if details {
                let _ = writeln!(text, "Contract digest  {}", goal.contract_digest);
                if let Some(digest) = goal.verifier_digest {
                    let _ = writeln!(text, "Checker digest  {digest}");
                }
                if let Some(digest) = goal.observation_digest {
                    let _ = writeln!(text, "Observation digest  {digest}");
                }
            }
            if let Some(reason) = goal.diagnostic {
                let _ = writeln!(text, "  {}", reason.replace('_', " "));
            }
        }
        text.push_str("\nUse /goals to refresh, or /goals ID to inspect one check.");
        self.show_result("File checks", text);
    }

    fn file_goal(
        &mut self,
        action: Action,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        let request = match action {
            Action::VerifyFile if arguments == "status" => rexy_protocol::GoalCall::Capabilities,
            Action::VerifyFile => {
                let Ok(file) = serde_json::from_str(arguments) else {
                    self.error =
                        Some(r#"Use /verify-file {"path":"FILE","expected":"TEXT"}"#.into());
                    return Ok(false);
                };
                rexy_protocol::GoalCall::Check {
                    key: identifier(16)?,
                    file,
                }
            }
            _ if arguments.is_empty() => rexy_protocol::GoalCall::List,
            _ => {
                let Ok(id) = arguments.parse() else {
                    self.error = Some("Use /goals ID with the number of a file check.".into());
                    return Ok(false);
                };
                rexy_protocol::GoalCall::Status { id }
            }
        };
        connection.send(Call::Goal { session, request })?;
        Ok(true)
    }

    fn improvements(&mut self, arguments: &str, connection: &Connection) -> io::Result<bool> {
        let request = match crate::improvements::request(arguments) {
            Ok(request) => request,
            Err(reason) => {
                self.error = Some(reason);
                return Ok(false);
            }
        };
        self.request_improvement(request, connection)
    }

    fn training(&mut self, arguments: &str, connection: &Connection) -> io::Result<bool> {
        match crate::training::command(arguments) {
            Ok(crate::training::Command::Request(request)) => {
                self.request_improvement(*request, connection)
            }
            Ok(crate::training::Command::Use(id)) => self.request_improvement(
                ImprovementCall::TrainingUse {
                    id,
                    target: format!("trained-{}", identifier(5)?),
                },
                connection,
            ),
            Ok(crate::training::Command::Export { id, path }) => {
                if self
                    .training_export
                    .as_ref()
                    .is_some_and(|(owner, _, _)| Some(owner) != self.session.as_ref())
                {
                    self.training_export = None;
                }
                if self.training_export.is_some() {
                    self.error = Some("A profile export is already pending.".into());
                    return Ok(false);
                }
                if self.request_improvement(ImprovementCall::TrainingExport { id }, connection)? {
                    if let Some(owner) = self.session.clone() {
                        self.training_export = Some((owner, id, path));
                    }
                    return Ok(true);
                }
                Ok(false)
            }
            Err(reason) => {
                self.error = Some(reason);
                Ok(false)
            }
        }
    }

    fn request_improvement(
        &mut self,
        request: ImprovementCall,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        if self.mode == ConnectionMode::Attached {
            self.error = Some("Open Rexy locally to manage improvements.".into());
            return Ok(false);
        }
        if matches!(&request, ImprovementCall::DraftStatus { id } if self.improvement_poll.as_ref().is_some_and(|(owner, draft)| owner == &session && draft == id))
        {
            return Ok(true);
        }
        if matches!(&request, ImprovementCall::TrainingStatus { id } if self.training_poll.as_ref().is_some_and(|(owner, run)| owner == &session && run == id))
        {
            return Ok(true);
        }
        connection.send(Call::Improvement { session, request })?;
        Ok(true)
    }

    fn receive_improvement(
        &mut self,
        session: &str,
        request: &ImprovementCall,
        value: &Value,
        connection: &Connection,
    ) -> io::Result<()> {
        let poll = self.take_improvement_poll(session, request);
        let training = self.take_training_poll(session, request);
        if self.session.as_deref() == Some(session)
            && poll.is_none_or(|id| self.watched_draft() == Some(id))
            && training.is_none_or(|id| self.watched_training() == Some(id))
        {
            self.improvement_reply(request, value, connection)?;
        }
        Ok(())
    }

    fn improvement_reply(
        &mut self,
        request: &ImprovementCall,
        value: &Value,
        connection: &Connection,
    ) -> io::Result<()> {
        self.error = None;
        if let ImprovementCall::TrainingUse { id, .. } = request {
            if let Some(session) = value["training_session"].as_str() {
                self.open(session.to_owned(), connection)?;
                self.opening_training_profile = Some((session.to_owned(), *id));
            }
            return Ok(());
        }
        if let ImprovementCall::TrainingExport { id } = request {
            if self
                .training_export
                .as_ref()
                .is_some_and(|(owner, run, _)| Some(owner) == self.session.as_ref() && run == id)
            {
                if let Some((_, _, path)) = self.training_export.take() {
                    match crate::training::export(value, &path) {
                        Ok(()) => self.show_result(
                            "Training export",
                            format!("Saved profile.json and cases.json in {}", path.display()),
                        ),
                        Err(error) => self.show_result(
                            "Training export",
                            format!("Could not export to {}. {error}", path.display()),
                        ),
                    }
                }
            }
            return Ok(());
        }
        if let Some(text) = crate::training::summary(value) {
            let scroll = self
                .result
                .as_ref()
                .filter(|view| view.title == "Training")
                .map_or(0, |view| view.scroll);
            self.show_result("Training", text);
            if let Some(result) = &mut self.result {
                result.scroll = scroll;
                result.improvement_actions =
                    crate::improvements::Actions::for_reply(request, value);
            }
            return Ok(());
        }
        if let ImprovementCall::DismissSuggestion { id } = request {
            if self.improvement_suggestion == Some(*id) {
                self.improvement_suggestion = None;
            }
            self.result = None;
            return self.refresh(connection);
        }
        if value["suggestion"].is_object() {
            let (text, suggestion) = crate::improvements::suggestion_review(value)?;
            let scroll = self
                .result
                .as_ref()
                .filter(|view| {
                    view.suggestion
                        .as_ref()
                        .is_some_and(|previous| previous.id == suggestion.id)
                })
                .map_or(0, |view| view.scroll);
            self.result = Some(ResultView {
                title: "Improvement suggestion",
                text,
                scroll,
                shares: Vec::new(),
                suggestion: Some(suggestion),
                improvement_actions: crate::improvements::Actions::for_reply(request, value),
            });
        } else {
            if let Some(text) = crate::improvements::draft_result(request, value) {
                self.show_result("Improvement draft", text);
            } else {
                self.show_result("Improvements", crate::improvements::result(value)?);
            }
            if let Some(result) = &mut self.result {
                result.improvement_actions =
                    crate::improvements::Actions::for_reply(request, value);
            }
        }
        Ok(())
    }

    fn improvement_rejected(
        &mut self,
        session: &str,
        request: &ImprovementCall,
        error: rexy_protocol::RemoteError,
    ) {
        let poll = self.take_improvement_poll(session, request);
        let training = self.take_training_poll(session, request);
        if matches!(request, ImprovementCall::TrainingExport { id } if self.training_export.as_ref().is_some_and(|(owner, run, _)| owner == session && run == id))
        {
            self.training_export = None;
        }
        if self.session.as_deref() != Some(session)
            || poll.is_some_and(|id| self.watched_draft() != Some(id))
            || training.is_some_and(|id| self.watched_training() != Some(id))
        {
            return;
        }
        if training.is_some() {
            if let Some(result) = &mut self.result {
                result.improvement_actions.watched_training = None;
            }
        }
        if poll.is_some() {
            if let Some(result) = &mut self.result {
                result.improvement_actions.watched_draft = None;
                result.text = "Could not refresh the draft. Press R to try again.".into();
            }
        }
        self.error = Some(if error.code == -32601 {
            "This Rexy server does not support improvements.".into()
        } else {
            error.message
        });
    }

    fn send_reply(&mut self, reply: &Value, connection: &Connection) -> io::Result<()> {
        self.submission = if reply["added"] == true {
            Submission::Acknowledged
        } else {
            Submission::Idle
        };
        self.composer = Composer::default();
        self.pending_send = None;
        self.restore_command_draft();
        self.follow_latest();
        if !self.paused && matches!(self.phase, Phase::Ready | Phase::Stopped(_)) {
            self.phase = Phase::Queued;
        }
        self.refresh(connection)
    }

    fn legacy_session_catalog(&mut self, result: Value, connection: &Connection) -> io::Result<()> {
        let ids: Vec<String> = serde_json::from_value(result)?;
        let sessions = ids
            .into_iter()
            .map(|session| SessionSummary {
                session,
                tags: Vec::new(),
                title: None,
                fallback_title: None,
                preview: None,
                activity_ms: None,
            })
            .collect();
        self.session_catalog(sessions, connection)
    }

    fn context_reply(&mut self, session: &str, result: Value) -> io::Result<()> {
        if self.session.as_deref() == Some(session) && !self.has_surface() {
            self.context = Some(Context {
                report: serde_json::from_value(result)?,
                position: 0,
            });
        }
        Ok(())
    }

    fn rename_reply(&mut self, session: &str, result: &Value) {
        self.unanswered.remove(&Unanswered::SessionEdit);
        let title = result["title"].as_str();
        if self.session.as_deref() == Some(session) {
            self.title = title.map(str::to_owned);
        }
        if let Some(picker) = &mut self.picker {
            picker.update(session, |item| item.title = title.map(str::to_owned));
        }
        if self
            .session_editor
            .as_ref()
            .is_some_and(|editor| editor.session == session && editor.tags.is_none())
        {
            self.session_editor = None;
            if self.picker.is_none() {
                self.return_palette = None;
            }
        }
        self.error = None;
        self.local_notice("Session renamed.".into());
    }

    fn tag_reply(&mut self, session: &str, tag: &str, enabled: bool, changed: bool) {
        self.unanswered.remove(&Unanswered::SessionEdit);
        if let Some(picker) = &mut self.picker {
            picker.update(session, |item| {
                sessions::update_tags(&mut item.tags, tag, enabled);
            });
        }
        if let Some(editor) = self
            .session_editor
            .as_mut()
            .filter(|editor| editor.session == session)
        {
            editor.tag_saved(tag, enabled);
        }
        if self.session.as_deref() == Some(session) && changed {
            let action = if enabled { "Added" } else { "Removed" };
            self.local_notice(format!("{action} session tag {tag}."));
        }
        self.error = None;
    }

    fn model_select_reply(&mut self, session: &str, model: String, result: &Value) {
        self.unanswered.remove(&Unanswered::ModelSelect);
        if self.session.as_deref() != Some(session) {
            return;
        }
        if let Some(picker) = &self.models {
            self.current_provider = picker
                .manual_connection
                .as_ref()
                .map(|(_, provider)| provider.clone())
                .or_else(|| {
                    picker
                        .matches()
                        .get(picker.position)
                        .map(|entry| entry.provider.clone())
                });
        }
        self.models = None;
        self.return_palette = None;
        if result["changed"] != false {
            let retry = if result["retry"] == true {
                " Press Ctrl+R to retry the saved prompt."
            } else {
                ""
            };
            self.local_notice(format!("Model changed to {model}.{retry}"));
            self.current_model = Some(model);
        }
    }

    fn history_reply(&mut self, result: Value, connection: &Connection) -> io::Result<()> {
        self.unanswered.remove(&Unanswered::History);
        self.events(serde_json::from_value(result)?, connection)?;
        if self.following.take_missed() {
            self.request_events(connection)?;
        }
        Ok(())
    }

    fn session_policy_reply(
        &mut self,
        call: Call,
        result: Value,
        connection: &Connection,
    ) -> io::Result<()> {
        match call {
            Call::AccessDecide { .. } => self.refresh(connection)?,
            Call::SessionMode { session, .. } => {
                if self.session.as_ref() == Some(&session) {
                    self.workspace_mode = Some(serde_json::from_value(result)?);
                }
            }
            Call::SessionVerification { enabled, .. } => {
                let setting = if enabled { "on" } else { "off" };
                self.local_notice(format!("Task verification {setting} for this session."));
            }
            Call::ModelSelect { session, model, .. } => {
                self.model_select_reply(&session, model, &result);
                self.refresh(connection)?;
            }
            _ => return Err(io::Error::other("Unexpected session policy reply")),
        }
        Ok(())
    }

    fn review_reply(
        &mut self,
        call: Call,
        result: Value,
        connection: &Connection,
    ) -> io::Result<()> {
        match call {
            Call::CommandDecide { .. } => {
                self.commands.deciding = false;
                self.error = None;
                self.refresh(connection)?;
            }
            Call::CommandOutput { session, id } => {
                if self.session.as_deref() == Some(&session) {
                    self.commands
                        .save_output(id, serde_json::from_value(result)?);
                }
            }
            Call::EditDecide { .. } => {
                self.edits.deciding = false;
                self.error = None;
                self.refresh(connection)?;
            }
            Call::EditRevert { session, .. } => {
                if self.session.as_deref() == Some(&session) {
                    self.error = None;
                    self.status = Some(format!(
                        "Reverse edit #{} prepared. Review it before applying.",
                        result["id"]
                    ));
                    if let Some(id) = result["id"].as_i64() {
                        self.edits.open_prepared(id);
                    }
                    self.refresh(connection)?;
                }
            }
            Call::EditDiff { session, id } => {
                if self.session.as_deref() == Some(&session) {
                    self.edits.save_diff(id, serde_json::from_value(result)?);
                }
            }
            _ => return Err(io::Error::other("Invalid review reply")),
        }
        Ok(())
    }

    fn share_reply(&mut self, call: &Call, result: Value) -> io::Result<()> {
        let text = match call {
            Call::SessionShare { enabled: true, .. } => format!(
                "Shared transcript {}",
                result["id"].as_str().unwrap_or_default()
            ),
            Call::SessionShare { enabled: false, .. } if result["removed"] == true => {
                "Revoked the shared transcript.".into()
            }
            Call::SessionShare { .. } => "No shared transcript to revoke.".into(),
            Call::SharedCatalog => {
                let shares = serde_json::from_value(result)?;
                self.result = Some(ResultView {
                    title: "Shared sessions",
                    text: "No transcripts shared with this workspace.".into(),
                    scroll: 0,
                    shares,
                    suggestion: None,
                    improvement_actions: crate::improvements::Actions::default(),
                });
                return Ok(());
            }
            Call::SharedRead { .. } => {
                let snapshot: rexy_protocol::SharedTranscript = serde_json::from_value(result)?;
                let mut text = format!(
                    "Shared snapshot of {} from {}",
                    snapshot.share.session, snapshot.share.workspace
                );
                for message in snapshot.messages {
                    let sender = if message.assistant { "Rexy" } else { "User" };
                    let _ = write!(text, "\n\n{sender}\n{}", message.text);
                }
                text
            }
            _ => return Err(io::Error::other("Invalid shared transcript reply")),
        };
        match call {
            Call::SharedRead { .. } => self.show_result("Shared transcript", text),
            _ => self.local_notice(text),
        }
        Ok(())
    }

    /// Sends `/permissions` to the server, or reports how to use it.
    fn permissions(&mut self, arguments: &str, connection: &Connection) -> io::Result<bool> {
        match crate::permissions::call(arguments) {
            Ok(call) => {
                connection.send(call)?;
                Ok(true)
            }
            Err(usage) => {
                self.error = Some(usage);
                Ok(false)
            }
        }
    }

    fn permissions_reply(&mut self, call: Call, result: Value) -> io::Result<()> {
        if let Call::PermissionsForget { rule } = call {
            if result["changed"] == true {
                self.status = Some(format!("Rexy will ask again before running \"{rule}\"."));
            } else {
                self.error = Some(format!("No saved rule \"{rule}\". See /permissions."));
            }
            return Ok(());
        }
        let info: rexy_protocol::PermissionsInfo = serde_json::from_value(result)?;
        self.show_result("Permissions", crate::permissions::text(&info));
        Ok(())
    }

    fn extension_catalog(&mut self, entries: &[rexy_protocol::Extension]) {
        let text = if entries.is_empty() {
            "No extensions enabled.".into()
        } else {
            entries
                .iter()
                .map(|entry| format!("{}:{}  {}", entry.kind, entry.name, entry.detail))
                .collect::<Vec<_>>()
                .join("\n")
        };
        self.show_result("Extensions", text);
    }

    fn open_reply(&mut self, session: String, connection: &Connection) -> io::Result<()> {
        let profile = self
            .opening_training_profile
            .take()
            .filter(|(target, _)| target == &session);
        self.park_draft();
        self.recover_draft(&session);
        self.requested_session = None;
        self.queue = self
            .interrupted_queue
            .take()
            .filter(|(owner, _)| owner == &session)
            .map(|(_, queue)| queue);
        self.return_palette = None;
        let session_id = session.clone();
        self.session = Some(session);
        self.refresh_slash();
        self.title = None;
        self.fallback_title = None;
        self.session_editor = None;
        self.conversation = None;
        self.result = None;
        self.return_result = None;
        self.status =
            profile.map(|(_, id)| format!("Training profile {id} is active in this session."));
        self.submission = Submission::Idle;
        self.current_model = None;
        self.current_provider = None;
        self.models = None;
        self.cursor = 0;
        self.scroll_through = 0;
        self.scroll_height = None;
        self.scroll_draft = None;
        self.viewport = Viewport::default();
        self.jump = None;
        self.search = None;
        self.context = None;
        self.transcript.clear();
        self.tasks.clear();
        self.references = None;
        self.reference_target = None;
        self.clear_draft();
        self.commands = CommandPanel::default();
        self.edits = Edits::default();
        self.workspace_mode = None;
        self.access = None;
        self.access_review = None;
        self.activity.reset();
        self.scroll = 0;
        self.paused = false;
        self.replaying = true;
        self.unanswered.remove(&Unanswered::Open);
        self.phase = Phase::Ready;
        self.following.reset();
        if let (Some(queue), Some(session)) = (&mut self.queue, &self.session) {
            queue.waiting = true;
            queue.failure = None;
            queue.status = None;
            connection.send(Call::SessionQueue {
                session: session.clone(),
            })?;
        }
        self.refresh(connection)?;
        connection.send(Call::Subscribe {
            session: session_id,
        })
    }

    fn persist_draft(&mut self) {
        let (Some(store), Some(info), Some(session)) =
            (&self.draft_store, &self.info, &self.session)
        else {
            return;
        };
        let active = self.command_draft.as_ref().unwrap_or(&self.composer);
        let current = drafts::Saved::current(active, self.pending_send.as_ref());
        if current == self.saved_composer {
            return;
        }
        match store.save(
            &info.workspace,
            session,
            self.saved_composer.as_ref(),
            current.as_ref(),
        ) {
            Ok(()) => self.saved_composer = current,
            Err(error) => {
                self.error
                    .get_or_insert_with(|| format!("Could not save draft. {error}"));
            }
        }
    }

    fn park_draft(&mut self) -> Option<String> {
        self.restore_command_draft();
        self.persist_draft();
        let session = self.session.take()?;
        self.session_drafts.insert(
            session.clone(),
            SessionDraft {
                composer: std::mem::take(&mut self.composer),
                pending: self.pending_send.take(),
                saved: self.saved_composer.take(),
            },
        );
        Some(session)
    }

    fn recover_draft(&mut self, session: &str) {
        if let Some(cached) = self.session_drafts.remove(session) {
            self.composer = cached.composer;
            self.pending_send = cached.pending;
            self.saved_composer = cached.saved;
            return;
        }
        let (Some(store), Some(info)) = (&self.draft_store, &self.info) else {
            return;
        };
        match store.load(&info.workspace, session) {
            Ok(Some(saved)) => {
                self.composer = Composer::from_draft(saved.text.clone(), saved.cursor);
                self.pending_send = saved.pending_id.clone().map(|id| (id, saved.text.clone()));
                self.saved_composer = Some(saved);
            }
            Ok(None) => {}
            Err(error) => self.error = Some(format!("Could not read draft. {error}")),
        }
    }

    fn session_catalog(
        &mut self,
        sessions: Vec<SessionSummary>,
        connection: &Connection,
    ) -> io::Result<()> {
        self.unanswered.remove(&Unanswered::List);
        if self.session.is_none() {
            return self.open(
                sessions
                    .into_iter()
                    .next()
                    .map_or_else(|| "main".into(), |item| item.session),
                connection,
            );
        }
        let position = sessions
            .iter()
            .position(|item| Some(&item.session) == self.session.as_ref())
            .unwrap_or_default();
        self.picker = Some(Picker {
            sessions,
            position,
            ..Picker::default()
        });
        Ok(())
    }

    fn reference_reply(&mut self, prefix: &str, entries: Vec<Reference>) {
        let Some(target) = self.reference_target.take() else {
            return;
        };
        if target.prefix != prefix
            || Target::at(&self.composer.text, self.composer.cursor).as_ref() != Some(&target)
            || self.picker.is_some()
            || self.session_editor.is_some()
            || self.palette.is_some()
            || self.search.is_some()
            || self.context.is_some()
            || self.queue.is_some()
            || self.show_workspace
            || self.commands.visible
            || self.edits.visible
            || self.activity.position.is_some()
        {
            return;
        }
        let mut entries: Vec<_> = entries
            .into_iter()
            .filter(|entry| !entry.path.contains('"'))
            .collect();
        match entries.len() {
            0 => self.error = Some("No matching workspace references.".into()),
            1 => self.insert_suggestion(&target, &Target::insertion(&entries.remove(0))),
            _ => {
                self.references = Some(references::Picker {
                    title: "Workspace files",
                    target,
                    entries: entries.iter().map(Suggestion::reference).collect(),
                    position: 0,
                });
            }
        }
    }

    fn insert_suggestion(&mut self, target: &Target, insertion: &str) {
        if !self.composer.replace(target.start..target.end, insertion) {
            self.error = Some("Message limit is 4 KiB".into());
            return;
        }
        self.error = None;
    }

    fn memory_reply(&mut self, call: Call, result: Value) -> io::Result<()> {
        match call {
            Call::MemorySearch { .. } => {
                let items: Vec<rexy_protocol::MemoryItem> = serde_json::from_value(result)?;
                let summary = if items.is_empty() {
                    "No matching memories.".into()
                } else {
                    items
                        .into_iter()
                        .map(|item| {
                            format!("{} (revision {})\n{}", item.key, item.revision, item.text)
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n")
                };
                self.show_result("Workspace memory", summary);
            }
            Call::MemorySave { key, .. } => self.local_notice(format!("Saved memory {key}.")),
            Call::MemoryForget { key } => {
                let action = if result["removed"] == true {
                    "Removed"
                } else {
                    "Could not find"
                };
                self.local_notice(format!("{action} memory {key}."));
            }
            Call::MemoryShare { key, enabled, .. } => {
                let action = if result["changed"] != true {
                    "No change for"
                } else if enabled {
                    "Shared"
                } else {
                    "Revoked access to"
                };
                self.local_notice(format!("{action} memory {key}."));
            }
            _ => return Err(io::Error::other("Invalid memory reply")),
        }
        Ok(())
    }

    fn accept_server(&mut self, info: ServerInfo, connection: &Connection) -> io::Result<()> {
        if info.version != VERSION {
            return Err(io::Error::other("Rexy protocol version is incompatible"));
        }
        if self
            .info
            .as_ref()
            .is_some_and(|previous| previous.workspace != info.workspace)
        {
            self.disconnected();
            self.error = Some("The endpoint now serves a different workspace.".into());
            return Ok(());
        }
        self.info = Some(info);
        if let Some(session) = self.requested_session.clone() {
            self.open(session, connection)
        } else {
            connection.send(Call::List)
        }
    }

    fn add_edit_diff(&mut self, diff: Option<String>, id: Option<i64>, sequence: i64, anchor: i64) {
        if let Some(diff) = diff {
            let anchor = self.activity.tool_turn(sequence).unwrap_or(anchor);
            let preview = Preview::parse(&diff, id);
            let mut line = Line::message(
                sequence,
                anchor,
                LineKind::AppliedEdit,
                diff,
                MessageMetadata::default(),
            );
            line.edit = Some(preview);
            self.transcript.push(line);
        }
    }

    fn update_workspace_policy(&mut self, page: &mut EventPage) {
        if let (Some(info), Some(sandbox)) = (self.info.as_mut(), page.sandbox.take()) {
            info.commands_unavailable.clone_from(&sandbox.unavailable);
            info.sandbox = sandbox;
        }
        self.workspace_mode = page.mode;
        self.access = page.access.take();
        if self
            .access_review
            .as_ref()
            .is_some_and(|(id, _)| self.access.as_ref().is_none_or(|request| &request.id != id))
        {
            self.access_review = None;
        }
        self.title = page.title.take();
        self.fallback_title = page.fallback_title.take();
    }

    fn events(&mut self, mut page: EventPage, connection: &Connection) -> io::Result<()> {
        self.update_workspace_policy(&mut page);
        self.current_model = page.model;
        self.current_provider = page.model_provider;
        self.pending_findings = page.pending_findings;
        if !page.more {
            self.activity.observe_edits(&page.edits);
            self.improvement_suggestion = page.improvement_suggestion;
        }
        self.edits.update(page.edits);
        let action = self.commands.update(page.commands);
        self.command_action(action, connection)?;
        if page.through < self.cursor {
            return Err(io::Error::other(
                "Server returned an invalid history cursor",
            ));
        }
        let detailed = page.activity.is_some();
        if let Some(activity) = page.activity {
            self.activity.ingest(activity, self.cursor, page.through);
        }
        if !page.task_events.is_empty() {
            page.events.append(&mut page.task_events);
            page.events.sort_unstable_by_key(|event| event.sequence);
        }
        for event in page.events {
            if event.sequence <= self.cursor || event.sequence > page.through {
                return Err(io::Error::other(
                    "Server returned an invalid event sequence",
                ));
            }
            self.cursor = event.sequence;
            let sequence = event.sequence;
            let anchor = page
                .conversation
                .as_ref()
                .and_then(|view| {
                    view.replies.iter().find_map(|&(output, source)| {
                        (output == sequence && source > 0).then_some(source)
                    })
                })
                .unwrap_or(sequence);
            self.append_event(event, anchor, detailed);
        }
        self.cursor = page.through;
        self.paused = page.paused;
        self.replaying = page.more;
        // Events recorded before this point belong to the replayed history.
        self.activity.live |= !page.more;
        if !page.more && self.submission == Submission::Acknowledged {
            self.submission = Submission::Idle;
        }
        self.update_draft(page.draft);
        self.conversation = if page.more { None } else { page.conversation };
        if page.more {
            self.refresh(connection)?;
        } else if self.paused {
            self.phase = match self.phase {
                Phase::Running | Phase::Pausing => Phase::Pausing,
                _ => Phase::Paused,
            };
        } else if self.phase == Phase::Paused {
            self.phase = Phase::Ready;
        }
        Ok(())
    }

    fn append_event(&mut self, event: rexy_protocol::Event, anchor: i64, detailed: bool) {
        let sequence = event.sequence;
        let metadata = MessageMetadata {
            at_ms: event.at_ms,
            generation: event.generation,
            turn_elapsed_ms: event.turn_elapsed_ms,
        };
        self.add_edit_diff(event.edit_diff, event.edit_diff_id, sequence, anchor);
        match event.item {
            EventItem::Task { update } => {
                let source = update.source_sequence;
                if crate::task_result::stopped_before_verification(&update) {
                    self.activity.observe_task_stop(sequence, source);
                }
                self.tasks
                    .entry(source)
                    .or_default()
                    .record(sequence, *update);
            }
            EventItem::User { message_id, text } => {
                self.observe_sent_draft(&message_id);
                self.transcript.push(Line::message(
                    sequence,
                    anchor,
                    LineKind::User,
                    text,
                    metadata,
                ));
            }
            EventItem::Assistant { text } => {
                self.activity.observe_reply(sequence, anchor);
                self.transcript.push(Line::message(
                    sequence,
                    anchor,
                    LineKind::Assistant,
                    text,
                    metadata,
                ));
            }
            EventItem::RelatedFinding { finding } => {
                self.transcript.push(Line::message(
                    sequence,
                    anchor,
                    LineKind::Tool,
                    format!(
                        "Related finding · {} · {}\n{}",
                        finding.workspace_path, finding.source.session, finding.excerpt
                    ),
                    metadata,
                ));
            }
            EventItem::Tool { name, outcome } => {
                if !detailed {
                    self.activity.legacy_tool(sequence, name, outcome);
                }
            }
            EventItem::Started => {
                self.activity.paused_elapsed_ms = None;
                self.suspension_detail = None;
                self.phase = Phase::Running;
            }
            EventItem::Ended if matches!(self.phase, Phase::Running | Phase::Pausing) => {
                self.phase = Phase::Ready;
            }
            EventItem::Ended => {}
            EventItem::Suspended { reason, .. } if reason == "user_paused" => {
                self.activity.paused_elapsed_ms = event.turn_elapsed_ms;
                self.phase = Phase::Paused;
            }
            EventItem::Suspended { reason, .. } if reason == "shutdown_requested" => {
                self.phase = Phase::Queued;
            }
            EventItem::Suspended { reason, detail } => {
                self.phase = if reason == "provider_retry_scheduled" {
                    Phase::Queued
                } else {
                    Phase::Stopped(reason)
                };
                self.suspension_detail = detail;
            }
        }
    }

    pub(crate) fn update_draft(&mut self, text: Option<String>) {
        let now = Instant::now();
        self.pacer.target(text, now);
        self.pacer.advance(now);
        self.show_paced_draft();
    }

    pub(crate) fn displayed_draft(&self) -> Option<&Draft> {
        if self.jump.is_some() {
            None
        } else if self.scroll == 0 {
            self.draft.as_deref()
        } else {
            self.scroll_draft.as_deref()
        }
    }

    fn open(&mut self, session: String, connection: &Connection) -> io::Result<()> {
        self.request_open(session, None, connection)
    }

    fn request_open(
        &mut self,
        session: String,
        inherit_from: Option<String>,
        connection: &Connection,
    ) -> io::Result<()> {
        self.history_findings.clear();
        self.pending_findings = 0;
        self.error = None;
        self.unanswered.insert(Unanswered::Open);
        connection.send(Call::Open {
            session,
            inherit_from,
        })
    }

    fn observe_sent_draft(&mut self, message_id: &str) {
        if self.sending_prompt() {
            return;
        }
        if let Some((id, text)) = &self.pending_send {
            if id == message_id {
                let editor = self.command_draft.as_mut().unwrap_or(&mut self.composer);
                if editor.text == *text {
                    *editor = Composer::default();
                    self.refresh_slash();
                }
                self.pending_send = None;
            }
        }
    }

    pub(crate) fn input(&mut self, input: Input, connection: &Connection) -> io::Result<bool> {
        let result = self
            .handle_input(input, connection)
            .and_then(|quit| self.apply_ui_effects(connection).map(|()| quit));
        self.persist_draft();
        result
    }

    fn handle_input(&mut self, input: Input, connection: &Connection) -> io::Result<bool> {
        match input {
            Input::Key(key) if key.kind != KeyEventKind::Release => self.key(key, connection),
            Input::Paste(_) if self.access_review.is_some() => Ok(false),
            Input::Paste(text) if self.search.is_some() => {
                if let Some(search) = &mut self.search {
                    search.insert(&text);
                }
                Ok(false)
            }
            Input::Paste(text) if self.queue.is_some() => {
                if let Some(queue) = &mut self.queue {
                    queue.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
                }
                Ok(false)
            }
            Input::Paste(text) if self.session_editor.is_some() => {
                if let Some(editor) = self
                    .session_editor
                    .as_mut()
                    .filter(|_| !self.unanswered.contains(&Unanswered::SessionEdit))
                {
                    editor.insert(&text);
                }
                Ok(false)
            }
            Input::Paste(text) if self.picker.is_some() => {
                if let Some(picker) = &mut self.picker {
                    picker.insert(&text);
                }
                Ok(false)
            }
            Input::Paste(text) if self.palette.is_some() || self.models.is_some() => {
                if let Some(palette) = &mut self.palette {
                    actions::filter_text(&mut palette.query, &text, 128);
                    palette.position = 0;
                } else if let Some(picker) = &mut self.models {
                    picker.insert(&text);
                }
                Ok(false)
            }
            Input::Paste(text)
                if self.phase != Phase::Connecting
                    && self.phase != Phase::Disconnected
                    && self.picker.is_none()
                    && self.result.is_none()
                    && self.context.is_none()
                    && self.activity.position.is_none()
                    && self.references.is_none()
                    && !self.show_workspace
                    && !self.commands.visible
                    && !self.edits.visible
                    && !self.sending_prompt() =>
            {
                self.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    fn key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<bool> {
        if key.code == KeyCode::Char('q') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Ok(true);
        }
        if self.phase == Phase::Disconnected {
            return Ok(false);
        }
        if self.modal_key(key, connection)? {
            return Ok(false);
        }
        if composer::is_word_erase(key) {
            self.erase_active_word();
            return Ok(false);
        }
        let key = self.list_navigation_key(key);
        if self.screen_mapped_key(key, connection)? {
            return Ok(false);
        }
        if self.search.is_some() || self.context.is_some() || self.queue.is_some() {
            self.session_dialog_key(key, connection)?;
            return Ok(false);
        }
        if self.activity.position.is_some() && self.result.is_none() {
            self.activity_key(key, connection)?;
            return Ok(false);
        }
        if self.edits.visible && key.code == KeyCode::F(2) {
            self.edits.visible = false;
            self.commands.open();
        } else if self.commands.visible && key.code == KeyCode::F(3) {
            self.commands.visible = false;
            self.edits.open();
        } else if self.edits.visible {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                let action = self.edits.key(key.code);
                self.edit_action(action, connection)?;
            }
        } else if self.commands.visible {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                let action = self.commands.key(key.code);
                self.command_action(action, connection)?;
            }
        } else if self.show_workspace {
            if matches!(key.code, KeyCode::Esc | KeyCode::F(1)) {
                self.show_workspace = false;
            }
        } else if self.session_editor.is_some() {
            self.session_editor_key(key, connection)?;
        } else if self.picker.is_some() {
            self.picker_key(key, connection)?;
        } else if self.result.is_some() {
            self.result_key(key, connection)?;
        } else if self.models.is_some() {
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                self.control_key(key.code, connection)?;
                if let Some(picker) = &mut self.models {
                    picker.failure = None;
                }
            } else if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                self.model_key(key.code, connection)?;
            }
        } else if self.palette.is_some() {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                self.palette_key(key.code, connection)?;
            }
        } else if self.references.is_some() {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                self.reference_key(key.code);
            }
        } else if let Some(outcome) = self.ui.key(Screen::Conversation, key) {
            self.mapped_key(outcome, connection)?;
        } else if key.modifiers.contains(KeyModifiers::CONTROL) && !composer::is_line_break(key) {
            self.control_key(key.code, connection)?;
        } else {
            self.editor_key(key, connection)?;
        }
        if key.code == KeyCode::Esc && !self.has_surface() {
            if self.palette.is_none() && self.return_palette.is_none() {
                // Script errors stay on screen until dismissed, since a failed
                // panel or hook only reports once; /lua-messages keeps them.
                self.error = None;
                self.ui.error = None;
            }
            self.palette = self.return_palette.take();
        }
        Ok(false)
    }

    /// Runs a `ui.lua` key map for the open screen. Reports whether one ran.
    fn screen_mapped_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<bool> {
        let Some(outcome) = self
            .key_screen()
            .and_then(|screen| self.ui.key(screen, key))
        else {
            return Ok(false);
        };
        self.mapped_key(outcome, connection)?;
        Ok(true)
    }

    /// The open screen whose `ui.lua` key maps apply before its own keys. The
    /// conversation's maps apply later, after dialogs and menus had the key.
    fn key_screen(&self) -> Option<Screen> {
        if self.search.is_some() {
            Some(Screen::History)
        } else if self.queue.is_some() {
            Some(Screen::Queue)
        } else if self.context.is_some() || self.activity.position.is_some() {
            None
        } else if self.edits.visible {
            Some(Screen::Edits)
        } else if self.commands.visible {
            Some(Screen::Commands)
        } else if self.show_workspace
            || self.session_editor.is_some()
            || self.picker.is_some()
            || self.result.is_some()
            || self.models.is_some()
        {
            None
        } else {
            self.palette.as_ref().map(|_| Screen::Palette)
        }
    }

    /// Applies a `ui.lua` key map, which takes precedence over built-in keys.
    fn mapped_key(&mut self, outcome: KeyOutcome, connection: &Connection) -> io::Result<()> {
        match outcome {
            KeyOutcome::Run(command) => {
                self.run_local(&command, "", connection)?;
            }
            KeyOutcome::Pending(keys) => self.local_notice(format!("{keys} …")),
            KeyOutcome::Disabled | KeyOutcome::Cancelled => self.status = None,
        }
        Ok(())
    }

    /// Gives a key to a dialog that takes every key: an access review or a
    /// `rexy.ui` dialog. Reports whether one did.
    fn modal_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<bool> {
        if self.access_key(key, connection)? {
            return Ok(true);
        }
        let Some(dialog) = &mut self.lua_dialog else {
            return Ok(false);
        };
        if let Some(answer) = dialog.key(key.code) {
            let id = dialog.request.id;
            self.lua_dialog = None;
            self.ui.answer_prompt(id, answer);
        }
        Ok(true)
    }

    fn access_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<bool> {
        if key.code == KeyCode::F(7) && self.access_review.is_none() {
            self.access_review = self.access.as_ref().map(|request| (request.id.clone(), 0));
            return Ok(true);
        }
        if let Some((id, scroll)) = &mut self.access_review {
            match key.code {
                KeyCode::Esc | KeyCode::F(7) => self.access_review = None,
                KeyCode::Up => *scroll = scroll.saturating_sub(1),
                KeyCode::Down => *scroll = scroll.saturating_add(1),
                KeyCode::PageUp => *scroll = scroll.saturating_sub(8),
                KeyCode::PageDown => *scroll = scroll.saturating_add(8),
                KeyCode::Char('a' | 'A' | 'd' | 'D') if key.modifiers.is_empty() => {
                    if let Some(session) = self.session.clone() {
                        connection.send(Call::AccessDecide {
                            session,
                            id: id.clone(),
                            approve: matches!(key.code, KeyCode::Char('a' | 'A')),
                        })?;
                        self.access_review = None;
                    }
                }
                _ => {}
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn list_navigation_key(&self, key: KeyEvent) -> KeyEvent {
        if self.has_surface() || self.slash.is_some() {
            keys::list_navigation(key)
        } else {
            key
        }
    }

    fn erase_active_word(&mut self) {
        if let Some(search) = &mut self.search {
            search.erase_word();
            return;
        }
        if let Some(queue) = &mut self.queue {
            if let Some(editor) = queue.editor.as_mut().filter(|_| !queue.waiting) {
                editor.erase_word();
            }
            return;
        }
        if self.activity.position.is_some()
            || self.edits.visible
            || self.commands.visible
            || self.show_workspace
        {
            return;
        }
        if let Some(editor) = &mut self.session_editor {
            if !self.unanswered.contains(&Unanswered::SessionEdit) {
                editor.erase_word();
            }
            return;
        }
        if let Some(picker) = &mut self.picker {
            composer::erase_word(&mut picker.query);
            picker.position = 0;
            return;
        }
        if self.result.is_some() || self.context.is_some() {
            return;
        }
        if let Some(picker) = &mut self.models {
            picker.erase_word();
        } else if let Some(palette) = &mut self.palette {
            composer::erase_word(&mut palette.query);
            palette.position = 0;
        } else if !self.sending_prompt() {
            self.composer.erase_word();
            self.references = None;
            self.refresh_slash();
        }
    }

    fn result_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        let Some(result) = &mut self.result else {
            return Ok(());
        };
        if result.title == HISTORY_RESULTS_TITLE && !self.history_findings.is_empty() {
            return self.history_result_key(key, connection);
        }
        if let Some(suggestion) = &result.suggestion {
            let id = suggestion.id;
            let request = match key.code {
                KeyCode::Char('d' | 'D') => Some(ImprovementCall::DismissSuggestion { id }),
                KeyCode::Char('r' | 'R') | KeyCode::F(6) => {
                    Some(ImprovementCall::ReviewSuggestion { id })
                }
                KeyCode::Enter if suggestion.can_draft => {
                    Some(ImprovementCall::DraftSuggestion { id })
                }
                _ => None,
            };
            if let Some(request) = request {
                return self.request_improvement(request, connection).map(|_| ());
            }
        }
        if let Some(request) = result.improvement_actions.request(key.code) {
            return self.request_improvement(request, connection).map(|_| ());
        }
        match key.code {
            KeyCode::Esc => self.result = self.return_result.take(),
            KeyCode::Enter => {
                if let Some(item) = result.shares.get(usize::from(result.scroll)) {
                    connection.send(Call::SharedRead {
                        id: item.id.clone(),
                    })?;
                    self.return_result = self.result.take();
                }
            }
            KeyCode::Down | KeyCode::PageDown => {
                let step = if key.code == KeyCode::Down { 1 } else { 8 };
                let next = result.scroll.saturating_add(step);
                result.scroll = if result.shares.is_empty() {
                    next
                } else {
                    next.min(u16::try_from(result.shares.len() - 1).unwrap_or(u16::MAX))
                };
            }
            KeyCode::Up => result.scroll = result.scroll.saturating_sub(1),
            KeyCode::PageUp => result.scroll = result.scroll.saturating_sub(8),
            _ => {}
        }
        Ok(())
    }

    fn activity_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        let Some(position) = self.activity.position else {
            return Ok(());
        };
        let code = if key.code == KeyCode::Char('t') && key.modifiers == KeyModifiers::CONTROL {
            KeyCode::Esc
        } else {
            key.code
        };
        self.activity.output_request = None;
        match code {
            KeyCode::Up => {
                self.activity.position = Some(position.saturating_sub(1));
                self.activity.detail_offset = 0;
            }
            KeyCode::Down => {
                let last = self.activity.turns(i64::MAX).len().saturating_sub(1);
                self.activity.position = Some((position + 1).min(last));
                self.activity.detail_offset = 0;
            }
            KeyCode::PageUp => {
                self.activity.detail_offset = self.activity.detail_offset.saturating_sub(1);
            }
            KeyCode::PageDown => {
                let turns = self.activity.turns(i64::MAX);
                if let Some(turn) = turns
                    .get(position)
                    .filter(|turn| self.activity.is_expanded(turn.id))
                {
                    let last = turn.details().len().saturating_sub(1);
                    self.activity.detail_offset = (self.activity.detail_offset + 1).min(last);
                }
            }
            KeyCode::Enter => {
                if let Some(id) = self
                    .activity
                    .turns(i64::MAX)
                    .get(position)
                    .map(|turn| turn.id)
                {
                    self.activity.toggle_turn(id);
                    self.activity.detail_offset = 0;
                }
            }
            KeyCode::Char('o' | 'O')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                let turns = self.activity.turns(i64::MAX);
                let selected = turns
                    .get(position)
                    .filter(|turn| self.activity.is_expanded(turn.id));
                let output = selected.and_then(|turn| {
                    turn.details()
                        .get(self.activity.detail_offset)
                        .and_then(|detail| detail.output)
                });
                if let (Some(session), Some(sequence)) = (self.session.clone(), output) {
                    connection.send(Call::ToolOutput { session, sequence })?;
                    self.activity.output_request = Some(sequence);
                }
            }
            KeyCode::Esc => {
                self.activity.position = None;
                self.palette = self.return_palette.take();
                if self.palette.is_none() {
                    self.refresh_slash();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn accept_tool_output(&mut self, session: &str, sequence: i64) -> bool {
        if self.session.as_deref() == Some(session)
            && self.activity.position.is_some()
            && self.activity.output_request == Some(sequence)
        {
            self.activity.output_request = None;
            return true;
        }
        false
    }

    fn tool_output_reply(&mut self, session: &str, sequence: i64, result: Value) -> io::Result<()> {
        if self.accept_tool_output(session, sequence) {
            let output = serde_json::from_value(result)?;
            self.show_result("Recorded tool output", output);
        }
        Ok(())
    }

    pub(crate) fn has_surface(&self) -> bool {
        self.session_editor.is_some()
            || self.picker.is_some()
            || self.search.is_some()
            || self.context.is_some()
            || self.queue.is_some()
            || self.result.is_some()
            || self.models.is_some()
            || self.palette.is_some()
            || self.references.is_some()
            || self.lua_dialog.is_some()
            || self.show_workspace
            || self.edits.visible
            || self.commands.visible
            || self.activity.position.is_some()
    }

    fn show_search(&mut self) {
        if self.session.is_some() {
            self.slash = None;
            self.search = Some(Search::new(self.cursor, self.searchable_through()));
        }
    }

    fn session_dialog_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        if self.search.is_some() {
            self.search_key(key, connection)?;
        } else if self.context.is_some() {
            self.context_key(key);
        } else {
            self.queue_key(key, connection)?;
        }
        if key.code == KeyCode::Esc && !self.has_surface() {
            self.palette = self.return_palette.take();
            self.refresh_slash();
        }
        Ok(())
    }

    fn show_queue(&mut self, connection: &Connection) -> io::Result<()> {
        if let Some(session) = self.session.clone() {
            connection.send(Call::SessionQueue { session })?;
            self.slash = None;
            self.queue = Some(Queue {
                waiting: true,
                ..Queue::default()
            });
        }
        Ok(())
    }

    fn queue_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        let (Some(queue), Some(session)) = (&mut self.queue, &self.session) else {
            return Ok(());
        };
        let call = match queue.key(key, self.queue_editor_width) {
            QueueAction::None => return Ok(()),
            QueueAction::Close => {
                self.queue = None;
                return Ok(());
            }
            QueueAction::Refresh => Call::SessionQueue {
                session: session.clone(),
            },
            QueueAction::UseDraft => {
                self.use_queue_draft();
                return Ok(());
            }
            QueueAction::Revise(change) => {
                let Some(row) = queue.selected() else {
                    return Ok(());
                };
                Call::QueueRevise {
                    session: session.clone(),
                    ordinal: row.ordinal,
                    revision: row.revision,
                    change,
                }
            }
        };
        connection.send(call)?;
        queue.waiting = true;
        queue.failure = None;
        queue.status = None;
        Ok(())
    }

    fn use_queue_draft(&mut self) {
        if self.sending_prompt() {
            return;
        }
        if let Some(editor) = self.queue.take().and_then(|queue| queue.editor) {
            self.restore_command_draft();
            if self.composer.text.is_empty() {
                self.composer = editor;
            } else {
                self.composer
                    .replace(0..self.composer.text.len(), &editor.text);
            }
            self.return_palette = None;
            self.refresh_slash();
            self.local_notice("Queued edit moved to the composer.".into());
        }
    }

    fn queue_reply(
        &mut self,
        call: Call,
        result: Value,
        connection: &Connection,
    ) -> io::Result<()> {
        let (session, status) = match call {
            Call::SessionQueue { session } => (session, None),
            Call::QueueRevise {
                session, change, ..
            } => {
                let label = match change {
                    rexy_protocol::QueueChange::Edit { .. } => "Prompt updated",
                    rexy_protocol::QueueChange::Withdraw => "Prompt withdrawn",
                };
                (session, Some(label))
            }
            _ => return Ok(()),
        };
        if self.session.as_ref() == Some(&session) {
            if let Some(queue) = &mut self.queue {
                let rows = serde_json::from_value(result)?;
                if let Some(status) = status {
                    queue.load(rows);
                    queue.status = Some(status);
                } else {
                    queue.refresh(rows);
                }
            }
            self.refresh(connection)?;
        }
        Ok(())
    }

    fn searchable_through(&self) -> i64 {
        self.conversation
            .as_ref()
            .map_or(i64::MAX, |view| view.source_through)
    }

    pub(crate) fn context_message(&self, record: &rexy_protocol::ContextRecord) -> Option<&Line> {
        let kind = match record.kind.as_str() {
            "message" => LineKind::User,
            "model_output" => LineKind::Assistant,
            _ => return None,
        };
        self.transcript
            .iter()
            .find(|line| line.sequence == record.sequence && line.kind == kind)
    }

    fn context_key(&mut self, key: KeyEvent) {
        let Some(context) = &self.context else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.context = None,
            KeyCode::Enter => {
                if let Some(line) = context
                    .selected()
                    .and_then(|record| self.context_message(record))
                {
                    self.jump_to(line.sequence);
                    self.context = None;
                }
            }
            _ => {
                if let Some(context) = &mut self.context {
                    context.move_selection(key.code);
                }
            }
        }
    }

    fn jump_to(&mut self, sequence: i64) {
        if self.jump.is_none() && self.scroll == 0 {
            self.scroll_height = self.viewport.height;
        }
        self.jump = Some(Jump {
            sequence,
            offset: 0,
        });
        self.scroll_through = self.cursor;
        self.scroll = 0;
        self.scroll_draft = None;
        self.return_palette = None;
        self.status = None;
    }

    fn navigate_turn(&mut self, next: bool) {
        let through = if self.jump.is_some() || self.scroll != 0 {
            self.scroll_through
        } else {
            self.cursor
        };
        let boundary = through.min(self.searchable_through());
        let current = self.jump.as_ref().map(|jump| jump.sequence);
        let mut prompts = self
            .transcript
            .iter()
            .filter(|line| line.kind == LineKind::User && line.sequence <= boundary);
        let target = if next {
            current.and_then(|sequence| prompts.find(|line| line.sequence > sequence))
        } else {
            prompts.rfind(|line| current.is_none_or(|sequence| line.sequence < sequence))
        };
        if let Some(line) = target {
            self.jump_to(line.sequence);
            self.scroll_through = through;
        } else if next {
            self.follow_latest();
        }
    }

    fn follow_latest(&mut self) {
        self.jump = None;
        self.scroll = 0;
        self.scroll_draft = None;
    }

    pub(crate) fn latest_hint(&self) -> Option<&'static str> {
        if (self.scroll == 0 && self.jump.is_none()) || self.has_surface() {
            return None;
        }
        let new_reply = self
            .transcript
            .iter()
            .rev()
            .take_while(|line| line.sequence > self.scroll_through)
            .any(|line| line.kind == LineKind::Assistant);
        if new_reply {
            Some("New reply · Ctrl+End Latest")
        } else if self.draft.is_some() {
            Some("Reply streaming · Ctrl+End Latest")
        } else {
            self.scroll_draft
                .as_ref()
                .map(|_| "Earlier draft · Ctrl+End Latest")
        }
    }

    pub(crate) fn click_transcript(
        &mut self,
        column: u16,
        row: u16,
        connection: &Connection,
    ) -> io::Result<()> {
        if self.has_surface() || self.access_review.is_some() {
            return Ok(());
        }
        if let Some(id) = self.viewport.edit_at(column, row) {
            self.open_applied_edit(id, connection)?;
        } else if let Some(turn) = self.viewport.activity_at(column, row) {
            self.activity.toggle_turn(turn);
        } else if let Some(source) = self.viewport.task_at(column, row) {
            self.open_task_result(Some(source));
        }
        Ok(())
    }

    fn open_applied_edit(&mut self, id: i64, connection: &Connection) -> io::Result<()> {
        let preview = self
            .transcript
            .iter()
            .filter_map(|line| line.edit.as_ref())
            .find(|preview| preview.id == Some(id));
        if let Some(preview) = preview {
            let path = preview.patch.path().map(str::to_owned);
            let action = self.edits.open_applied(id, path);
            self.edit_action(action, connection)?;
        }
        Ok(())
    }

    pub(crate) fn scroll_wheel(&mut self, down: bool) {
        if self.session.is_some() && !self.has_surface() && self.access_review.is_none() {
            self.scroll_transcript(down, 3);
        }
    }

    fn scroll_transcript(&mut self, down: bool, rows: usize) {
        if let Some(jump) = &mut self.jump {
            let rows = isize::try_from(rows).unwrap_or(isize::MAX);
            jump.offset = jump.offset.saturating_add(if down { rows } else { -rows });
        } else if down {
            self.scroll = self.scroll.saturating_sub(rows);
            if self.scroll == 0 {
                self.follow_latest();
            }
        } else {
            if self.scroll == 0 {
                self.scroll_through = self.cursor;
                self.scroll_height = self.viewport.height;
                // Freeze the transient tail along with the saved event boundary.
                self.scroll_draft.clone_from(&self.draft);
            }
            self.scroll = self.scroll.saturating_add(rows);
        }
    }

    fn search_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        if self.unanswered.contains(&Unanswered::Open) {
            return Ok(());
        }
        let Some(search) = &mut self.search else {
            return Ok(());
        };
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('b') {
            let reply = search.matches(&self.transcript).nth(search.position);
            if let Some(line) = reply.filter(|line| matches!(line.kind, LineKind::Assistant)) {
                if let Some(session) = self.session.clone() {
                    let target = format!("session-{}", identifier(8)?);
                    connection.send(Call::SessionFork {
                        session,
                        through: line.sequence,
                        target,
                    })?;
                    self.error = None;
                    self.unanswered.insert(Unanswered::Open);
                }
            }
            return Ok(());
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Ok(());
        }
        match key.code {
            KeyCode::Esc => self.search = None,
            KeyCode::Enter => {
                let selected = search.matches(&self.transcript).nth(search.position);
                if let Some(line) = selected {
                    self.jump_to(line.sequence);
                    self.search = None;
                }
            }
            _ => {
                let count = match key.code {
                    KeyCode::Down | KeyCode::PageDown => search.matches(&self.transcript).count(),
                    _ => 0,
                };
                search.key(key.code, count);
            }
        }
        Ok(())
    }

    fn command_action(&self, action: CommandAction, connection: &Connection) -> io::Result<()> {
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        let call = match action {
            CommandAction::None => return Ok(()),
            CommandAction::Fetch(id) => Call::CommandOutput {
                session: session.clone(),
                id,
            },
            CommandAction::Decide {
                id,
                snapshot,
                decision,
            } => Call::CommandDecide {
                session: session.clone(),
                id,
                snapshot,
                decision,
            },
        };
        connection.send(call)
    }

    fn edit_action(&self, action: EditAction, connection: &Connection) -> io::Result<()> {
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        let call = match action {
            EditAction::None => return Ok(()),
            EditAction::Fetch(id) => Call::EditDiff {
                session: session.clone(),
                id,
            },
            EditAction::Decide {
                id,
                digest,
                approve,
            } => Call::EditDecide {
                session: session.clone(),
                id,
                digest,
                approve,
            },
        };
        connection.send(call)
    }

    fn control_key(&mut self, key: KeyCode, connection: &Connection) -> io::Result<()> {
        if self.phase == Phase::Disconnected
            || self.info.is_none()
            || self.unanswered.contains(&Unanswered::Open)
        {
            return Ok(());
        }
        match key {
            KeyCode::Char('p') => {
                self.slash = None;
                self.palette = Some(Palette {
                    priority: self.palette_priority(),
                    ..Palette::default()
                });
            }
            KeyCode::Char('l') => self.show_models(connection)?,
            KeyCode::Char('f') => self.show_search(),
            KeyCode::Char('g') => self.show_queue(connection)?,
            KeyCode::End => self.follow_latest(),
            KeyCode::Char('n') => self.new_session(connection)?,
            KeyCode::Char('_' | '/') if !self.sending_prompt() => {
                self.composer.undo();
                self.refresh_slash();
            }
            KeyCode::Char('s') => {
                self.run_builtin("sessions", "", connection)?;
            }
            KeyCode::Char('t') => {
                self.run_builtin("activity", "", connection)?;
            }
            KeyCode::Char('c') => {
                self.run_builtin("pause", "", connection)?;
            }
            KeyCode::Char('r') => {
                self.run_builtin("resume", "", connection)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn reference_key(&mut self, key: KeyCode) {
        let Some(picker) = &mut self.references else {
            return;
        };
        match key {
            KeyCode::Up => picker.position = picker.position.saturating_sub(1),
            KeyCode::Down => picker.position = (picker.position + 1).min(picker.entries.len() - 1),
            KeyCode::Esc => self.references = None,
            KeyCode::Enter => {
                if let Some(picker) = self.references.take() {
                    let insertion = &picker.entries[picker.position].insertion;
                    self.insert_suggestion(&picker.target, insertion);
                }
            }
            _ => {}
        }
    }

    fn complete(&mut self, connection: &Connection) -> io::Result<()> {
        if let Some(target) = Target::at(&self.composer.text, self.composer.cursor) {
            if self.reference_target.is_none() {
                connection.send(Call::References {
                    prefix: target.prefix.clone(),
                })?;
                self.reference_target = Some(target);
            }
        } else if actions::slash_prefix(&self.composer.text).is_some() {
            self.slash = Some(0);
        } else {
            self.complete_arguments();
        }
        Ok(())
    }

    /// Offers the choices a `ui.lua` command returns for the arguments typed
    /// so far. A choice replaces those arguments.
    fn complete_arguments(&mut self) {
        let text = &self.composer.text;
        let Some((name, start)) = text.strip_prefix('/').and_then(|rest| {
            let end = rest.find(char::is_whitespace)?;
            let start = 1 + end + rest[end..].chars().next()?.len_utf8();
            Some((rest[..end].to_owned(), start))
        }) else {
            return;
        };
        let Some(arguments) = text.get(start..self.composer.cursor) else {
            return;
        };
        let target = Target {
            start,
            end: self.composer.cursor,
            prefix: arguments.to_owned(),
        };
        let Some(mut choices) = self.ui.complete(&name, arguments) else {
            return;
        };
        match choices.len() {
            0 => self.status = Some(format!("/{name} has no matching choices.")),
            1 => self.insert_suggestion(&target, &choices.remove(0).value),
            _ => {
                self.references = Some(references::Picker {
                    title: "Choices",
                    target,
                    entries: choices
                        .into_iter()
                        .map(|choice| Suggestion {
                            label: choice.value.clone(),
                            detail: choice.description,
                            insertion: choice.value,
                        })
                        .collect(),
                    position: 0,
                });
            }
        }
    }

    fn palette_priority(&self) -> Priority {
        if self.commands.pending() != 0 {
            Priority::Commands
        } else if self.edits.pending() {
            Priority::Edits
        } else if matches!(self.phase, Phase::Paused | Phase::Stopped(_)) {
            Priority::Resume
        } else if matches!(self.phase, Phase::Queued | Phase::Running) {
            Priority::Pause
        } else {
            Priority::Regular
        }
    }

    pub(crate) fn command_entries(&self, priority: Priority) -> Vec<actions::Entry> {
        let mut entries = self.ui.entries();
        priority.order(&mut entries);
        entries
    }

    fn palette_key(&mut self, key: KeyCode, connection: &Connection) -> io::Result<()> {
        let Some(priority) = self.palette.as_ref().map(|palette| palette.priority) else {
            return Ok(());
        };
        let entries = self.command_entries(priority);
        let Some(palette) = &mut self.palette else {
            return Ok(());
        };
        match key {
            KeyCode::Esc => {
                self.palette = None;
                self.refresh_slash();
            }
            KeyCode::Enter => {
                let choices = palette.matches(&entries);
                let Some(entry) = choices.get(palette.position).copied() else {
                    return Ok(());
                };
                let palette = self.palette.take();
                if entry.takes_arguments && !self.composer.text.is_empty() {
                    self.command_draft = Some(std::mem::take(&mut self.composer));
                }
                self.activate_entry(entry, connection)?;
                if self.has_surface()
                    || self.unanswered.contains(&Unanswered::List)
                    || matches!(
                        entry.name.as_str(),
                        "extensions" | "memory" | "shared" | "read-shared" | "context"
                    )
                {
                    self.return_palette = palette;
                }
            }
            _ => palette.key(key, &entries),
        }
        Ok(())
    }

    fn complete_command(&mut self, name: &str) {
        self.composer = Composer::default();
        self.insert(&format!("/{name} "));
    }

    fn activate_entry(
        &mut self,
        entry: &actions::Entry,
        connection: &Connection,
    ) -> io::Result<bool> {
        if entry.takes_arguments {
            self.complete_command(&entry.name);
            Ok(false)
        } else {
            self.run_local(&entry.name, "", connection)
        }
    }

    fn slash_key(&mut self, key: KeyCode, connection: &Connection) -> io::Result<bool> {
        let (Some(position), Some(prefix)) =
            (self.slash, actions::slash_prefix(&self.composer.text))
        else {
            return Ok(false);
        };
        let entries = self.command_entries(Priority::Regular);
        let matches = actions::slash_matches(prefix, &entries);
        let handled = match key {
            KeyCode::Esc => {
                self.slash = None;
                true
            }
            KeyCode::Up => {
                self.slash = Some(position.saturating_sub(1));
                true
            }
            KeyCode::Down => {
                self.slash = Some((position + 1).min(matches.len().saturating_sub(1)));
                true
            }
            KeyCode::Tab | KeyCode::Enter if !matches.is_empty() => {
                let entry = matches[position.min(matches.len() - 1)];
                self.slash = None;
                if key == KeyCode::Tab {
                    self.complete_command(&entry.name);
                } else if self.activate_entry(entry, connection)? {
                    self.composer = Composer::default();
                }
                true
            }
            KeyCode::Enter if prefix.is_empty() => true,
            _ => false,
        };
        Ok(handled)
    }

    fn show_models(&mut self, connection: &Connection) -> io::Result<()> {
        if let Some(session) = self.session.clone() {
            if !self.unanswered.contains(&Unanswered::ModelCatalog)
                && !self.unanswered.contains(&Unanswered::ModelSelect)
            {
                connection.send(Call::ModelCatalog { session })?;
                self.unanswered.insert(Unanswered::ModelCatalog);
            }
            self.models = Some(models::Picker::default());
        } else {
            self.error = Some("Open a session to choose a model.".into());
        }
        Ok(())
    }

    fn model_key(&mut self, key: KeyCode, connection: &Connection) -> io::Result<()> {
        let (Some(picker), Some(session)) = (&mut self.models, &self.session) else {
            return Ok(());
        };
        if picker.saving {
            return Ok(());
        }
        match key {
            KeyCode::Esc if picker.manual.is_some() => {
                picker.manual = None;
                picker.manual_connection = None;
                picker.failure = None;
            }
            KeyCode::Esc => self.models = None,
            KeyCode::F(4)
                if picker
                    .choices
                    .as_ref()
                    .is_some_and(|choices| choices.selectable) =>
            {
                picker.begin_manual();
            }
            KeyCode::Enter if picker.manual_entry_selected() => picker.begin_manual(),
            KeyCode::Enter => {
                if let Some((model, selected_connection)) = picker.selection() {
                    connection.send(Call::ModelSelect {
                        session: session.clone(),
                        model,
                        connection: Some(selected_connection),
                    })?;
                    self.unanswered.insert(Unanswered::ModelSelect);
                    picker.saving = true;
                }
            }
            _ => picker.key(key),
        }
        Ok(())
    }

    fn run_local(
        &mut self,
        name: &str,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        self.share_with_ui();
        match self.ui.run(name, arguments) {
            Some(CommandResult::Completed(Some(request))) => {
                self.run_builtin(&request.action, request.arguments.trim(), connection)
            }
            Some(CommandResult::Completed(None)) => {
                self.error = None;
                self.status = None;
                Ok(true)
            }
            Some(CommandResult::Failed) => {
                self.error = self.ui.error.take();
                Ok(false)
            }
            None => self.run_builtin(name, arguments, connection),
        }
    }

    /// Applies the client effects that `ui.lua` requested, in request order.
    ///
    /// Input handling calls this after a command finishes, so the command's own
    /// composer cleanup happens before the script's edits.
    pub(crate) fn apply_ui_effects(&mut self, connection: &Connection) -> io::Result<()> {
        for effect in self.ui.take_effects() {
            self.apply_ui_effect(effect, connection)?;
        }
        self.ui.flush_store();
        Ok(())
    }

    fn apply_ui_effect(&mut self, effect: Effect, connection: &Connection) -> io::Result<()> {
        match effect {
            Effect::Notify {
                text,
                level: Level::Info,
            } => self.local_notice(text),
            Effect::Notify {
                text,
                level: Level::Error,
            } => self.error = Some(text),
            Effect::SetComposer(text) => {
                let all = 0..self.composer.text.len();
                self.edit_composer_from_lua(|composer| composer.replace(all, &clean(&text)));
            }
            Effect::InsertComposer(text) => {
                self.edit_composer_from_lua(|composer| composer.insert(&clean(&text)));
            }
            Effect::Send(text) => self.send_from_lua(&text, connection)?,
            Effect::Action { name, arguments } => {
                self.run_builtin(&name, &arguments, connection)?;
            }
            Effect::Prompt(request) => {
                self.palette = None;
                self.return_palette = None;
                self.references = None;
                self.lua_dialog = Some(crate::lua_dialog::Dialog::new(request));
            }
        }
        Ok(())
    }

    fn edit_composer_from_lua(&mut self, edit: impl FnOnce(&mut Composer) -> bool) {
        if !edit(&mut self.composer) {
            self.error = Some("UI Lua: Message limit is 4 KiB".into());
        }
        self.refresh_slash();
    }

    /// Submits script text as if the user typed it, without replacing a draft.
    fn send_from_lua(&mut self, text: &str, connection: &Connection) -> io::Result<()> {
        if !self.composer.text.trim().is_empty() && self.composer.text != text {
            self.error = Some("UI Lua: rexy.send kept your unsent draft.".into());
            return Ok(());
        }
        self.composer = Composer::at_end(clean(text));
        self.refresh_slash();
        self.send(connection)
    }

    fn request_session_catalog(&mut self, connection: &Connection) -> io::Result<()> {
        if !self.unanswered.contains(&Unanswered::List) && !self.sending_prompt() {
            self.unanswered.insert(Unanswered::List);
            connection.send(Call::SessionCatalog)?;
        }
        Ok(())
    }

    fn switch_mode(&self, connection: &Connection) -> io::Result<()> {
        if let Some((session, mode)) = self.session.clone().zip(self.workspace_mode) {
            let mode = mode.next();
            connection.send(Call::SessionMode { session, mode })?;
        }
        Ok(())
    }

    fn set_verification(&mut self, arguments: &str, connection: &Connection) -> io::Result<bool> {
        let enabled = match arguments {
            "on" => true,
            "off" => false,
            _ => {
                self.error = Some("Use /verify-task on or /verify-task off.".into());
                return Ok(false);
            }
        };
        self.session_call(
            |session| Call::SessionVerification { session, enabled },
            connection,
        )?;
        Ok(true)
    }

    fn session_call(
        &self,
        call: impl FnOnce(String) -> Call,
        connection: &Connection,
    ) -> io::Result<()> {
        if let Some(session) = self.session.clone() {
            connection.send(call(session))?;
        }
        Ok(())
    }

    fn show_activity(&mut self) {
        self.activity.detail_offset = 0;
        self.activity.position = Some(self.activity.turns(i64::MAX).len().saturating_sub(1));
    }

    fn run_builtin(
        &mut self,
        name: &str,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(command) = actions::find(name) else {
            self.error = Some(format!(
                "Unknown command /{name}. Press Ctrl+P for commands."
            ));
            return Ok(false);
        };
        self.error = None;
        self.status = None;
        match command.action {
            Action::Models => self.show_models(connection)?,
            Action::Mode => self.switch_mode(connection)?,
            Action::History => self.show_search(),
            Action::WorkspaceHistory | Action::OpenFinding | Action::SendFinding => {
                return self.workspace_history_call(command.action, arguments, connection);
            }
            Action::Queue => self.show_queue(connection)?,
            Action::Steer | Action::QueueNext => {
                return self.send_action(
                    arguments,
                    matches!(command.action, Action::QueueNext),
                    connection,
                )
            }
            Action::Usage => {
                self.session_call(|session| Call::SessionUsage { session }, connection)?;
            }
            Action::Context => {
                self.session_call(|session| Call::SessionContext { session }, connection)?;
            }
            Action::Sessions => self.request_session_catalog(connection)?,
            Action::NewSession => self.new_session(connection)?,
            Action::RenameSession => return self.rename_active(arguments, connection),
            Action::CopySessionInfo => return Ok(self.copy_session_info()),
            Action::CopyReply => return Ok(self.copy_reply()),
            Action::RecallPrompt => return Ok(self.recall_prompt()),
            Action::RevertEdit => return self.revert_edit(arguments, connection),
            Action::Improvements | Action::DraftImprovement => {
                return self.improvements("", connection)
            }
            Action::Train => return self.training(arguments, connection),
            Action::VerifyFile | Action::FileChecks => {
                return self.file_goal(command.action, arguments, connection)
            }
            Action::TaskResult => self.show_task_result(arguments),
            Action::VerifyTask => return self.set_verification(arguments, connection),
            Action::Extensions => connection.send(Call::ExtensionCatalog)?,
            Action::Permissions => return self.permissions(arguments, connection),
            Action::Workspace => self.show_workspace = self.info.is_some(),
            Action::SwitchWorkspace | Action::Attach => {
                return Ok(self.request_switch(command.action, arguments))
            }
            Action::ShareSession
            | Action::UnshareSession
            | Action::SharedCatalog
            | Action::SharedRead => {
                return self.run_share(command.action, arguments, connection);
            }
            Action::Tag | Action::Untag => {
                return self.tag_active(
                    arguments,
                    matches!(command.action, Action::Tag),
                    connection,
                )
            }

            Action::Activity => self.show_activity(),
            Action::ToolActivity => {
                self.activity.tools = self.activity.tools.cycle();
                self.local_notice(format!(
                    "Tool activity set to {}.",
                    self.activity.tools.label()
                ));
            }
            Action::ExtraActivity => {
                self.activity.notices = !self.activity.notices;
                let setting = if self.activity.notices { "on" } else { "off" };
                self.local_notice(format!("Activity notices {setting}."));
            }
            Action::LuaMessages | Action::ReloadUi => return Ok(self.script_action(command.action)),
            Action::Commands => self.commands.open(),
            Action::Edits => self.edits.open(),
            Action::Pause => {
                self.session_call(|session| Call::Interrupt { session }, connection)?;
            }
            Action::Resume => self.session_call(|session| Call::Resume { session }, connection)?,
            Action::Memory
            | Action::Remember
            | Action::Forget
            | Action::ShareMemory
            | Action::UnshareMemory => {
                let call = match command.memory_call(arguments) {
                    Ok(call) => call,
                    Err(usage) => {
                        self.error = Some(usage);
                        return Ok(false);
                    }
                };
                connection.send(call)?;
            }
        }
        Ok(true)
    }

    /// Runs a client action that inspects or replaces the `ui.lua` script.
    fn script_action(&mut self, action: Action) -> bool {
        if matches!(action, Action::LuaMessages) {
            self.show_result("Lua messages", self.ui.log_text());
            return true;
        }
        match self.ui.reload() {
            Ok(()) => {
                self.local_notice("Reloaded ui.lua.".into());
                true
            }
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }

    fn history_result_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        let Some(view) = &mut self.result else {
            return Ok(());
        };
        match key.code {
            KeyCode::Esc => self.result = None,
            KeyCode::Down | KeyCode::PageDown => {
                let step = if key.code == KeyCode::Down { 1 } else { 8 };
                let last = u16::try_from(self.history_findings.len().saturating_sub(1))
                    .unwrap_or(u16::MAX);
                view.scroll = view.scroll.saturating_add(step).min(last);
            }
            KeyCode::Up | KeyCode::PageUp => {
                let step = if key.code == KeyCode::Up { 1 } else { 8 };
                view.scroll = view.scroll.saturating_sub(step);
            }
            KeyCode::Enter | KeyCode::F(5) => {
                let number = (usize::from(view.scroll) + 1).to_string();
                let action = if key.code == KeyCode::Enter {
                    Action::OpenFinding
                } else {
                    Action::SendFinding
                };
                if self.workspace_history_call(action, &number, connection)? {
                    let previous = self.result.take();
                    if key.code == KeyCode::Enter {
                        self.return_result = previous;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn history_search_reply(&mut self, call: &Call, result: Value) -> io::Result<()> {
        match call {
            Call::HistorySearch { session, .. } if self.session.as_ref() == Some(session) => {
                let results: rexy_protocol::HistoryResults = serde_json::from_value(result)?;
                self.history_findings = results.findings;
                self.return_result = None;
                self.show_result(
                    HISTORY_RESULTS_TITLE,
                    "No matching workspace history.".into(),
                );
                if results.partial {
                    self.local_notice("Some workspace history could not be searched.".into());
                }
            }
            Call::HistoryRead { session, .. } if self.session.as_ref() == Some(session) => {
                let item: rexy_protocol::HistoryFinding = serde_json::from_value(result)?;
                let mut detail = format!(
                    "{} · {} · {}\n{}\n\n{}",
                    item.workspace_path,
                    item.source.session,
                    item.source.record,
                    item.reason,
                    item.excerpt
                );
                if let Some(git) = item.git {
                    let branch = git["branch"].as_str().unwrap_or("detached HEAD");
                    let head = git["head"].as_str().unwrap_or("unknown commit");
                    let root = git["root"].as_str().unwrap_or(".");
                    let _ = write!(detail, "\n\n{root} · {branch} · {head}");
                }
                self.show_result("Related finding", detail);
            }
            Call::HistorySend { session, .. } if self.session.as_ref() == Some(session) => {
                self.local_notice(if result["added"] == true {
                    "Related finding queued for this session.".into()
                } else {
                    "This finding is already in the session.".into()
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn workspace_history_call(
        &mut self,
        action: Action,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        let call = if matches!(action, Action::WorkspaceHistory) {
            if arguments.is_empty() {
                self.error = Some("Use /search-history QUERY.".into());
                return Ok(false);
            }
            self.history_findings.clear();
            Call::HistorySearch {
                session,
                query: rexy_protocol::HistoryQuery {
                    query: arguments.into(),
                    repository: None,
                    session: None,
                    kind: None,
                },
            }
        } else {
            let finding = arguments
                .parse::<usize>()
                .ok()
                .and_then(|number| number.checked_sub(1))
                .and_then(|index| self.history_findings.get(index));
            let Some(finding) = finding else {
                self.error = Some("Enter a result number from /search-history.".into());
                return Ok(false);
            };
            let source = finding.source.clone();
            if matches!(action, Action::SendFinding) {
                Call::HistorySend { session, source }
            } else {
                Call::HistoryRead { session, source }
            }
        };
        connection.send(call)?;
        Ok(true)
    }

    fn run_share(
        &mut self,
        action: Action,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let call = match action {
            Action::ShareSession | Action::UnshareSession => {
                let Some(session) = self.session.clone() else {
                    return Ok(false);
                };
                if !PathBuf::from(arguments).is_absolute() {
                    self.error = Some("Enter an absolute workspace directory.".into());
                    return Ok(false);
                }
                Call::SessionShare {
                    session,
                    workspace: arguments.into(),
                    enabled: matches!(action, Action::ShareSession),
                }
            }
            Action::SharedCatalog => Call::SharedCatalog,
            Action::SharedRead if !arguments.is_empty() => Call::SharedRead {
                id: arguments.into(),
            },
            _ => {
                self.error = Some("Use /read-shared SNAPSHOT_ID".into());
                return Ok(false);
            }
        };
        connection.send(call)?;
        Ok(true)
    }

    fn request_switch(&mut self, action: Action, arguments: &str) -> bool {
        let path = PathBuf::from(arguments);
        if !path.is_absolute() {
            self.error = Some("Enter an absolute workspace or endpoint path.".into());
            return false;
        }
        if matches!(action, Action::SwitchWorkspace) && self.mode == ConnectionMode::Attached {
            self.error = Some("Use /attach ENDPOINT to switch from an attached server.".into());
            return false;
        }
        self.switch = Some(if matches!(action, Action::Attach) {
            Switch::Endpoint(path)
        } else {
            Switch::Workspace(path)
        });
        true
    }

    fn copy_reply(&mut self) -> bool {
        let Some(reply) = self
            .transcript
            .iter()
            .rev()
            .find(|line| line.kind == LineKind::Assistant)
        else {
            self.error = Some("No saved assistant reply to copy.".into());
            return false;
        };
        match crate::selection::copy(&reply.text) {
            Ok(()) => {
                self.status = Some("Sent the latest saved reply to the terminal clipboard.".into());
                true
            }
            Err(error) => {
                self.error = Some(format!("Could not copy reply: {error}"));
                false
            }
        }
    }

    fn recall_prompt(&mut self) -> bool {
        // Do not replace a pending send or an existing draft.
        if self.sending_prompt()
            || self
                .command_draft
                .as_ref()
                .is_some_and(|draft| !draft.text.is_empty())
            || (!self.composer.text.is_empty() && self.composer.text.trim() != "/recall-prompt")
        {
            self.error = Some("Clear or send the current draft before recalling a prompt.".into());
            return false;
        }
        if let Some(prompt) = self
            .transcript
            .iter()
            .rev()
            .find(|line| line.kind == LineKind::User)
        {
            self.composer = Composer::at_end(prompt.text.clone());
            self.slash = None;
            self.command_draft = None;
            self.persist_draft();
        } else {
            self.error = Some("No sent prompt to recall.".into());
        }
        // The caller must preserve the composer instead of clearing it.
        false
    }

    fn revert_edit(&mut self, arguments: &str, connection: &Connection) -> io::Result<bool> {
        let (Some(session), Ok(id)) = (self.session.clone(), arguments.parse::<i64>()) else {
            self.error = Some("Use /revert-edit ID with an applied edit in this session.".into());
            return Ok(false);
        };
        connection.send(Call::EditRevert {
            session,
            id,
            request: identifier(16)?,
        })?;
        Ok(true)
    }

    fn copy_session_info(&mut self) -> bool {
        let Some(summary) = self.session_info() else {
            self.error = Some("Open a session before copying its information.".into());
            return false;
        };
        match crate::selection::copy(&summary) {
            Ok(()) => self.status = Some("Sent session info to the terminal clipboard.".into()),
            Err(error) => {
                self.error = Some(format!("Could not copy session info: {error}"));
                return false;
            }
        }
        true
    }

    pub(crate) fn provider_label(&self) -> Option<&str> {
        self.current_provider
            .as_deref()
            .or_else(|| self.info.as_ref()?.provider.as_deref())
    }

    /// Describes outstanding command reviews while the worker is idle.
    pub(crate) fn command_approval_status(&self) -> Option<String> {
        if self.phase != Phase::Ready {
            return None;
        }
        let pending = self.commands.pending();
        if pending != 0
            && self
                .workspace_mode
                .is_some_and(|mode| mode != rexy_protocol::WorkspaceMode::Work)
        {
            return Some("Command reviews pending in Work mode".into());
        }
        match pending {
            0 => None,
            1 => Some("Waiting for command approval".into()),
            count => Some(format!("Waiting for {count} command approvals")),
        }
    }

    fn session_info(&self) -> Option<String> {
        let session = self.session.as_deref()?;
        let info = self.info.as_ref()?;
        let one_line = |text: &str| clean(text).split_whitespace().collect::<Vec<_>>().join(" ");
        let workspace = PathBuf::from(&info.workspace);
        let workspace = workspace
            .file_name()
            .and_then(|part| part.to_str())
            .unwrap_or("Unknown");
        let model = self.current_model.as_deref().unwrap_or(&info.model);
        let model = model
            .split_once(" (ChatGPT: ")
            .map_or(model, |(model, _)| model);
        let mode = self
            .workspace_mode
            .map_or("Unknown", rexy_protocol::WorkspaceMode::label);
        let status = match &self.phase {
            Phase::Stopped(reason) => format!("Stopped ({})", one_line(reason)),
            _ => self
                .command_approval_status()
                .unwrap_or_else(|| self.phase.label().into()),
        };
        Some(format!(
            "Rexy {} ({} {})\nProtocol: {}\nWorkspace: {}\nSession: {}\nProvider: {}\nModel: {}\nMode: {}\nStatus: {}\nLast event: {}",
            env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH,
            info.version, one_line(workspace), one_line(session),
            one_line(self.provider_label().unwrap_or("Unknown")), one_line(model), mode,
            status, self.cursor,
        ))
    }

    pub(crate) fn update_ui(&mut self, columns: u16, rows: u16) {
        self.composer_width = crate::view::composer_width(columns, self.ui.max_width);
        self.queue_editor_width = crate::view::queue_editor_width(columns);
        self.share_with_ui();
        let state = State {
            workspace: self.info.as_ref().map(|info| info.workspace.clone()),
            session: self.session.clone(),
            model: self
                .current_model
                .clone()
                .or_else(|| self.info.as_ref().map(|info| info.model.clone())),
            mode: self.workspace_mode.map(rexy_protocol::WorkspaceMode::name),
            phase: self.phase.label().into(),
            working: matches!(self.phase, Phase::Queued | Phase::Running | Phase::Pausing),
            transcript_lines: self.transcript.len() + self.tasks.len() + self.activity.tool_events,
            columns,
            rows,
        };
        self.ui.update(state, self.activity.take_events());
        self.ui
            .annotate(self.transcript.iter().rev().map(|line| AnnotatedMessage {
                sequence: line.sequence,
                role: line.kind.lua_role(),
                text: &line.text,
            }));
    }

    /// Shares what `ui.lua` may read: the draft, and the transcript and edit
    /// list when they changed.
    fn share_with_ui(&self) {
        use crate::ui::conversation::{Edit, Message};
        self.ui.observe_composer(&self.composer.text);
        let key = self.transcript.last().map_or((0, 0, 0), |line| {
            (self.transcript.len(), line.sequence, line.text.len())
        });
        self.ui.observe_messages(key, || {
            self.transcript.iter().rev().map(|line| Message {
                role: line.kind.lua_role(),
                text: line.text.clone(),
                at_ms: line.metadata.at_ms,
            })
        });
        self.ui.observe_edits(self.edits.revision(), || {
            self.edits.items().iter().map(Edit::from_summary).collect()
        });
    }

    pub(crate) fn update_viewport(&mut self, viewport: Viewport) {
        if let Some(scroll) = viewport.rendered_scroll {
            self.scroll = scroll;
            if scroll == 0 {
                self.follow_latest();
            }
        }
        if let Some(scroll) = viewport.rendered_command_scroll {
            self.commands.scroll = scroll;
        }
        self.viewport = viewport;
    }

    fn new_session(&mut self, connection: &Connection) -> io::Result<()> {
        if self.sending_prompt() || self.unanswered.contains(&Unanswered::Open) {
            return Ok(());
        }
        self.picker = None;
        self.return_palette = None;
        self.request_open(
            format!("session-{}", identifier(5)?),
            self.session.clone(),
            connection,
        )
    }

    fn tag_active(
        &mut self,
        tag: &str,
        enabled: bool,
        connection: &Connection,
    ) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        if self.unanswered.contains(&Unanswered::SessionEdit) {
            return Ok(false);
        }
        if tag.is_empty() {
            let command = if enabled { "tag" } else { "untag" };
            self.error = Some(format!("Use /{command} NAME"));
            return Ok(false);
        }
        self.send_session_edit(
            Call::SessionTag {
                session,
                tag: tag.into(),
                enabled,
            },
            connection,
        )?;
        Ok(true)
    }

    fn rename_active(&mut self, arguments: &str, connection: &Connection) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        if self.unanswered.contains(&Unanswered::SessionEdit) {
            return Ok(false);
        }
        let text = if arguments.is_empty() {
            self.title.clone().unwrap_or_default()
        } else {
            arguments.into()
        };
        self.session_editor = Some(sessions::Editor::rename(session, text));
        if !arguments.is_empty() {
            self.submit_session_edit(connection)?;
        }
        Ok(true)
    }

    fn session_editor_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        if self.unanswered.contains(&Unanswered::SessionEdit) {
            return Ok(());
        }
        match key.code {
            KeyCode::Esc => {
                self.session_editor = None;
                self.error = None;
            }
            KeyCode::Enter => self.submit_session_edit(connection)?,
            _ => {
                if let Some(editor) = &mut self.session_editor {
                    editor.key(key);
                }
            }
        }
        Ok(())
    }

    fn submit_session_edit(&mut self, connection: &Connection) -> io::Result<()> {
        if let Some(call) = self
            .session_editor
            .as_ref()
            .and_then(sessions::Editor::request)
        {
            self.send_session_edit(call, connection)?;
        }
        Ok(())
    }

    fn send_session_edit(&mut self, call: Call, connection: &Connection) -> io::Result<()> {
        if !self.unanswered.contains(&Unanswered::SessionEdit) {
            connection.send(call)?;
            self.unanswered.insert(Unanswered::SessionEdit);
            self.error = None;
        }
        Ok(())
    }

    fn picker_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        let Some(picker) = &mut self.picker else {
            return Ok(());
        };
        let selected = picker.matches().get(picker.position).copied();
        if key.modifiers == KeyModifiers::CONTROL {
            if let Some(item) = selected {
                self.session_editor = match key.code {
                    KeyCode::Char('e') => Some(sessions::Editor::rename(
                        item.session.clone(),
                        item.title.clone().unwrap_or_default(),
                    )),
                    KeyCode::Char('t') => Some(picker.tag_editor(item)),
                    _ => None,
                };
            }
            return Ok(());
        }
        match key.code {
            KeyCode::F(5) => self.new_session(connection)?,
            KeyCode::Up => picker.position = picker.position.saturating_sub(1),
            KeyCode::Down => {
                picker.position =
                    (picker.position + 1).min(picker.matches().len().saturating_sub(1));
            }
            KeyCode::Esc => self.picker = None,
            KeyCode::Backspace => {
                picker.query.pop();
                picker.position = 0;
            }
            KeyCode::Enter => {
                let Some(item) = selected else {
                    return Ok(());
                };
                let session = item.session.clone();
                self.picker = None;
                self.return_palette = None;
                if self.session.as_ref() != Some(&session) {
                    self.open(session, connection)?;
                }
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::ALT) => {
                picker.insert(ch.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
        Ok(())
    }

    fn editor_key(&mut self, key: KeyEvent, connection: &Connection) -> io::Result<()> {
        if !composer::is_line_break(key)
            && !key
                .modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
            && !self.sending_prompt()
            && self.slash_key(key.code, connection)?
        {
            return Ok(());
        }
        match key.code {
            KeyCode::BackTab | KeyCode::Tab
                if key.code == KeyCode::BackTab || key.modifiers == KeyModifiers::SHIFT =>
            {
                self.switch_mode(connection)?;
            }
            KeyCode::F(1) if self.info.is_some() => self.show_workspace = true,
            KeyCode::F(2) if self.session.is_some() => self.commands.open(),
            KeyCode::F(3) if self.session.is_some() => self.edits.open(),
            KeyCode::F(6) if self.improvement_suggestion.is_some() => {
                if let Some(id) = self.improvement_suggestion {
                    self.request_improvement(ImprovementCall::ReviewSuggestion { id }, connection)?;
                }
            }
            KeyCode::Up | KeyCode::Down if key.modifiers == KeyModifiers::ALT => {
                self.navigate_turn(key.code == KeyCode::Down);
            }
            KeyCode::Char('t') if key.modifiers == KeyModifiers::ALT => {
                if let Some(turn) = self.viewport.last_activity() {
                    self.activity.toggle_turn(turn);
                }
            }
            KeyCode::Char('d')
                if key.modifiers == KeyModifiers::ALT && self.viewport.last_edit().is_some() =>
            {
                if let Some(id) = self.viewport.last_edit() {
                    self.open_applied_edit(id, connection)?;
                }
            }
            KeyCode::PageUp => self.scroll_transcript(false, 8),
            KeyCode::PageDown => self.scroll_transcript(true, 8),
            KeyCode::Esc if self.command_draft.is_some() => self.restore_command_draft(),
            KeyCode::Esc if self.jump.is_some() => self.follow_latest(),
            _ if self.phase == Phase::Connecting => {}
            _ if self.sending_prompt() => {}
            _ if composer::is_line_break(key) => self.insert("\n"),
            KeyCode::Enter => self.send(connection)?,
            KeyCode::Tab => self.complete(connection)?,
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::ALT) => {
                if !character.is_control() {
                    let inserted = self.composer.type_text(character.encode_utf8(&mut [0; 4]));
                    self.finish_insert(inserted);
                }
            }
            KeyCode::Left => self.composer.left(),
            KeyCode::Right => self.composer.right(),
            KeyCode::Up => self.composer.move_wrapped(self.composer_width, false),
            KeyCode::Down => self.composer.move_wrapped(self.composer_width, true),
            KeyCode::Home => self.composer.home(),
            KeyCode::End => self.composer.end(),
            KeyCode::Backspace => {
                self.composer.backspace();
                self.refresh_slash();
            }
            KeyCode::Delete => {
                self.composer.delete();
                self.refresh_slash();
            }
            _ => {}
        }
        Ok(())
    }

    fn insert(&mut self, text: &str) {
        let inserted = self.composer.insert(&clean(text));
        self.finish_insert(inserted);
    }

    fn finish_insert(&mut self, inserted: bool) {
        if inserted {
            self.refresh_slash();
        } else {
            self.error = Some("Message limit is 4 KiB".into());
        }
    }

    fn refresh_slash(&mut self) {
        self.slash = actions::slash_prefix(&self.composer.text).map(|_| 0);
    }

    fn send(&mut self, connection: &Connection) -> io::Result<()> {
        if matches!(self.phase, Phase::Connecting | Phase::Disconnected)
            || self.unanswered.contains(&Unanswered::Open)
            || self.composer.text.trim().is_empty()
        {
            return Ok(());
        }
        let input = self.composer.text.trim();
        let (command, arguments) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
        if let Some(name) = actions::slash_prefix(command).filter(|name| !name.is_empty()) {
            let name = name.to_ascii_lowercase();
            let arguments = arguments.trim().to_owned();
            let sent = match name.as_str() {
                "improvements" => self.improvements(&arguments, connection)?,
                "draft-improvement" if !arguments.is_empty() => {
                    self.improvements(&format!("draft {arguments}"), connection)?
                }
                "draft-improvement" => {
                    self.error = Some("Describe the change after /draft-improvement.".into());
                    false
                }
                _ => self.run_local(&name, &arguments, connection)?,
            };
            if sent {
                self.composer = Composer::default();
                self.restore_command_draft();
                self.refresh_slash();
            }
            return Ok(());
        }
        let text = self.composer.text.clone();
        let Some(text) = self.run_submit_hook(None, text) else {
            return Ok(());
        };
        self.send_prompt(text, false, connection)
    }

    fn retrying_send(&self) -> bool {
        self.pending_send
            .as_ref()
            .is_some_and(|(_, draft)| draft == &self.composer.text)
    }

    /// Applies `on.submit` to a new prompt and returns the text to send, or
    /// `None` when the handler holds it.
    ///
    /// A rewrite replaces the draft, keeping a `/steer` or `/queue-next`
    /// prefix, so a retry resends the same text under the same message ID
    /// instead of running the handler again.
    fn run_submit_hook(&mut self, command: Option<&str>, text: String) -> Option<String> {
        if self.retrying_send() {
            return Some(text);
        }
        match self.ui.submit(&text) {
            Submit::Keep => Some(text),
            Submit::Replace(text) => {
                let text = clean(&text);
                let draft =
                    command.map_or_else(|| text.clone(), |command| format!("{command} {text}"));
                self.composer = Composer::at_end(draft);
                Some(text)
            }
            Submit::Block => {
                self.local_notice("ui.lua held this message.".into());
                None
            }
        }
    }

    fn send_action(
        &mut self,
        arguments: &str,
        after_current: bool,
        connection: &Connection,
    ) -> io::Result<bool> {
        let command = if after_current {
            "/queue-next"
        } else {
            "/steer"
        };
        let source = self.composer.text.trim().split_once(char::is_whitespace);
        if arguments.trim().is_empty()
            || !source.is_some_and(|(name, text)| {
                name.eq_ignore_ascii_case(command) && text.trim() == arguments.trim()
            })
        {
            self.error = Some(format!("Enter {command} MESSAGE in the composer."));
            return Ok(false);
        }
        let Some(text) = self.run_submit_hook(Some(command), arguments.trim().to_owned()) else {
            return Ok(false);
        };
        self.send_prompt(text, after_current, connection)?;
        // Keep the command draft until the server acknowledges the message.
        Ok(false)
    }

    fn send_prompt(
        &mut self,
        text: String,
        after_current: bool,
        connection: &Connection,
    ) -> io::Result<()> {
        if self.sending_prompt()
            || matches!(self.phase, Phase::Connecting | Phase::Disconnected)
            || self.unanswered.contains(&Unanswered::Open)
        {
            return Ok(());
        }
        if let Some(session) = self.session.clone() {
            // The original command text is the retry identity, not only its
            // payload, because /steer and /queue-next have different intent.
            let draft = self.composer.text.clone();
            let id = match &self.pending_send {
                Some((id, previous)) if previous == &draft => id.clone(),
                _ => identifier(16)?,
            };
            self.pending_send = Some((id.clone(), draft));
            self.error = None;
            self.status = None;
            self.activity.edit_notice = None;
            self.persist_draft();
            let call = if after_current {
                Call::SendAfter {
                    session,
                    message_id: id,
                    text,
                }
            } else {
                Call::Send {
                    session,
                    message_id: id,
                    text,
                }
            };
            connection.send(call)?;
            self.submission = Submission::Sending;
        }
        Ok(())
    }

    fn restore_command_draft(&mut self) {
        if let Some(draft) = self.command_draft.take() {
            self.composer = draft;
            self.refresh_slash();
        }
    }

    fn local_notice(&mut self, text: String) {
        self.status = Some(text);
    }

    fn show_result(&mut self, title: &'static str, text: String) {
        self.result = Some(ResultView {
            title,
            text,
            scroll: 0,
            shares: Vec::new(),
            suggestion: None,
            improvement_actions: crate::improvements::Actions::default(),
        });
    }

    fn show_task_result(&mut self, arguments: &str) {
        let source = if arguments.is_empty() {
            self.tasks.last_key_value().map(|(source, _)| *source)
        } else {
            arguments.parse().ok()
        };
        self.open_task_result(source);
    }

    pub(crate) fn task_updates_at(
        &self,
        through: i64,
    ) -> impl Iterator<Item = (i64, &rexy_protocol::TaskUpdate)> {
        self.tasks
            .values()
            .filter_map(move |history| history.update_at(through))
    }

    fn open_task_result(&mut self, source: Option<i64>) {
        let history = source.and_then(|source| self.tasks.get(&source));
        let text = history.map_or_else(
            || "No matching task in this session.".into(),
            crate::task_result::History::details,
        );
        self.show_result("Task details", text);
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
    format!("Saved conversation responses: {}\nInput: {}\nOutput: {}\n\nIncludes tool-proposal responses. Excludes inherited history, unsaved calls and separate evaluator or classifier requests. No cost or quota estimate.",
        usage.responses,
        measurement(usage.input_tokens, usage.input_measurements),
        measurement(usage.output_tokens, usage.output_measurements))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_offers_the_arguments_a_lua_command_completes() -> io::Result<()> {
        let ui = Ui::from_source(
            "return { commands = { branch = {
                description = 'Switch branch',
                takes_arguments = true,
                run = function() end,
                complete = function(typed)
                    local names = { 'main', 'feature/lua', 'feature/theme' }
                    local found = {}
                    for _, name in ipairs(names) do
                        if name:sub(1, #typed) == typed then
                            found[#found + 1] = { value = name, description = 'branch' }
                        end
                    end
                    return found
                end,
            } } }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        let tab = |app: &mut App| {
            app.input(
                Input::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
                &connection,
            )
        };

        app.composer = Composer::at_end("/branch ma".into());
        tab(&mut app)?;
        assert_eq!(app.composer.text, "/branch main");

        app.composer = Composer::at_end("/branch feat".into());
        tab(&mut app)?;
        let picker = app
            .references
            .as_ref()
            .ok_or_else(|| io::Error::other("no choices shown"))?;
        assert_eq!(picker.title, "Choices");
        assert_eq!(picker.entries.len(), 2);
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            &connection,
        )?;
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &connection,
        )?;
        assert_eq!(app.composer.text, "/branch feature/theme");
        assert!(app.references.is_none());

        app.composer = Composer::at_end("/branch zzz".into());
        tab(&mut app)?;
        assert_eq!(
            app.status.as_deref(),
            Some("/branch has no matching choices.")
        );
        Ok(())
    }

    #[test]
    fn screen_key_maps_run_only_on_their_screen() -> io::Result<()> {
        let ui = Ui::from_source(
            "return {
                commands = { mark = { description = 'Mark', run = function()
                    rexy.notify('marked')
                end } },
                keymaps = { edits = { ['Alt+m'] = 'mark' } },
            }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        let alt_m = || Input::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT));
        app.input(alt_m(), &connection)?;
        assert_eq!(app.status, None);
        app.edits.open();
        app.input(alt_m(), &connection)?;
        assert_eq!(app.status.as_deref(), Some("marked"));
        assert!(app.edits.visible);
        Ok(())
    }

    #[test]
    fn lua_dialogs_ask_and_call_back_with_the_answer() -> io::Result<()> {
        let ui = Ui::from_source(
            "return { commands = {
                pick = { description = 'Pick', run = function()
                    rexy.ui.select({ 'main', { label = 'dev', detail = 'daily' } },
                        { prompt = 'Branch' },
                        function(item) rexy.notify('picked ' .. (item and item.label or 'nothing')) end)
                end },
                name = { description = 'Name', run = function()
                    rexy.ui.input({ prompt = 'Name', default = 'a' },
                        function(text) rexy.composer.set(text or 'cancelled') end)
                end },
            } }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        let press = |app: &mut App, code: KeyCode| {
            app.input(
                Input::Key(KeyEvent::new(code, KeyModifiers::NONE)),
                &connection,
            )
        };

        app.run_local("pick", "", &connection)?;
        app.apply_ui_effects(&connection)?;
        assert!(app.has_surface());
        for ch in "dai".chars() {
            press(&mut app, KeyCode::Char(ch))?;
        }
        press(&mut app, KeyCode::Enter)?;
        assert!(app.lua_dialog.is_none());
        assert_eq!(app.status.as_deref(), Some("picked dev"));

        app.run_local("name", "", &connection)?;
        app.apply_ui_effects(&connection)?;
        press(&mut app, KeyCode::Char('b'))?;
        press(&mut app, KeyCode::Enter)?;
        assert_eq!(app.composer.text, "ab");

        app.run_local("name", "", &connection)?;
        app.apply_ui_effects(&connection)?;
        press(&mut app, KeyCode::Esc)?;
        assert_eq!(app.composer.text, "cancelled");
        assert!(!app.has_surface());
        Ok(())
    }

    #[test]
    fn lua_commands_read_the_transcript_and_edits() -> io::Result<()> {
        let ui = Ui::from_source(
            "return { commands = { recap = { description = 'Recap', run = function()
                local edit = rexy.edits()[1]
                rexy.notify(#rexy.messages() .. ' ' .. rexy.last_reply() .. ' ' .. edit.path .. ' ' .. edit.state)
            end } } }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        for (sequence, kind, text) in [
            (1, LineKind::User, "fix it"),
            (2, LineKind::Assistant, "first"),
            (3, LineKind::Assistant, "done"),
        ] {
            app.transcript.push(Line::message(
                sequence,
                sequence,
                kind,
                text.into(),
                MessageMetadata::default(),
            ));
        }
        app.edits.update(vec![rexy_protocol::EditSummary {
            id: 4,
            path: "src/main.rs".into(),
            digest: "d".into(),
            state: rexy_protocol::EditState::Pending,
            detail: None,
        }]);
        app.run_local("recap", "", &connection)?;
        app.apply_ui_effects(&connection)?;
        assert_eq!(app.status.as_deref(), Some("3 done src/main.rs pending"));
        Ok(())
    }

    #[test]
    fn lua_effects_edit_the_composer_and_send_without_replacing_a_draft() -> io::Result<()> {
        let ui = Ui::from_source(
            "return { commands = {
                stamp = { description = 'Stamp', run = function()
                    rexy.composer.set('Review ' .. rexy.composer.text())
                    rexy.notify('Stamped')
                end },
                ask = { description = 'Ask', run = function() rexy.send('hello') end },
            } }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        app.session = Some("session".into());

        app.composer = Composer::at_end("café".into());
        assert!(app.run_local("stamp", "", &connection)?);
        app.apply_ui_effects(&connection)?;
        assert_eq!(app.composer.text, "Review café");
        assert_eq!(app.status.as_deref(), Some("Stamped"));

        app.run_local("ask", "", &connection)?;
        app.apply_ui_effects(&connection)?;
        assert_eq!(app.composer.text, "Review café");
        assert!(app
            .error
            .as_deref()
            .is_some_and(|error| error.contains("draft")));
        assert!(calls.try_recv().is_err());

        app.composer = Composer::default();
        app.run_local("ask", "", &connection)?;
        app.apply_ui_effects(&connection)?;
        assert!(matches!(
            calls.try_recv(),
            Ok(Call::Send { text, .. }) if text == "hello"
        ));
        Ok(())
    }

    #[test]
    fn submit_hook_rewrites_or_holds_new_prompts() -> io::Result<()> {
        let ui = Ui::from_source(
            "return { on = { submit = function(text)
                if text == 'secret' then return false end
                return 'Context: ' .. text
            end } }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        app.session = Some("session".into());

        app.composer = Composer::at_end("secret".into());
        app.send(&connection)?;
        assert!(calls.try_recv().is_err());
        assert_eq!(app.composer.text, "secret");

        app.composer = Composer::at_end("hello".into());
        app.send(&connection)?;
        assert!(matches!(
            calls.try_recv(),
            Ok(Call::Send { text, .. }) if text == "Context: hello"
        ));
        assert_eq!(app.composer.text, "Context: hello");
        assert!(app.retrying_send());
        Ok(())
    }

    #[test]
    fn shift_tab_cycles_modes_and_lua_can_remap_it() -> io::Result<()> {
        use rexy_protocol::WorkspaceMode;
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.session = Some("main".into());
        app.workspace_mode = Some(WorkspaceMode::Work);
        let key = |app: &mut App, code, modifiers| {
            app.input(Input::Key(KeyEvent::new(code, modifiers)), &connection)
        };
        for (from, to) in [
            (WorkspaceMode::Work, WorkspaceMode::ReadOnly),
            (WorkspaceMode::ReadOnly, WorkspaceMode::Plan),
            (WorkspaceMode::Plan, WorkspaceMode::Work),
        ] {
            app.workspace_mode = Some(from);
            key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT)?;
            assert!(matches!(
                calls.try_recv().map_err(io::Error::other)?,
                Call::SessionMode { mode, .. } if mode == to
            ));
        }
        app.ui =
            Ui::from_source("return { keymaps = { ['Shift+Tab'] = false, ['Alt+m'] = 'mode' } }")
                .map_err(|error| io::Error::other(error.to_string()))?;
        app.workspace_mode = Some(WorkspaceMode::Work);
        key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT)?;
        assert!(calls.try_recv().is_err());
        key(&mut app, KeyCode::Char('m'), KeyModifiers::ALT)?;
        assert!(matches!(
            calls.try_recv().map_err(io::Error::other)?,
            Call::SessionMode {
                mode: WorkspaceMode::ReadOnly,
                ..
            }
        ));
        let entries = app.ui.entries();
        assert!(entries
            .iter()
            .any(|entry| entry.name == "mode" && entry.shortcut.as_deref() == Some("Alt+m")));
        Ok(())
    }

    #[test]
    fn verify_task_asks_the_server_to_verify_this_session_only_when_told() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.session = Some("main".into());
        let enter = |app: &mut App, text: &str| {
            app.composer = Composer::at_end(text.into());
            app.input(
                Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                &connection,
            )
        };
        for (text, expected) in [("/verify-task on", true), ("/verify-task off", false)] {
            enter(&mut app, text)?;
            assert!(matches!(
                calls.try_recv().map_err(io::Error::other)?,
                Call::SessionVerification { enabled, .. } if enabled == expected
            ));
        }
        enter(&mut app, "/verify-task")?;
        assert!(calls.try_recv().is_err());
        assert!(app
            .error
            .as_deref()
            .is_some_and(|error| error.contains("/verify-task on")));
        Ok(())
    }

    #[test]
    fn lua_key_maps_override_built_in_keys_and_update_the_palette() -> io::Result<()> {
        let ui = Ui::from_source(
            "return { keymaps = { ['Ctrl+l'] = false, ['Ctrl+k'] = 'history', ['Ctrl+x f'] = 'history' } }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        app.session = Some("session".into());
        let key = |app: &mut App, code, modifiers| {
            app.input(Input::Key(KeyEvent::new(code, modifiers)), &connection)
        };

        key(&mut app, KeyCode::Char('l'), KeyModifiers::CONTROL)?;
        assert!(app.models.is_none());
        assert!(calls.try_recv().is_err());
        key(&mut app, KeyCode::Char('k'), KeyModifiers::CONTROL)?;
        assert!(app.search.is_some());

        app.search = None;
        key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL)?;
        assert_eq!(app.status.as_deref(), Some("Ctrl+x …"));
        key(&mut app, KeyCode::Char('f'), KeyModifiers::NONE)?;
        assert!(app.search.is_some());
        assert!(
            app.composer.text.is_empty(),
            "the sequence key is not typed"
        );

        let entries = app.ui.entries();
        let shortcut = |name: &str| {
            entries
                .iter()
                .find(|entry| entry.name == name)
                .and_then(|entry| entry.shortcut.clone())
        };
        assert_eq!(shortcut("models"), None);
        assert_eq!(shortcut("history").as_deref(), Some("Ctrl+k"));
        Ok(())
    }

    #[test]
    fn script_errors_show_a_short_location_and_esc_dismisses_them() -> io::Result<()> {
        let ui = Ui::from_source("return { panel = function()\n error('no panel') end }")
            .map_err(|error| io::Error::other(error.to_string()))?;
        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, ui);
        app.phase = Phase::Ready;
        app.update_ui(80, 24);
        // Startup and session replies reset the client error, so the script
        // error must survive them until the user dismisses it.
        app.error = None;
        assert!(
            app.ui
                .error
                .as_deref()
                .is_some_and(|error| error.contains("ui.lua:2: no panel")),
            "{:?}",
            app.ui.error
        );
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &connection,
        )?;
        app.update_ui(80, 24);
        assert!(app.error.is_none() && app.ui.error.is_none());
        assert!(app.ui.log_text().contains("no panel"));
        Ok(())
    }

    #[test]
    fn submit_hook_also_checks_steering_and_queued_prompts() -> io::Result<()> {
        let ui = Ui::from_source(
            "return { on = { submit = function(text)
                if text:find('secret') then return false end
                return text .. '!'
            end } }",
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, ui);
        app.phase = Phase::Running;
        app.session = Some("session".into());

        app.composer = Composer::at_end("/steer the secret".into());
        app.send(&connection)?;
        assert!(calls.try_recv().is_err());
        assert_eq!(app.status.as_deref(), Some("ui.lua held this message."));

        app.composer = Composer::at_end("/queue-next later".into());
        app.send(&connection)?;
        assert!(matches!(
            calls.try_recv(),
            Ok(Call::SendAfter { text, .. }) if text == "later!"
        ));
        assert_eq!(app.composer.text, "/queue-next later!");
        Ok(())
    }

    #[test]
    fn recall_prompt_keeps_drafts_and_does_not_send() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.session = Some("session".into());
        app.transcript.push(Line::message(
            1,
            1,
            LineKind::User,
            "Review café".into(),
            MessageMetadata::default(),
        ));
        app.transcript.push(Line::message(
            2,
            2,
            LineKind::Assistant,
            "Reply".into(),
            MessageMetadata::default(),
        ));
        app.composer = Composer::at_end("unsent draft".into());
        assert!(!app.run_builtin("recall-prompt", "", &connection)?);
        assert_eq!(app.composer.text, "unsent draft");
        app.composer = Composer::at_end("/recall-prompt".into());
        assert!(!app.run_builtin("recall-prompt", "", &connection)?);
        assert_eq!(app.composer.text, "Review café");
        assert_eq!(app.composer.cursor, app.composer.text.len());
        assert!(calls.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn reconnect_keeps_the_session_and_draft_if_the_first_open_is_interrupted() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("original".into());
        app.composer = Composer::from_draft("my draft".into(), 2);

        for _ in 0..2 {
            app.disconnected();
            app.reconnect(&connection)?;
            assert!(matches!(calls.try_recv(), Ok(Call::Initialize { .. })));

            let info = ServerInfo {
                provider: None,
                account: None,
                version: VERSION,
                project_config: None,
                workspace: "workspace".into(),
                model: "Offline".into(),
                commands_unavailable: None,
                sandbox: rexy_protocol::SandboxInfo {
                    backend: "fixture".into(),
                    output_publication: false,
                    external_inputs: false,
                    https_grants: false,
                    unavailable: None,
                    startup: rexy_protocol::SandboxStartup::Finished,
                    development: None,
                },
            };
            app.accept_server(info, &connection)?;
            assert!(matches!(
                calls.try_recv(),
                Ok(Call::Open { session, inherit_from: None }) if session == "original"
            ));
        }

        app.open_reply("original".into(), &connection)?;
        assert_eq!(app.composer.text, "my draft");
        assert_eq!(app.composer.cursor, 2);
        Ok(())
    }

    #[test]
    fn applied_patch_colors_changed_rows_across_the_diff_area() -> io::Result<()> {
        use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};

        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        let patch = "--- a/docs/rexy.md\n+++ b/docs/rexy.md\n@@ -1 +1,2 @@\n | Key | Action |\n+| F8 | Turn off mouse controls so you can drag to select visible text and use the terminal copy shortcut. |\n";
        app.add_edit_diff(Some(patch.into()), None, 1, 1);

        for columns in [52, 96] {
            let mut terminal =
                Terminal::new(TestBackend::new(columns, 24)).map_err(io::Error::other)?;
            terminal
                .draw(|frame| {
                    crate::view::draw(frame, &app);
                })
                .map_err(io::Error::other)?;
            let buffer = terminal.backend().buffer();
            let row = |text| {
                buffer
                    .content
                    .chunks(usize::from(columns))
                    .find(|cells| {
                        cells
                            .iter()
                            .map(Cell::symbol)
                            .collect::<String>()
                            .contains(text)
                    })
                    .ok_or_else(|| io::Error::other(format!("Missing row containing {text}")))
            };
            let width = crate::view::composer_width(columns, app.ui.max_width);
            let edge = usize::from(u16::midpoint(columns, width) - 1);
            let colors = app.ui.theme.markdown;
            let added = row("+ | F8 |")?;
            let continuation = row("↪ ")?;
            assert_eq!(row("| Key | Action |")?[edge].bg, colors.code_background);
            assert_eq!(added[edge].bg, colors.diff.added_background);
            assert_eq!(continuation[edge].bg, colors.diff.added_background);
            assert_eq!(
                added.iter().position(|cell| cell.symbol() == "+"),
                continuation.iter().position(|cell| cell.symbol() == "↪"),
            );
        }
        Ok(())
    }

    #[test]
    fn replayed_edit_links_open_their_own_read_only_patch() -> io::Result<()> {
        use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};
        use serde_json::json;

        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("active".into());
        let first = "--- /dev/null\n+++ b/first.txt\n@@ -0,0 +1 @@\n+first\n";
        let second = "--- /dev/null\n+++ b/second.txt\n@@ -0,0 +1 @@\n+second\n";
        let history = json!({
            "through": 5, "more": false, "paused": false, "edits": [], "commands": [],
            "events": [
                {"sequence": 1, "kind": "user", "message_id": "edit", "text": "Update both files"},
                {"sequence": 2, "kind": "tool", "name": "workspace.edit", "outcome": "succeeded",
                 "edit_diff": first, "edit_diff_id": 12},
                {"sequence": 3, "kind": "tool", "name": "workspace.edit", "outcome": "succeeded",
                 "edit_diff": second, "edit_diff_id": 15},
                {"sequence": 4, "kind": "assistant", "text": "Both files updated"},
                {"sequence": 5, "kind": "ended"}
            ],
            "conversation": {"source_through": 1, "replies": [[4, 1]], "waiting": 0, "previews": []},
            "activity": {"work": null, "records": [
                {"sequence": 2, "turn": 1, "kind": "tool", "name": "workspace.edit",
                 "outcome": "succeeded"},
                {"sequence": 3, "turn": 1, "kind": "tool", "name": "workspace.edit",
                 "outcome": "succeeded"}
            ]}
        });
        app.events(serde_json::from_value(history)?, &connection)?;
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).map_err(io::Error::other)?;
        let mut viewport = Viewport::default();
        terminal
            .draw(|frame| viewport = crate::view::draw(frame, &app))
            .map_err(io::Error::other)?;
        app.viewport = viewport;

        let first_link = (0..30)
            .flat_map(|row| (0..80).map(move |column| (column, row)))
            .find(|&(column, row)| app.viewport.edit_at(column, row) == Some(12))
            .ok_or_else(|| io::Error::other("Missing first diff link"))?;

        app.click_transcript(first_link.0, first_link.1, &connection)?;
        let fetch = calls.try_recv().map_err(io::Error::other)?;
        assert!(matches!(fetch, Call::EditDiff { id: 12, .. }));
        app.notice(Notice::Reply(fetch, json!(first)), &connection)?;
        terminal
            .draw(|frame| {
                crate::view::draw(frame, &app);
            })
            .map_err(io::Error::other)?;
        let display: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(Cell::symbol)
            .collect();
        assert!(display.contains("first.txt") && display.contains("+ first"));
        assert!(!display.contains("A Apply") && !display.contains("+ second"));
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
            &connection,
        )?;
        assert!(calls.try_recv().is_err());

        app.input(
            Input::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &connection,
        )?;
        assert!(!app.edits.visible);
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT)),
            &connection,
        )?;
        let fetch = calls.try_recv().map_err(io::Error::other)?;
        assert!(matches!(fetch, Call::EditDiff { id: 15, .. }));
        Ok(())
    }

    #[test]
    fn latest_transcript_shows_reply_after_applied_edit() -> io::Result<()> {
        use ratatui_core::{backend::TestBackend, terminal::Terminal};

        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("active".into());
        app.phase = Phase::Running;

        let edits = serde_json::from_value(serde_json::json!({
            "through": 3, "more": true, "paused": false, "edits": [], "commands": [],
            "events": [
                {"sequence": 1, "kind": "user", "message_id": "edit", "text": "Update notes"},
                {"sequence": 3, "kind": "tool", "name": "workspace.replace", "outcome": "succeeded",
                 "edit_diff": format!("{}+Last changed line", "+Changed line\n".repeat(30))}
            ],
            "activity": {"work": null, "records": [
                {"sequence": 3, "turn": 1, "kind": "tool", "name": "workspace.replace",
                 "outcome": "succeeded"}
            ]}
        }))?;
        app.events(edits, &connection)?;
        let next_page = calls.try_recv().map_err(io::Error::other)?;
        assert!(matches!(next_page, Call::Events { after: 3, .. }));

        let reply = serde_json::json!({
            "through": 5, "more": false, "paused": false, "edits": [], "commands": [],
            "events": [
                {"sequence": 4, "kind": "assistant", "text": "Notes are ready"},
                {"sequence": 5, "kind": "ended"}
            ],
            "conversation": {"source_through": 1, "replies": [[4, 1]], "waiting": 0, "previews": []}
        });
        app.notice(Notice::Reply(next_page, reply), &connection)?;

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
        let frame = terminal
            .draw(|frame| {
                crate::view::draw(frame, &app);
            })
            .map_err(io::Error::other)?;
        let display: String = frame
            .buffer
            .content()
            .iter()
            .map(ratatui_core::buffer::Cell::symbol)
            .collect();
        let diff = display.find("Changed line");
        let reply = display.find("Notes are ready");
        assert!(
            matches!(diff.zip(reply), Some((diff, reply)) if diff < reply),
            "{display}"
        );
        assert!(display.contains("Partial diff"));
        assert!(!display.contains("Last changed line"));
        Ok(())
    }

    #[test]
    fn task_verdict_follows_a_long_reply_and_retains_prior_attempts() -> io::Result<()> {
        use ratatui_core::{backend::TestBackend, terminal::Terminal};

        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("active".into());
        app.phase = Phase::Ready;

        let update = |sequence, attempt, state, observed, matched| {
            serde_json::json!({
                "sequence": sequence, "at_ms": 0, "kind": "task",
                "update": {
                    "goal_id": 3, "source_sequence": 2, "attempt": attempt, "state": state,
                    "source_revision": "snapshot", "observation_digest": "observation",
                    "contract_digest": "contract", "diagnostic": null,
                    "conditions": [{"condition":"Save requested text", "source_sequence":2,
                        "expected":"Approved", "observed": observed, "matched": matched}]
                }
            })
        };
        let reply = format!(
            "{}End of the change summary.",
            "Workspace change.\n\n".repeat(30)
        );
        let page = serde_json::from_value(serde_json::json!({
            "through": 8, "more": false, "paused": false, "events": [], "edits": [], "commands": [],
            "events": [{"sequence": 7, "kind": "assistant", "text": reply}],
            "task_events": [
                update(6, 1, "failed", "Pending", false),
                update(8, 2, "verified", "Approved", true)
            ]
        }))?;
        app.events(page, &connection)?;
        assert_eq!(app.task_updates_at(i64::MAX).count(), 1);
        assert_eq!(
            app.task_updates_at(7).next().map(|(sequence, _)| sequence),
            Some(6)
        );

        let mut terminal = Terminal::new(TestBackend::new(96, 25)).map_err(io::Error::other)?;
        let frame = terminal
            .draw(|frame| {
                crate::view::draw(frame, &app);
            })
            .map_err(io::Error::other)?;
        let display = frame
            .buffer
            .content()
            .iter()
            .map(ratatui_core::buffer::Cell::symbol)
            .collect::<String>();
        let reply_end = display
            .find("End of the change summary.")
            .ok_or_else(|| io::Error::other("missing reply end"))?;
        let verdict = display
            .find("Task #2 · Verified · 1 check passed")
            .ok_or_else(|| io::Error::other("verdict missing from the latest view"))?;
        assert!(reply_end < verdict);
        app.composer = Composer::at_end("/task-result 2".into());
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &connection,
        )?;
        let detail = &app
            .result
            .as_ref()
            .ok_or_else(|| io::Error::other("missing task detail"))?
            .text;
        assert!(detail.contains("Failed · attempt 1"));
        assert!(detail.contains("Observed Pending"));
        assert!(detail.contains("Verified · attempt 2"));
        Ok(())
    }

    #[test]
    fn rejected_task_explains_the_stop_and_opens_details_from_the_transcript() -> io::Result<()> {
        use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};
        use serde_json::json;

        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("active".into());
        app.phase = Phase::Running;
        let update = |sequence, state, diagnostic| {
            json!({"sequence":sequence, "kind":"task", "update":{
                "source_sequence":78, "state":state, "conditions":[], "diagnostic":diagnostic
            }})
        };
        let retry = json!({
            "through":114, "more":false, "paused":false, "edits":[], "commands":[],
            "events":[{"sequence":78,"kind":"user","message_id":"try","text":"Try again"}],
            "activity":{"records":[
                {"sequence":107,"turn":78,"kind":"tool","name":"session.tool_result",
                 "outcome":"failed","summary":"saved tool result unavailable"}
            ]},
            "task_events":[update(114, "repairing", "task_rule_missing_stdout")]
        });
        app.events(serde_json::from_value(retry)?, &connection)?;
        let (_, retry) = app
            .task_updates_at(114)
            .next()
            .ok_or_else(|| io::Error::other("missing retry update"))?;
        assert!(crate::task_result::transcript_text(retry).contains("Retrying task checks"));

        let stop = json!({
            "through":118, "more":false, "paused":false, "edits":[], "commands":[],
            "events":[{"sequence":118,"kind":"ended"}],
            "task_events":[update(117, "failed", "task_rule_missing_stdout")]
        });
        app.events(serde_json::from_value(stop)?, &connection)?;
        assert_eq!(app.task_updates_at(i64::MAX).count(), 1);
        assert!(app.activity.turns(i64::MAX)[0].reply.is_none());

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
        let mut viewport = Viewport::default();
        let frame = terminal
            .draw(|frame| viewport = crate::view::draw(frame, &app))
            .map_err(io::Error::other)?;
        let display: String = frame.buffer.content().iter().map(Cell::symbol).collect();
        assert!(display.contains("Stopped before verification"));
        assert!(display.contains("missing its expected output"));
        assert!(display.contains("Task details · Ctrl+P"));
        assert!(display.contains("saved result lookup"));
        assert!(!display.contains("saved tool result unavailable"));

        app.viewport = viewport;
        let link = (0..24)
            .flat_map(|row| (0..80).map(move |column| (column, row)))
            .find(|&(column, row)| app.viewport.task_at(column, row) == Some(78))
            .ok_or_else(|| io::Error::other("Missing task details link"))?;
        app.click_transcript(link.0, link.1, &connection)?;
        let details = app
            .result
            .as_ref()
            .ok_or_else(|| io::Error::other("Missing task details"))?;
        assert_eq!(details.title, "Task details");
        assert!(details.text.contains("Task #78"));
        assert!(details.text.contains("task rule missing stdout"));
        Ok(())
    }

    #[test]
    fn rename_command_preserves_the_session_and_picker_tag_edits_apply_on_reply() -> io::Result<()>
    {
        let (connection, requests) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("active".into());
        app.phase = Phase::Ready;
        app.composer = Composer::at_end("/rename Release notes".into());
        let key = |app: &mut App, code, modifiers| {
            app.input(Input::Key(KeyEvent::new(code, modifiers)), &connection)
        };
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE)?;
        let rename = requests.try_recv().map_err(io::Error::other)?;
        assert!(
            matches!(&rename, Call::SessionRename { session, title } if session == "active" && title == "Release notes")
        );
        app.notice(
            Notice::Reply(rename, serde_json::json!({"title": "Release notes"})),
            &connection,
        )?;
        assert_eq!(app.title.as_deref(), Some("Release notes"));
        assert_eq!(app.session.as_deref(), Some("active"));
        assert!(app.session_editor.is_none());

        app.picker = Some(Picker {
            sessions: serde_json::from_value(serde_json::json!([
                {"session": "active", "title": "Release notes", "tags": []},
                {"session": "another", "tags": ["release"]}
            ]))?,
            ..Picker::default()
        });
        key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL)?;
        app.input(Input::Paste("rel".into()), &connection)?;
        for enabled in [true, false] {
            key(&mut app, KeyCode::Tab, KeyModifiers::NONE)?;
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE)?;
            let tag_edit = requests.try_recv().map_err(io::Error::other)?;
            assert!(
                matches!(&tag_edit, Call::SessionTag { session, tag, enabled: proposed }
                if session == "active" && tag == "release" && *proposed == enabled)
            );
            app.notice(
                Notice::Reply(tag_edit, serde_json::json!({"changed": true})),
                &connection,
            )?;
            let picker = app
                .picker
                .as_ref()
                .ok_or_else(|| io::Error::other("picker closed"))?;
            assert_eq!(picker.sessions[0].tags.contains(&"release".into()), enabled);
        }
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE)?;
        assert!(app.picker.is_some());
        assert!(app.session_editor.is_none());
        Ok(())
    }

    #[test]
    fn new_session_from_the_palette_inherits_model_and_preserves_the_previous_draft(
    ) -> io::Result<()> {
        let (connection, requests) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.open_reply("saved".into(), &connection)?;
        assert!(matches!(requests.try_recv(), Ok(Call::Events { .. })));
        assert!(matches!(requests.try_recv(), Ok(Call::Subscribe { .. })));

        app.composer = Composer::at_end("Unsent in saved session".into());
        app.current_model = Some("gateway-model".into());
        app.current_provider = Some("OpenAI API · gateway".into());
        app.palette = Some(Palette::default());
        app.input(Input::Paste("new session".into()), &connection)?;
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &connection,
        )?;
        let Ok(Call::Open {
            session,
            inherit_from,
        }) = requests.try_recv()
        else {
            return Err(io::Error::other("New session did not request an open"));
        };
        assert_ne!(session, "saved");
        assert_eq!(inherit_from.as_deref(), Some("saved"));
        app.reply(
            Call::Open { session, inherit_from },
            serde_json::json!({"created":true,"model":"gateway-model","model_provider":"OpenAI API · gateway"}),
            &connection,
        )?;
        assert_eq!(app.current_model.as_deref(), Some("gateway-model"));
        assert_eq!(
            app.current_provider.as_deref(),
            Some("OpenAI API · gateway")
        );
        assert!(app.composer.text.is_empty());
        app.open_reply("saved".into(), &connection)?;
        assert_eq!(app.composer.text, "Unsent in saved session");
        Ok(())
    }

    #[test]
    fn deferred_prompt_command_preserves_unrelated_drafts_and_sends_the_selected_intent(
    ) -> io::Result<()> {
        let (connection, requests) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.open_reply("saved-session".into(), &connection)?;
        assert!(matches!(requests.try_recv(), Ok(Call::Events { .. })));
        assert!(matches!(requests.try_recv(), Ok(Call::Subscribe { .. })));
        app.composer = Composer::at_end("Unrelated draft".into());
        assert!(!app.run_builtin("queue-next", "Follow-up", &connection)?);
        assert_eq!(app.composer.text, "Unrelated draft");
        assert!(requests.try_recv().is_err());
        app.composer = Composer::at_end("/queue-next Follow-up".into());
        app.send(&connection)?;
        assert!(
            matches!(requests.try_recv(), Ok(Call::SendAfter { text, .. }) if text == "Follow-up")
        );
        assert_eq!(app.composer.text, "/queue-next Follow-up");
        Ok(())
    }

    #[test]
    fn line_break_shortcuts_edit_without_submitting_until_enter() -> io::Result<()> {
        let (connection, requests) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.open_reply("saved-session".into(), &connection)?;
        assert!(matches!(requests.try_recv(), Ok(Call::Events { .. })));
        assert!(matches!(requests.try_recv(), Ok(Call::Subscribe { .. })));
        app.input(Input::Paste("First line".into()), &connection)?;
        for key in [
            KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        ] {
            app.input(Input::Key(key), &connection)?;
            app.input(Input::Paste("Next line".into()), &connection)?;
            assert!(requests.try_recv().is_err());
        }
        let expected = "First line\nNext line\nNext line\nNext line";
        assert_eq!(app.composer.text, expected);
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &connection,
        )?;
        assert!(matches!(requests.try_recv(), Ok(Call::Send { text, .. }) if text == expected));
        Ok(())
    }

    #[test]
    fn enter_sends_to_the_open_session_during_history_restore() -> io::Result<()> {
        let (connection, requests) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.input(
            Input::Paste("Prompt before session opens".into()),
            &connection,
        )?;
        app.input(Input::Key(enter), &connection)?;
        assert!(app.composer.text.is_empty());
        assert!(requests.try_recv().is_err());

        app.open_reply("saved-session".into(), &connection)?;
        assert!(app.replaying);
        assert!(matches!(
            requests.try_recv(),
            Ok(Call::Events { session, after: 0 }) if session == "saved-session"
        ));
        assert!(matches!(requests.try_recv(), Ok(Call::Subscribe { .. })));
        app.input(
            Input::Paste("Prompt while history loads".into()),
            &connection,
        )?;
        app.input(Input::Key(enter), &connection)?;
        app.input(Input::Key(enter), &connection)?;
        assert!(matches!(
            requests.try_recv(),
            Ok(Call::Send { session, text, .. })
                if session == "saved-session" && text == "Prompt while history loads"
        ));
        assert!(requests.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn list_shortcuts_take_priority_over_composer_shortcuts() {
        let next = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let previous = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
        let mut app = App::new(None, Ui::default());
        assert_eq!(app.list_navigation_key(next), next);
        assert_eq!(app.list_navigation_key(previous), previous);

        app.palette = Some(Palette::default());
        assert_eq!(
            app.list_navigation_key(previous),
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)
        );
        app.palette = None;
        app.picker = Some(Picker::default());
        assert_eq!(
            app.list_navigation_key(next),
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
        );
        app.picker = None;
        app.slash = Some(0);
        assert_eq!(
            app.list_navigation_key(previous),
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)
        );
    }

    #[test]
    fn turn_navigation_keeps_its_history_boundary_until_returning_live() {
        let mut app = App::new(None, Ui::default());
        app.cursor = 12;
        app.transcript = [
            (2, LineKind::User),
            (5, LineKind::Assistant),
            (9, LineKind::User),
        ]
        .into_iter()
        .map(|(sequence, kind)| {
            Line::message(
                sequence,
                sequence,
                kind,
                "Fixture".into(),
                MessageMetadata::default(),
            )
        })
        .collect();
        app.navigate_turn(false);
        assert_eq!(app.jump.as_ref().map(|jump| jump.sequence), Some(9));
        app.navigate_turn(false);
        assert_eq!(app.jump.as_ref().map(|jump| jump.sequence), Some(2));

        app.cursor = 14;
        app.transcript.push(Line::message(
            14,
            14,
            LineKind::User,
            "Later".into(),
            MessageMetadata::default(),
        ));
        app.navigate_turn(true);
        assert_eq!(app.jump.as_ref().map(|jump| jump.sequence), Some(9));
        assert_eq!(app.scroll_through, 12);
        app.navigate_turn(true);
        assert!(app.jump.is_none());
        assert_eq!(app.scroll, 0);
        app.navigate_turn(false);
        assert_eq!(app.jump.as_ref().map(|jump| jump.sequence), Some(14));
    }

    #[test]
    fn page_down_moves_immediately_after_repeated_page_up_at_the_start() -> io::Result<()> {
        use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};

        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.session = Some("daily".into());
        for sequence in 1..=16 {
            app.transcript.push(Line::message(
                sequence,
                sequence,
                LineKind::Assistant,
                format!("Saved reply {sequence:02}"),
                MessageMetadata::default(),
            ));
        }
        app.cursor = 16;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
        let draw = |app: &mut App, terminal: &mut Terminal<TestBackend>| -> io::Result<String> {
            let mut viewport = Viewport::default();
            let frame = terminal
                .draw(|frame| viewport = crate::view::draw(frame, app))
                .map_err(io::Error::other)?;
            app.update_viewport(viewport);
            Ok(frame.buffer.content().iter().map(Cell::symbol).collect())
        };
        draw(&mut app, &mut terminal)?;
        let page_up = Input::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        app.input(page_up, &connection)?;
        for _ in 0..20 {
            app.input(
                Input::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
                &connection,
            )?;
            draw(&mut app, &mut terminal)?;
        }
        assert!(draw(&mut app, &mut terminal)?.contains("Saved reply 01"));
        app.input(
            Input::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
            &connection,
        )?;
        assert!(!draw(&mut app, &mut terminal)?.contains("Saved reply 01"));
        Ok(())
    }

    #[test]
    fn copied_session_info_reports_pending_command_reviews() -> io::Result<()> {
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.session = Some("main".into());
        app.info = Some(ServerInfo {
            provider: None,
            account: None,
            version: VERSION,
            project_config: None,
            workspace: "workspace".into(),
            model: "fixture".into(),
            commands_unavailable: None,
            sandbox: rexy_protocol::SandboxInfo {
                backend: "fixture".into(),
                output_publication: false,
                external_inputs: false,
                https_grants: false,
                unavailable: None,
                startup: rexy_protocol::SandboxStartup::Finished,
                development: None,
            },
        });
        let mut command = rexy_protocol::CommandSummary {
            id: 1,
            argv: vec!["mise".into(), "--version".into()],
            directory: ".".into(),
            policy: "Host v1 · workspace write · network on".into(),
            edit_id: None,
            snapshot: "a".repeat(64),
            state: rexy_protocol::CommandState::Pending,
            permission: None,
        };
        app.commands.update(vec![command.clone()]);
        let summary = app
            .session_info()
            .ok_or_else(|| io::Error::other("missing summary"))?;
        assert!(
            summary.contains("Status: Waiting for command approval\n"),
            "{summary}"
        );

        app.phase = Phase::Running;
        let summary = app
            .session_info()
            .ok_or_else(|| io::Error::other("missing summary"))?;
        assert!(summary.contains("Status: Working\n"), "{summary}");

        command.state = rexy_protocol::CommandState::Rejected;
        app.commands.update(vec![command]);
        app.phase = Phase::Ready;
        let summary = app
            .session_info()
            .ok_or_else(|| io::Error::other("missing summary"))?;
        assert!(summary.contains("Status: Ready\n"), "{summary}");
        Ok(())
    }

    #[test]
    fn streaming_reply_remains_scrollable_without_following_new_text() -> io::Result<()> {
        use ratatui_core::{backend::TestBackend, buffer::Cell, terminal::Terminal};

        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Running;
        app.session = Some("streaming".into());
        app.info = Some(ServerInfo {
            provider: None,
            account: None,
            version: VERSION,
            project_config: None,
            workspace: "workspace".into(),
            model: "fixture".into(),
            commands_unavailable: None,
            sandbox: rexy_protocol::SandboxInfo {
                backend: "fixture".into(),
                output_publication: false,
                external_inputs: false,
                https_grants: false,
                unavailable: None,
                startup: rexy_protocol::SandboxStartup::Finished,
                development: None,
            },
        });
        app.cursor = 2;
        let mut draft = String::new();
        for line in 1..=40 {
            writeln!(draft, "Streaming line {line:02}\n").map_err(io::Error::other)?;
        }
        app.update_draft(Some(draft.clone()));
        reveal_paced_draft(&mut app);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).map_err(io::Error::other)?;
        let draw = |app: &mut App, terminal: &mut Terminal<TestBackend>| -> io::Result<String> {
            let mut viewport = Viewport::default();
            let frame = terminal
                .draw(|frame| viewport = crate::view::draw(frame, app))
                .map_err(io::Error::other)?;
            app.update_viewport(viewport);
            Ok(frame.buffer.content().iter().map(Cell::symbol).collect())
        };
        let latest = draw(&mut app, &mut terminal)?;
        assert!(latest.contains("Streaming line 40"));
        app.scroll_wheel(false);
        let earlier = draw(&mut app, &mut terminal)?;
        assert!(earlier.contains("Streaming line 35"), "{earlier}");
        assert!(!earlier.contains("Streaming line 40"), "{earlier}");
        assert!(app.scroll > 0);

        app.update_draft(Some(format!("{draft}New streamed text.")));
        reveal_paced_draft(&mut app);
        let updated = draw(&mut app, &mut terminal)?;
        assert!(updated.contains("Streaming line 35"), "{updated}");
        assert!(!updated.contains("New streamed text."));
        app.input(
            Input::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
            &connection,
        )?;
        let previous = draw(&mut app, &mut terminal)?;
        assert!(!previous.contains("Streaming line 35"), "{previous}");
        app.input(
            Input::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
            &connection,
        )?;
        assert!(draw(&mut app, &mut terminal)?.contains("Streaming line 35"));
        app.scroll_wheel(true);
        assert!(draw(&mut app, &mut terminal)?.contains("New streamed text."));
        app.scroll_wheel(false);
        draw(&mut app, &mut terminal)?;

        app.update_draft(None);
        app.cursor = 3;
        app.transcript.push(Line::message(
            3,
            3,
            LineKind::Assistant,
            format!("{draft}Final reply."),
            MessageMetadata::default(),
        ));
        app.phase = Phase::Ready;
        let finished = draw(&mut app, &mut terminal)?;
        assert!(!finished.contains("Final reply."));
        assert!(
            finished.contains("New reply · Ctrl+End Latest"),
            "{finished}"
        );
        app.input(
            Input::Key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL)),
            &connection,
        )?;
        assert!(draw(&mut app, &mut terminal)?.contains("Final reply."));
        assert!(app.scroll_draft.is_none());
        Ok(())
    }

    #[test]
    fn queue_arrows_move_between_wrapped_rows_at_normal_and_narrow_widths() -> io::Result<()> {
        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("daily".into());
        app.phase = Phase::Ready;
        let text = "0123456789".repeat(17) + "END";
        for columns in [42, 80] {
            app.update_ui(columns, 24);
            app.queue = Some(Queue {
                editor: Some(Composer::at_end(text.clone())),
                ..Queue::default()
            });
            let cursor = |app: &App| {
                app.queue
                    .as_ref()
                    .and_then(|queue| queue.editor.as_ref())
                    .map(|editor| editor.cursor)
            };
            app.input(
                Input::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
                &connection,
            )?;
            assert_eq!(
                cursor(&app),
                Some(text.len() - usize::from(app.queue_editor_width))
            );
            app.input(
                Input::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
                &connection,
            )?;
            assert_eq!(cursor(&app), Some(text.len()));
        }
        Ok(())
    }

    #[test]
    fn paste_does_not_change_the_draft_behind_access_review() -> io::Result<()> {
        let (connection, _) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.phase = Phase::Ready;
        app.composer = Composer::at_end("Saved draft".into());
        app.access_review = Some(("access-review".into(), 0));
        app.input(Input::Paste("unrelated clipboard".into()), &connection)?;
        assert_eq!(app.composer.text, "Saved draft");
        app.input(
            Input::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &connection,
        )?;
        app.input(Input::Paste(" plus more".into()), &connection)?;
        assert_eq!(app.composer.text, "Saved draft plus more");
        Ok(())
    }

    #[test]
    fn using_a_stale_queue_edit_preserves_the_previous_draft_for_undo() {
        let mut app = App::new(None, Ui::default());
        app.composer = Composer::at_end("Existing draft".into());
        app.queue = Some(Queue {
            editor: Some(Composer::at_end("Revised follow-up".into())),
            stale: true,
            ..Queue::default()
        });
        app.use_queue_draft();
        assert_eq!(app.composer.text, "Revised follow-up");
        app.composer.undo();
        assert_eq!(app.composer.text, "Existing draft");
    }
    /// Lets the pacer commit everything it holds, as the event loop would.
    fn reveal_paced_draft(app: &mut App) {
        let mut now = Instant::now();
        while let Some(wait) = app.pace_due(now) {
            now += wait.max(Duration::from_millis(1));
            app.pace_draft(now);
        }
    }

    fn following_app() -> (App, Connection, std::sync::mpsc::Receiver<Call>) {
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("active".into());
        app.phase = Phase::Ready;
        app.following.subscribed();
        app.following.polled(Instant::now());
        (app, connection, calls)
    }

    #[test]
    fn server_progress_fetches_events_without_waiting_for_the_poll() -> io::Result<()> {
        let (mut app, connection, calls) = following_app();

        app.tick(&connection)?;
        assert!(
            calls.try_recv().is_err(),
            "the fallback poll is not due yet"
        );

        app.notice(Notice::Progress("active".into()), &connection)?;
        assert!(matches!(
            calls.try_recv().map_err(io::Error::other)?,
            Call::Events { after: 0, .. }
        ));
        Ok(())
    }

    #[test]
    fn progress_for_another_session_is_ignored() -> io::Result<()> {
        let (mut app, connection, calls) = following_app();

        app.notice(Notice::Progress("elsewhere".into()), &connection)?;

        assert!(calls.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn progress_during_a_read_triggers_one_more_read_when_it_returns() -> io::Result<()> {
        let (mut app, connection, calls) = following_app();
        app.notice(Notice::Progress("active".into()), &connection)?;
        let first = calls.try_recv().map_err(io::Error::other)?;

        app.notice(Notice::Progress("active".into()), &connection)?;
        app.notice(Notice::Progress("active".into()), &connection)?;
        assert!(calls.try_recv().is_err(), "one read at a time");

        let page = serde_json::json!({
            "through": 0, "more": false, "paused": false, "events": [], "edits": [], "commands": []
        });
        app.notice(Notice::Reply(first, page), &connection)?;
        assert!(matches!(
            calls.try_recv().map_err(io::Error::other)?,
            Call::Events { .. }
        ));
        assert!(
            calls.try_recv().is_err(),
            "the missed progress needs only one read"
        );
        Ok(())
    }

    #[test]
    fn a_server_that_cannot_push_keeps_the_timer_poll() -> io::Result<()> {
        let (connection, calls) = Connection::test_requests();
        let mut app = App::new(None, Ui::default());
        app.session = Some("active".into());
        app.phase = Phase::Ready;
        app.following.subscribed();
        app.following.polled(Instant::now());
        app.notice(
            Notice::Rejected(
                Call::Subscribe {
                    session: "active".into(),
                },
                rexy_protocol::RemoteError {
                    code: -32601,
                    message: "Unknown method".into(),
                },
            ),
            &connection,
        )?;

        app.tick(&connection)?;

        assert!(matches!(calls.try_recv(), Ok(Call::Events { .. })));
        assert_eq!(app.error, None, "an unsupported push is not an error");
        Ok(())
    }

    #[test]
    fn a_large_draft_chunk_appears_in_steps_and_the_reply_replaces_it_whole() -> io::Result<()> {
        let mut app = App::new(None, Ui::default());
        let mut text = String::new();
        for line in 0..40 {
            writeln!(text, "streamed line {line}").map_err(io::Error::other)?;
        }

        app.update_draft(Some(text.clone()));
        let first = app.draft.as_ref().map_or(0, |draft| draft.text.len());
        let mut now = Instant::now();
        let mut steps = 1;
        while let Some(wait) = app.pace_due(now) {
            now += wait.max(Duration::from_millis(1));
            steps += usize::from(app.pace_draft(now));
        }

        assert!(
            first > 0 && first < text.len(),
            "first step shows {first} bytes"
        );
        assert!(steps > 3, "{steps} steps");
        assert_eq!(
            app.draft.as_ref().map(|draft| draft.text.as_str()),
            Some(text.as_str())
        );
        app.update_draft(None);
        assert!(app.draft.is_none());
        assert_eq!(app.pace_due(now), None);
        Ok(())
    }
}
