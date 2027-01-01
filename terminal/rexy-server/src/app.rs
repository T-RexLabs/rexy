mod facts;
use crate::{
    commands::Commands,
    edits::Edits,
    extensions::Registry,
    models,
    progress::{Follow, Progress},
    shares::Shares,
    workspace::Workspace,
};
use harness_runtime::model;
use harness_store::{
    ActionState, Error, EventKind, MemoryScope, MemoryStore, Message, ParentLink, Store,
};
use rexy_protocol::{
    read_frame, write_frame, Call, ContextRecord, ContextReport, Event, EventItem, EventPage,
    Generation, ImprovementCall, Notification, QueueChange, QueuedPrompt, RemoteError, Reply,
    ReplyBody, Request, ServerInfo, SessionSummary, SharedMessage, ToolOutcome, JSON_RPC,
    MAX_MESSAGE_BYTES, VERSION,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, Write},
    path::Path,
    sync::{mpsc::Receiver, Arc, Mutex, PoisonError},
    thread::{self, Thread},
};

type SourcedEvent = (Option<String>, harness_store::Event);

pub(crate) const ACTOR: &str = "rexy-user";
const PAGE_SIZE: u32 = 16;
// Auxiliary previews have separate limits from conversation text.
const PREVIEW_BYTES: usize = 24 * 1024;

#[derive(Default)]
pub(crate) struct Drafts(Mutex<Option<Draft>>);

struct Draft {
    session: String,
    input: i64,
    text: String,
}

impl Drafts {
    pub(crate) fn set(&self, session: &str, input: i64, text: Option<&str>) {
        let next = text.filter(|text| !text.is_empty()).map(|text| Draft {
            session: session.into(),
            input,
            text: text.to_owned(),
        });
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = next;
    }

    fn get(&self, session: &str) -> Option<(i64, String)> {
        let draft = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        draft
            .as_ref()
            .filter(|draft| draft.session == session)
            .map(|draft| (draft.input, draft.text.clone()))
    }
}

/// Writes one progress notification per changed session until the connection
/// ends and its `Follow` closes the channel. Sessions that changed while a
/// write was slow collapse into one frame.
fn push_progress(notices: &Receiver<String>, writer: &Mutex<&mut (impl Write + Send)>) {
    loop {
        let Ok(first) = notices.recv() else {
            return;
        };
        let mut changed = std::collections::BTreeSet::from([first]);
        changed.extend(notices.try_iter());
        let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
        for session in changed {
            if write_frame(&mut **writer, &Notification::progress(&session)).is_err() {
                return;
            }
        }
    }
}

pub(crate) struct Server {
    roadmaps: harness_runtime::worker::RoadmapTracker,
    store: Store,
    commands: Commands,
    edits: Edits,
    info: ServerInfo,
    worker: Thread,
    drafts: Arc<Drafts>,
    workspace: WorkspaceContext,
}

pub(crate) struct WorkspaceContext {
    pub(crate) timings: Option<crate::timings::Samples>,
    pub(crate) library: Option<crate::library::Bridge>,
    pub(crate) controls: Option<crate::window_control::Bridge>,
    pub(crate) delegation: crate::delegation::Policy,
    pub(crate) memory: MemoryStore,
    pub(crate) desktop_memory: Option<crate::config::MemoryPolicy>,
    pub(crate) history: crate::workspace_history::History,
    pub(crate) identity: String,
    pub(crate) files: Arc<Workspace>,
    pub(crate) knowledge: Arc<crate::knowledge::Knowledge>,
    pub(crate) notes: Option<std::path::PathBuf>,
    pub(crate) readiness: Arc<crate::sandbox::Readiness>,
    pub(crate) access: Arc<crate::access::Access>,
    pub(crate) extensions: Arc<Registry>,
    pub(crate) shares: Shares,
    pub(crate) models: models::State,
    pub(crate) goals: Result<crate::goals::Goals, String>,
    pub(crate) improvements: Result<crate::improvements::Improvements, String>,
    pub(crate) local_improvement_review: bool,
    pub(crate) progress: Arc<Progress>,
}

enum ReplyWork {
    Value(Value),
    Catalog(models::Catalog),
    CatalogSnapshot(models::Catalog, Option<bool>),
}

impl ReplyWork {
    fn resolve(self) -> Result<Value, RemoteError> {
        match self {
            Self::Value(value) => Ok(value),
            Self::Catalog(catalog) => encode(catalog.resolve()),
            Self::CatalogSnapshot(catalog, refresh) => encode(catalog.snapshot(refresh)),
        }
    }
}

impl Server {
    pub(crate) fn advance_improvements(&mut self) -> Result<(), crate::Failure> {
        // Automatic learning starts only after foreground work settles.
        if self.store.foreground_work_pending(crate::now_ms())? {
            return Ok(());
        }
        let Ok(improvements) = &mut self.workspace.improvements else {
            return Ok(());
        };
        let suggestions = self.commands.suggestions()?;
        let history = &self.workspace.history;
        improvements.advance_automatic(&suggestions, |id| history.draft_context(id))
    }

    pub(crate) fn new(
        store: Store,
        commands: Commands,
        edits: Edits,
        info: ServerInfo,
        worker: Thread,
        drafts: Arc<Drafts>,
        workspace: WorkspaceContext,
    ) -> Self {
        Self {
            roadmaps: harness_runtime::worker::RoadmapTracker::default(),
            store,
            commands,
            edits,
            info,
            worker,
            drafts,
            workspace,
        }
    }

    pub(crate) fn serve(
        server: &Mutex<Self>,
        reader: &mut impl BufRead,
        writer: &mut (impl Write + Send),
    ) -> io::Result<()> {
        let progress = server
            .lock()
            .map_err(|_| io::Error::other("The broker is unavailable"))?
            .workspace
            .progress
            .clone();
        let (follow, notices) = progress.subscribe();
        let writer = Mutex::new(writer);
        let shared_writer = &writer;
        thread::scope(|scope| {
            scope.spawn(move || push_progress(&notices, shared_writer));
            let result = Self::answer(server, reader, &writer, &follow);
            // Closing the outlet ends the notification thread without a delay.
            drop(follow);
            result
        })
    }

    fn answer(
        server: &Mutex<Self>,
        reader: &mut impl BufRead,
        writer: &Mutex<&mut (impl Write + Send)>,
        follow: &Follow,
    ) -> io::Result<()> {
        let mut initialized = false;
        while let Some(frame) = read_frame(reader)? {
            let (id, result) = match serde_json::from_slice::<Value>(&frame) {
                Ok(value) => match serde_json::from_value::<Request>(value) {
                    Ok(request) => {
                        let mut server = server
                            .lock()
                            .map_err(|_| io::Error::other("The broker is unavailable"))?;
                        (
                            Some(request.id),
                            server.request(&request, &mut initialized, follow),
                        )
                    }
                    Err(_) => (None, Err(rpc_error(-32600, "Invalid request envelope"))),
                },
                Err(_) => (None, Err(rpc_error(-32700, "Invalid JSON"))),
            };
            let body = match result.and_then(ReplyWork::resolve) {
                Ok(result) => ReplyBody::Success { result },
                Err(error) => ReplyBody::Failure { error },
            };
            let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
            write_frame(
                &mut **writer,
                &Reply {
                    jsonrpc: JSON_RPC.into(),
                    id,
                    body,
                },
            )?;
        }
        Ok(())
    }

    fn request(
        &mut self,
        request: &Request,
        initialized: &mut bool,
        follow: &Follow,
    ) -> Result<ReplyWork, RemoteError> {
        if request.jsonrpc != JSON_RPC {
            return Err(rpc_error(-32600, "Use JSON-RPC 2.0"));
        }
        let params = if matches!(
            request.method.as_str(),
            "session.list" | "session.catalog" | "extensions.list" | "session.shared"
        ) && matches!(&request.params, Value::Null)
        {
            json!({ "method": request.method })
        } else {
            json!({ "method": request.method, "params": request.params })
        };
        let call = serde_json::from_value::<Call>(params).map_err(|error| {
            if error.to_string().starts_with("unknown variant") {
                rpc_error(-32601, "Unknown method")
            } else {
                rpc_error(-32602, "Invalid method parameters")
            }
        })?;
        if let Call::Initialize { version } = call {
            if version != VERSION {
                return Err(rpc_error(-32001, "Rexy protocol version is incompatible"));
            }
            *initialized = true;
            let mut info = self.info.clone();
            info.sandbox = self.workspace.readiness.info();
            info.commands_unavailable
                .clone_from(&info.sandbox.unavailable);
            return encode(info).map(ReplyWork::Value);
        }
        if !*initialized {
            return Err(rpc_error(-32001, "Initialize the Rexy protocol first"));
        }
        if let Call::Subscribe { session } = &call {
            self.require_owner(session)?;
            follow.follow(session);
            return Ok(ReplyWork::Value(json!({ "subscribed": true })));
        }
        if let Call::ModelCatalog { session } = call {
            self.require_owner(&session)?;
            return self
                .workspace
                .models
                .catalog(&self.store, &session)
                .map(ReplyWork::Catalog)
                .map_err(|error| store_error(&error));
        }
        if let Call::ModelCatalogSnapshot {
            session, refresh, ..
        } = call
        {
            self.require_owner(&session)?;
            return self
                .workspace
                .models
                .catalog(&self.store, &session)
                .map(|catalog| ReplyWork::CatalogSnapshot(catalog, refresh))
                .map_err(|error| store_error(&error));
        }
        self.dispatch(call).map(ReplyWork::Value)
    }

