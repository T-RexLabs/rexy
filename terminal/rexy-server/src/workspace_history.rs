mod deletion;
pub(crate) use deletion::delete_conversation;
pub(crate) mod git;
mod improvement;

use crate::{config::workspace_identity, Failure};
use harness_runtime::gateway::{
    Capability, ConcurrentRead, Outcome, ReadContext, TurnContext, TurnTool,
};
use harness_store::{Message, Store};
use rexy_protocol::{HistoryFinding, HistoryQuery, HistoryRecord, HistoryResults, HistorySource};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) const PIN: Capability<'static> = Capability {
    name: "workspace.search_history",
    version: "1",
};

pub(crate) const READ_PIN: Capability<'static> = Capability {
    name: "workspace.read_history",
    version: "1",
};

const RECORD_LIMIT: u32 = 512;
const RESULT_LIMIT: u32 = 8;
// Bound indexed excerpts across workspaces even when individual plans are long.
const INDEX_TEXT_BYTES: usize = 32 * 1024 * 1024;
const SEARCH_KINDS: [&str; 6] = [
    "event",
    "message",
    "model_output",
    "verification",
    "command",
    "edit",
];

#[derive(Clone)]
pub(crate) struct History {
    root: PathBuf,
    state: PathBuf,
    mode: &'static str,
}

struct Source {
    id: String,
    root: PathBuf,
    database: PathBuf,
}

/// Restrict the desktop reader to the same owner, modes and visible replies as
/// the chat UI. The caller supplies one indexed session, never a search term.
pub(crate) fn desktop_messages(
    project: &Path,
    state: &Path,
    session: &str,
    after: i64,
    offline: bool,
    library: bool,
    images_at: Option<i64>,
) -> Result<Value, Failure> {
    use harness_runtime::model::{Content, Response};
    let root = project.canonicalize()?;
    let history = History {
        root: root.clone(),
        state: state.into(),
        mode: if offline { "offline" } else { "workspace" },
    };
    let source = history
        .sources(Some(&workspace_identity(&root)))?
        .into_iter()
        .find(|source| source.root == root)
        .ok_or("Unknown project")?;
    let db = Connection::open_with_flags(&source.database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(250))?;
    let access: String = db.query_row(
        "SELECT p.value FROM sessions s JOIN session_preferences p ON p.session_id = s.id
         WHERE s.id = ?1 AND s.owner = ?2 AND p.name = 'rexy.workspace_mode'
           AND p.value IN ('plan','review','edit_files')",
        params![session, crate::app::ACTOR],
        |row| row.get(0),
    )?;
    // Fetch pixels only for an explicitly selected message in the validated session.
    if let Some(sequence) = images_at {
        let bytes: Vec<u8> = db.query_row(
            "SELECT p.bytes FROM events e
             JOIN message_images i ON i.inbox_ordinal = e.inbox_ordinal
             JOIN payloads p ON p.digest = i.payload_digest
             WHERE e.session_id = ?1 AND e.sequence = ?2 AND e.kind = 'message'",
            params![session, sequence],
            |row| row.get(0),
        )?;
        let images: Vec<String> = serde_json::from_slice(&bytes)?;
        crate::app::validate_images(&images).map_err(|_| "Invalid saved images")?;
        return Ok(json!(images));
    }
    let mut statement = db.prepare(
        "SELECT e.sequence, e.kind, p.bytes,
            CASE WHEN ?3 AND e.kind = 'message' THEN
            (SELECT json_array_length(CAST(img.bytes AS TEXT)) FROM message_images i
             JOIN payloads img ON img.digest = i.payload_digest WHERE i.inbox_ordinal = e.inbox_ordinal) END
         FROM events e
         JOIN payloads p ON p.digest = e.payload_digest
         WHERE e.session_id = ?1 AND e.sequence > ?2 AND e.kind IN ('message','model_output')
           AND NOT EXISTS (SELECT 1 FROM model_turns t WHERE t.session_id = e.session_id
                           AND t.output_sequence = e.sequence AND t.suppressed = 1)
         ORDER BY e.sequence",
    )?;
    let mut rows = statement.query(params![session, after, library])?;
    let mut events = Vec::new();
    let mut through = after;
    let mut more = false;
    let mut bytes = 0;
    while let Some(row) = rows.next()? {
        if events.len() >= 128 || bytes >= 512 * 1024 {
            more = true;
            break;
        }
        through = row.get(0)?;
        let payload: Vec<u8> = row.get(2)?;
        let (kind, text) = if row.get::<_, String>(1)? == "message" {
            ("user", String::from_utf8(payload)?)
        } else {
            match serde_json::from_slice::<Response>(&payload)?.content {
                Content::Reply { text } | Content::Waiting { text, .. } => ("assistant", text),
                _ => continue,
            }
        };
        bytes += text.len();
        let image_count: Option<i64> = row.get(3)?;
        if library && image_count.is_none() {
            let marker = if kind == "user" {
                "Attached file: "
            } else {
                "```"
            };
            if !text.contains(marker) {
                continue;
            }
        }
        let mut event = json!({"sequence":through,"kind":kind,"text":text});
        if let Some(count) = image_count {
            event["imageCount"] = json!(count);
        }
        events.push(event);
    }
    let pending = !library
        && crate::edits::pending_sessions(&source.database)?
            .iter()
            .any(|id| id == session);
    Ok(json!({"mode":access,"through":through,"more":more,"events":events,"pending":pending}))
}

