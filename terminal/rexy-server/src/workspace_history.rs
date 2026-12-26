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
        let connection = self.catalog()?;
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
        let projection = Connection::open_in_memory()?;
        projection.execute_batch(
            "CREATE VIRTUAL TABLE history USING fts5(text, refs, record UNINDEXED, at_ms UNINDEXED);"
        )?;
        let mut partial = false;
        let mut sources = self.sources(None)?;
        sources.sort_by_key(|source| source.root != self.root);
        partial |= sources.len() > 32;

        let mut insert = projection.prepare("INSERT INTO history VALUES (?1, ?2, ?3, ?4)")?;
        let mut records = Vec::new();
        'sources: for source in sources.into_iter().take(32) {
            let request = ReadRecords {
                actor,
                session: query.session.as_deref(),
                record: None,
            };
            for kind in [
                HistoryRecord::Event,
                HistoryRecord::Command,
                HistoryRecord::Edit,
            ] {
                if let Ok(findings) = self.records(&source, &request, kind) {
                    partial |= findings.len() >= RECORD_LIMIT as usize;
                    for finding in findings {
                        if records.len() == 8_192 {
                            partial = true;
                            break 'sources;
                        }
                        if matches_filters(query, &finding) && include(&finding) {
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
        let (extension, sql) = match kind {
            HistoryRecord::Event => (None, EVENTS),
            HistoryRecord::Command => (Some("sqlite3-commands"), COMMANDS),
            HistoryRecord::Edit => (Some("sqlite3-edits"), EDITS),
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

        let mut statement = connection.prepare(sql)?;
        let path = source.root.strip_prefix(&self.root)?.to_string_lossy();
        let workspace_path = if path.is_empty() { "." } else { &path };
        let rows = statement.query_map(
            params![request.actor, request.session, request.record, RECORD_LIMIT],
            |row| {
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
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

struct ReadRecords<'a> {
    actor: &'a str,
    session: Option<&'a str>,
    record: Option<i64>,
}

const EVENTS: &str = "
    SELECT e.session_id, e.sequence, e.at_ms, e.kind,
           CASE e.kind
             WHEN 'model_output' THEN COALESCE(substr(json_extract(CAST(p.bytes AS TEXT), '$.content.text'), 1, 4096), '')
             ELSE substr(p.bytes, 1, 4096) END,
           NULL, NULL, NULL
    FROM events e JOIN sessions s ON s.id = e.session_id JOIN payloads p ON p.digest = e.payload_digest
    WHERE s.owner = ?1 AND (?2 IS NULL OR e.session_id = ?2) AND (?3 IS NULL OR e.sequence = ?3)
      AND e.kind IN ('message', 'model_output', 'verification')
      AND NOT EXISTS (SELECT 1 FROM model_turns t WHERE t.session_id = e.session_id
                      AND t.output_sequence = e.sequence AND t.suppressed = 1)
    ORDER BY e.at_ms DESC, e.rowid DESC LIMIT ?4";

const EDITS: &str = "
    SELECT e.session, e.id, e.resolved_at, 'edit',
           e.path || ' ' || e.state || ' ' || COALESCE(e.detail, ''),
           g.metadata, e.digest, NULL
    FROM ledger.edits e JOIN sessions s ON s.id = e.session
    LEFT JOIN ledger.edit_git g ON g.edit = e.id
    WHERE s.owner = ?1 AND (?2 IS NULL OR e.session = ?2) AND (?3 IS NULL OR e.id = ?3)
      AND e.resolved_at IS NOT NULL
    ORDER BY e.resolved_at DESC, e.id DESC LIMIT ?4";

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
    WHERE s.owner = ?1 AND (?2 IS NULL OR c.session = ?2) AND (?3 IS NULL OR c.id = ?3)
      AND c.state IN ('succeeded', 'failed') AND c.resolved_at IS NOT NULL
    ORDER BY c.resolved_at DESC, c.id DESC LIMIT ?4";

fn matches_filters(query: &HistoryQuery, finding: &HistoryFinding) -> bool {
    query.kind.as_ref().is_none_or(|kind| kind == &finding.kind)
        && query.repository.as_ref().is_none_or(|repository| {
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
        "Search prior workspace work by literal terms. Filter by repository, session or record kind. Saved findings are advisory; verify current state before acting."
    }

    fn argument_schema(&self) -> Value {
        json!({"type":"object","required":["query"],"additionalProperties":false,"properties":{
            "query":{"type":"string","maxLength":256},"repository":{"type":"string"},
            "session":{"type":"string"},"kind":{"type":"string"}
        }})
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        let query: HistoryQuery =
            serde_json::from_value(arguments.clone()).map_err(|_| "invalid_history_query")?;
        expression(&query.query)
            .ok_or("invalid_history_query")
            .map(|_| ())
    }

    fn validation_hint(&self, arguments: &Value, code: &str) -> Option<String> {
        (code == "invalid_history_query" && arguments.get("limit").is_some())
            .then(|| format!("Remove limit. History search returns up to {RESULT_LIMIT} results."))
    }

    fn concurrent_read(&self) -> Option<&dyn ConcurrentRead> {
        Some(self)
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        context.run_read(self, arguments)
    }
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
