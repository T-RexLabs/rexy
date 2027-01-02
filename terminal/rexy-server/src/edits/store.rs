use super::Plan;
use crate::workspace::Patch;
use rexy_protocol::{EditState, EditSummary, TaskEdits};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Row};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) struct Ledger {
    connection: Connection,
    identity: String,
}

pub(crate) struct Edit {
    pub(crate) id: i64,
    pub(crate) digest: String,
    pub(super) plan: Plan,
    pub(crate) state: EditState,
    pub(super) action: String,
}

const SUMMARY: &str = "id, path, digest, state, detail, action";

pub(crate) fn path(database: &Path) -> PathBuf {
    database.with_extension("sqlite3-edits")
}

pub(crate) fn pending_sessions(database: &Path) -> Result<Vec<String>, crate::Failure> {
    let path = path(database);
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_millis(250))?;
    let mut statement = connection.prepare(
        "SELECT DISTINCT session FROM edits WHERE state IN ('pending', 'applying') ORDER BY session",
    )?;
    let sessions = statement.query_map([], |row| row.get(0))?;
    Ok(sessions.collect::<rusqlite::Result<_>>()?)
}

#[derive(serde::Serialize)]
pub(crate) struct History {
    entries: Vec<HistoryEntry>,
    before: Option<i64>,
}

#[derive(serde::Serialize)]
struct HistoryEntry {
    edit: EditSummary,
    source: Option<i64>,
}

// Keep the visibility rules of list(), including unattributed operator reversals.
// Only the owner's recorded model turn can identify the originating request.
pub(super) fn history(
    database: &Path,
    session: &str,
    before: Option<i64>,
) -> rusqlite::Result<History> {
    const PAGE: u16 = 32;
    let connection = read_ledger(database)?;
    let mut statement = connection.prepare(
        "SELECT e.id, e.path, e.digest, e.state, e.detail, e.action,
            (SELECT m.sequence FROM actions a
             JOIN model_turns t ON t.session_id = a.session_id AND t.input_sequence = a.turn_input_sequence
             JOIN sessions s ON s.id = a.session_id AND s.owner = a.actor
             JOIN events m ON m.session_id = s.id AND m.sequence = t.owner_source
                 AND m.kind = 'message' AND m.actor = s.owner
             WHERE a.id = e.action AND a.session_id = e.session
                 AND a.operator_command IS NULL AND a.program_parent IS NULL)
         FROM ledger.edits e
         WHERE e.session = ?1 AND e.id < ?2 AND instr(e.action, ?3) != 1
           AND (instr(e.action, ?4) != 1 OR e.state = 'applied')
         ORDER BY e.id DESC LIMIT ?5",
    )?;
    let rows = statement.query_map(
        params![
            session,
            before.unwrap_or(i64::MAX),
            super::PROPOSAL_ACTION,
            super::AUTO_PROPOSAL_ACTION,
            PAGE + 1
        ],
        |row| {
            Ok(HistoryEntry {
                edit: summary(row)?,
                source: row.get(6)?,
            })
        },
    )?;
    let mut entries = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let before = if entries.len() > usize::from(PAGE) {
        entries.truncate(usize::from(PAGE));
        entries.last().map(|row| row.edit.id)
    } else {
        None
    };
    Ok(History { entries, before })
}

fn read_ledger(database: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_secs(2))?;
    connection.execute(
        "ATTACH DATABASE ?1 AS ledger",
        [path(database).to_string_lossy().as_ref()],
    )?;
    Ok(connection)
}