    #[allow(
        clippy::too_many_lines,
        reason = "Keep the typed protocol routes in one dispatcher"
    )]
    fn dispatch(&mut self, call: Call) -> Result<Value, RemoteError> {
        match call {
            Call::Goal { session, request } => self.file_goal(&session, request),
            Call::Improvement { session, request } => self.improve(&session, request),
            call @ (Call::HistorySearch { .. }
            | Call::HistoryRead { .. }
            | Call::HistorySend { .. }) => self.history_call(call),
            Call::List => self.list(),
            call @ (Call::Children { .. }
            | Call::SubAgentThread { .. }
            | Call::ChildCancel { .. }) => self.child_call(call),
            call @ (Call::SubAgentProposal { .. } | Call::SubAgentProposalDecide { .. }) => {
                self.proposal_call(call)
            }
            Call::SessionCatalog => self.session_catalog(),
            Call::SessionTag {
                session,
                tag,
                enabled,
            } => self.session_tag(&session, &tag, enabled),
            Call::References { prefix } => self.references(&prefix),
            Call::ExtensionCatalog => encode(self.extension_catalog()?),
            Call::SessionPermissions {
                session,
                profile,
                clear,
            } => self.command_permissions(&session, profile, clear),
            Call::Permissions => encode(
                self.commands
                    .permissions()
                    .map_err(|error| command_error(&error))?,
            ),
            Call::PermissionsUntrust { program } => {
                let changed = self
                    .commands
                    .untrust(&program)
                    .map_err(|error| command_error(&error))?;
                Ok(json!({ "changed": changed }))
            }
            Call::PermissionsForget { rule } => {
                let changed = self
                    .commands
                    .forget_rule(&rule)
                    .map_err(|error| command_error(&error))?;
                Ok(json!({ "changed": changed }))
            }
            Call::Open {
                session,
                inherit_from,
                recent,
            } => self.open(&session, inherit_from.as_deref(), recent),
            Call::SessionFork {
                session,
                through,
                target,
            } => self.fork(&session, through, &target),
            Call::SessionContext { session } => self.context(&session),
            Call::SessionUsage { session } => self.usage(&session),
            Call::SessionRoadmap { session, source } => {
                self.require_owner(&session)?;
                self.task_roadmap(&session, source)
            }
            Call::SessionRename { session, title } => {
                self.require_owner(&session)?;
                self.store.rename_session(&session, ACTOR, &title).map_err(
                    |error| match error {
                        Error::InvalidInput(_) => {
                            rpc_error(-32602, "Enter a title of 1 to 160 bytes.")
                        }
                        _ => store_error(&error),
                    },
                )?;
                Ok(json!({ "title": title.trim() }))
            }
            Call::OperatorCommand {
                session,
                message_id,
                command,
            } => {
                self.require_owner(&session)?;
                require_id(&message_id)?;
                validate_prompt(&command)?;
                if !crate::mode::writable(&self.store, &session) {
                    return Err(rpc_error(-32602, "Operator commands require Work mode"));
                }
                let arguments = crate::commands::operator_arguments(&command)
                    .map_err(|code| rpc_error(-32602, code))?;
                let added = self
                    .store
                    .enqueue_operator_command(
                        &session,
                        ACTOR,
                        &message_id,
                        &arguments,
                        super::now_ms(),
                    )
                    .map_err(|error| store_error(&error))?;
                if added {
                    self.worker.unpark();
                }
                Ok(json!({"message_id": message_id, "added": added}))
            }
            Call::Answer {
                session,
                question,
                text,
            } => {
                self.require_owner(&session)?;
                validate_prompt(&text)?;
                let added = self
                    .store
                    .answer_question(&session, ACTOR, question, &text, super::now_ms())
                    .map_err(|error| store_error(&error))?;
                if !added {
                    return Err(rpc_error(-32004, "This question is no longer open."));
                }
                self.worker.unpark();
                Ok(json!({"added": true}))
            }
            Call::DesktopTimings {
                session,
                through,
                finish,
            } => {
                let samples = self
                    .workspace
                    .timings
                    .as_ref()
                    .ok_or_else(|| rpc_error(-32601, "Desktop timing unavailable"))?;
                self.require_owner(&session)?;
                Ok(samples.take(&session, through, finish))
            }
            Call::SendLibrary {
                session,
                message_id,
                text,
                write,
                images,
            } => {
                self.require_review_session(&session)?;
                let bridge = self
                    .workspace
                    .library
                    .clone()
                    .ok_or_else(|| rpc_error(-32601, "Library unavailable"))?;
                self.store
                    .pin_owned_session_tools(ACTOR, &crate::library::PINS)
                    .map_err(|error| store_error(&error))?;
                bridge.admit(&session, &message_id, write, || {
                    self.send(&session, &message_id, &text, false, &images)
                })
            }
            Call::Library {
                session,
                message_id,
                action,
                result,
            } => {
                self.require_review_session(&session)?;
                let accepted =
                    self.workspace.library.as_ref().is_some_and(|b| {
                        b.reply(&session, &message_id, &action, result.as_deref())
                    });
                Ok(serde_json::json!({"accepted":accepted}))
            }
            Call::SendControls {
                session,
                message_id,
                text,
                roles,
            } => self.send_controls(&session, &message_id, &text, Some(roles)),
            Call::SendCheckbox {
                session,
                message_id,
                text,
            } => self.send_controls(&session, &message_id, &text, None),
            Call::Control {
                session,
                message_id,
                action,
                index,
                step,
            } => {
                self.require_owner(&session)?;
                let bridge = self
                    .workspace
                    .controls
                    .as_ref()
                    .ok_or_else(|| rpc_error(-32601, "Desktop control unavailable"))?;
                Ok(bridge.exchange(
                    &session,
                    &message_id,
                    action.as_deref(),
                    crate::window_control::Reply::Plan(index, step),
                ))
            }
            Call::Checkbox {
                session,
                message_id,
                action,
                step,
            } => {
                self.require_owner(&session)?;
                let bridge = self
                    .workspace
                    .controls
                    .as_ref()
                    .ok_or_else(|| rpc_error(-32601, "Desktop control unavailable"))?;
                Ok(bridge.exchange(
                    &session,
                    &message_id,
                    action.as_deref(),
                    crate::window_control::Reply::Checkbox(step),
                ))
            }
            Call::Send {
                session,
                message_id,
                text,
            } => self.send(&session, &message_id, &text, false, &[]),
            Call::SendAfter {
                session,
                message_id,
                text,
            } => self.send(&session, &message_id, &text, true, &[]),
            Call::SendImages {
                session,
                message_id,
                text,
                images,
                after_current,
            } => {
                validate_images(&images)?;
                self.send(&session, &message_id, &text, after_current, &images)
            }
            Call::SessionQueue { session } => self.queue(&session),
            Call::QueueRevise {
                session,
                ordinal,
                revision,
                change,
            } => self.revise_queue(&session, ordinal, revision, &change),
            Call::Events { session, after } => self.events(&session, after),
            Call::Earlier { session, through } => {
                self.require_owner(&session)?;
                history_window(|limit| encode(self.earlier_history(&session, through, limit)?))
            }
            Call::ToolOutput { session, sequence } => self.tool_output(&session, sequence),
            Call::Interrupt { session } => {
                self.require_owner(&session)?;
                let accepted = self
                    .store
                    .request_worker_pause(&session, super::now_ms())
                    .map_err(|error| store_error(&error))?;
                Ok(json!({ "accepted": accepted }))
            }
            Call::Resume { session } => {
                self.require_owner(&session)?;
                let accepted = self
                    .store
                    .resume_worker(&session, super::now_ms())
                    .map_err(|error| store_error(&error))?;
                self.worker.unpark();
                Ok(json!({ "accepted": accepted }))
            }
            Call::EditChanges { session } => {
                self.require_review_session(&session)?;
                self.edits
                    .changes(&session)
                    .map_err(|error| edit_error(&*error))
            }
            Call::EditUndo {
                session,
                target,
                request,
            } => self.undo(&session, &target, &request),
            call @ (Call::CommandDecide { .. }
            | Call::CommandOutput { .. }
            | Call::TaskEdits { .. }
            | Call::EditHistory { .. }
            | Call::EditDiff { .. }
            | Call::EditCheckBase { .. }
            | Call::EditRevert { .. }
            | Call::EditDecide { .. }) => self.review(call),
            Call::SessionShare {
                session,
                workspace,
                enabled,
            } => self.share_session(&session, &workspace, enabled),
            Call::SharedCatalog => encode(
                self.workspace
                    .shares
                    .list(&self.workspace.identity)
                    .map_err(|_| rpc_error(-32603, "Shared sessions are unavailable"))?,
            ),
            Call::SharedRead { id } => self.read_shared(&id),
            Call::DesktopFacts { session, action } => self.desktop_facts(&session, *action),
            Call::MemorySearch { query } => self.memory_search(&query),
            Call::MemorySave { key, text } => self.memory_save(&key, &text),
            Call::MemoryForget { key } => self.memory_forget(&key),
            Call::MemoryShare {
                key,
                workspace,
                enabled,
            } => self.memory_share(&key, &workspace, enabled),
            Call::KnowledgeApply {
                session,
                request,
                change,
            } => self.apply_note(&session, &request, *change, false),
            Call::DesktopSaveNote {
                session,
                request,
                change,
            } => self.apply_note(&session, &request, *change, true),
            Call::KnowledgeBrowse {
                session,
                operation,
                arguments,
            } => self.browse_notes(&session, &operation, &arguments),
            call @ (Call::AccessDecide { .. }
            | Call::SessionMode { .. }
            | Call::KnowledgeInit { .. }
            | Call::SessionDelegation { .. }
            | Call::SessionVerification { .. }
            | Call::ModelSelect { .. }) => self.session_policy(call),
            Call::Initialize { .. }
            | Call::ModelCatalog { .. }
            | Call::ModelCatalogSnapshot { .. }
            | Call::Subscribe { .. } => Err(rpc_error(-32600, "Invalid session method")),
        }
    }

    fn undo(
        &mut self,
        session: &str,
        target: &rexy_protocol::UndoTarget,
        request: &str,
    ) -> Result<Value, RemoteError> {
        self.require_review_session(session)?;
        let mode = crate::mode::get(&self.store, session).map_err(|error| store_error(&error))?;
        if !matches!(
            mode,
            rexy_protocol::WorkspaceMode::EditFiles | rexy_protocol::WorkspaceMode::Review
        ) || std::env::var_os("REXY_DESKTOP").is_none_or(|value| value != "1")
            || std::env::var_os("REXY_CHAT_ONLY").is_some_and(|value| value == "1")
        {
            return Err(rpc_error(
                -32006,
                "Choose file access that permits edits in this project.",
            ));
        }
        crate::mode::set_idle(&mut self.store, session, mode).map_err(|error| match error {
            Error::RetryBusy => {
                rpc_error(-32006, "Finish the current request before undoing changes.")
            }
            _ => store_error(&error),
        })?;
        self.edits
            .undo(session, target, request, mode)
            .map_err(|error| edit_error(&*error))?
            .map_err(|message| rpc_error(-32005, message))
    }

    fn change_mode(
        &mut self,
        session: &str,
        mode: rexy_protocol::WorkspaceMode,
    ) -> Result<Value, RemoteError> {
        use rexy_protocol::WorkspaceMode;
        self.require_owner(session)?;
        let current =
            crate::mode::get(&self.store, session).map_err(|error| store_error(&error))?;
        // The desktop can change file access between turns. It cannot grant
        // Work authority, or promote a queued request to a more powerful mode.
        let desktop = std::env::var_os("REXY_DESKTOP").is_some_and(|value| value == "1");
        let project = std::env::var_os("REXY_CHAT_ONLY").is_none_or(|value| value != "1");
        if desktop && crate::mode::desktop_access(current) {
            self.require_review_session(session)?;
            if !project || !crate::mode::desktop_access(mode) {
                return Err(rpc_error(-32006, "Choose file access in a project chat."));
            }
            if current != mode {
                crate::mode::set_idle(&mut self.store, session, mode).map_err(
                    |error| match error {
                        Error::RetryBusy => rpc_error(
                            -32006,
                            "Finish the current request before changing file access.",
                        ),
                        _ => store_error(&error),
                    },
                )?;
            }
            return encode(mode);
        }
        if mode == WorkspaceMode::EditFiles || current == WorkspaceMode::EditFiles {
            return Err(rpc_error(
                -32006,
                "Edit files requires a desktop project chat.",
            ));
        }
        // Never reinterpret a queued or recovered proposal as permission to write.
        if current == WorkspaceMode::Review {
            if mode != current {
                return Err(rpc_error(
                    -32006,
                    "Review conversations cannot switch modes. Start a new conversation.",
                ));
            }
            return encode(current);
        }
        if mode == WorkspaceMode::Review {
            self.require_review_session(session)?;
            if current != WorkspaceMode::Plan
                || self
                    .store
                    .worker_pause_requested(session)
                    .map_err(|error| store_error(&error))?
                || !self
                    .store
                    .queued_messages(session, ACTOR, 1)
                    .map_err(|error| store_error(&error))?
                    .is_empty()
                || !self
                    .edits
                    .list(session)
                    .map_err(|error| edit_error(&error))?
                    .is_empty()
            {
                return Err(rpc_error(
                    -32006,
                    "Start Review from an idle Plan conversation without prior edits.",
                ));
            }
        }
        if mode != rexy_protocol::WorkspaceMode::Work {
            let commands = self
                .commands
                .list(session)
                .map_err(|error| command_error(&error))?;
            if commands.iter().any(|command| {
                matches!(
                    command.state,
                    rexy_protocol::CommandState::Approved | rexy_protocol::CommandState::Running
                )
            }) {
                return Err(rpc_error(
                    -32006,
                    "Cancel or finish approved commands before switching to a read-only mode.",
                ));
            }
        }
        crate::mode::set(&mut self.store, session, mode).map_err(|error| match error {
            Error::RetryBusy => rpc_error(
                -32006,
                "Finish or pause the current turn before switching modes.",
            ),
            _ => store_error(&error),
        })?;
        encode(mode)
    }

    fn session_policy(&mut self, call: Call) -> Result<Value, RemoteError> {
        match call {
            Call::AccessDecide {
                session,
                id,
                approve,
            } => {
                self.require_owner(&session)?;
                if self.workspace.access.decide(&session, &id, approve) {
                    Ok(json!({"accepted": true}))
                } else {
                    Err(rpc_error(-32007, "The access request has ended."))
                }
            }
            Call::SessionDelegation { session, mode } => {
                self.require_review_session(&session)?;
                if let Some(mode) = mode {
                    self.store
                        .set_session_preference(
                            &session,
                            ACTOR,
                            crate::mode::DELEGATION,
                            mode.name(),
                        )
                        .map_err(|error| match error {
                            Error::RetryBusy => rpc_error(
                                -32006,
                                "Finish or pause this turn before changing delegation.",
                            ),
                            _ => store_error(&error),
                        })?;
                }
                let mode = self.delegation_mode(&session)?;
                Ok(json!({"mode":mode}))
            }
            Call::SessionVerification { session, enabled } => {
                self.require_owner(&session)?;
                crate::mode::set_verification(&mut self.store, &session, enabled)
                    .map_err(|error| store_error(&error))?;
                Ok(json!({"enabled": enabled}))
            }
            Call::KnowledgeInit { session } => {
                self.require_owner(&session)?;
                self.workspace
                    .knowledge
                    .init(&self.store, &session)
                    .map_err(|code| rpc_error(-32006, crate::knowledge::init_error_message(code)))
            }
            Call::SessionMode { session, mode } => self.change_mode(&session, mode),
            Call::ModelSelect {
                session,
                model,
                connection,
                reasoning_effort,
            } => {
                self.require_owner(&session)?;
                let (changed, retry) = self.workspace.models.select(
                    &mut self.store,
                    &session,
                    &model,
                    connection.as_deref(),
                    reasoning_effort.as_deref(),
                )?;
                Ok(json!({ "model": model, "changed": changed, "retry": retry }))
            }
            _ => Err(rpc_error(-32600, "Invalid session policy method")),
        }
    }

    fn command_permissions(
        &mut self,
        session: &str,
        profile: Option<rexy_protocol::PermissionProfile>,
        clear: bool,
    ) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        if let Some(profile) = profile {
            if self
                .commands
                .list(session)
                .map_err(|error| command_error(&error))?
                .iter()
                .any(|command| {
                    matches!(
                        command.state,
                        rexy_protocol::CommandState::Approved
                            | rexy_protocol::CommandState::Running
                    )
                })
            {
                return Err(rpc_error(
                    -32006,
                    "Finish or stop running commands before changing profiles.",
                ));
            }
            crate::mode::set_profile(&mut self.store, session, profile).map_err(
                |error| match error {
                    Error::RetryBusy => rpc_error(
                        -32006,
                        "Finish or pause this turn before changing profiles.",
                    ),
                    _ => store_error(&error),
                },
            )?;
        }
        let current =
            crate::mode::profile(&self.store, session).map_err(|error| store_error(&error))?;
        encode(
            self.commands
                .session_permissions(session, current, clear)
                .map_err(|error| command_error(&error))?,
        )
    }

    fn decide_command(
        &mut self,
        session: &str,
        id: i64,
        snapshot: &str,
        decision: rexy_protocol::CommandDecision,
    ) -> Result<Value, RemoteError> {
        self.require_review_session(session)?;
        if matches!(
            decision,
            rexy_protocol::CommandDecision::Approve
                | rexy_protocol::CommandDecision::SessionApprove
                | rexy_protocol::CommandDecision::ConfigSessionApprove
                | rexy_protocol::CommandDecision::PrefixSessionApprove
                | rexy_protocol::CommandDecision::ToolWorkspaceApprove
                | rexy_protocol::CommandDecision::AlwaysApprove
        ) {
            if !crate::mode::writable(&self.store, session) {
                return Err(rpc_error(
                    -32006,
                    "Switch to Work mode to approve a command.",
                ));
            }
            let profile =
                crate::mode::profile(&self.store, session).map_err(|error| store_error(&error))?;
            if let Some(message) = self
                .commands
                .approval_issue(session, id, decision, profile, self.workspace.files.path())
                .map_err(|error| command_error(&error))?
            {
                return Err(rpc_error(-32006, message));
            }
        }
        let accepted = self
            .commands
            .decide(session, id, snapshot, decision)
            .map_err(|error| command_error(&error))?;
        if accepted {
            Ok(json!({"accepted": true}))
        } else {
            Err(rpc_error(
                -32004,
                "The command or snapshot is unavailable for that decision.",
            ))
        }
    }

    fn decide_edit(
        &self,
        session: &str,
        id: i64,
        digest: &str,
        approve: bool,
    ) -> Result<Value, RemoteError> {
        use rexy_protocol::WorkspaceMode;

        self.require_review_session(session)?;
        let mode = crate::mode::get(&self.store, session).map_err(|error| store_error(&error))?;
        if approve
            && !matches!(
                mode,
                WorkspaceMode::Work | WorkspaceMode::Review | WorkspaceMode::EditFiles
            )
        {
            return Err(rpc_error(
                -32006,
                "Switch out of read-only access before applying an edit.",
            ));
        }
        let accepted = self
            .edits
            .decide_in_mode(session, id, digest, approve, mode)
            .map_err(|error| edit_error(&*error))?;
        if accepted {
            Ok(json!({ "accepted": true }))
        } else {
            Err(rpc_error(
                -32005,
                "The edit or digest is unavailable for that decision.",
            ))
        }
    }

    fn edit_history(
        &self,
        session: &str,
        source: Option<i64>,
        before: Option<i64>,
    ) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        match source {
            Some(source) => encode(
                self.edits
                    .task_list(session, source, before)
                    .map_err(|error| edit_error(&error))?,
            ),
            None => encode(
                self.edits
                    .history(session, before)
                    .map_err(|error| edit_error(&error))?,
            ),
        }
    }

    fn review(&mut self, call: Call) -> Result<Value, RemoteError> {
        match call {
            Call::CommandDecide {
                session,
                id,
                snapshot,
                decision,
            } => self.decide_command(&session, id, &snapshot, decision),
            Call::CommandOutput { session, id } => {
                self.require_owner(&session)?;
                encode(
                    self.commands
                        .output(&session, id)
                        .map_err(|error| command_error(&error))?,
                )
            }
            Call::EditHistory { session, before } => self.edit_history(&session, None, before),
            Call::TaskEdits {
                session,
                source,
                before,
            } => self.edit_history(&session, Some(source), before),
            Call::EditDiff { session, id } => {
                self.require_owner(&session)?;
                encode(
                    self.edits
                        .diff(&session, id)
                        .map_err(|error| edit_error(&error))?,
                )
            }
            Call::EditCheckBase {
                session,
                id,
                digest,
            } => {
                self.require_review_session(&session)?;
                let mode =
                    crate::mode::get(&self.store, &session).map_err(|error| store_error(&error))?;
                if !crate::mode::desktop_access(mode) {
                    return Err(rpc_error(-32006, "Open the session in Review mode."));
                }
                let status = self
                    .edits
                    .check_base(&session, id, &digest)
                    .map_err(|error| edit_error(&*error))?
                    .ok_or_else(|| rpc_error(-32005, "Pending review unavailable."))?;
                encode(status)
            }
            Call::EditRevert {
                session,
                id,
                request,
            } => {
                self.require_review_session(&session)?;
                if !crate::mode::writable(&self.store, &session) {
                    return Err(rpc_error(
                        -32006,
                        "Switch to Work mode to prepare a reverse edit.",
                    ));
                }
                match self
                    .edits
                    .revert(&session, id, &request)
                    .map_err(|error| edit_error(&*error))?
                {
                    crate::edits::Revert::Prepared(id) => Ok(json!({"id": id})),
                    crate::edits::Revert::Unavailable => Err(rpc_error(
                        -32005,
                        "Only an applied edit in this session can be reversed.",
                    )),
                    crate::edits::Revert::Changed(path) => Err(rpc_error(
                        -32005,
                        &format!("Cannot reverse edit: {path} has changed or is unavailable."),
                    )),
                    crate::edits::Revert::Limit => Err(rpc_error(
                        -32005,
                        "Resolve pending edits before preparing another.",
                    )),
                    crate::edits::Revert::InvalidRequest => {
                        Err(rpc_error(-32602, "Invalid reverse edit request."))
                    }
                }
            }
            Call::EditDecide {
                session,
                id,
                digest,
                approve,
            } => self.decide_edit(&session, id, &digest, approve),
            _ => Err(rpc_error(-32600, "Invalid review method")),
        }
    }

    fn list(&self) -> Result<Value, RemoteError> {
        encode(
            self.store
                .owned_sessions(ACTOR)
                .map_err(|error| store_error(&error))?
                .into_iter()
                .filter(|id| require_id(id).is_ok())
                .collect::<Vec<_>>(),
        )
    }

    fn session_catalog(&self) -> Result<Value, RemoteError> {
        let sessions = self
            .store
            .session_details(ACTOR)
            .map_err(|error| store_error(&error))?;
        let mut tags = self
            .store
            .session_tags(ACTOR)
            .map_err(|error| store_error(&error))?;
        // Returning the statement to the cache between rows can force a recompile.
        let mut titles = self
            .store
            .session_title_reader()
            .map_err(|error| store_error(&error))?;
        let catalog = sessions
            .into_iter()
            .filter(|session| require_id(&session.id).is_ok())
            .map(|session| {
                let fallback_title = if session.title.is_some() {
                    None
                } else {
                    let inputs = titles
                        .inputs(&session.id)
                        .map_err(|error| store_error(&error))?;
                    crate::session_title::fallback(&inputs)
                };
                Ok(SessionSummary {
                    tags: tags.remove(&session.id).unwrap_or_default(),
                    session: session.id,
                    title: session.title,
                    fallback_title,
                    preview: session.preview.map(|bytes| excerpt(&bytes)),
                    activity_ms: session.activity_ms,
                })
            })
            .collect::<Result<Vec<_>, RemoteError>>()?;
        encode(catalog)
    }

    fn read_session_titles(
        &self,
        session: &str,
    ) -> Result<(Option<String>, Option<String>), RemoteError> {
        let saved = self
            .store
            .session_title(session)
            .map_err(|error| store_error(&error))?;
        if saved.is_some() {
            return Ok((saved, None));
        }
        let inputs = self
            .store
            .session_title_inputs(session)
            .map_err(|error| store_error(&error))?;
        Ok((None, crate::session_title::fallback(&inputs)))
    }

    fn session_tag(
        &mut self,
        session: &str,
        tag: &str,
        enabled: bool,
    ) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        let changed = self
            .store
            .set_session_tag(ACTOR, session, tag, enabled)
            .map_err(|error| match error {
                Error::InvalidInput("session tag") => rpc_error(
                    -32602,
                    "Use up to 48 letters, digits, dots, underscores, or hyphens.",
                ),
                Error::InvalidInput("session tag limit") => {
                    rpc_error(-32602, "A session can have up to 16 tags.")
                }
                _ => store_error(&error),
            })?;
        Ok(json!({"changed": changed}))
    }

    fn extension_catalog(&self) -> Result<Vec<rexy_protocol::Extension>, RemoteError> {
        let mut entries = self.workspace.extensions.catalog().to_vec();
        if let Ok(improvements) = &self.workspace.improvements {
            entries.extend(
                improvements
                    .catalog()
                    .map_err(|_| rpc_error(-32603, "Could not load active skills"))?,
            );
        }
        Ok(entries)
    }

    fn references(&self, prefix: &str) -> Result<Value, RemoteError> {
        if let Some((kind, name)) = prefix.split_once(':') {
            let matches: Vec<_> = self
                .extension_catalog()?
                .into_iter()
                .filter(|entry| entry.kind == kind && entry.name.starts_with(name))
                .map(|entry| rexy_protocol::Reference {
                    path: format!("{kind}:{}", entry.name),
                    directory: false,
                })
                .collect();
            return encode(matches);
        }
        encode(
            self.workspace
                .files
                .references(prefix)
                .map_err(|error| rpc_error(-32602, error.code()))?,
        )
    }

    fn open(
        &mut self,
        session: &str,
        inherit_from: Option<&str>,
        recent: bool,
    ) -> Result<Value, RemoteError> {
        require_id(session)?;
        let inherited = if let Some(source) = inherit_from {
            self.require_owner(source)?;
            self.workspace
                .models
                .inherited_selection(&self.store, source)
                .map_err(|error| store_error(&error))?
        } else {
            None
        };
        let selection = inherited.as_ref().map(|choice| {
            (
                choice.provider.as_str(),
                choice.model.as_str(),
                choice.reasoning_effort.as_deref(),
            )
        });
        let created = self
            .store
            .open_session_with_model_and_effort(session, ACTOR, selection)
            .map_err(|error| store_error(&error))?;
        if created {
            crate::mode::set_profile(
                &mut self.store,
                session,
                rexy_protocol::PermissionProfile::Standard,
            )
            .map_err(|error| store_error(&error))?;
        }
        self.pin_session(session)?;

        if recent {
            return history_window(|limit| {
                let history = self.recent_history(session, limit)?;
                Ok(
                    json!({ "session": session, "created": created, "model": history.page.model,
                    "model_provider": history.page.model_provider, "recent": history }),
                )
            });
        }
        let model = self
            .workspace
            .models
            .display_selected(&self.store, session)
            .map_err(|error| store_error(&error))?;
        let provider = self
            .workspace
            .models
            .label(&self.store, session)
            .map_err(|error| store_error(&error))?;
        Ok(
            json!({ "session": session, "created": created, "model": model, "model_provider": provider }),
        )
    }

    fn fork(&mut self, source: &str, through: i64, target: &str) -> Result<Value, RemoteError> {
        require_id(source)?;
        require_id(target)?;
        self.store
            .fork_conversation(ACTOR, source, through, target)
            .map_err(|error| store_error(&error))?;
        // A fork must not inherit elevated command authority.
        let profile =
            crate::mode::profile(&self.store, source).map_err(|error| store_error(&error))?;
        if profile == rexy_protocol::PermissionProfile::Trusted {
            crate::mode::set_profile(
                &mut self.store,
                target,
                rexy_protocol::PermissionProfile::Standard,
            )
            .map_err(|error| store_error(&error))?;
        }
        self.pin_session(target)?;
        Ok(json!({ "session": target }))
    }

    fn usage(&self, session: &str) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        let usage = self
            .store
            .conversation_usage(session)
            .map_err(|error| store_error(&error))?;
        encode(rexy_protocol::UsageReport {
            responses: usage.responses,
            input_tokens: usage.input_tokens,
            input_measurements: usage.input_measurements,
            output_tokens: usage.output_tokens,
            output_measurements: usage.output_measurements,
            cached_input_tokens: usage.cached_input_tokens,
            cached_input_measurements: usage.cached_input_measurements,
            cache_write_tokens: usage.cache_write_tokens,
            cache_write_measurements: usage.cache_write_measurements,
        })
    }

    fn context(&self, session: &str) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        let turn = self
            .store
            .latest_model_turn(session)
            .map_err(|error| store_error(&error))?;
        let Some(turn) = turn else {
            return Ok(Value::Null);
        };
        let saved = self
            .store
            .event_payload(session, turn.input_sequence)
            .map_err(|error| store_error(&error))?;
        let request: model::Request = serde_json::from_slice(&saved)
            .map_err(|_| rpc_error(-32603, "Invalid stored model request"))?;

        let measured = if self
            .store
            .model_context_retry_pending(session, turn.input_sequence)
            .map_err(|error| store_error(&error))?
        {
            None
        } else if let Some(output) = turn.output_sequence {
            let saved = self
                .store
                .event_payload(session, output)
                .map_err(|error| store_error(&error))?;
            let response: model::Response = serde_json::from_slice(&saved)
                .map_err(|_| rpc_error(-32603, "Invalid stored model response"))?;
            let duration = self
                .store
                .model_response_duration(session, output)
                .map_err(|error| store_error(&error))?;
            Some((response.usage, duration))
        } else {
            None
        };
        encode(ContextReport {
            request: turn.input_sequence,
            model: request.selection.model,
            memory: request.memory.len(),
            output_limit: request.max_output_tokens,
            input_tokens: measured
                .and_then(|(usage, _)| (usage.input_tokens > 0).then_some(usage.input_tokens)),
            cached_input_tokens: measured.and_then(|(usage, _)| {
                (usage.input_tokens > 0).then_some(usage.cached_input_tokens)
            }),
            cache_write_tokens: measured.and_then(|(usage, _)| usage.cache_write_tokens),
            response_duration_ms: measured.and_then(|(_, duration)| duration),
            records: request
                .messages
                .into_iter()
                .map(|message| ContextRecord {
                    sequence: message.sequence,
                    kind: message.kind,
                    truncated: message.truncated,
                })
                .collect(),
        })
    }

    fn memory_search(&self, query: &str) -> Result<Value, RemoteError> {
        let scope = MemoryScope {
            actor: ACTOR,
            workspace: &self.workspace.identity,
        };
        encode(
            self.workspace
                .memory
                .search(scope, query, 32)
                .map_err(|error| store_error(&error))?,
        )
    }

    fn memory_save(&mut self, key: &str, text: &str) -> Result<Value, RemoteError> {
        let scope = MemoryScope {
            actor: ACTOR,
            workspace: &self.workspace.identity,
        };
        encode(
            self.workspace
                .memory
                .save(scope, key, text, "user", super::now_ms())
                .map_err(|error| store_error(&error))?,
        )
    }

    fn memory_forget(&mut self, key: &str) -> Result<Value, RemoteError> {
        let scope = MemoryScope {
            actor: ACTOR,
            workspace: &self.workspace.identity,
        };
        let removed = self
            .workspace
            .memory
            .forget(scope, key)
            .map_err(|error| store_error(&error))?;
        Ok(json!({"removed": removed}))
    }

    fn memory_share(
        &mut self,
        key: &str,
        workspace: &str,
        enabled: bool,
    ) -> Result<Value, RemoteError> {
        let recipient = workspace_recipient(workspace)?;
        let scope = MemoryScope {
            actor: ACTOR,
            workspace: &self.workspace.identity,
        };
        let change = if enabled {
            self.workspace.memory.share(scope, key, &recipient)
        } else {
            self.workspace.memory.unshare(scope, key, &recipient)
        }
        .map_err(|error| store_error(&error))?;
        Ok(json!({"changed": change}))
    }

    fn share_session(
        &self,
        session: &str,
        target: &str,
        enabled: bool,
    ) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        let target = workspace_recipient(target)?;
        let origin = &self.workspace.identity;
        if &target == origin {
            return Err(rpc_error(-32602, "Choose a different workspace"));
        }
        if enabled {
            let messages = self.share_messages(session)?;
            let id = self
                .workspace
                .shares
                .grant(origin, &target, &self.info.workspace, session, &messages)
                .map_err(|error| rpc_error(-32006, &error.to_string()))?;
            Ok(json!({"id": id}))
        } else {
            let removed = self
                .workspace
                .shares
                .revoke(origin, &target, session)
                .map_err(|_| rpc_error(-32603, "Could not revoke the shared transcript"))?;
            Ok(json!({"removed": removed}))
        }
    }

    fn read_shared(&self, id: &str) -> Result<Value, RemoteError> {
        if id.len() != 24 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(rpc_error(-32602, "Enter the shared transcript ID"));
        }
        let transcript = self
            .workspace
            .shares
            .read(&self.workspace.identity, id)
            .map_err(|_| rpc_error(-32603, "Shared sessions are unavailable"))?
            .ok_or_else(|| rpc_error(-32002, "Shared transcript is unavailable"))?;
        encode(transcript)
    }

    fn share_messages(&self, session: &str) -> Result<Vec<SharedMessage>, RemoteError> {
        let boundary = self
            .store
            .event_cursor(session)
            .map_err(|error| store_error(&error))?;
        let boundary = boundary.max(
            self.store
                .fork_boundary(session)
                .map_err(|error| store_error(&error))?
                .unwrap_or_default(),
        );
        let mut after = 0;
        let mut messages = Vec::new();
        let mut bytes = 0_usize;
        for _ in 0..64 {
            let page = self.conversation_events(session, after, 128)?;
            for (origin, event) in page
                .iter()
                .take_while(|(_, event)| event.sequence <= boundary)
            {
                after = event.sequence;
                if !matches!(event.kind, EventKind::Message | EventKind::ModelOutput) {
                    continue;
                }
                let source = origin.as_deref().unwrap_or(session);
                let Some((message, _)) = self.stored_message(event, source, &mut Vec::new())?
                else {
                    continue;
                };
                bytes = bytes.saturating_add(message.text.len());
                if messages.len() >= 256 || bytes > crate::shares::MAX_TRANSCRIPT_BYTES {
                    return Err(rpc_error(
                        -32006,
                        "The session exceeds the transcript sharing limit",
                    ));
                }
                messages.push(message);
            }
            if after >= boundary || page.len() < 128 {
                return Ok(messages);
            }
        }
        Err(rpc_error(
            -32006,
            "The session exceeds the transcript sharing limit",
        ))
    }

    fn stored_message(
        &self,
        event: &harness_store::Event,
        session: &str,
        updates: &mut Vec<rexy_protocol::ModelUpdate>,
    ) -> Result<Option<(SharedMessage, Option<u32>)>, RemoteError> {
        let bytes = self
            .store
            .payload(&event.payload_digest)
            .map_err(|error| store_error(&error))?;
        match event.kind {
            EventKind::Message => Ok(Some((
                SharedMessage {
                    assistant: false,
                    text: String::from_utf8_lossy(&bytes).into_owned(),
                },
                None,
            ))),
            EventKind::ModelOutput => {
                if self
                    .store
                    .model_output_suppressed(session, event.sequence)
                    .map_err(|error| store_error(&error))?
                {
                    return Ok(None);
                }
                let response: model::Response = serde_json::from_slice(&bytes)
                    .map_err(|_| rpc_error(-32603, "Invalid stored model response"))?;
                if !response.update.is_empty() {
                    updates.push(rexy_protocol::ModelUpdate {
                        sequence: event.sequence,
                        commentary: preview_text(&response.update.commentary),
                        summary: preview_text(&response.update.summary),
                    });
                }
                Ok(
                    if let model::Content::Reply { text } | model::Content::Waiting { text, .. } =
                        response.content
                    {
                        Some((
                            SharedMessage {
                                assistant: true,
                                text,
                            },
                            Some(response.usage.output_tokens).filter(|tokens| *tokens > 0),
                        ))
                    } else {
                        None
                    },
                )
            }
            _ => Ok(None),
        }
    }

    fn pin_session(&mut self, session: &str) -> Result<(), RemoteError> {
        crate::pin_tools(&mut self.store, session, &self.workspace.extensions)
            .map_err(|error| store_error(&error))?;
        if let Ok(improvements) = &self.workspace.improvements {
            improvements
                .pin(&mut self.store, session)
                .map_err(|_| rpc_error(-32603, "Could not restore the session guidance"))?;
        }
        Ok(())
    }

    fn improve(&mut self, session: &str, request: ImprovementCall) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        if matches!(request, ImprovementCall::Promote { .. })
            && !crate::mode::writable(&self.store, session)
        {
            return Err(rpc_error(
                -32006,
                "Switch to Work mode to promote an improvement.",
            ));
        }
        if !self.workspace.local_improvement_review {
            return Err(rpc_error(
                -32002,
                "Open Rexy locally to manage improvements",
            ));
        }
        if let ImprovementCall::TrainingUse { id, target } = &request {
            require_id(target)?;
            let improvements = self
                .workspace
                .improvements
                .as_ref()
                .map_err(|reason| rpc_error(-32002, reason))?;
            improvements
                .use_training(&mut self.store, *id, target)
                .map_err(|error| rpc_error(-32002, &error.to_string()))?;
            return Ok(json!({"training_session":target}));
        }
        let setup = match &self.workspace.improvements {
            Ok(improvements) => improvements.setup_needed(),
            Err(reason) => Some(reason.as_str()),
        };
        match request {
            ImprovementCall::List if setup.is_some() => {
                return self.improvement_list(json!({"setup": setup}))
            }
            ImprovementCall::ReviewSuggestion { id } => return self.suggestion_review(id, setup),
            ImprovementCall::DismissSuggestion { id } => {
                let dismissed = self
                    .commands
                    .dismiss_suggestion(id)
                    .map_err(|error| command_error(&error))?;
                if !dismissed {
                    return Err(rpc_error(-32004, "Improvement suggestion unavailable"));
                }
                return Ok(json!({ "dismissed": id }));
            }
            _ => {}
        }
        self.execute_improvement(session, request)
    }

    // Execute an already authorized local improvement request.
    fn execute_improvement(
        &mut self,
        session: &str,
        request: ImprovementCall,
    ) -> Result<Value, RemoteError> {
        // Reuse the actual completed trajectory for explicit training review
        // and guidance drafts. It is read-only and never invokes another model.
        let assessment = if matches!(
            request,
            ImprovementCall::TrainingList | ImprovementCall::Draft { .. }
        ) {
            crate::improvements::assessment::completed(&self.store, session)
                .map_err(|error| rpc_error(-32002, &error.to_string()))?
        } else {
            None
        };
        let model = self
            .workspace
            .models
            .default_model(&self.store, session)
            .map_err(|error| store_error(&error))?;
        let improvements = self
            .workspace
            .improvements
            .as_mut()
            .map_err(|reason| rpc_error(-32002, reason))?;
        match request {
            ImprovementCall::TrainingList => {
                let mut result = improvements.call(session, &model, request)?;
                if let Some(assessment) = assessment {
                    result["session_assessment"] = assessment;
                }
                Ok(result)
            }
            ImprovementCall::Draft { description } => improvements
                .start_draft(
                    &model,
                    &description,
                    None,
                    assessment.unwrap_or(Value::Null),
                )
                .map_err(|error| rpc_error(-32002, &error.to_string())),
            ImprovementCall::List => {
                let result = improvements.call(session, &model, request)?;
                self.improvement_list(result)
            }
            ImprovementCall::DraftSuggestion { id } => {
                let suggestion = self
                    .commands
                    .suggestion(id)
                    .map_err(|error| command_error(&error))?
                    .ok_or_else(|| rpc_error(-32004, "Improvement suggestion unavailable"))?;
                let executable: String = suggestion
                    .argv
                    .first()
                    .map_or("command", String::as_str)
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("command")
                    .chars()
                    .take(60)
                    .collect();
                let description = format!("The approved {executable} command exited with an error three times. Improve the workspace guidance for finding the correct command and checking its prerequisites.");
                improvements
                    .start_draft(
                        &model,
                        &description,
                        Some(id),
                        self.workspace
                            .history
                            .draft_context(id)
                            .map_err(|error| rpc_error(-32002, &error.to_string()))?,
                    )
                    .map_err(|error| rpc_error(-32002, &error.to_string()))?;
                self.suggestion_review(id, None)
            }
            _ => improvements.call(session, &model, request),
        }
    }

    fn improvement_list(&self, mut result: Value) -> Result<Value, RemoteError> {
        let suggestions = self
            .commands
            .suggestions()
            .map_err(|error| command_error(&error))?;
        result["suggestions"] = encode(suggestions)?;
        Ok(result)
    }

    fn suggestion_review(&self, id: i64, setup: Option<&str>) -> Result<Value, RemoteError> {
        let suggestion = self
            .commands
            .suggestion(id)
            .map_err(|error| command_error(&error))?
            .ok_or_else(|| rpc_error(-32004, "Improvement suggestion unavailable"))?;
        let (draft, trial, automation) = self
            .workspace
            .improvements
            .as_ref()
            .ok()
            .map(|improvements| -> Result<_, crate::Failure> {
                let (draft, trial) = improvements.suggestion_review(id)?;
                Ok((draft, trial, improvements.automation_review(id)?))
            })
            .transpose()
            .map_err(|error| rpc_error(-32002, &error.to_string()))?
            .unwrap_or_default();
        Ok(
            json!({"suggestion": suggestion, "draft": draft, "trial": trial, "setup": setup, "automation": automation}),
        )
    }

    fn file_goal(
        &mut self,
        session: &str,
        request: rexy_protocol::GoalCall,
    ) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        match &mut self.workspace.goals {
            Ok(goals) => encode(goals.call(session, request)?),
            Err(reason) if matches!(request, rexy_protocol::GoalCall::Capabilities) => {
                encode(rexy_protocol::GoalReply::Capabilities {
                    unavailable: Some(reason.clone()),
                })
            }
            Err(reason) => Err(rpc_error(-32002, reason)),
        }
    }

    fn require_owner(&self, session: &str) -> Result<(), RemoteError> {
        require_id(session)?;
        if self
            .store
            .session_owner(session)
            .map_err(|error| store_error(&error))?
            .as_deref()
            == Some(ACTOR)
        {
            Ok(())
        } else {
            Err(rpc_error(-32002, "Session is unavailable"))
        }
    }

    fn apply_note(
        &mut self,
        session: &str,
        request: &str,
        change: rexy_protocol::NoteChange,
        manual: bool,
    ) -> Result<Value, RemoteError> {
        self.require_review_session(session)?;
        require_id(request)?;
        let mode = crate::mode::get(&self.store, session).map_err(|error| store_error(&error))?;
        let registration = self
            .workspace
            .notes
            .as_deref()
            .filter(|_| {
                crate::mode::desktop_access(mode)
                    && (manual || mode != rexy_protocol::WorkspaceMode::Plan)
            })
            .ok_or_else(|| {
                rpc_error(
                    -32006,
                    "Choose file access that permits edits in this project.",
                )
            })?;
        crate::mode::set_idle(&mut self.store, session, mode).map_err(|error| match error {
            Error::RetryBusy => {
                rpc_error(-32006, "Finish the current request before saving a note.")
            }
            _ => store_error(&error),
        })?;
        let creating = change.revision.is_none();
        crate::knowledge::apply_note(
            &self.workspace.files,
            &self.workspace.knowledge,
            registration,
            request,
            change,
        )
        .map_err(|code| {
            let message = match code {
                "knowledge_revision_changed" if creating => {
                    "A note already exists at this path. Choose another name."
                }
                "knowledge_revision_changed" => {
                    "This note changed. Compare with the current version before saving."
                }
                "knowledge_read_only" | "knowledge_directory_changed" => {
                    "Collection access changed. Reopen Project notes."
                }
                "knowledge_path_protected" => {
                    "Choose an unprotected Markdown path in this collection."
                }
                "knowledge_save_interrupted" => {
                    "Save could not be confirmed. Check the note before retrying."
                }
                "knowledge_edit_too_large" => "The revised note exceeds 256 KiB.",
                "invalid_knowledge_arguments" => {
                    "Check the note path and use up to 16 KiB of Markdown."
                }
                _ => "Cannot save this note. Check its location and permissions.",
            };
            rpc_error(-32006, message)
        })
    }

    fn browse_notes(
        &self,
        session: &str,
        operation: &str,
        arguments: &Value,
    ) -> Result<Value, RemoteError> {
        self.require_review_session(session)?;
        let mode = crate::mode::get(&self.store, session).map_err(|error| store_error(&error))?;
        let registration = self
            .workspace
            .notes
            .as_deref()
            .filter(|_| crate::mode::desktop_access(mode))
            .ok_or_else(|| {
                rpc_error(
                    -32006,
                    "Open a desktop project conversation to browse notes.",
                )
            })?;
        crate::knowledge::browse(
            &self.workspace.files,
            &self.workspace.knowledge,
            registration,
            operation,
            arguments,
            operation == "destinations" || mode != rexy_protocol::WorkspaceMode::Plan,
        )
        .map_err(|code| {
            let message = match code {
                "knowledge_revision_changed" => {
                    "This note changed. Reload the note and select the passage again."
                }
                "knowledge_unknown_name" => {
                    "This collection is unavailable. Refresh the collection list."
                }
                "knowledge_interrupted" => "The search timed out. Try a more specific query.",
                _ => "Cannot read this note or collection. Check its registration and access.",
            };
            rpc_error(-32006, message)
        })
    }

    fn require_review_session(&self, session: &str) -> Result<(), RemoteError> {
        self.require_owner(session)?;
        if self
            .store
            .is_delegated_session(session)
            .map_err(|error| store_error(&error))?
        {
            return Err(rpc_error(
                -32002,
                "Session is unavailable for review decisions",
            ));
        }
        Ok(())
    }

    fn send_controls(
        &mut self,
        session: &str,
        message: &str,
        text: &str,
        roles: Option<Vec<rexy_protocol::ControlRole>>,
    ) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        let bridge = self
            .workspace
            .controls
            .clone()
            .ok_or_else(|| rpc_error(-32601, "Desktop control unavailable"))?;
        let pin = if roles.is_some() {
            crate::window_control::PLAN
        } else {
            crate::window_control::PIN
        };
        self.store
            .pin_owned_session_tools(ACTOR, &[pin])
            .map_err(|error| store_error(&error))?;
        bridge.admit(session, message, roles, || {
            self.send(session, message, text, false, &[])
        })
    }

    fn send(
        &mut self,
        session: &str,
        message_id: &str,
        text: &str,
        after_current: bool,
        images: &[String],
    ) -> Result<Value, RemoteError> {
        require_id(session)?;
        require_id(message_id)?;
        validate_prompt(text)?;
        let message = Message {
            session,
            id: message_id,
            actor: ACTOR,
            payload: text.as_bytes(),
        };
        let now = super::now_ms();
        let added = if !images.is_empty() {
            self.require_owner(session)?;
            let selection = self
                .workspace
                .models
                .inherited_selection(&self.store, session)
                .map_err(|error| store_error(&error))?;
            if !selection.is_some_and(|model| model.supports_images()) {
                return Err(rpc_error(
                    -32602,
                    "Choose an image-capable ChatGPT or OpenAI model before sending.",
                ));
            }
            self.store
                .enqueue_owned_with_images(&message, now, after_current, images)
        } else if after_current {
            self.store.enqueue_owned_after_current(&message, now)
        } else {
            self.store.enqueue_owned(&message, now)
        }
        .map_err(|error| store_error(&error))?;
        // A failure between these writes leaves an admitted message for reconciliation.
        self.store
            .activate(session, now)
            .map_err(|error| store_error(&error))?;
        self.worker.unpark();
        Ok(json!({ "message_id": message_id, "added": added }))
    }

    fn queue(&self, session: &str) -> Result<Value, RemoteError> {
        require_id(session)?;
        let messages = self
            .store
            .queued_messages(session, ACTOR, 32)
            .map_err(|error| store_error(&error))?;
        let prompts: Vec<_> = messages
            .into_iter()
            .map(|message| QueuedPrompt {
                ordinal: message.ordinal,
                revision: message.revision,
                text: String::from_utf8_lossy(&message.payload).into_owned(),
                deferred: message.deferred,
            })
            .collect();
        encode(prompts)
    }

    fn revise_queue(
        &mut self,
        session: &str,
        ordinal: i64,
        revision: i64,
        change: &QueueChange,
    ) -> Result<Value, RemoteError> {
        require_id(session)?;
        let payload = match change {
            QueueChange::Edit { text } => {
                validate_prompt(text)?;
                Some(text.as_bytes())
            }
            QueueChange::Withdraw => None,
        };
        let updated = self
            .store
            .revise_queued_message(session, ACTOR, ordinal, revision, payload, crate::now_ms())
            .map_err(|error| store_error(&error))?;
        if !updated {
            return Err(rpc_error(
                -32004,
                "The prompt has changed or the worker has taken it",
            ));
        }
        self.queue(session)
    }

    fn tool_output(&self, session: &str, sequence: i64) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        encode(crate::activity::output(&self.store, session, sequence)?)
    }

    fn events(&mut self, session: &str, after: i64) -> Result<Value, RemoteError> {
        self.require_owner(session)?;
        if after < 0 {
            return Err(rpc_error(-32602, "Event cursor must be nonnegative"));
        }
        history_window(|limit| {
            let page = self.conversation_events(session, after, limit)?;
            let more = page.len() >= limit as usize;
            let mut value = encode(self.event_page(session, after, page, more)?)?;
            if let Some(request) = self
                .workspace
                .library
                .as_ref()
                .and_then(|b| b.proposal(session))
            {
                value["library"] = request;
            }
            if let Some((key, proposal)) = self
                .workspace
                .controls
                .as_ref()
                .and_then(|b| b.proposal(session))
            {
                value[key] = proposal;
            }
            Ok(value)
        })
    }

    fn backward_page(
        &self,
        session: &str,
        through: i64,
        limit: u32,
    ) -> Result<(i64, Vec<SourcedEvent>), RemoteError> {
        if through <= 0 {
            return Err(rpc_error(-32602, "History boundary must be positive"));
        }
        let earlier_through = self
            .store
            .earlier_cursor(session, through, limit)
            .map_err(|error| store_error(&error))?;
        let mut events = self.conversation_events(session, earlier_through, limit)?;
        events.retain(|(_, event)| event.sequence <= through);
        Ok((earlier_through, events))
    }

    fn earlier_history(
        &self,
        session: &str,
        through: i64,
        limit: u32,
    ) -> Result<rexy_protocol::EarlierHistory, RemoteError> {
        let (after, events) = self.backward_page(session, through, limit)?;
        let mut history = self.project_history(session, after, events)?;
        history.replies = self
            .store
            .reply_sources(session, after, history.through)
            .map_err(|error| store_error(&error))?;
        Ok(history)
    }

    fn recent_history(
        &mut self,
        session: &str,
        limit: u32,
    ) -> Result<rexy_protocol::RecentHistory, RemoteError> {
        let (earlier_through, events) = self.backward_page(session, i64::MAX, limit)?;
        let mut page = self.event_page(session, earlier_through, events, false)?;
        if earlier_through > 0 {
            let delivered = page
                .conversation
                .as_ref()
                .map_or(0, |view| view.source_through);
            let markers = self
                .store
                .resume_events(session, page.through, delivered)
                .map_err(|error| store_error(&error))?;
            for sequence in markers
                .into_iter()
                .filter(|sequence| *sequence <= earlier_through)
            {
                let Some((origin, event)) =
                    self.conversation_events(session, sequence - 1, 1)?.pop()
                else {
                    continue;
                };
                let Some(projected) = self.project(
                    origin.as_deref().unwrap_or(session),
                    &event,
                    &mut page.updates,
                )?
                else {
                    continue;
                };
                if matches!(projected.item, EventItem::Assistant { .. }) {
                    if let Some(view) = &mut page.conversation {
                        view.replies.extend(
                            self.store
                                .reply_sources(session, sequence - 1, sequence)
                                .map_err(|error| store_error(&error))?,
                        );
                    }
                }
                page.events.push(projected);
            }
            page.events.sort_unstable_by_key(|event| event.sequence);
        }
        Ok(rexy_protocol::RecentHistory {
            earlier_through,
            page,
        })
    }

    fn work_goal(&mut self, session: &str) -> Option<rexy_protocol::WorkGoal> {
        // A missing advisory display must never prevent session recovery.
        let goal = self.roadmaps.summary(&self.store, session).ok()??;
        Some(rexy_protocol::WorkGoal {
            objective: goal.objective,
            next: goal.next,
            total: goal.total,
            done: goal.done,
            needs_review: goal.needs_review,
            blocked: goal.blocked,
            decisions: goal.decisions,
            deferred: goal.deferred,
            proposed: goal.proposed,
        })
    }

    fn pending_question(
        &self,
        session: &str,
        more: bool,
    ) -> Result<Option<rexy_protocol::Question>, RemoteError> {
        if more {
            return Ok(None);
        }
        Ok(self
            .store
            .pending_question(session)
            .map_err(|error| store_error(&error))?
            .map(|question| rexy_protocol::Question {
                sequence: question.sequence,
                text: question.text,
                choices: question
                    .choices
                    .and_then(|raw| serde_json::from_str(&raw).ok())
                    .unwrap_or_default(),
                blocking: question.blocking,
            }))
    }

    fn delegation_mode(&self, session: &str) -> Result<rexy_protocol::DelegationMode, RemoteError> {
        self.workspace
            .delegation
            .mode(&self.store, session)
            .map_err(|error| store_error(&error))
    }

    fn child_reviews(
        &self,
        session: &str,
        through: i64,
        more: bool,
    ) -> Result<Vec<rexy_protocol::ChildReview>, RemoteError> {
        if more
            || !self
                .store
                .current_request_has_children(session)
                .map_err(|error| store_error(&error))?
        {
            return Ok(Vec::new());
        }
        let Some((source, _)) = self
            .store
            .latest_user_message(session)
            .map_err(|error| store_error(&error))?
        else {
            return Ok(Vec::new());
        };
        let children = self
            .store
            .children_for_request(session, ACTOR, source)
            .map_err(|error| store_error(&error))?;
        let mut reviews = Vec::new();
        for child in children {
            let proposal_attempt = if child.proposal_sequence.is_some_and(|seq| seq <= through)
                && self.patch_state(session, &child)? == Some(rexy_protocol::EditState::Pending)
            {
                child.proposal_attempt
            } else {
                None
            };
            let running = child.status == harness_store::GoalStatus::Running;
            if running || child.suspension.is_some() || proposal_attempt.is_some() {
                reviews.push(rexy_protocol::ChildReview {
                    running,
                    parent_goal: child.parent_goal,
                    parent_attempt: child.parent_attempt,
                    child_goal: child.goal_id,
                    assignment: child.assignment,
                    suspension: child.suspension,
                    proposal_attempt,
                });
            }
        }
        Ok(reviews)
    }

    fn patch_state(
        &self,
        session: &str,
        child: &harness_store::ChildStatus,
    ) -> Result<Option<rexy_protocol::EditState>, RemoteError> {
        crate::implementation::patches::state(&self.store, session, &self.edits, child)
            .map_err(|error| edit_error(&*error))
    }

    fn task_roadmap(&self, session: &str, source: Option<i64>) -> Result<Value, RemoteError> {
        let mut roadmap = harness_runtime::worker::session_roadmap(&self.store, session, source)
            .map_err(|_| rpc_error(-32603, "Cannot read the saved work roadmap"))?;
        if let Some(goal) = &mut roadmap {
            if let Some(owner) = goal["source"].as_i64() {
                if let Some(plan) = self
                    .store
                    .initial_work_plan(session, owner)
                    .map_err(|error| store_error(&error))?
                {
                    let response: Value = serde_json::from_slice(&plan)
                        .map_err(|_| rpc_error(-32603, "Invalid saved plan"))?;
                    goal["steps"] = response["content"]["progress"]["intent"]["steps"].clone();
                }
                let children = self
                    .store
                    .children_for_request(session, ACTOR, owner)
                    .map_err(|error| store_error(&error))?;
                let related: Vec<_> = children
                    .iter()
                    .map(|child| {
                        json!({
                            "id": child.goal_id,
                            "assignment": child.assignment,
                            "status": child.status,
                            "suspension": child.suspension,
                        })
                    })
                    .collect();
                goal["agents"] = json!(related);
            }
        }
        Ok(json!({"roadmap":roadmap}))
    }

    fn pending_suggestion(&self, more: bool) -> Result<Option<i64>, RemoteError> {
        if more || !self.workspace.local_improvement_review {
            return Ok(None);
        }
        self.commands
            .pending_suggestion()
            .map_err(|error| command_error(&error))
    }

    fn event_page(
        &mut self,
        session: &str,
        after: i64,
        page: Vec<SourcedEvent>,
        more: bool,
    ) -> Result<EventPage, RemoteError> {
        let through = page.last().map_or(after, |(_, event)| event.sequence);
        let paused = self
            .store
            .worker_pause_requested(session)
            .map_err(|error| store_error(&error))?;
        let draft = if paused || more {
            None
        } else {
            self.visible_draft(session, through)?
        };
        let saved = self.project_history(session, after, page)?;
        let (task_events, events) = saved
            .events
            .into_iter()
            .partition(|event| matches!(event.item, EventItem::Task { .. }));
        let commands = self
            .commands
            .display_list(session, &self.store)
            .map_err(|error| command_error(&error))?;
        let conversation = self
            .store
            .conversation_view(session, after, through)
            .map_err(|error| store_error(&error))?;
        let (title, fallback_title) = self.read_session_titles(session)?;
        let child_reviews = self.child_reviews(session, through, more)?;
        Ok(EventPage {
            question: self.pending_question(session, more)?,
            suspended_children: child_reviews
                .iter()
                .filter(|child| child.suspension.is_some())
                .count(),
            child_reviews,
            delegation: Some(self.delegation_mode(session)?),
            verification: Some(crate::mode::verification_requested(&self.store, session)),
            work_goal: if more { None } else { self.work_goal(session) },
            updates: saved.updates,
            sandbox: (!more).then(|| self.workspace.readiness.info()),
            permission_profile: Some(
                crate::mode::profile(&self.store, session).map_err(|error| store_error(&error))?,
            ),
            pending_findings: self
                .store
                .pending_findings(session)
                .map_err(|error| store_error(&error))?,
            access: self.workspace.access.pending(session),
            mode: Some(
                crate::mode::get(&self.store, session).map_err(|error| store_error(&error))?,
            ),
            improvement_suggestion: self.pending_suggestion(more)?,
            activity: Some(crate::activity::page(
                &self.store,
                session,
                (!paused && !more).then_some(draft.is_some()),
                self.workspace.progress.summarizing(session),
                saved.records,
                saved.tool_calls,
            )?),
            fallback_title,
            title,
            conversation: Some(rexy_protocol::Conversation {
                source_through: conversation.source_through,
                replies: conversation.replies,
                waiting: conversation.waiting,
                previews: conversation
                    .inbox
                    .iter()
                    .map(|bytes| excerpt(bytes))
                    .collect(),
            }),
            model: self
                .workspace
                .models
                .display_selected(&self.store, session)
                .map_err(|error| store_error(&error))?,
            model_provider: self
                .workspace
                .models
                .label(&self.store, session)
                .map_err(|error| store_error(&error))?,
            context_window_tokens: self
                .workspace
                .models
                .context_window(&self.store, session)
                .map_err(|error| store_error(&error))?,
            through,
            more,
            paused,
            events,
            sub_agent_results: saved.sub_agent_results,
            task_events,
            draft,
            commands,
            edits: self
                .edits
                .list(session)
                .map_err(|error| edit_error(&error))?,
        })
    }

    fn visible_draft(&self, session: &str, through: i64) -> Result<Option<String>, RemoteError> {
        let Some((input, text)) = self
            .drafts
            .get(session)
            .filter(|(input, _)| *input <= through)
        else {
            return Ok(None);
        };
        Ok(self
            .store
            .latest_model_turn(session)
            .map_err(|error| store_error(&error))?
            .filter(|turn| turn.input_sequence == input && turn.output_sequence.is_none())
            .map(|_| text))
    }

    fn project_history(
        &self,
        session: &str,
        after: i64,
        page: Vec<SourcedEvent>,
    ) -> Result<rexy_protocol::EarlierHistory, RemoteError> {
        let through = page.last().map_or(after, |(_, event)| event.sequence);
        let mut events = Vec::new();
        let mut sub_agent_results = Vec::new();
        let mut records = Vec::new();
        let mut tool_calls = Vec::new();
        let mut updates = Vec::new();
        for (origin, event) in page {
            let source = origin.as_deref().unwrap_or(session);
            let projected = self.project(source, &event, &mut updates)?;
            let item = projected.as_ref().map(|event| &event.item);
            if origin.is_none() {
                if event.kind == EventKind::ToolIntent {
                    tool_calls.extend(crate::activity::dispatch(&self.store, session, &event)?);
                }
                if let Some(record) =
                    crate::activity::project(&self.store, &self.edits, session, &event, item)?
                {
                    records.push(record);
                }
            }
            if let Some(mut projected) = projected {
                if matches!(projected.item, EventItem::SubAgentResult { .. }) {
                    if origin.is_some() {
                        projected.edit_diff_id = None;
                    }
                    sub_agent_results.push(projected);
                } else {
                    events.push(projected);
                }
            }
        }
        Ok(rexy_protocol::EarlierHistory {
            updates,
            earlier_through: after,
            through,
            events,
            sub_agent_results,
            records,
            tool_calls,
            replies: Vec::new(),
        })
    }

    fn conversation_events(
        &self,
        session: &str,
        after: i64,
        limit: u32,
    ) -> Result<Vec<SourcedEvent>, RemoteError> {
        let prefix = self
            .store
            .inherited_conversation_page(session, after, limit)
            .map_err(|error| store_error(&error))?;
        let consumed = u32::try_from(prefix.len()).unwrap_or(limit);
        let mut events: Vec<_> = prefix
            .into_iter()
            .map(|(origin, event)| (Some(origin), event))
            .collect();
        if consumed < limit {
            let own = self
                .store
                .events_page(session, after, limit - consumed)
                .map_err(|error| store_error(&error))?;
            // The output and its review are separate commits. Never advance
            // the cursor past an undecided reply, even for a recent-history read.
            let pending = if own.iter().any(|e| e.kind == EventKind::ModelOutput) {
                self.store
                    .pending_reply(session)
                    .map_err(|error| store_error(&error))?
            } else {
                None
            };
            // The import commits before the edit ledger. Keep a transient
            // pending or applying state out of the append-only transcript.
            let integrating = if own.iter().any(|e| e.kind == EventKind::ChildResult) {
                let through = own.last().map_or(after, |event| event.sequence);
                self.store
                    .pending_proposal_delivery(session, after, through)
                    .map_err(|error| store_error(&error))?
            } else {
                None
            };
            let boundary = pending.into_iter().chain(integrating).min();
            events.extend(
                own.into_iter()
                    .take_while(|event| boundary.is_none_or(|seq| event.sequence < seq))
                    .map(|event| (None, event)),
            );
        }
        Ok(events)
    }

    fn child_call(&mut self, call: Call) -> Result<Value, RemoteError> {
        match call {
            Call::Children {
                session,
                goal_id,
                attempt,
            } => {
                self.require_owner(&session)?;
                let mut children = match (goal_id, attempt) {
                    (None, None) => self.store.recent_children(&session, ACTOR),
                    (Some(goal_id), Some(attempt)) => self.store.children_for_parent(
                        &ParentLink {
                            session: session.clone(),
                            goal_id,
                            attempt,
                        },
                        ACTOR,
                    ),
                    _ => return Err(rpc_error(-32602, "Specify both goal and attempt")),
                }
                .map_err(|error| store_error(&error))?;
                let mut rows = Vec::new();
                for child in &mut children {
                    child.reply = child.reply.as_deref().map(preview_text);
                    let mut row = encode(&*child)?;
                    if let Some(state) = self.patch_state(&session, child)? {
                        row["patch_state"] = json!(state);
                    }
                    rows.push(row);
                }
                Ok(Value::Array(rows))
            }
            Call::SubAgentThread {
                session,
                goal_id,
                attempt,
                child_goal_id,
            } => {
                self.require_owner(&session)?;
                let parent = ParentLink {
                    session,
                    goal_id,
                    attempt,
                };
                let mut thread = self
                    .store
                    .child_thread(&parent, ACTOR, child_goal_id)
                    .map_err(|error| store_error(&error))?;
                for instruction in &mut thread.steering {
                    instruction.text = thread_preview(&instruction.text);
                }
                let mut detail = json!({
                    "status": thread.child.status,
                    "steering": thread.steering,
                    "reply": thread.child.reply.as_deref().map(thread_preview),
                });
                if let Some(state) = self.patch_state(&parent.session, &thread.child)? {
                    detail["patch_state"] = json!(state);
                }
                if let Some(issue) = thread.child.patch_issue {
                    detail["patch_issue"] = json!(issue);
                }
                if let Some(reason) = thread.child.suspension {
                    detail["suspension"] = json!(reason);
                }
                Ok(detail)
            }
            Call::ChildCancel {
                session,
                goal_id,
                attempt,
                child_goal_id,
            } => {
                self.require_owner(&session)?;
                let parent = ParentLink {
                    session,
                    goal_id,
                    attempt,
                };
                let accepted = self
                    .store
                    .cancel_child(&parent, ACTOR, child_goal_id, super::now_ms())
                    .map_err(|error| store_error(&error))?;
                Ok(json!({ "accepted": accepted }))
            }
            _ => unreachable!("only child calls are routed here"),
        }
    }

    fn proposal_call(&mut self, call: Call) -> Result<Value, RemoteError> {
        match call {
            Call::SubAgentProposalDecide {
                session,
                goal_id,
                attempt,
                child_goal_id,
                child_attempt,
                digest,
                approve,
            } => {
                self.require_review_session(&session)?;
                if approve && !crate::mode::writable(&self.store, &session) {
                    return Err(rpc_error(
                        -32006,
                        "Switch to Work mode to apply a sub-agent proposal.",
                    ));
                }
                let parent = ParentLink {
                    session,
                    goal_id,
                    attempt,
                };
                let bytes = self.sub_agent_proposal(&parent, child_goal_id, child_attempt)?;
                let state = self
                    .edits
                    .decide_proposal(
                        &parent,
                        (child_goal_id, child_attempt),
                        &bytes,
                        &digest,
                        crate::edits::ProposalDecision::Operator(approve),
                    )
                    .map_err(|error| edit_error(&*error))?
                    .ok_or_else(|| {
                        rpc_error(
                            -32005,
                            "The sub-agent proposal or digest is unavailable for that decision.",
                        )
                    })?;
                Ok(
                    json!({ "parent": parent, "child_goal_id": child_goal_id, "child_attempt": child_attempt, "state": state }),
                )
            }
            Call::SubAgentProposal {
                session,
                goal_id,
                attempt,
                child_goal_id,
                child_attempt,
            } => {
                self.require_owner(&session)?;
                let parent = ParentLink {
                    session,
                    goal_id,
                    attempt,
                };
                let bytes = self.sub_agent_proposal(&parent, child_goal_id, child_attempt)?;
                let (digest, diff) = crate::edits::inspect_proposal(&bytes)
                    .ok_or_else(|| rpc_error(-32004, "Sub-agent proposal unavailable"))?;
                let state = self
                    .edits
                    .patch_state(&parent, (child_goal_id, child_attempt), &bytes)
                    .map_err(|error| edit_error(&*error))?;
                Ok(json!({
                    "state": state,
                    "parent": parent,
                    "child_goal_id": child_goal_id,
                    "child_attempt": child_attempt,
                    "digest": digest,
                    "diff": diff,
                }))
            }
            _ => Err(rpc_error(-32601, "Unknown proposal method")),
        }
    }

    fn sub_agent_proposal(
        &self,
        parent: &ParentLink,
        child_goal_id: i64,
        child_attempt: i64,
    ) -> Result<Vec<u8>, RemoteError> {
        self.store
            .implementation_proposal(parent, ACTOR, child_goal_id, child_attempt)
            .map_err(|error| store_error(&error))?
            .ok_or_else(|| rpc_error(-32004, "Sub-agent proposal unavailable"))
    }

    fn history_call(&mut self, call: Call) -> Result<Value, RemoteError> {
        match call {
            Call::HistorySearch { session, query } => {
                self.require_owner(&session)?;
                let results = self
                    .workspace
                    .history
                    .search(ACTOR, &query)
                    .map_err(|error| rpc_error(-32002, &error.to_string()))?;
                encode(results)
            }
            Call::HistoryRead { session, source } => {
                self.require_owner(&session)?;
                let finding = self
                    .workspace
                    .history
                    .read(ACTOR, &source)
                    .map_err(|error| rpc_error(-32002, &error.to_string()))?
                    .ok_or_else(|| rpc_error(-32004, "History source unavailable"))?;
                encode(finding)
            }
            Call::HistorySend { session, source } => {
                self.require_owner(&session)?;
                let finding = self
                    .workspace
                    .history
                    .read(ACTOR, &source)
                    .map_err(|error| rpc_error(-32002, &error.to_string()))?
                    .ok_or_else(|| rpc_error(-32004, "History source unavailable"))?;
                let added = crate::workspace_history::History::send(
                    &mut self.store,
                    &session,
                    ACTOR,
                    &finding,
                    "operator",
                )
                .map_err(|error| rpc_error(-32002, &error.to_string()))?;
                Ok(json!({"added": added}))
            }
            _ => Err(rpc_error(-32601, "Unknown history method")),
        }
    }

    fn project_finding(
        &self,
        event: &harness_store::Event,
    ) -> Result<Option<EventItem>, RemoteError> {
        let bytes = self
            .store
            .payload(&event.payload_digest)
            .map_err(|error| store_error(&error))?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| rpc_error(-32002, "Invalid saved finding"))?;
        if let (Some(text), Some(sequence)) = (
            value["user_answer"].as_str(),
            value["question_sequence"].as_i64(),
        ) {
            let id = format!("answer:{sequence}");
            if event.actor.as_deref() == Some(ACTOR) && event.message_id.as_ref() == Some(&id) {
                return Ok(Some(EventItem::User {
                    message_id: id,
                    text: text.into(),
                }));
            }
        }
        if value.get("command_completion").is_some() || value.get("command_quiet").is_some() {
            // The Commands panel already projects this command from its ledger.
            return Ok(None);
        }
        let finding = serde_json::from_value(value["finding"].clone())
            .map_err(|_| rpc_error(-32002, "Invalid saved finding"))?;
        Ok(Some(EventItem::RelatedFinding { finding }))
    }

    fn project_sub_agent_result(
        &self,
        session: &str,
        sequence: i64,
        edit_id: &mut Option<i64>,
    ) -> Result<Option<EventItem>, RemoteError> {
        let result = self
            .store
            .imported_child_result(session, sequence)
            .map_err(|error| store_error(&error))?;
        let Some(mut result) = result else {
            return Ok(None);
        };
        let parent = ParentLink {
            session: session.into(),
            goal_id: result.parent_goal,
            attempt: result.parent_attempt,
        };
        if let Some(issue) = result.patch_issue {
            result.status = issue;
        } else if let Some(bytes) = self
            .store
            .implementation_proposal(&parent, ACTOR, result.child_goal, result.child_attempt)
            .map_err(|error| store_error(&error))?
        {
            use rexy_protocol::EditState;
            let state = self
                .edits
                .patch_state(&parent, (result.child_goal, result.child_attempt), &bytes)
                .map_err(|error| edit_error(&*error))?;
            // The private reply can ask for a decision that is already made.
            // Keep the transcript factual even after review in another terminal.
            result.reply = None;
            if state == EditState::Applied {
                if let Some((id, files)) = self
                    .edits
                    .applied_proposal(&parent, (result.child_goal, result.child_attempt), &bytes)
                    .map_err(|error| edit_error(&error))?
                {
                    *edit_id = id;
                    result.reply = Some(files);
                }
            }
            result.status = match state {
                EditState::Applied => "patch_applied",
                EditState::Applying => "patch_applying",
                EditState::Pending => "patch_submitted",
                EditState::Rejected => "patch_rejected",
                EditState::Stale => "patch_stale",
                EditState::Interrupted => "patch_interrupted",
            }
            .into();
        }
        Ok(Some(EventItem::SubAgentResult {
            sub_agent_goal_id: result.child_goal,
            sub_agent_attempt: result.child_attempt,
            parent_goal_id: result.parent_goal,
            parent_attempt: result.parent_attempt,
            status: result.status,
            preview: result.reply.as_deref().map(thread_preview),
        }))
    }

    fn project_tool_result(
        &self,
        session: &str,
        event: &harness_store::Event,
    ) -> Result<Option<ToolResult>, RemoteError> {
        let Some(id) = &event.action_id else {
            return Ok(None);
        };
        let action = if event.goal_id.is_some() {
            self.store
                .action(id)
                .map(|action| action.map(|action| (action.tool, action.state)))
        } else {
            self.store
                .turn_action(id)
                .map(|action| action.map(|action| (action.tool, action.state)))
        }
        .map_err(|error| store_error(&error))?;
        let Some((name, state)) = action else {
            return Ok(None);
        };
        let outcome = match state {
            ActionState::Succeeded => ToolOutcome::Succeeded,
            ActionState::Failed => ToolOutcome::Failed,
            ActionState::Unknown => ToolOutcome::Unknown,
            ActionState::Dispatched => return Ok(None),
        };
        let edit_diff = if matches!(
            name.as_str(),
            "workspace.edit" | "workspace.replace" | "workspace.apply_patch"
        ) {
            self.edits
                .applied_preview(session, id)
                .map_err(|error| edit_error(&error))?
        } else {
            None
        };
        Ok(Some(ToolResult {
            item: EventItem::Tool { name, outcome },
            edit_diff,
        }))
    }

    fn project_operator_command(
        &self,
        session: &str,
        event: &harness_store::Event,
    ) -> Result<Option<rexy_protocol::OperatorCommandDisplay>, RemoteError> {
        let Some(id) = &event.action_id else {
            return Ok(None);
        };
        let Some(arguments) = self
            .store
            .operator_arguments_for_action(session, id)
            .map_err(|error| store_error(&error))?
        else {
            return Ok(None);
        };
        let bytes = self
            .store
            .payload(&event.payload_digest)
            .map_err(|error| store_error(&error))?;
        Ok(crate::commands::transcript_display(&arguments, &bytes))
    }

    fn project(
        &self,
        session: &str,
        event: &harness_store::Event,
        updates: &mut Vec<rexy_protocol::ModelUpdate>,
    ) -> Result<Option<Event>, RemoteError> {
        let mut generation = None;
        let mut operator_command = None;
        let mut edit_diff = None;
        let mut proposal_edit_id = None;
        let item = match event.kind {
            EventKind::Request
            | EventKind::TaskQualificationStarted
            | EventKind::GoalRetry
            | EventKind::GoalProposalRejected
            | EventKind::EvidenceCollected
            | EventKind::Verification
            | EventKind::VerificationError => {
                let Some(item) = crate::tasks::project(&self.store, session, event)? else {
                    return Ok(None);
                };
                item
            }
            EventKind::Message | EventKind::ModelOutput => {
                let Some((message, output_tokens)) =
                    self.stored_message(event, session, updates)?
                else {
                    return Ok(None);
                };
                let text = message.text;
                if message.assistant {
                    if let Some(output_tokens) = output_tokens {
                        let duration_ms = self
                            .store
                            .model_response_duration(session, event.sequence)
                            .map_err(|error| store_error(&error))?;
                        generation = Some(Generation {
                            output_tokens,
                            duration_ms,
                        });
                    }
                    EventItem::Assistant { text }
                } else {
                    EventItem::User {
                        message_id: event.message_id.clone().unwrap_or_default(),
                        text,
                    }
                }
            }
            EventKind::RelatedFinding => {
                let Some(item) = self.project_finding(event)? else {
                    return Ok(None);
                };
                item
            }
            EventKind::ChildResult => {
                let Some(item) =
                    self.project_sub_agent_result(session, event.sequence, &mut proposal_edit_id)?
                else {
                    return Ok(None);
                };
                item
            }
            EventKind::ToolResult => {
                let Some(tool) = self.project_tool_result(session, event)? else {
                    return Ok(None);
                };
                edit_diff = tool.edit_diff;
                if matches!(&tool.item, EventItem::Tool { name, .. } if name == "workspace.command")
                {
                    operator_command = self.project_operator_command(session, event)?;
                }
                tool.item
            }
            EventKind::RunStarted => EventItem::Started,
            EventKind::RunEnded => EventItem::Ended,
            EventKind::RunSuspended => {
                let bytes = self
                    .store
                    .payload(&event.payload_digest)
                    .map_err(|error| store_error(&error))?;
                project_suspension(&bytes)
            }
            _ => return Ok(None),
        };
        let at_ms = if event.kind == EventKind::Message {
            self.store
                .message_arrival(session, event.sequence)
                .map_err(|error| store_error(&error))?
                .unwrap_or(event.at_ms)
        } else {
            event.at_ms
        };
        let (edit_diff_id, edit_diff) = edit_diff.unzip();
        Ok(Some(Event {
            sequence: event.sequence,
            at_ms: Some(at_ms),
            generation,
            turn_elapsed_ms: crate::activity::elapsed(&self.store, session, event, &item)?,
            edit_diff,
            edit_diff_id: edit_diff_id.or(proposal_edit_id),
            operator_command,
            item,
        }))
    }
}