/// Return only routing information to the local desktop. Never load a provider,
/// follow a provider directory link or expose titles, prompts or edit contents.
pub(crate) fn desktop_pending(worktree: &Path, sessions: &Path) -> Result<Value, Failure> {
    let root = worktree.canonicalize()?;
    let mut states = Vec::new();
    if sessions.join("history/workspaces.sqlite3").try_exists()? {
        states.push(sessions.to_owned());
    }
    for entry in std::fs::read_dir(sessions)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && entry
                .path()
                .join("history/workspaces.sqlite3")
                .try_exists()?
        {
            states.push(entry.path());
        }
    }

    if states.is_empty() {
        return Err("Missing desktop history catalog".into());
    }
    states.sort();
    let mut routes = Vec::new();
    for state in states {
        let connection = state.strip_prefix(sessions)?.file_name();
        for mode in ["offline", "workspace"] {
            let history = History {
                root: root.clone(),
                state: state.clone(),
                mode,
            };
            for source in history.sources(None)? {
                for session in crate::edits::pending_sessions(&source.database)? {
                    routes.push(json!({
                        "project": source.root.to_str().ok_or("Invalid project path")?,
                        "connection": connection.map(|name| name.to_str().ok_or("Invalid provider name")).transpose()?,
                        "offline": mode == "offline",
                        "session": session,
                    }));
                }
            }
        }
    }
    Ok(Value::Array(routes))
}