pub(super) fn task_list(
    database: &Path,
    session: &str,
    source: i64,
    before: Option<i64>,
) -> rusqlite::Result<TaskEdits> {
    const PAGE: u16 = 32;

    let connection = read_ledger(database)?;
    let mut statement = connection.prepare(
        "SELECT e.id, e.path, e.digest, e.state, e.detail, e.action
         FROM ledger.edits e
         JOIN actions a ON a.id = e.action AND a.session_id = e.session
         JOIN model_turns t ON t.session_id = a.session_id AND t.input_sequence = a.turn_input_sequence
         JOIN sessions s ON s.id = e.session AND s.owner = a.actor
         JOIN events m ON m.session_id = s.id AND m.sequence = t.owner_source
             AND m.kind = 'message' AND m.actor = s.owner
         WHERE e.session = ?1 AND t.owner_source = ?2 AND (?3 IS NULL OR e.id < ?3)
             AND a.operator_command IS NULL AND a.program_parent IS NULL
         ORDER BY e.id DESC LIMIT ?4",
    )?;
    let rows = statement.query_map(params![session, source, before, PAGE + 1], summary)?;
    let mut edits = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let before = if edits.len() > usize::from(PAGE) {
        edits.truncate(usize::from(PAGE));
        edits.last().map(|edit| edit.id)
    } else {
        None
    };
    Ok(TaskEdits { edits, before })
}

