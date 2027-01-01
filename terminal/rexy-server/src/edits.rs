//! Review and apply exact workspace edits.

// The gateway records static failure codes. Include the failing position
// without retaining file contents or allocating a permanent error string.
macro_rules! indexed_codes {
    ($prefix:literal) => {
        indexed_codes!($prefix; 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31)
    };
    ($prefix:literal; $($index:literal)*) => { [$(concat!($prefix, $index)),*] };
}

mod changes;
pub(crate) mod implementation;
mod patch;
mod replace;
mod store;

use crate::workspace::{self, Apply, Image, Patch, Workspace};
use harness_runtime::gateway::{Capability, Gateway, Outcome, TurnContext, TurnTool};
use rexy_protocol::{EditState, EditSummary, WorkspaceMode};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use similar::TextDiff;
use std::{
    fmt::Write as _,
    fs::{File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
pub(crate) use store::pending_sessions;
use store::Ledger;

const PIN: Capability<'static> = Capability {
    name: "workspace.edit",
    version: "1",
};
const REPLACE_PIN: Capability<'static> = Capability {
    name: "workspace.replace",
    version: "1",
};
const PATCH_PIN: Capability<'static> = Capability {
    name: "workspace.apply_patch",
    version: "1",
};
pub(crate) const PINS: [Capability<'static>; 3] = [PIN, REPLACE_PIN, PATCH_PIN];

#[derive(Deserialize, serde::Serialize)]
#[serde(untagged)]
pub(super) enum Plan {
    Single(Patch),
    Group(Vec<Patch>),
}

impl Plan {
    fn files(&self) -> &[Patch] {
        match self {
            Self::Single(file) => std::slice::from_ref(file),
            Self::Group(files) => files,
        }
    }

    fn matches_base(&self, workspace: &Workspace) -> io::Result<bool> {
        for file in self.files() {
            let current =
                workspace.edit_preimage(&file.path, workspace::MAX_REPLACEMENT_FILE_BYTES)?;
            if current != file.before {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Writes only to an owned staging tree. Discard the snapshot on any error.
    fn apply_to_snapshot(&self, snapshot: &workspace::Snapshot) -> Result<(), crate::Failure> {
        let staging = Workspace::open(snapshot.path())?;
        if !self.matches_base(&staging)? {
            return Err("The proposed edit no longer matches the staged file.".into());
        }
        for (index, file) in self.files().iter().enumerate() {
            let ticket = format!("rexy-edit-command-preview-{index}");
            if staging.apply(file, &ticket)? != Apply::Applied {
                return Err("The proposed edit no longer matches the staged file.".into());
            }
        }
        Ok(())
    }

    fn label(&self) -> String {
        match self.files() {
            [file] => file.path.clone(),
            files => format!("{} files", files.len()),
        }
    }

    fn diff(&self) -> String {
        self.files().iter().map(diff).collect()
    }

    fn preview(&self) -> String {
        let files: Vec<_> = self.files().iter().map(diff).collect();
        if files.iter().map(String::len).sum::<usize>() <= 4096 {
            return files.concat();
        }

        // A byte prefix can end inside the first removal. Keep the original file
        // headers and one sample of each sign, without inventing line numbers.
        let mut preview = String::new();
        let mut added = false;
        let mut removed = false;
        for file in files {
            let mut lines = file.split_inclusive('\n');
            let headers = lines.by_ref().take(2).collect::<String>();
            let mut named = false;
            for line in lines {
                match line.as_bytes().first() {
                    Some(b'+') if !added => added = true,
                    Some(b'-') if !removed => removed = true,
                    _ => continue,
                }
                if !named {
                    preview.push_str(&headers);
                    named = true;
                }
                // At most two pairs of 512-byte paths and two 900-byte samples.
                let mut end = line.len().min(900);
                while !line.is_char_boundary(end) {
                    end -= 1;
                }
                preview.push_str("…\n");
                preview.push_str(&line[..end]);
                if end < line.len() {
                    preview.push_str("…\n");
                }
            }
            if added && removed {
                break;
            }
        }
        preview.push_str("… Open F3 for the full diff.");
        preview
    }
}

pub(crate) enum Revert {
    Prepared(i64),
    Unavailable,
    Changed(String),
    Limit,
    InvalidRequest,
}

const INVALID_REVISION: &str = "invalid_revision_use_64_lowercase_hex_from_workspace.read";
const PROPOSAL_ACTION: &str = "operator-sub-agent-proposal:";
const AUTO_PROPOSAL_ACTION: &str = "automatic-sub-agent-proposal:";

#[derive(Clone, Copy)]
pub(crate) enum ProposalDecision {
    Operator(bool),
    Automatic,
}

fn valid_revision(revision: &str) -> bool {
    revision.len() == 64
        && revision
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) struct Edits {
    ledger: Ledger,
    database: PathBuf,
    workspace: Arc<Workspace>,
    lock: PathBuf,
}

impl Edits {
    pub(crate) fn open(database: &Path, workspace: Arc<Workspace>) -> Result<Self, crate::Failure> {
        let stem = database
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or("Invalid session database name")?;
        let identity = stem.split_once('-').map_or(stem, |(_, digest)| digest);
        let lock = database.with_file_name(format!("workspace-{identity}.sqlite3-edit-lock"));
        let ledger = Ledger::open(&store::path(database))?;
        let edits = Self {
            ledger,
            database: database.to_owned(),
            workspace,
            lock,
        };
        if let Some(_lock) = edits.try_lock()? {
            edits.recover()?;
        }
        Ok(edits)
    }

    pub(crate) fn list(&self, session: &str) -> rusqlite::Result<Vec<EditSummary>> {
        self.ledger.list(session)
    }

    pub(crate) fn history(
        &self,
        session: &str,
        before: Option<i64>,
    ) -> rusqlite::Result<store::History> {
        store::history(&self.database, session, before)
    }

    pub(crate) fn task_list(
        &self,
        session: &str,
        source: i64,
        before: Option<i64>,
    ) -> rusqlite::Result<rexy_protocol::TaskEdits> {
        store::task_list(&self.database, session, source, before)
    }

    pub(crate) fn publish_output(
        &self,
        session: &str,
        action: &str,
        patch: &Patch,
    ) -> Result<EditState, crate::Failure> {
        let id = self
            .ledger
            .request(action, session, patch)?
            .ok_or("Edit request limit")?;
        let edit = self
            .ledger
            .get(session, id)?
            .ok_or("Missing output record")?;
        self.decide(session, id, &edit.digest, true)?;
        Ok(self
            .ledger
            .get(session, id)?
            .ok_or("Missing output record")?
            .state)
    }

    pub(crate) fn action_state(
        &self,
        session: &str,
        action: &str,
    ) -> rusqlite::Result<Option<(i64, EditState)>> {
        self.ledger.action_state(session, action)
    }

    pub(crate) fn applied_preview(
        &self,
        session: &str,
        action: &str,
    ) -> rusqlite::Result<Option<(i64, String)>> {
        let Some(id) = self.ledger.find_action(action)? else {
            return Ok(None);
        };
        Ok(self
            .ledger
            .get(session, id)?
            .filter(|edit| edit.state == EditState::Applied)
            .map(|edit| (id, edit.plan.preview())))
    }

    pub(crate) fn diff(&self, session: &str, id: i64) -> rusqlite::Result<Option<String>> {
        Ok(self
            .ledger
            .visible_edit(session, id)?
            .map(|edit| edit.plan.diff()))
    }

    /// Creates a new pending edit; never changes the original record or files.
    pub(crate) fn revert(
        &self,
        session: &str,
        id: i64,
        request: &str,
    ) -> Result<Revert, crate::Failure> {
        if request.len() != 32 || !request.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Ok(Revert::InvalidRequest);
        }
        let action = format!("user-revert-{session}-{id}-{request}");
        if let Some(existing) = self.ledger.find_action(&action)? {
            return Ok(Revert::Prepared(existing));
        }
        let Some(original) = self
            .ledger
            .visible_edit(session, id)?
            .filter(|edit| edit.state == EditState::Applied)
        else {
            return Ok(Revert::Unavailable);
        };
        let mut inverse = Vec::new();
        for patch in original.plan.files().iter().rev() {
            if self
                .workspace
                .edit_preimage(&patch.path, workspace::MAX_REPLACEMENT_FILE_BYTES)
                .ok()
                .as_ref()
                != Some(&patch.after)
            {
                return Ok(Revert::Changed(patch.path.clone()));
            }
            inverse.push(Patch {
                path: patch.path.clone(),
                before: patch.after.clone(),
                after: patch.before.clone(),
            });
        }
        let plan = Plan::Group(inverse);
        Ok(self
            .ledger
            .request_plan(&action, session, &plan)?
            .map_or(Revert::Limit, Revert::Prepared))
    }

    pub(crate) fn decide(
        &self,
        session: &str,
        id: i64,
        digest: &str,
        approve: bool,
    ) -> Result<bool, crate::Failure> {
        self.decide_in_mode(session, id, digest, approve, WorkspaceMode::Work)
    }

    fn review_base(&self) -> Value {
        crate::workspace_history::git::observe(self.workspace.path(), ".").unwrap_or(Value::Null)
    }

    fn same_checkout(&self, id: i64) -> Result<bool, crate::Failure> {
        let metadata = self.ledger.review_base(id)?;
        // Legacy proposals have no branch evidence. Require a fresh proposal in Git.
        let saved = serde_json::from_str::<Value>(metadata.as_deref().unwrap_or("null"))?;
        Ok(saved == self.review_base())
    }

    /// A read-only observation. Approval repeats the checks under the edit lock.
    pub(crate) fn check_base(
        &self,
        session: &str,
        id: i64,
        digest: &str,
    ) -> Result<Option<&'static str>, crate::Failure> {
        let Some(edit) = self.ledger.ordinary_edit(session, id)? else {
            return Ok(None);
        };
        if edit.state != EditState::Pending || edit.digest != digest {
            return Ok(None);
        }
        if !self.same_checkout(id)? {
            return Ok(Some("checkoutChanged"));
        }
        if !edit.plan.matches_base(&self.workspace)? {
            return Ok(Some("filesChanged"));
        }
        Ok(Some("current"))
    }

    pub(crate) fn decide_in_mode(
        &self,
        session: &str,
        id: i64,
        digest: &str,
        approve: bool,
        mode: WorkspaceMode,
    ) -> Result<bool, crate::Failure> {
        let Some(edit) = self
            .ledger
            .ordinary_edit(session, id)?
            .filter(|edit| edit.digest == digest)
        else {
            return Ok(false);
        };
        let Some(_lock) = self.try_lock()? else {
            return Err("Another workspace edit is being applied.".into());
        };
        self.recover()?;
        if approve
            && matches!(mode, WorkspaceMode::Review | WorkspaceMode::EditFiles)
            && edit.state == EditState::Pending
            && !self.same_checkout(id)?
        {
            return Ok(self.ledger.stale_review(session, id, digest)?);
        }
        self.decide_locked(session, &edit, approve)
    }

    fn proposal_record(
        &self,
        parent: &harness_store::ParentLink,
        child: (i64, i64),
        digest: &str,
    ) -> rusqlite::Result<(String, Option<store::Edit>)> {
        let (goal, attempt) = child;
        let key = format!(
            "{}:{}:{goal}:{attempt}:{digest}",
            parent.goal_id, parent.attempt
        );
        // Both decision paths share one result, including across restarts.
        for prefix in [AUTO_PROPOSAL_ACTION, PROPOSAL_ACTION] {
            if let Some(id) = self.ledger.find_action(&format!("{prefix}{key}"))? {
                return Ok((key, self.ledger.get(&parent.session, id)?));
            }
        }
        Ok((key, None))
    }

    pub(crate) fn proposal_state(
        &self,
        parent: &harness_store::ParentLink,
        child: (i64, i64),
        digest: &str,
    ) -> rusqlite::Result<EditState> {
        let (_, edit) = self.proposal_record(parent, child, digest)?;
        Ok(edit.map_or(EditState::Pending, |edit| edit.state))
    }

    /// Return the files actually changed, which can be a subset of the assignment.
    pub(crate) fn applied_proposal(
        &self,
        parent: &harness_store::ParentLink,
        child: (i64, i64),
        bytes: &[u8],
    ) -> rusqlite::Result<Option<(Option<i64>, String)>> {
        let (_, edit) = self.proposal_record(parent, child, &proposal_digest(bytes))?;
        Ok(edit
            .filter(|edit| edit.state == EditState::Applied)
            .map(|edit| {
                let id = edit
                    .action
                    .starts_with(AUTO_PROPOSAL_ACTION)
                    .then_some(edit.id);
                let files = edit
                    .plan
                    .files()
                    .iter()
                    .map(|file| escape_review_text(&file.path))
                    .collect::<Vec<_>>()
                    .join(" · ");
                (id, files)
            }))
    }

    /// Show conflicts even when a pending proposal predates the current server.
    /// The write path checks the same targets again under the edit lock.
    pub(crate) fn patch_state(
        &self,
        parent: &harness_store::ParentLink,
        child: (i64, i64),
        bytes: &[u8],
    ) -> Result<EditState, crate::Failure> {
        let state = self.proposal_state(parent, child, &proposal_digest(bytes))?;
        if state == EditState::Pending {
            let proposal: implementation::Proposal = serde_json::from_slice(bytes)?;
            if proposal.base.scoped && proposal.check_targets(&self.workspace).is_err() {
                return Ok(EditState::Stale);
            }
        }
        Ok(state)
    }

    /// Only call after authorizing the exact parent and sub-agent attempts.
    pub(crate) fn decide_proposal(
        &self,
        parent: &harness_store::ParentLink,
        child: (i64, i64),
        bytes: &[u8],
        digest: &str,
        decision: ProposalDecision,
    ) -> Result<Option<EditState>, crate::Failure> {
        let (prefix, approve) = match decision {
            ProposalDecision::Operator(approve) => (PROPOSAL_ACTION, approve),
            ProposalDecision::Automatic => (AUTO_PROPOSAL_ACTION, true),
        };
        let Some((proposal, _)) = implementation::Proposal::for_review(bytes) else {
            return Ok(None);
        };
        if proposal_digest(bytes) != digest {
            return Ok(None);
        }
        let Some(_lock) = self.try_lock()? else {
            return Err("Another workspace edit is being applied.".into());
        };
        self.recover()?;

        let session = &parent.session;
        let (key, existing) = self.proposal_record(parent, child, digest)?;
        if existing
            .as_ref()
            .is_none_or(|edit| edit.state == EditState::Pending)
            && approve
        {
            proposal.check_targets(&self.workspace)?;
        }
        let edit = if let Some(edit) = existing {
            edit
        } else {
            let id = self
                .ledger
                .request_plan(&format!("{prefix}{key}"), session, &proposal.plan)?
                .ok_or("Resolve pending edits before applying a sub-agent proposal.")?;
            self.ledger
                .get(session, id)?
                .ok_or("Missing proposal edit record")?
        };
        if !self.decide_locked(session, &edit, approve)? {
            return Ok(None);
        }
        Ok(self.ledger.get(session, edit.id)?.map(|edit| edit.state))
    }

    fn decide_locked(
        &self,
        session: &str,
        edit: &store::Edit,
        approve: bool,
    ) -> Result<bool, crate::Failure> {
        match self
            .ledger
            .decide(session, edit.id, &edit.digest, approve)?
        {
            None => Ok(false),
            Some(false) => Ok(true),
            Some(true) => {
                if approve {
                    let label = edit.plan.label();
                    let directory = Path::new(&label)
                        .parent()
                        .and_then(Path::to_str)
                        .filter(|value| !value.is_empty())
                        .unwrap_or(".");
                    if let Some(git) =
                        crate::workspace_history::git::observe(self.workspace.path(), directory)
                    {
                        if let Err(error) = self.ledger.observe_git(edit.id, &git) {
                            eprintln!("Could not record edit Git metadata: {error}");
                        }
                    }
                    let ticket = self.ledger.ticket(edit);
                    let result = self.apply(&edit.plan, &ticket);
                    self.settle(edit, result)?;
                }
                Ok(true)
            }
        }
    }

    /// Takes the edit lock, or returns `None` if another apply still holds it after a short wait.
    ///
    /// The wait covers brief holders such as a child process that inherited the lock's
    /// descriptor between fork and exec while another thread spawned a command.
    fn try_lock(&self) -> io::Result<Option<File>> {
        const PATIENCE: Duration = Duration::from_secs(1);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&self.lock)?;
        let deadline = Instant::now() + PATIENCE;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
    }

    fn recover(&self) -> rusqlite::Result<()> {
        for edit in self.ledger.unsettled()? {
            let result = self.recover_plan(&edit.plan, &self.ledger.ticket(&edit));
            self.settle(&edit, result)?;
        }
        Ok(())
    }

    fn settle(&self, edit: &store::Edit, result: io::Result<Apply>) -> rusqlite::Result<()> {
        match result {
            Ok(Apply::Applied) => self.ledger.finish(edit.id, "applied", None),
            Ok(Apply::Stale) => self.ledger.finish(edit.id, "stale", None),
            Ok(Apply::Interrupted(detail)) => {
                self.ledger.finish(edit.id, "interrupted", Some(&detail))
            }
            Err(error) => {
                eprintln!("Rexy edit #{}: {error}", edit.id);
                let recovered = self.recover_plan(&edit.plan, &self.ledger.ticket(edit));
                let detail = if let Ok(Apply::Interrupted(detail)) = recovered {
                    detail
                } else {
                    format!(
                        "Check {} and recovery directory {}.",
                        edit.plan.label(),
                        self.ledger.ticket(edit)
                    )
                };
                self.ledger.finish(edit.id, "interrupted", Some(&detail))
            }
        }
    }

    fn apply(&self, plan: &Plan, ticket: &str) -> io::Result<Apply> {
        let Plan::Group(files) = plan else {
            return self.workspace.apply(&plan.files()[0], ticket);
        };
        // Check all preimages under the workspace edit lock before touching any file.
        if !plan.matches_base(&self.workspace)? {
            return Ok(Apply::Stale);
        }
        for (index, file) in files.iter().enumerate() {
            let result = self.workspace.apply(file, &format!("{ticket}-{index}"));
            match result {
                Ok(Apply::Applied) => {}
                Ok(Apply::Stale) if index == 0 => return Ok(Apply::Stale),
                result => {
                    if let Err(error) = result {
                        eprintln!("Rexy patch at {}: {error}", file.path);
                    }
                    return self.recover_plan(plan, ticket);
                }
            }
        }
        Ok(Apply::Applied)
    }

    fn recover_plan(&self, plan: &Plan, ticket: &str) -> io::Result<Apply> {
        let Plan::Group(files) = plan else {
            return self.workspace.recover_edit(&plan.files()[0], ticket);
        };
        let mut details = Vec::new();
        for (index, file) in files.iter().enumerate() {
            let file_ticket = format!("{ticket}-{index}");
            match self.workspace.recover_edit(file, &file_ticket) {
                Ok(Apply::Interrupted(detail)) if detail.contains(&file_ticket) => {
                    details.push(detail);
                }
                Err(error) => details.push(format!("Could not recover {}: {error}", file.path)),
                _ => {}
            }
            if self.workspace.replacement_image(&file.path).ok().as_ref() != Some(&file.before) {
                details.push(format!("Inspect {} before retrying.", file.path));
            }
        }
        Ok(Apply::Interrupted(format!(
            "Patch interrupted. Completed file changes were retained. {}",
            details.join(" ")
        )))
    }
}

fn diff(patch: &Patch) -> String {
    let (a, b) = (
        patch.before.as_ref().map_or("", |file| file.text.as_str()),
        patch.after.as_ref().map_or("", |file| file.text.as_str()),
    );
    let before = patch
        .before
        .as_ref()
        .map_or_else(|| "/dev/null".to_owned(), |_| format!("a/{}", patch.path));
    let after = patch
        .after
        .as_ref()
        .map_or_else(|| "/dev/null".to_owned(), |_| format!("b/{}", patch.path));
    if a == b {
        return format!("--- {before}\n+++ {after}\n");
    }
    TextDiff::configure()
        .timeout(std::time::Duration::from_millis(150))
        .diff_lines(a, b)
        .unified_diff()
        .context_radius(3)
        .header(&before, &after)
        .to_string()
}

// Keep the escaped diff and its metadata comfortably within one RPC frame.
const MAX_PROPOSAL_BYTES: usize = 1024 * 1024;

/// Renders the immutable plan without creating an edit ledger entry.
pub(crate) fn inspect_proposal(bytes: &[u8]) -> Option<(String, String)> {
    let (_, diff) = implementation::Proposal::for_review(bytes)?;
    Some((proposal_digest(bytes), diff))
}

pub(crate) fn proposal_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn proposal_diff(file: &Patch) -> String {
    let display = |image: &Image| Image {
        text: escape_review_text(&image.text),
        executable: image.executable,
    };
    let visible = Patch {
        path: escape_review_text(&file.path),
        before: file.before.as_ref().map(display),
        after: file.after.as_ref().map(display),
    };
    let mode = |image: &Image| if image.executable { "100755" } else { "100644" };
    let modes = match (&file.before, &file.after) {
        (Some(before), Some(after)) if before.executable != after.executable => {
            format!("old mode {}\nnew mode {}\n", mode(before), mode(after))
        }
        (None, Some(after)) => format!("new file mode {}\n", mode(after)),
        (Some(before), None) => format!("deleted file mode {}\n", mode(before)),
        _ => String::new(),
    };
    modes + &diff(&visible)
}

fn escape_review_text(text: &str) -> String {
    let mut visible = String::new();
    for ch in text.chars() {
        match ch {
            '\\' => visible.push_str("\\\\"),
            '\n' | '\t' => visible.push(ch),
            ch if crate::review_character_is_hidden(ch) => {
                let _ = write!(visible, "\\u{{{:x}}}", u32::from(ch));
            }
            ch => visible.push(ch),
        }
    }
    visible
}

/// Applies a saved proposal only to the private command staging directory.
pub(crate) fn stage_edit(
    database: &Path,
    session: &str,
    edit_id: Option<i64>,
    snapshot: &workspace::Snapshot,
) -> Result<String, crate::Failure> {
    let Some(id) = edit_id else {
        return Ok(snapshot.stamp().into());
    };
    let ledger = Ledger::open(&store::path(database))?;
    let edit = ledger
        .ordinary_edit(session, id)?
        .filter(|edit| edit.state == rexy_protocol::EditState::Pending)
        .ok_or("The proposed edit is unavailable.")?;
    edit.plan.apply_to_snapshot(snapshot)?;
    let mut binding = Sha256::new();
    binding.update(b"rexy staged edit v1\0");
    binding.update(snapshot.stamp());
    binding.update(edit.digest);
    Ok(format!("{:x}", binding.finalize()))
}

pub(crate) fn validate_replacement(arguments: &Value) -> Result<(), &'static str> {
    replace::Arguments::parse(arguments).map(|_| ())
}