impl History {
    pub(crate) fn register(root: &Path, database: &Path, offline: bool) -> Result<Self, Failure> {
        let mode = if offline { "offline" } else { "workspace" };
        let state = database.parent().ok_or("Missing history state directory")?;
        std::fs::create_dir_all(state.join("history"))?;
        let service = Self {
            root: root.into(),
            state: state.into(),
            mode,
        };
        let connection = service.catalog()?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS workspaces (
                 mode TEXT NOT NULL, id TEXT NOT NULL, root BLOB NOT NULL,
                 PRIMARY KEY (mode, id)
             ) STRICT;",
        )?;
        connection.execute(
            "INSERT OR IGNORE INTO workspaces VALUES (?1, ?2, ?3)",
            params![mode, workspace_identity(root), encode_path(root)],
        )?;
        Ok(service)
    }

    fn catalog(&self) -> rusqlite::Result<Connection> {
        let connection = Connection::open(self.state.join("history").join("workspaces.sqlite3"))?;
        connection.busy_timeout(Duration::from_millis(250))?;
        Ok(connection)
    }

    fn sources(&self, id: Option<&str>) -> Result<Vec<Source>, Failure> {
        let connection = Connection::open_with_flags(
            self.state.join("history/workspaces.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        connection.busy_timeout(Duration::from_millis(250))?;
        let mut query = connection.prepare(
            "SELECT id, root FROM workspaces WHERE mode = ?1 AND (?2 IS NULL OR id = ?2) ORDER BY id"
        )?;
        let sources = query.query_map(params![self.mode, id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        let mut visible = Vec::new();
        for source in sources {
            let (id, bytes) = source?;
            let Some(root) = decode_path(&bytes) else {
                continue;
            };
            if !root.starts_with(&self.root)
                || !root.canonicalize().is_ok_and(|actual| actual == root)
                || workspace_identity(&root) != id
            {
                continue;
            }
            let database = self.state.join(format!("{}-{id}.sqlite3", self.mode));
            visible.push(Source { id, root, database });
        }
        Ok(visible)
    }

    pub(crate) fn search(
        &self,
        actor: &str,
        query: &HistoryQuery,
    ) -> Result<HistoryResults, Failure> {
        self.search_matching(actor, query, |_| true)
    }

    fn search_matching(
        &self,
        actor: &str,
        query: &HistoryQuery,
        include: impl Fn(&HistoryFinding) -> bool,
    ) -> Result<HistoryResults, Failure> {
        let expression =
            expression(&query.query).ok_or("Enter a search query of up to 256 bytes.")?;
        let mut projection = Connection::open_in_memory()?;
        projection.execute_batch(
            "CREATE VIRTUAL TABLE history USING fts5(text, refs, record UNINDEXED, at_ms UNINDEXED);"
        )?;
        let mut partial = false;
        let mut sources = self.sources(None)?;
        sources.sort_by_key(|source| source.root != self.root);
        partial |= sources.len() > 32;

        // Build one FTS index per search. The source databases stay read-only.
        let batch = projection.transaction()?;
        let mut insert = batch.prepare("INSERT INTO history VALUES (?1, ?2, ?3, ?4)")?;
        let mut records = Vec::new();
        let mut remaining = INDEX_TEXT_BYTES;
        let request = ReadRecords {
            actor,
            session: query.session.as_deref(),
            record: None,
            kind: query.kind.as_deref(),
        };
        'sources: for source in sources.into_iter().take(32) {
            for &kind in request.search_kinds() {
                if let Ok(findings) = self.records(&source, &request, kind) {
                    partial |= findings.len() >= RECORD_LIMIT as usize;
                    for finding in findings {
                        if matches_repository(query, &finding) && include(&finding) {
                            if records.len() == 8_192 || finding.excerpt.len() > remaining {
                                partial = true;
                                break 'sources;
                            }
                            remaining -= finding.excerpt.len();
                            let references = format!(
                                "{} {} {} {} {}",
                                finding.source.workspace,
                                finding.source.session,
                                finding.source.record,
                                finding.workspace_path,
                                finding.git.as_ref().map_or(String::new(), Value::to_string)
                            );
                            insert.execute(params![
                                finding.excerpt,
                                references,
                                u32::try_from(records.len())?,
                                finding.at_ms
                            ])?;
                            records.push(Some(finding));
                        }
                    }
                } else {
                    partial = true;
                }
            }
        }

        drop(insert);
        batch.commit()?;

        let mut statement = projection.prepare(
            "SELECT record, snippet(history, 0, '', '', ' … ', 28) FROM history WHERE history MATCH ?1
             ORDER BY CASE WHEN instr(lower(refs), lower(?2)) > 0 THEN 0 WHEN instr(lower(text), lower(?2)) > 0 THEN 1 ELSE 2 END, rank, at_ms DESC, rowid
             LIMIT ?3"
        )?;
        let selected = statement.query_map(
            params![expression, query.query.trim(), RESULT_LIMIT],
            |row| Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?)),
        )?;
        let mut findings = Vec::new();
        for index in selected {
            let (index, matching_excerpt) = index?;
            if let Some(mut finding) = records.get_mut(index as usize).and_then(Option::take) {
                finding.reason = if finding
                    .excerpt
                    .to_lowercase()
                    .contains(&query.query.trim().to_lowercase())
                {
                    "Exact text match".into()
                } else {
                    "Matching search terms".into()
                };
                finding.excerpt = excerpt(&matching_excerpt, 320);
                findings.push(finding);
            }
        }
        Ok(HistoryResults { findings, partial })
    }

    pub(crate) fn read(
        &self,
        actor: &str,
        reference: &HistorySource,
    ) -> Result<Option<HistoryFinding>, Failure> {
        let Some(source) = self.sources(Some(&reference.workspace))?.pop() else {
            return Ok(None);
        };
        let request = ReadRecords {
            actor,
            session: Some(&reference.session),
            record: Some(reference.record),
            kind: None,
        };
        Ok(self
            .records(&source, &request, reference.kind)?
            .pop()
            .map(|mut finding| {
                finding.excerpt = excerpt(&finding.excerpt, 1_000);
                finding
            }))
    }

    pub(crate) fn send(
        store: &mut Store,
        session: &str,
        actor: &str,
        finding: &HistoryFinding,
        sender: &str,
    ) -> Result<bool, Failure> {
        let reference = serde_json::to_string(&finding.source)?;
        let key = format!("finding:{reference}");
        let payload = serde_json::to_vec(&json!({"sender": sender, "finding": finding}))?;
        Ok(store.enqueue_finding(
            &Message {
                session,
                actor,
                id: &key,
                payload: &payload,
            },
            crate::now_ms(),
        )?)
    }

    fn records(
        &self,
        source: &Source,
        request: &ReadRecords<'_>,
        kind: HistoryRecord,
    ) -> Result<Vec<HistoryFinding>, Failure> {
        let extension = match kind {
            HistoryRecord::Event => None,
            HistoryRecord::Command => Some("sqlite3-commands"),
            HistoryRecord::Edit => Some("sqlite3-edits"),
        };
        let connection =
            Connection::open_with_flags(&source.database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_millis(250))?;
        if let Some(extension) = extension {
            let path = source.database.with_extension(extension);
            if !path.is_file() {
                return Ok(Vec::new());
            }
            connection.execute(
                "ATTACH DATABASE ?1 AS ledger",
                [path.to_string_lossy().as_ref()],
            )?;
        }

        let mut statement = connection.prepare(&request.sql(kind))?;
        let path = source.root.strip_prefix(&self.root)?.to_string_lossy();
        let workspace_path = if path.is_empty() { "." } else { &path };
        let rows = statement.query_map(request.params(), |row| {
            let git: Option<String> = row.get(5)?;
            let command: Option<String> = row.get(7)?;
            let text = row.get_ref(4)?.as_bytes()?;
            let text = String::from_utf8_lossy(text);
            Ok(HistoryFinding {
                source: HistorySource {
                    workspace: source.id.clone(),
                    session: row.get(0)?,
                    record: row.get(1)?,
                    kind,
                },
                workspace_path: workspace_path.to_owned(),
                at_ms: row.get(2)?,
                kind: row.get(3)?,
                excerpt: text.into_owned(),
                reason: "Recorded workspace history".into(),
                git: git.and_then(|value| serde_json::from_str(&value).ok()),
                snapshot: row.get(6)?,
                command: command.and_then(|value| serde_json::from_str(&value).ok()),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

struct ReadRecords<'a> {
    actor: &'a str,
    session: Option<&'a str>,
    record: Option<i64>,
    kind: Option<&'a str>,
}

impl ReadRecords<'_> {
    fn search_kinds(&self) -> &'static [HistoryRecord] {
        use HistoryRecord::{Command, Edit, Event};
        match self.kind {
            None => &[Event, Command, Edit],
            Some("event" | "message" | "model_output" | "verification") => &[Event],
            Some("command") => &[Command],
            Some("edit") => &[Edit],
            Some(_) => &[],
        }
    }

    fn params(&self) -> [&dyn rusqlite::ToSql; 5] {
        [
            &self.actor,
            &self.session,
            &self.record,
            &self.kind,
            &RECORD_LIMIT,
        ]
    }

    fn sql(&self, kind: HistoryRecord) -> String {
        let (select, by_id, order) = match kind {
            HistoryRecord::Event => (EVENTS, " AND e.sequence = ?3", "e.at_ms DESC, e.rowid DESC"),
            HistoryRecord::Command => (COMMANDS, " AND c.id = ?3", "c.resolved_at DESC, c.id DESC"),
            HistoryRecord::Edit => (EDITS, " AND e.id = ?3", "e.resolved_at DESC, e.id DESC"),
        };
        // SQLite can seek through the session join when the filter is a direct equality.
        let session = if self.session.is_some() {
            " AND s.id = ?2"
        } else {
            ""
        };
        let record = if self.record.is_some() { by_id } else { "" };
        // An equality predicate lets SQLite select a partial index for the requested kind.
        let filter = match (kind, self.kind) {
            (HistoryRecord::Event, Some("verification")) => " AND e.kind = 'verification'",
            (HistoryRecord::Event, Some("message" | "model_output")) => " AND e.kind = ?4",
            _ => "",
        };
        format!("{select}{session}{record}{filter} ORDER BY {order} LIMIT ?5")
    }
}

const EVENTS: &str = "
    SELECT e.session_id, e.sequence, e.at_ms, e.kind,
           substr(CASE e.kind
             WHEN 'model_output' THEN COALESCE(json_extract(CAST(p.bytes AS TEXT), '$.content.text'), '')
             ELSE CAST(p.bytes AS TEXT) END, 1, 16384) AS excerpt,
           NULL, NULL, NULL
    FROM events e JOIN sessions s ON s.id = e.session_id JOIN payloads p ON p.digest = e.payload_digest
    WHERE s.owner = ?1
      AND e.kind IN ('message', 'model_output', 'verification')
      AND NOT EXISTS (SELECT 1 FROM model_turns t WHERE t.session_id = e.session_id
                      AND t.output_sequence = e.sequence AND t.suppressed = 1)
      AND (?3 IS NOT NULL OR trim(excerpt, char(9,10,11,12,13,32)) <> '')";

const EDITS: &str = "
    SELECT e.session, e.id, e.resolved_at, 'edit',
           e.path || ' ' || e.state || ' ' || COALESCE(e.detail, ''),
           g.metadata, e.digest, NULL
    FROM ledger.edits e JOIN sessions s ON s.id = e.session
    LEFT JOIN ledger.edit_git g ON g.edit = e.id
    WHERE s.owner = ?1 AND e.resolved_at IS NOT NULL";

const COMMANDS: &str = "
    SELECT c.session, c.id, c.resolved_at, 'command',
           c.argv || ' in ' || c.directory || ' ' || c.state || ' ' ||
           COALESCE(json_extract(c.output, '$.exit_code'), '') || ' ' ||
           COALESCE(json_extract(c.output, '$.detail'), '') || ' ' ||
           COALESCE(substr(json_extract(c.output, '$.stderr'), 1, 1024), ''),
           g.metadata, c.snapshot, json_object('argv', json(c.argv), 'directory', c.directory,
              'policy', c.policy, 'signature', o.signature, 'guidance', o.guidance)
    FROM ledger.commands c JOIN sessions s ON s.id = c.session
    LEFT JOIN ledger.command_git g ON g.command = c.id
    LEFT JOIN ledger.command_observations o ON o.command = c.id
    WHERE s.owner = ?1 AND c.state IN ('succeeded', 'failed') AND c.resolved_at IS NOT NULL";

fn matches_repository(query: &HistoryQuery, finding: &HistoryFinding) -> bool {
    query.repository.as_ref().is_none_or(|repository| {
        finding.git.as_ref().is_some_and(|git| {
            git["repository"] == *repository
                || git["root"] == *repository
                || format!(
                    "{}/{}",
                    finding.workspace_path,
                    git["root"].as_str().unwrap_or_default()
                ) == *repository
        })
    })
}

fn expression(text: &str) -> Option<String> {
    if text.len() > 256 {
        return None;
    }
    let terms: Vec<_> = text
        .split_whitespace()
        .filter(|part| part.chars().any(char::is_alphanumeric))
        .map(|part| format!("\"{}\"", part.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" AND "))
}

fn excerpt(text: &str, limit: usize) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(limit)
        .collect()
}

#[cfg(unix)]
fn encode_path(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
fn decode_path(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    (!bytes.contains(&0)).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn encode_path(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn decode_path(bytes: &[u8]) -> Option<PathBuf> {
    std::str::from_utf8(bytes).ok().map(PathBuf::from)
}

impl TurnTool for History {
    fn capability(&self) -> Capability<'_> {
        PIN
    }

    fn description(&self) -> &'static str {
        "Search workspace history by literal terms. Returns up to 8 results. Use kind event for messages, replies and verification. Verify saved findings before acting."
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object","required":["query"],"additionalProperties":false,"properties":{
            "query":{"type":"string","maxLength":256},"repository":{"type":"string"},
            "session":{"type":"string"},"kind":{"type":"string","enum":SEARCH_KINDS}
        }})
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        let query: HistoryQuery =
            serde_json::from_value(arguments.clone()).map_err(|_| "invalid_history_query")?;
        if invalid_kind(arguments) {
            return Err("invalid_history_query");
        }
        expression(&query.query)
            .ok_or("invalid_history_query")
            .map(|_| ())
    }

    fn validation_hint(&self, arguments: &Value, code: &str) -> Option<String> {
        if code != "invalid_history_query" {
            return None;
        }
        if arguments.get("limit").is_some() {
            return Some(format!(
                "Remove limit. History search returns up to {RESULT_LIMIT} results."
            ));
        }
        invalid_kind(arguments)
            .then(|| format!("Omit kind or use one of {}.", SEARCH_KINDS.join(", ")))
    }

    fn concurrent_read(&self) -> Option<&dyn ConcurrentRead> {
        Some(self)
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        context.run_read(self, arguments)
    }
}

