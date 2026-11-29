use crate::{
    capabilities::{DraftRoute, DRAFTS},
    now, Result,
};
use rusqlite::{params, Connection, OptionalExtension as _};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    pub draft: String,
    pub revision: u32,
    pub kind: Kind,
    pub capability: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Open,
    Dismiss,
    Correct,
    Submit,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Accept { label: String },
    Dismiss,
    Remove,
}

#[derive(Serialize)]
pub struct Preference {
    pub capability: String,
    pub status: String,
    pub label: String,
}

pub fn show(db: &Connection, id: &str, revision: u32, route: &DraftRoute) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO shown VALUES (?1,?2,?3,?4)",
        params![
            id,
            revision,
            serde_json::to_string(&route.candidates)?,
            route.chosen
        ],
    )?;
    if revision % 20 == 0 {
        db.execute(
            "DELETE FROM shown WHERE rowid < (SELECT max(rowid)-5000 FROM shown)",
            [],
        )?;
        db.execute(
            "DELETE FROM feedback WHERE observed < ?1",
            [now() - 30 * 24 * 3600 * 1000],
        )?;
    }
    Ok(())
}

pub fn signal(db: &mut Connection, input: &Signal) -> Result<bool> {
    let tx = db.transaction()?;
    let shown: Option<(String, Option<String>)> = tx
        .query_row(
            "SELECT candidates,chosen FROM shown WHERE draft=?1 AND revision=?2",
            params![input.draft, input.revision],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((candidates, chosen)) = shown else {
        return Ok(false);
    };
    let candidates: Vec<String> = serde_json::from_str(&candidates)?;
    let kind = match input.kind {
        Kind::Open => "open",
        Kind::Dismiss => "dismiss",
        Kind::Correct => "correct",
        Kind::Submit => "submit",
    };
    let valid = if kind == "correct" {
        let other = chosen.as_deref().is_some_and(|id| id != input.capability);
        other && candidates.contains(&input.capability)
    } else {
        chosen.as_deref() == Some(input.capability.as_str())
    };
    if !valid {
        return Ok(false);
    }
    tx.execute(
        "INSERT OR IGNORE INTO feedback VALUES (?1,?2,?3,?4,?5)",
        params![input.draft, input.revision, kind, input.capability, now()],
    )?;
    if kind == "correct" {
        let count: i64 = tx.query_row(
            "SELECT count(DISTINCT draft) FROM feedback WHERE kind='correct'
            AND value=?1 AND observed>=?2",
            params![input.capability, now() - 30 * 24 * 3600 * 1000],
            |row| row.get(0),
        )?;
        if count >= 3 {
            let label = DRAFTS
                .iter()
                .find(|cap| cap.id == input.capability)
                .map_or("Preferred card", |cap| cap.description);
            tx.execute(
                "INSERT OR IGNORE INTO preferences VALUES (?1,'suggested',?2)",
                params![input.capability, label],
            )?;
        }
    }
    tx.commit()?;
    Ok(true)
}

pub fn preferences(db: &Connection) -> Result<Vec<Preference>> {
    let mut statement = db.prepare("SELECT capability,status,label FROM preferences WHERE status IN ('suggested','accepted') ORDER BY capability")?;
    let entries = statement
        .query_map([], |row| {
            Ok(Preference {
                capability: row.get(0)?,
                status: row.get(1)?,
                label: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(entries)
}

pub fn accepted(db: &Connection) -> Result<Vec<String>> {
    Ok(preferences(db)?
        .into_iter()
        .filter(|entry| entry.status == "accepted")
        .map(|entry| entry.capability)
        .collect())
}

pub fn edit(db: &Connection, id: &str, edit: &Edit) -> Result<bool> {
    let changed = match edit {
        Edit::Accept { label } if !label.trim().is_empty() && label.len() <= 160 => db.execute(
            "UPDATE preferences SET status='accepted',label=?2 WHERE capability=?1 AND status IN ('suggested','accepted')",
            params![id,label.trim()],
        )?,
        Edit::Dismiss => db.execute("UPDATE preferences SET status='dismissed' WHERE capability=?1 AND status='suggested'", [id])?,
        Edit::Remove => db.execute("UPDATE preferences SET status='removed' WHERE capability=?1 AND status='accepted'", [id])?,
        Edit::Accept { .. } => 0,
    };
    Ok(changed == 1)
}