pub(crate) fn replacement_patch(
    workspace: &Workspace,
    arguments: &Value,
) -> Result<Patch, &'static str> {
    replace::Arguments::parse(arguments)?.patch(workspace)
}

pub(crate) fn register(
    gateway: &mut Gateway<'_>,
    database: &Path,
    workspace: &Arc<Workspace>,
) -> Result<(), crate::Failure> {
    for capability in PINS {
        gateway.register_turn_tool(Propose {
            edits: Edits::open(database, workspace.clone())?,
            capability,
        })?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    path: String,
    content: Option<String>,
    revision: Option<String>,
    preview: Option<bool>,
}

impl Arguments {
    fn parse(value: &Value) -> Result<Self, &'static str> {
        const INVALID: &str = "invalid_edit_arguments";
        if value.get("content").is_none() {
            return Err(INVALID);
        }
        let args: Self = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
        if !workspace::valid_path(&args.path)
            || args.path.chars().any(crate::review_character_is_hidden)
            || args
                .content
                .as_ref()
                .is_some_and(|text| !workspace::valid_text(text))
        {
            return Err(INVALID);
        }
        Ok(args)
    }
}

struct Propose {
    edits: Edits,
    capability: Capability<'static>,
}

impl Propose {
    fn prepare(
        &self,
        context: &TurnContext<'_>,
        arguments: &Value,
        review: bool,
    ) -> Result<i64, &'static str> {
        let base = review.then(|| self.edits.review_base());
        let plan = if self.capability == PATCH_PIN {
            let args = patch::Arguments::parse(arguments)?;
            if review {
                args.private_plan(&self.edits.workspace)?
            } else {
                args.plan(&self.edits.workspace)?
            }
        } else if self.capability == REPLACE_PIN {
            Plan::Single(replace::Arguments::parse(arguments)?.patch(&self.edits.workspace)?)
        } else {
            Plan::Single(self.whole_file_patch(arguments, review)?)
        };
        crate::implementation::patches::guard_write(
            context.store(),
            context.session,
            &self.edits,
            plan.files(),
        )?;
        let ledger = &self.edits.ledger;
        let request = match base {
            Some(base) => ledger.request_review(context.action_id, context.session, &plan, &base),
            None => ledger.request_plan(context.action_id, context.session, &plan),
        };
        request
            .map_err(|_| "edit_storage")?
            .ok_or("edit_request_limit")
    }

    fn whole_file_patch(&self, arguments: &Value, review: bool) -> Result<Patch, &'static str> {
        let args = Arguments::parse(arguments)?;
        let before = self
            .edits
            .workspace
            .edit_preimage(&args.path, workspace::MAX_EDIT_BYTES)
            .map_err(|_| "edit_file_unavailable")?;
        let revision = before
            .as_ref()
            .map(|file| workspace::text_revision(&file.text));
        if (review || args.preview == Some(false)) && args.revision != revision {
            return Err("edit_revision_changed");
        }
        let executable = before.as_ref().is_some_and(|file| file.executable);
        let after = args.content.map(|text| Image { text, executable });
        if before == after {
            return Err("edit_has_no_change");
        }
        Ok(Patch {
            path: args.path,
            before,
            after,
        })
    }
}