fn invalid_kind(arguments: &Value) -> bool {
    arguments.get("kind").is_some_and(|value| {
        !value.is_null()
            && value
                .as_str()
                .is_none_or(|kind| !SEARCH_KINDS.contains(&kind))
    })
}

impl ConcurrentRead for History {
    fn execute_read(&self, context: &ReadContext<'_>, arguments: &Value) -> Outcome {
        let Ok(query) = serde_json::from_value(arguments.clone()) else {
            return Outcome::Failed("invalid_history_query");
        };
        self.search(context.actor, &query)
            .and_then(|found| Ok(serde_json::to_value(&found)?))
            .map_or(
                Outcome::Failed("workspace_history_unavailable"),
                Outcome::Succeeded,
            )
    }
}

pub(crate) struct ReadHistory(pub(crate) History);

impl TurnTool for ReadHistory {
    fn capability(&self) -> Capability<'_> {
        READ_PIN
    }

    fn description(&self) -> &'static str {
        "Read the saved excerpt and provenance for a source returned by workspace.search_history."
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object","required":["workspace","session","record","kind"],"additionalProperties":false,
        "properties":{
            "workspace":{"type":"string"},"session":{"type":"string"},"record":{"type":"integer"},
            "kind":{"type":"string","enum":["event","command","edit"]}
        }})
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        serde_json::from_value::<HistorySource>(arguments.clone())
            .map(|_| ())
            .map_err(|_| "invalid_history_source")
    }

    fn concurrent_read(&self) -> Option<&dyn ConcurrentRead> {
        Some(self)
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        context.run_read(self, arguments)
    }
}