struct ToolResult {
    item: EventItem,
    edit_diff: Option<(i64, String)>,
}

fn project_suspension(bytes: &[u8]) -> EventItem {
    let payload = String::from_utf8_lossy(bytes);
    let suspension = harness_store::Suspension::parse(&payload);
    // Protocol 7 clients already distinguish scheduled retries from stops.
    let reason = match suspension.reason {
        harness_runtime::worker::DEADLINE_RETRY_SCHEDULED => {
            harness_runtime::worker::PROVIDER_RETRY_SCHEDULED
        }
        other => other,
    };
    EventItem::Suspended {
        reason: preview_text(reason),
        detail: suspension
            .detail
            .filter(|detail| reason != "provider_deadline" || *detail != reason)
            .map(preview_text),
    }
}

fn excerpt(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn validate_images(images: &[String]) -> Result<(), RemoteError> {
    use base64::{engine::general_purpose::STANDARD, Engine};

    if images.is_empty()
        || images.len() > rexy_protocol::MAX_IMAGES
        || images.iter().map(String::len).sum::<usize>() > rexy_protocol::MAX_IMAGE_BYTES
    {
        return Err(rpc_error(
            -32602,
            "Invalid image count or total image size.",
        ));
    }
    for image in images {
        let invalid = || rpc_error(-32602, "Invalid attached image.");
        let (kind, data) = image.split_once(";base64,").ok_or_else(invalid)?;
        let bytes = STANDARD.decode(data).map_err(|_| invalid())?;
        let valid = match kind {
            "data:image/png" => {
                bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.get(12..16) == Some(b"IHDR")
            }
            "data:image/jpeg" => bytes.starts_with(b"\xff\xd8\xff") && bytes.ends_with(b"\xff\xd9"),
            "data:image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
            _ => false,
        };
        if !valid {
            return Err(invalid());
        }
    }
    Ok(())
}

fn validate_prompt(text: &str) -> Result<(), RemoteError> {
    if text.trim().is_empty() || text.len() > MAX_MESSAGE_BYTES {
        return Err(rpc_error(-32602, "Enter a message of up to 4 KiB"));
    }
    Ok(())
}

fn thread_preview(text: &str) -> String {
    preview_text(text)
        .chars()
        .map(|ch| {
            if ch.is_control() && ch != '\n' {
                ' '
            } else {
                ch
            }
        })
        .collect()
}

fn preview_text(text: &str) -> String {
    let mut end = PREVIEW_BYTES.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if end < text.len() {
        format!("{}\n[Display limit reached]", &text[..end])
    } else {
        text.into()
    }
}

fn workspace_recipient(workspace: &str) -> Result<String, RemoteError> {
    let requested = Path::new(workspace);
    if !requested.is_absolute() {
        return Err(rpc_error(-32602, "Enter an absolute workspace directory"));
    }
    let recipient = requested
        .canonicalize()
        .ok()
        .filter(|path| path.is_dir() && path.parent().is_some())
        .ok_or_else(|| rpc_error(-32602, "The workspace directory is unavailable"))?;
    Ok(crate::config::workspace_identity(&recipient))
}

fn require_id(id: &str) -> Result<(), RemoteError> {
    if !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Ok(())
    } else {
        Err(rpc_error(-32602, "Invalid session or message ID"))
    }
}