impl Propose {
    fn outcome(&self, session: &str, id: i64, review: bool) -> Outcome {
        match self.edits.ledger.get(session, id) {
            Ok(Some(edit)) => match edit.state {
                EditState::Pending if review => Outcome::Succeeded(json!({
                    "edit_id": id, "state": "pending", "approval_required": true,
                    "review_instructions": "Review the proposed diff in Changes. Only the operator can apply it."
                })),
                EditState::Pending => pending(id),
                EditState::Applied => Outcome::Succeeded(json!({
                    "edit_id": id, "state": "applied", "path": edit.plan.label(),
                    "approval_required": false,
                })),
                EditState::Stale => Outcome::Failed("edit_revision_changed"),
                EditState::Rejected => Outcome::Failed("edit_rejected"),
                EditState::Applying | EditState::Interrupted => {
                    Outcome::Unknown("edit_interrupted")
                }
            },
            Ok(None) => Outcome::Failed("edit_unavailable"),
            Err(_) => Outcome::Unknown("edit_storage"),
        }
    }
}

impl TurnTool for Propose {
    fn available_for(&self, store: &harness_store::Store, session: &str) -> bool {
        crate::mode::edits_allowed(store, session)
    }

    fn capability(&self) -> Capability<'_> {
        self.capability
    }

    fn description(&self) -> &'static str {
        if self.capability == PATCH_PIN {
            return patch::DESCRIPTION;
        }
        if self.capability == REPLACE_PIN {
            return "Replace exact passages in an existing UTF-8 workspace file. Read the relevant excerpt and pass its revision with either one expected_text and replacement, or an edits array of up to 32 {expected_text, replacement} entries applied in order to one file as one edit. Each expected_text must match exactly once in the text left by the earlier entries; otherwise the whole call fails and names the failing entry index, and nothing is changed. Set preview to false to apply now, or true for a requested preview. Files may be up to 256 KiB, with 16 KiB combined expected and replacement text across all entries.";
        }
        "Create, replace, or delete a UTF-8 workspace file up to 16 KiB. Missing parent directories are created only when a creation is applied. Pass full content or null to delete, and the revision from workspace.read for an existing file. Set preview to false to apply now, or true for a requested preview. Prefer workspace.replace for a local change."
    }

    fn argument_schema(&self) -> Value {
        if self.capability == PATCH_PIN {
            return patch::schema();
        }
        if self.capability == REPLACE_PIN {
            return json!({
                "type":"object","additionalProperties":false,
                "required":["path","revision","preview"],
                "properties": {
                    "path":{"type":"string"},
                    "revision":{"type":"string","pattern":"^[0-9a-f]{64}$"},
                    "expected_text":{"type":"string","minLength":1},
                    "replacement":{"type":"string"},
                    "edits":{
                        "type":"array","minItems":1,"maxItems":replace::MAX_ENTRIES,
                        "items":{
                            "type":"object","additionalProperties":false,
                            "required":["expected_text","replacement"],
                            "properties":{
                                "expected_text":{"type":"string","minLength":1},
                                "replacement":{"type":"string"}
                            }
                        }
                    },
                    "preview":{"type":"boolean"}
                }
            });
        }
        json!({
            "type":"object", "additionalProperties":false, "required":["path","content","preview"],
            "properties":{"path":{"type":"string"}, "content":{"type":["string","null"]},
                          "revision":{"type":["string","null"]}, "preview":{"type":"boolean"}}
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        if self.capability == PATCH_PIN {
            patch::Arguments::parse(arguments).map(|_| ())
        } else if self.capability == REPLACE_PIN {
            replace::Arguments::parse(arguments).map(|_| ())
        } else {
            Arguments::parse(arguments).map(|_| ())
        }
    }

    fn validation_hint(&self, arguments: &Value, code: &str) -> Option<String> {
        if self.capability != REPLACE_PIN || code != "invalid_replace_arguments" {
            return None;
        }
        let wrong_field = |entry: &Value| entry.get("replacement_text").is_some();
        let hint = "Remove replacement_text and supply a single replacement field.";
        if wrong_field(arguments) {
            return Some(hint.into());
        }
        let index = arguments["edits"]
            .as_array()?
            .iter()
            .position(wrong_field)?;
        Some(format!("Check edits[{index}]. {hint}"))
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let Ok(mode @ (WorkspaceMode::Review | WorkspaceMode::EditFiles | WorkspaceMode::Work)) =
            crate::mode::get(context.store(), context.session)
        else {
            return Outcome::Failed("turn_tool_unavailable");
        };
        let desktop = mode != WorkspaceMode::Work;
        let immediate = arguments.get("preview").and_then(Value::as_bool) == Some(false);
        if self.capability != PATCH_PIN
            && (desktop || immediate)
            && !arguments["path"]
                .as_str()
                .is_some_and(workspace::automatic_write_path)
        {
            return Outcome::Failed("edit_path_protected");
        }
        // A replay can observe a recorded proposal, never authorize it.
        match self.edits.ledger.find_action(context.action_id) {
            Ok(Some(id)) => return self.outcome(context.session, id, desktop),
            Err(_) => return Outcome::Failed("edit_storage"),
            Ok(None) => {}
        }
        let id = match self.prepare(context, arguments, desktop) {
            Ok(id) => id,
            Err(error) => return Outcome::Failed(error),
        };
        // A model-controlled preview flag cannot authorize a Review write.
        if mode != WorkspaceMode::Review && immediate && !context.pause_requested() {
            let Ok(Some(edit)) = self.edits.ledger.get(context.session, id) else {
                return Outcome::Unknown("edit_storage");
            };
            // Deleting a file, even as one part of a larger patch, needs
            // an explicit decision. Never apply only part of the group.
            if desktop && edit.plan.files().iter().any(|file| file.after.is_none()) {
                return self.outcome(context.session, id, true);
            }
            if self
                .edits
                .decide_in_mode(context.session, id, &edit.digest, true, mode)
                .is_err()
            {
                return Outcome::Unknown("edit_interrupted");
            }
        }
        self.outcome(context.session, id, desktop)
    }

    fn reconcile(&mut self, context: &TurnContext<'_>) -> Option<Outcome> {
        match self.edits.ledger.find_action(context.action_id) {
            Ok(Some(id)) => Some(self.outcome(
                context.session,
                id,
                !crate::mode::writable(context.store(), context.session),
            )),
            Ok(None) => Some(Outcome::Failed("edit_request_interrupted")),
            Err(_) => None,
        }
    }
}

fn pending(id: i64) -> Outcome {
    Outcome::Succeeded(json!({
        "edit_id": id,
        "approval_required": true,
        "review_instructions": "Open Review diff, or select the edit in F3 and press Enter. Press A in the diff to apply."
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_store::{Lease, Message, RunOutcome, Store, ToolPin, TurnActionIntent};
    use rexy_protocol::EditState;
    use std::fs;

    const EDIT_TOOL: ToolPin<'static> = ToolPin {
        name: "edit",
        version: "1",
    };

    fn task_edit_turn(
        history: &mut Store,
        session: &str,
        request: &str,
        now: i64,
    ) -> Result<(Lease, i64, i64), crate::Failure> {
        history.open_session(session, "owner")?;
        history.pin_session_tools(session, "owner", &[EDIT_TOOL])?;
        history.enqueue_owned(
            &Message {
                session,
                actor: "owner",
                id: request,
                payload: b"write a file",
            },
            now,
        )?;
        history.activate(session, now)?;
        let lease = history.claim_next(now, 100)?.ok_or("missing lease")?;
        history.import_inbox(&lease, now)?;
        let (source, _) = history
            .latest_user_message(session)?
            .ok_or("missing message")?;
        let previous = history
            .latest_model_turn(session)?
            .map_or(0, |turn| turn.source_through);
        let owner_source = history.model_delivery_owner_source(session, previous, source)?;
        assert_eq!(owner_source, Some(source));
        let input =
            history.begin_model_turn_for_owner_source(&lease, source, owner_source, b"{}", now)?;
        history.record_model_response(&lease, input, b"{}", false, now)?;
        Ok((lease, source, input))
    }

    fn record_task_edit(
        history: &mut Store,
        ledger: &store::Ledger,
        lease: &Lease,
        input: i64,
        action: &str,
        now: i64,
    ) -> Result<i64, crate::Failure> {
        history.begin_turn_action(
            lease,
            &TurnActionIntent {
                id: action,
                input_sequence: input,
                actor: "owner",
                capability: EDIT_TOOL,
                input: b"{}",
            },
            now,
        )?;
        let patch = Patch {
            path: "sample.txt".into(),
            before: None,
            after: Some(Image {
                text: "candidate".into(),
                executable: false,
            }),
        };
        let session = lease.session();
        let id = ledger
            .request(action, session, &patch)?
            .ok_or("missing edit")?;
        assert_eq!(ledger.request(action, session, &patch)?, Some(id));
        let edit = ledger.get(session, id)?.ok_or("missing edit")?;
        assert_eq!(ledger.decide(session, id, &edit.digest, false)?, Some(true));
        history.record_turn_action_outcome(
            lease,
            action,
            harness_store::ActionOutcome::Failed(b"rejected"),
            now,
        )?;
        Ok(id)
    }

    #[test]
    fn task_edit_pages_exclude_other_requests_sessions_and_unlinked_edits(
    ) -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let database = root.path().join("history.sqlite3");
        let mut history = Store::open(&database)?;
        let ledger = store::Ledger::open(&store::path(&database))?;
        let (lease, source, input) = task_edit_turn(&mut history, "main", "first", 1)?;
        let mut ids = Vec::new();
        for index in 0..34 {
            let action = format!("first-{index}");
            ids.push(record_task_edit(
                &mut history,
                &ledger,
                &lease,
                input,
                &action,
                2,
            )?);
        }
        history.finish_model_turn(&lease, input, false, 3)?;
        history.finish_run(&lease, RunOutcome::Succeeded, 3)?;

        let (lease, second, input) = task_edit_turn(&mut history, "main", "second", 4)?;
        let newer = record_task_edit(&mut history, &ledger, &lease, input, "second-0", 5)?;
        history.finish_model_turn(&lease, input, false, 6)?;
        history.finish_run(&lease, RunOutcome::Succeeded, 6)?;
        let (lease, foreign, input) = task_edit_turn(&mut history, "other", "third", 7)?;
        let other = record_task_edit(&mut history, &ledger, &lease, input, "third-0", 8)?;
        let unlinked = Patch {
            path: "old.txt".into(),
            before: None,
            after: None,
        };
        assert!(ledger.request("unlinked", "main", &unlinked)?.is_some());

        ids.reverse();
        let page = store::task_list(&database, "main", source, None)?;
        assert_eq!(
            page.edits.iter().map(|edit| edit.id).collect::<Vec<_>>(),
            ids[..32]
        );
        assert_eq!(page.before, Some(ids[31]));
        let tail = store::task_list(&database, "main", source, page.before)?;
        assert_eq!(
            tail.edits.iter().map(|edit| edit.id).collect::<Vec<_>>(),
            ids[32..]
        );
        assert_eq!(tail.before, None);

        assert_eq!(
            store::task_list(&database, "main", second, None)?.edits[0].id,
            newer
        );
        assert_eq!(
            store::task_list(&database, "other", foreign, None)?.edits[0].id,
            other
        );
        // Event sequences can repeat in different sessions; the session is part of the identity.
        assert_eq!(foreign, source);
        assert!(store::task_list(&database, "other", second, None)?
            .edits
            .is_empty());
        Ok(())
    }

    #[test]
    fn a_briefly_held_edit_lock_is_waited_for() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("project");
        fs::create_dir(&source)?;
        let database = root.path().join("workspace-fixture.sqlite3");
        let edits = Edits::open(&database, Arc::new(Workspace::open(&source)?))?;
        // Another holder of the lock file, such as a child process that briefly inherited
        // the descriptor between fork and exec, releases it shortly.
        let holder = OpenOptions::new().write(true).open(&edits.lock)?;
        holder.lock()?;
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            drop(holder);
        });
        let acquired = edits.try_lock()?;
        release.join().map_err(|_| "release thread failed")?;
        assert!(acquired.is_some());
        Ok(())
    }

    #[test]
    fn reopening_the_ledger_restores_an_interrupted_lift() -> Result<(), crate::Failure> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("project");
        fs::create_dir(&source)?;
        fs::write(source.join("sample.txt"), b"original")?;
        let database = root.path().join("workspace-fixture.sqlite3");
        let workspace = Arc::new(Workspace::open(&source)?);
        let edits = Edits::open(&database, workspace.clone())?;
        let patch = Patch {
            path: "sample.txt".into(),
            before: workspace.image("sample.txt")?,
            after: Some(Image {
                text: "candidate".into(),
                executable: false,
            }),
        };
        let id = edits
            .ledger
            .request("action", "session", &patch)?
            .ok_or("missing review")?;
        let edit = edits.ledger.get("session", id)?.ok_or("missing edit")?;
        assert_eq!(
            edits.ledger.decide("session", id, &edit.digest, true)?,
            Some(true)
        );
        let journal = source.join(edits.ledger.ticket(&edit));
        fs::create_dir(&journal)?;
        fs::write(journal.join("after"), b"candidate")?;
        fs::rename(source.join("sample.txt"), journal.join("before"))?;
        drop(edits);

        let edits = Edits::open(&database, workspace)?;
        assert_eq!(edits.list("session")?[0].state, EditState::Interrupted);
        assert_eq!(fs::read(source.join("sample.txt"))?, b"original");
        assert!(!journal.exists());
        Ok(())
    }
}