impl ConcurrentRead for ReadHistory {
    fn execute_read(&self, context: &ReadContext<'_>, arguments: &Value) -> Outcome {
        let Ok(reference) = serde_json::from_value(arguments.clone()) else {
            return Outcome::Failed("invalid_history_source");
        };
        match self.0.read(context.actor, &reference) {
            Ok(Some(finding)) => Outcome::Succeeded(json!(finding)),
            _ => Outcome::Failed("history_source_unavailable"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_reader_requires_the_registered_owner_mode_and_connection() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let database = root.join(format!("offline-{}.sqlite3", workspace_identity(&root)));
        History::register(&root, &database, true)?;
        let mut store = Store::open(&database)?;
        let actor = crate::app::ACTOR;
        store.open_session("chat", actor)?;
        store.open_session("other", "someone")?;
        store.set_session_preference("other", "someone", "rexy.workspace_mode", "plan")?;
        let read = |id, offline| desktop_messages(&root, &root, id, 0, offline, false, None);
        assert!(read("chat", true).is_err());
        assert!(read("other", true).is_err());
        store.set_session_preference("chat", actor, "rexy.workspace_mode", "plan")?;
        assert!(read("chat", false).is_err());
        assert_eq!(read("chat", true)?["events"], json!([]));
        let images = vec!["data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".to_owned()];
        store.enqueue_owned_with_images(
            &Message {
                session: "chat",
                actor,
                id: "image",
                payload: b"[Image #1]",
            },
            1,
            false,
            &images,
        )?;
        store.activate("chat", 1)?;
        let lease = store.claim_next(1, 100)?.ok_or("missing lease")?;
        store.import_inbox(&lease, 2)?;
        let (sequence, _) = store
            .latest_user_message("chat")?
            .ok_or("missing message")?;
        assert!(read("chat", true)?["events"][0].get("imageCount").is_none());
        let page = desktop_messages(&root, &root, "chat", 0, true, true, None)?;
        assert_eq!(page["events"][0]["imageCount"], 1);
        assert!(!page.to_string().contains("base64"));
        let pixels = |id, seq| desktop_messages(&root, &root, id, 0, true, false, Some(seq));
        assert_eq!(pixels("chat", sequence)?, json!(images));
        assert!(pixels("other", sequence).is_err());
        assert!(pixels("chat", sequence + 1).is_err());
        assert!(!root
            .join(format!("workspace-{}.sqlite3", workspace_identity(&root)))
            .exists());
        Ok(())
    }

    #[test]
    fn history_tool_accepts_source_kinds_and_explains_unknown_filters() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let history = History::register(dir.path(), &dir.path().join("offline.sqlite3"), true)?;
        for kind in SEARCH_KINDS {
            history.validate(&json!({"query":"migration","kind":kind}))?;
        }
        let invalid = json!({"query":"migration","kind":"reply"});
        let code = history
            .validate(&invalid)
            .err()
            .ok_or("accepted unknown kind")?;
        assert_eq!(code, "invalid_history_query");
        assert!(history
            .validation_hint(&invalid, code)
            .is_some_and(|hint| hint.contains("model_output")));
        Ok(())
    }

    #[test]
    fn event_search_ignores_an_unreadable_command_ledger() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let database = root.join(format!("offline-{}.sqlite3", workspace_identity(&root)));
        let history = History::register(&root, &database, true)?;
        let mut store = Store::open(&database)?;
        store.open_session("main", "owner")?;
        for id in ["first", "second"] {
            store.enqueue_owned(
                &Message {
                    session: "main",
                    actor: "owner",
                    id,
                    payload: b"migration notes",
                },
                1,
            )?;
        }
        store.activate("main", 1)?;
        let lease = store.claim_next(1, 100)?.ok_or("missing lease")?;
        assert_eq!(store.import_inbox(&lease, 2)?, 2);
        let (last, _) = store
            .latest_user_message("main")?
            .ok_or("missing message")?;
        drop(store);
        std::fs::write(
            database.with_extension("sqlite3-commands"),
            b"broken ledger",
        )?;

        let mut query = HistoryQuery {
            query: "migration".into(),
            repository: None,
            session: None,
            kind: Some("event".into()),
        };
        let events = history.search("owner", &query)?;
        assert!(!events.partial);
        assert_eq!(events.findings.len(), 2);
        assert_eq!(events.findings[0].source.record, last);
        assert_eq!(events.findings[1].source.record, last - 1);
        query.kind = Some("command".into());
        assert!(history.search("owner", &query)?.partial);
        query.kind = None;
        let combined = history.search("owner", &query)?;
        assert!(combined.partial);
        assert_eq!(json!(combined.findings), json!(events.findings));
        Ok(())
    }