// Keep messages intact when several large replies would overflow one frame.
// Rebuild at the same boundary so cursors, activity and reply anchors agree.
// The caller performs any session mutations once, before entering this loop.
fn history_window(
    mut read: impl FnMut(u32) -> Result<Value, RemoteError>,
) -> Result<Value, RemoteError> {
    let mut limit = PAGE_SIZE;
    loop {
        let reply = Reply {
            jsonrpc: JSON_RPC.into(),
            id: Some(u64::MAX),
            body: ReplyBody::Success {
                result: read(limit)?,
            },
        };
        // Include JSON escaping and the longest possible request ID.
        let fits = write_frame(&mut io::sink(), &reply);
        if let (Ok(()), ReplyBody::Success { result }) = (fits, reply.body) {
            return Ok(result);
        }
        if limit == 1 {
            return Err(rpc_error(-32603, "Session history exceeds the frame limit"));
        }
        limit /= 2;
    }
}

fn encode(value: impl Serialize) -> Result<Value, RemoteError> {
    serde_json::to_value(value).map_err(|_| rpc_error(-32603, "Could not encode response"))
}

pub(crate) fn rpc_error(code: i32, message: &str) -> RemoteError {
    RemoteError {
        code,
        message: message.into(),
    }
}

pub(crate) fn store_error(error: &Error) -> RemoteError {
    match error {
        Error::GoalUnavailable => rpc_error(-32002, "Session is unavailable"),
        Error::InvalidInput("withdraw the image prompt and send a new one") => {
            rpc_error(-32602, "Withdraw the image prompt and send a new one.")
        }
        Error::IdempotencyConflict => rpc_error(-32003, "Message ID already has different content"),
        _ => {
            eprintln!("Session storage: {error}");
            rpc_error(-32603, "Session storage failed")
        }
    }
}

fn command_error(error: &rusqlite::Error) -> RemoteError {
    eprintln!("Rexy command ledger: {error}");
    rpc_error(-32603, "Command storage is unavailable.")
}

fn edit_error(error: &dyn std::error::Error) -> RemoteError {
    eprintln!("Rexy edit ledger: {error}");
    rpc_error(
        -32603,
        "The workspace edit could not be handled. Check the saved status before retrying.",
    )
}