impl Ledger {
    pub(super) fn open(path: &Path) -> rusqlite::Result<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        // Write-ahead logging lets history readers attach this ledger while an edit
        // is recorded; the rollback journal makes a reader fail once its wait ends.
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.execute_batch(include_str!("schema.sql"))?;
        let identity =
            connection.query_row("SELECT token FROM edit_identity WHERE id = 1", [], |row| {
                row.get(0)
            })?;
        Ok(Self {
            connection,
            identity,
        })
    }

    pub(super) fn ticket(&self, edit: &Edit) -> String {
        format!(
            "rexy-edit-{}-{}-{}",
            &self.identity[..12],
            edit.id,
            &edit.digest[..12]
        )
    }

    pub(super) fn request(
        &self,
        action: &str,
        session: &str,
        patch: &Patch,
    ) -> rusqlite::Result<Option<i64>> {
        self.record(action, session, &patch.path, patch, None)
    }

    pub(super) fn request_plan(
        &self,
        action: &str,
        session: &str,
        plan: &Plan,
    ) -> rusqlite::Result<Option<i64>> {
        self.record(action, session, &plan.label(), plan, None)
    }

    pub(super) fn request_review(
        &self,
        action: &str,
        session: &str,
        plan: &Plan,
        base: &serde_json::Value,
    ) -> rusqlite::Result<Option<i64>> {
        self.record(action, session, &plan.label(), plan, Some(base))
    }

    pub(super) fn review_base(&self, id: i64) -> rusqlite::Result<Option<String>> {
        self.connection
            .query_row(
                "SELECT metadata FROM edit_review_base WHERE edit = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()
    }

    fn record(
        &self,
        action: &str,
        session: &str,
        label: &str,
        plan: &impl serde::Serialize,
        base: Option<&serde_json::Value>,
    ) -> rusqlite::Result<Option<i64>> {
        let bytes = serde_json::to_string(plan)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        let digest = format!("{:x}", Sha256::digest(bytes.as_bytes()));
        // A replay must never replace the base of an earlier proposal.
        let transaction = base
            .map(|_| self.connection.unchecked_transaction())
            .transpose()?;
        let id = self.connection.query_row(
            "INSERT INTO edits(action, session, path, patch, digest, state, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, 'pending', ?6
             WHERE (SELECT count(*) FROM edits WHERE session = ?2 AND state IN ('pending','applying')) < 12
             ON CONFLICT(action) DO NOTHING RETURNING id",
            params![action, session, label, bytes, digest, crate::now_ms()],
            |row| row.get(0),
        ).optional()?;
        if let (Some(id), Some(base)) = (id, base) {
            self.connection.execute(
                "INSERT INTO edit_review_base(edit, metadata) VALUES (?1, ?2)",
                params![id, base.to_string()],
            )?;
        }
        if let Some(transaction) = transaction {
            transaction.commit()?;
        }
        match id {
            Some(_) => Ok(id),
            None => self.find_action(action),
        }
    }

    pub(super) fn observe_git(
        &self,
        edit: i64,
        metadata: &serde_json::Value,
    ) -> rusqlite::Result<()> {
        self.connection.execute(
            "INSERT OR IGNORE INTO edit_git VALUES (?1, ?2)",
            params![edit, metadata.to_string()],
        )?;
        Ok(())
    }

    pub(super) fn action_state(
        &self,
        session: &str,
        action: &str,
    ) -> rusqlite::Result<Option<(i64, EditState)>> {
        self.connection
            .query_row(
                "SELECT id, state FROM edits WHERE session = ?1 AND action = ?2",
                params![session, action],
                |row| Ok((row.get(0)?, read_state(row.get_ref(1)?.as_str()?)?)),
            )
            .optional()
    }

    pub(super) fn find_action(&self, action: &str) -> rusqlite::Result<Option<i64>> {
        self.connection
            .query_row("SELECT id FROM edits WHERE action = ?1", [action], |row| {
                row.get(0)
            })
            .optional()
    }

    // Approval order can differ from proposal order. Stream the full history,
    // including edits older than the 32 entries in a transcript update.
    pub(super) fn applied(
        &self,
        session: &str,
        mut visit: impl FnMut(Plan, Option<String>) -> Result<(), crate::Failure>,
    ) -> Result<(), crate::Failure> {
        let mut query = self.connection.prepare(
            "SELECT e.id,e.digest,e.patch,e.state,e.action,b.metadata
             FROM edits e LEFT JOIN edit_review_base b ON b.edit = e.id
             WHERE e.session = ?1 AND e.state = 'applied' AND instr(e.action, ?2) != 1
             ORDER BY e.resolved_at,e.id",
        )?;
        let mut rows = query.query(params![session, super::PROPOSAL_ACTION])?;
        while let Some(row) = rows.next()? {
            visit(decode(row)?.plan, row.get(5)?)?;
        }
        Ok(())
    }

    // Compare the entire request with the latest applications. Proposals
    // approved out of order must be reversed in application order.
    pub(super) fn latest_applications(
        &self,
        session: &str,
        count: u16,
    ) -> rusqlite::Result<Vec<i64>> {
        let mut query = self.connection.prepare(
            "SELECT id FROM edits WHERE session = ?1 AND state = 'applied' AND instr(action, ?2) != 1
             ORDER BY resolved_at DESC, id DESC LIMIT ?3",
        )?;
        let rows = query.query_map(params![session, super::PROPOSAL_ACTION, count], |row| {
            row.get(0)
        })?;
        rows.collect()
    }

    pub(super) fn list(&self, session: &str) -> rusqlite::Result<Vec<EditSummary>> {
        let sql = format!(
            "SELECT {SUMMARY} FROM edits WHERE session = ?1 AND instr(action, ?2) != 1
               AND (instr(action, ?3) != 1 OR state = 'applied')
             ORDER BY CASE WHEN state IN ('pending','applying') THEN 0 ELSE 1 END, id DESC LIMIT 32"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(
            params![session, super::PROPOSAL_ACTION, super::AUTO_PROPOSAL_ACTION],
            summary,
        )?;
        rows.collect()
    }

    pub(super) fn get(&self, session: &str, id: i64) -> rusqlite::Result<Option<Edit>> {
        self.connection
            .query_row(
                "SELECT id,digest,patch,state,action FROM edits WHERE session = ?1 AND id = ?2",
                params![session, id],
                decode,
            )
            .optional()
    }

    // Only completed automatic writes can use the regular diff and undo paths.
    // Proposals still require their own parent and attempt checks for decisions.
    pub(super) fn visible_edit(&self, session: &str, id: i64) -> rusqlite::Result<Option<Edit>> {
        Ok(self.get(session, id)?.filter(|edit| {
            !edit.action.starts_with(super::PROPOSAL_ACTION)
                && (!edit.action.starts_with(super::AUTO_PROPOSAL_ACTION)
                    || edit.state == EditState::Applied)
        }))
    }

    pub(super) fn ordinary_edit(&self, session: &str, id: i64) -> rusqlite::Result<Option<Edit>> {
        Ok(self.get(session, id)?.filter(|edit| {
            !edit.action.starts_with(super::PROPOSAL_ACTION)
                && !edit.action.starts_with(super::AUTO_PROPOSAL_ACTION)
        }))
    }

    pub(super) fn stale_review(
        &self,
        session: &str,
        id: i64,
        digest: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.connection.execute(
            "UPDATE edits SET state = 'stale', decision = 1, decided_at = ?4, resolved_at = ?4,
                 detail = 'The Git checkout no longer matches this proposal. Request a new diff.'
             WHERE session = ?1 AND id = ?2 AND digest = ?3 AND state = 'pending'",
            params![session, id, digest, crate::now_ms()],
        )?;
        Ok(changed == 1)
    }

    pub(super) fn decide(
        &self,
        session: &str,
        id: i64,
        digest: &str,
        approve: bool,
    ) -> rusqlite::Result<Option<bool>> {
        let state = if approve { "applying" } else { "rejected" };
        let changed = self.connection.execute(
            "UPDATE edits SET state = ?4, decision = ?5, decided_at = ?6,
                 resolved_at = CASE WHEN ?5 = 0 THEN ?6 ELSE NULL END
             WHERE session = ?1 AND id = ?2 AND digest = ?3 AND state = 'pending'",
            params![session, id, digest, state, approve, crate::now_ms()],
        )?;
        if changed != 0 {
            return Ok(Some(true));
        }
        let same: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM edits WHERE session = ?1 AND id = ?2 AND digest = ?3 AND decision = ?4)",
            params![session,id,digest,approve], |row| row.get(0),
        )?;
        Ok(same.then_some(false))
    }

    pub(super) fn unsettled(&self) -> rusqlite::Result<Vec<Edit>> {
        let mut statement = self.connection.prepare(
            "SELECT id,digest,patch,state,action FROM edits WHERE state = 'applying' ORDER BY id",
        )?;
        let rows = statement.query_map([], decode)?;
        rows.collect()
    }

    pub(super) fn finish(
        &self,
        id: i64,
        state: &str,
        detail: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE edits SET state = ?2, detail = ?3, resolved_at = ?4 WHERE id = ?1 AND state = 'applying'",
            params![id,state,detail,crate::now_ms()],
        )?;
        Ok(())
    }
}