    #[test]
    fn verification_search_skips_newer_messages() -> Result<(), Failure> {
        use rusqlite::StatementStatus;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("history.sqlite3");
        Store::open(&path)?.open_session("main", "owner")?;
        let db = Connection::open(path)?;
        db.execute_batch(
            "INSERT INTO payload_records(digest, bytes) VALUES ('data', x'6869');
             INSERT INTO runs(id, session_id, token, started_at_ms, expires_at_ms, ended_at_ms, status)
                 VALUES (1, 'main', 'token', 1, 100, 90, 'succeeded');
             INSERT INTO events(session_id, sequence, schema_version, run_id, kind, at_ms, payload_digest)
                 VALUES ('main', 1, 1, 1, 'verification', 1, 'data'),
                        ('main', 2, 1, 1, 'verification', 1, 'data');",
        )?;

        let search = |session| -> Result<i32, Failure> {
            let request = ReadRecords {
                actor: "owner",
                session,
                record: None,
                kind: Some("verification"),
            };
            let mut statement = db.prepare(&request.sql(HistoryRecord::Event))?;
            let records = statement
                .query(request.params())?
                .mapped(|row| row.get::<_, i64>(1))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(records, [2, 1]);
            Ok(statement.get_status(StatementStatus::VmStep))
        };
        let scopes = [None, Some("main")];
        let before = scopes.map(search);
        db.execute_batch(
            "WITH RECURSIVE n(i) AS (VALUES(3) UNION ALL SELECT i+1 FROM n WHERE i < 2050)
             INSERT INTO events(session_id, sequence, schema_version, run_id, kind, at_ms, payload_digest)
                 SELECT 'main', i, 1, 1, 'message', i, 'data' FROM n;",
        )?;
        for (scope, steps) in scopes.into_iter().zip(before) {
            let after = search(scope)?;
            assert!(after <= steps? + 100, "{scope:?} used {after} steps");
        }
        Ok(())
    }

    #[test]
    fn scoped_event_queries_do_not_scan_unrelated_history() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let database = dir.path().join("history.sqlite3");
        let mut store = Store::open(&database)?;
        for session in ["main", "other"] {
            store.open_session(session, "owner")?;
            for index in 1..=2 {
                store.enqueue_owned(
                    &Message {
                        session,
                        actor: "owner",
                        id: &format!("{session}-{index}"),
                        payload: b"migration",
                    },
                    1,
                )?;
            }
            store.activate(session, 1)?;
            let lease = store.claim_next(1, 100)?.ok_or("missing lease")?;
            assert_eq!(store.import_inbox(&lease, 2)?, 2);
        }
        let (last, _) = store.latest_user_message("main")?.ok_or("missing prompt")?;
        drop(store);

        let connection = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        for (record, expected) in [(Some(last), vec![last]), (None, vec![last, last - 1])] {
            let request = ReadRecords {
                actor: "owner",
                session: Some("main"),
                record,
                kind: None,
            };
            let mut statement = connection.prepare(&request.sql(HistoryRecord::Event))?;
            let sequences = statement
                .query(request.params())?
                .mapped(|row| row.get::<_, i64>(1))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(sequences, expected);
            assert_eq!(
                statement.get_status(rusqlite::StatementStatus::FullscanStep),
                0,
                "full scan for record {record:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn tool_turns_do_not_hide_searchable_events() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let database = root.join(format!("offline-{}.sqlite3", workspace_identity(&root)));
        let history = History::register(&root, &database, true)?;
        let mut store = Store::open(&database)?;
        store.open_session("main", "owner")?;
        store.enqueue_owned(
            &Message {
                session: "main",
                actor: "owner",
                id: "request",
                payload: b"Include migration",
            },
            1,
        )?;
        store.activate("main", 1)?;
        let lease = store.claim_next(1, 100)?.ok_or("missing lease")?;
        store.import_inbox(&lease, 2)?;
        let (source, _) = store
            .latest_user_message("main")?
            .ok_or("missing message")?;
        for i in 0..=RECORD_LIMIT {
            let response = match i {
                0 => {
                    json!({"finish":"reply","text":format!("Check {}migration", "step ".repeat(2400))})
                }
                1 => json!({"finish":"reply","text":" \t\n"}),
                _ => json!({"finish":"turn_tools","calls":[{"name":"migration"}]}),
            };
            let input = store.begin_model_turn(&lease, source, b"{}", 3)?;
            let bytes = serde_json::to_vec(&json!({"content":response}))?;
            store.record_model_response(&lease, input, &bytes, false, 4)?;
            store.finish_model_turn(&lease, input, true, 5)?;
        }
        let input = store.begin_model_turn(&lease, source, b"{}", 6)?;
        let hidden = store.record_superseded_reply(
            &lease,
            input,
            br#"{"content":{"finish":"reply","text":"Hidden migration"}}"#,
            7,
            None,
        )?;
        drop(store);

        let mut reference = HistorySource {
            workspace: workspace_identity(&root),
            session: "main".into(),
            record: hidden,
            kind: HistoryRecord::Event,
        };
        assert!(history.read("owner", &reference)?.is_none());
        reference.record = source;
        assert!(history.read("other", &reference)?.is_none());
        assert_eq!(
            history
                .read("owner", &reference)?
                .ok_or("lost prompt")?
                .excerpt,
            "Include migration"
        );

        for (kind, count) in [
            (None, 2),
            (Some("event"), 2),
            (Some("message"), 1),
            (Some("model_output"), 1),
            (Some("command"), 0),
            (Some("edit"), 0),
            (Some("verification"), 0),
        ] {
            let query = HistoryQuery {
                query: "migration".into(),
                repository: None,
                session: Some("main".into()),
                kind: kind.map(str::to_owned),
            };
            let results = history.search("owner", &query)?;
            assert_eq!(results.findings.len(), count, "{kind:?}");
            assert!(!results.partial);
            assert!(history.search("other", &query)?.findings.is_empty());
            for finding in results.findings {
                assert!(finding.excerpt.contains("migration"));
                if let Some("message" | "model_output") = kind {
                    assert_eq!(Some(finding.kind.as_str()), kind);
                }
                let saved = history
                    .read("owner", &finding.source)?
                    .ok_or("lost event")?;
                assert!(
                    saved.excerpt == "Include migration" || saved.excerpt.starts_with("Check step")
                );
            }
        }
        Ok(())
    }
}