fn decode(row: &Row<'_>) -> rusqlite::Result<Edit> {
    let plan = serde_json::from_str(row.get_ref(2)?.as_str()?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, error.into())
    })?;
    Ok(Edit {
        id: row.get(0)?,
        digest: row.get(1)?,
        plan,
        state: read_state(row.get_ref(3)?.as_str()?)?,
        action: row.get(4)?,
    })
}

fn summary(row: &Row<'_>) -> rusqlite::Result<EditSummary> {
    let state = read_state(row.get_ref(3)?.as_str()?)?;
    Ok(EditSummary {
        id: row.get(0)?,
        path: row.get(1)?,
        digest: row.get(2)?,
        state,
        detail: row.get(4)?,
        undo_edits: row
            .get_ref(5)?
            .as_str()?
            .strip_prefix("desktop-undo-request-")
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(ids, _)| {
                ids.split('.')
                    .map(str::parse)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()
            })
            .unwrap_or_default(),
        undo_of: row
            .get_ref(5)?
            .as_str()?
            .strip_prefix("desktop-undo-edit-")
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(id, _)| id.parse().ok()),
    })
}

fn read_state(text: &str) -> rusqlite::Result<EditState> {
    let state = match text {
        "pending" => EditState::Pending,
        "applying" => EditState::Applying,
        "applied" => EditState::Applied,
        "rejected" => EditState::Rejected,
        "stale" => EditState::Stale,
        "interrupted" => EditState::Interrupted,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(state)
}
